//! Writes a synthetic data folder for smoke tests (no one's real list): `cargo run --release --example
//! fixture -- <empty folder> [count] [--distinct] [--library <empty folder>] [--accounts]`, then
//! `tora-native --data <folder>`. `--library` also writes tiny made-up video files there. With
//! `--distinct` every cover URL differs (`?n=<i>`), so each one is downloaded and decoded on its own, as a
//! real list's covers are (memory of the cover cache). Ids start at 9,000,000
//! (anime-relations has rules for small real ids).
//! `--accounts` adds two made-up signed-in accounts: only run such a folder with the network blocked, or their
//! sign-in fails at once.
//! The first anime has a real one (AniList 16498) among its related anime: its page and saga are then read from
//! AniList, without an account. The first 60 have characters, staff and recommendations; the last 300 days a
//! made-up watch history.
//! Covers point at a few AniList CDN pictures, repeated.

use std::collections::HashMap;

use chrono::Datelike as _;
use tora_core::db::{AniListHistoryState, AnimeEntry, Database, ImportStatus, ListOwner, TrackerAccount};
use tora_core::trackers::{
    ActivityMedia, AiringScheduleItem, CharacterRole, MediaDetails, MediaMetadata, MediaRanking, MediaRecommendation, MediaRelation, MediaTag,
    RemoteListActivity, RemoteListMembership, SeasonalAnime, StaffRole, StudioRef, VoiceActor,
};

const COVERS: &[&str] = &[
    "https://s4.anilist.co/file/anilistcdn/media/anime/cover/large/bx1-CXtrrkMpJ8Zq.png",
    "https://s4.anilist.co/file/anilistcdn/media/anime/cover/large/bx5114-KJTQz9AIm6Wk.jpg",
    "https://s4.anilist.co/file/anilistcdn/media/anime/cover/large/bx16498-73IhOXpJZiMF.jpg",
    "https://s4.anilist.co/file/anilistcdn/media/anime/cover/large/bx21-YCDoj1EkAxFn.jpg",
];
const TITLES: &[(&str, &str)] = &[
    ("Hoshi no Kanata", "星の彼方"),
    ("Kaze to Ki no Uta", "風と木の詩"),
    ("Tsuki ga Kirei desu ne: Mou Ichido", "月が綺麗ですね もう一度"),
    ("Sora no Oto", "ソ・ラ・ノ・ヲ・ト"),
    ("Dungeon Meshi", "ダンジョン飯"),
    ("A very long romaji title that has to be truncated somewhere in the card footer", "とても長いタイトル"),
];
const GENRES: &[&str] = &["Drama", "Slice of Life", "Action", "Comedy", "Romance", "Fantasy", "Sci-Fi", "Mystery"];
const TAGS: &[&str] = &["Iyashikei", "Ensemble Cast", "Travel", "Tragic Ending", "School", "Female Protagonist", "Seinen", "Magic"];
const LISTS: &[&str] = &["Rewatch someday", "With friends", "Favorites"];
const STATUSES: &[&str] = &["CURRENT", "CURRENT", "PLANNING", "COMPLETED", "COMPLETED", "PAUSED", "DROPPED", "REPEATING"];

/// This season and the one before (half of each on the list), and what airs from last week to the next one.
fn seasons_and_weeks(db: &Database, now: i64, entries: &[AnimeEntry], metadata: &MediaMetadata) {
    let today = chrono::Local::now().date_naive();
    let of = |n: i32| (n.div_euclid(4), ["WINTER", "SPRING", "SUMMER", "FALL"][n.rem_euclid(4) as usize]);
    let current = today.year() * 4 + today.month0() as i32 / 3;
    for back in 0..2 {
        let (year, season) = of(current - back);
        let items: Vec<SeasonalAnime> = (0..90)
            .map(|i| {
                let mut e = entries[(i * 3 + back as usize) % entries.len()].clone();
                e.id = if i % 2 == 0 { e.id } else { 8_500_000 + i as i64 + 1_000 * back as i64 };
                e.anilist_id = Some(e.id);
                if i % 2 == 1 {
                    e.title_romaji = format!("Shin Anime {i}: {}", TITLES[i % 6].0);
                    e.title_english = (i % 3 == 0).then(|| format!("New Anime {i}"));
                    e.user_status = "PLANNING".into();
                    (e.user_progress, e.user_score) = (0, 0.);
                }
                e.format = ["TV", "TV", "TV_SHORT", "MOVIE", "OVA", "ONA", "SPECIAL"][i % 7].into();
                (e.season, e.season_year) = (Some(season.into()), Some(year as u32));
                e.airing_status = ["RELEASING", "FINISHED", "NOT_YET_RELEASED"][i % 3].into();
                let mut metadata = metadata.clone();
                metadata.prequels = Some(Vec::new());
                SeasonalAnime { entry: e, popularity: Some(90_000 - 900 * i as u32), metadata }
            })
            .collect();
        db.put_season_cache(season, year as u32, now, &items).expect("write a season");
    }
    let monday = today - chrono::Days::new(today.weekday().num_days_from_monday() as u64);
    let midnight = |days: i64| {
        let day = monday + chrono::TimeDelta::days(days);
        day.and_time(chrono::NaiveTime::MIN).and_local_timezone(chrono::Local).earliest().expect("midnight").timestamp()
    };
    for week in -1..2i64 {
        let mut items: Vec<AiringScheduleItem> = (0..70usize)
            .map(|i| {
                let day = (i * 5 % 7) as i64;
                let mut media = entries[i % 2 * 100 + i].clone();
                if i % 2 == 1 {
                    media.id = 8_500_000 + i as i64;
                    media.title_romaji = format!("Shin Anime {i}: {}", TITLES[i % 6].0);
                }
                AiringScheduleItem {
                    episode: (3 + week + (i % 9) as i64) as u32,
                    airing_at: midnight(week * 7 + day) + 3_600 * (9 + (i as i64 * 3) % 14) + 1_800 * (i as i64 % 2),
                    media,
                    country: Some(["JP", "JP", "JP", "CN", "KR"][i % 5].into()),
                }
            })
            .collect();
        // A whole season released at once
        items.extend((1..=12).map(|episode| AiringScheduleItem {
            episode,
            airing_at: midnight(week * 7 + 3) + 3_600 * 9,
            media: entries[8].clone(),
            country: Some("JP".into()),
        }));
        items.sort_by_key(|i| i.airing_at);
        db.put_airing_schedule_cache(midnight(week * 7), midnight(week * 7 + 7), now, &items).expect("write a week");
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let dir = std::path::PathBuf::from(args.first().expect("usage: fixture <empty folder> [count]"));
    let count: usize = args.get(1).and_then(|c| c.parse().ok()).unwrap_or(600);
    let distinct = args.iter().any(|a| a == "--distinct");
    if dir.join("tora_library.db").exists() {
        eprintln!("{} already holds a database", dir.display());
        std::process::exit(1);
    }
    let db = Database::open(&dir.join("tora_library.db")).expect("create the database");
    let now = chrono::Utc::now().timestamp();
    let entries: Vec<AnimeEntry> = (0..count)
        .map(|i| {
            let (romaji, native) = TITLES[i % TITLES.len()];
            let episodes = [12u32, 13, 24, 25, 1, 0][i % 6];
            let status = STATUSES[i % STATUSES.len()];
            let progress = match status {
                "COMPLETED" => episodes,
                "PLANNING" => 0,
                _ => (i as u32 % 12).min(episodes.max(1)),
            };
            AnimeEntry {
                id: 9_000_000 + i as i64,
                anilist_id: Some(9_000_000 + i as i64),
                mal_id: None,
                title_romaji: format!("{romaji} {}", i / TITLES.len() + 1),
                title_english: (i % 3 == 0).then(|| format!("English Title {i}")),
                title_native: Some(native.to_string()),
                synonyms: vec![],
                custom_synonyms: vec![],
                format: ["TV", "MOVIE", "OVA", "TV_SHORT"][i % 4].into(),
                airing_status: if i % 5 == 0 { "RELEASING" } else { "FINISHED" }.into(),
                episodes: (episodes > 0).then_some(episodes),
                duration: Some(24),
                season: Some(["WINTER", "SPRING", "SUMMER", "FALL"][i % 4].into()),
                season_year: Some(2000 + (i % 26) as u32),
                average_score: (i % 7 != 0).then_some(60 + (i % 35) as u32),
                cover_image: {
                    let url = COVERS[i % COVERS.len()].replace("/large/", "/extraLarge/");
                    if distinct { format!("{url}?n={i}") } else { url }
                },
                banner_image: None,
                cover_color: None,
                synopsis: format!(
                    "A synthetic entry for the prototype's smoke test.<br><br>Line two with <i>markup</i> &amp; an entity. \
                     日本語の文も入れておきます。{}",
                    "Filler sentence to wrap across lines. ".repeat(i % 8)
                ),
                genres: vec![GENRES[i % 8].into(), GENRES[(i / 3 + 1) % 8].into()],
                studios: vec![["Madhouse", "Kyoto Animation", "Studio 雲"][i % 3].into()],
                next_airing_episode: (i % 5 == 0).then_some(progress + 2),
                next_airing_at: (i % 5 == 0).then_some(now + 7_200 + (i as i64 % 40) * 14_400),
                trailer_url: None,
                site_url: None,
                source_material: None,
                start_date: Some(format!("{}-{:02}-07", 2000 + i % 26, 1 + (i % 4) * 3)),
                end_date: None,
                user_status: status.into(),
                user_progress: progress,
                user_score: if i % 4 == 0 { 70. + (i % 30) as f64 } else { 0. },
                user_repeats: 0,
                user_notes: String::new(),
                user_started_at: Some("2026-01-02".into()),
                user_completed_at: None,
                custom_folder: None,
                updated_at: now - (i as i64) * 3_600,
                local_episode_count: 0,
                available_episodes: vec![],
                offline_episodes: vec![],
                sync_pending: false,
                remote_entry_id: None,
            }
        })
        .collect();
    db.upsert_anime_entries_batch(&entries).expect("write the entries");
    // Related anime of the first ones: the next entry, and one that isn't on the list
    let relation = |id: i64, kind: &str, title: &str, year: u32| MediaRelation {
        id,
        relation_type: kind.into(),
        media_type: if kind == "SOURCE" { "MANGA" } else { "ANIME" }.into(),
        title_romaji: title.into(),
        title_english: None,
        title_native: None,
        format: Some(if kind == "SOURCE" { "MANGA" } else { "TV" }.into()),
        status: Some("FINISHED".into()),
        episodes: Some(12),
        year: Some(year),
        cover_image: Some(COVERS[1].into()),
    };
    let known: Vec<SeasonalAnime> = entries
        .iter()
        .take(60)
        .enumerate()
        .map(|(i, e)| SeasonalAnime {
            entry: e.clone(),
            popularity: Some(1000),
            metadata: MediaMetadata {
                relations: Some({
                    let mut all = vec![
                        relation(entries[(i + 6) % entries.len()].id, "SEQUEL", "The one after", 2011),
                        relation(8_000_000 + i as i64, "SIDE_STORY", "A story on the side", 2012),
                        relation(7_000_000 + i as i64, "SOURCE", "The manga", 2005),
                    ];
                    if i == 0 {
                        all.push(relation(16_498, "PREQUEL", "Shingeki no Kyojin", 2013));
                        all.extend((1..5).map(|n| relation(8_100_000 + n, "SPIN_OFF", &format!("Spin-off number {n}"), 2013 + n as u32)));
                    }
                    all
                }),
                mean_score: Some(78),
                favourites: Some(12_345),
                prequels: Some(Vec::new()),
                studios: vec![
                    StudioRef { id: 11, name: "Madhouse".into(), is_main: true, is_animation_studio: true },
                    StudioRef { id: 12, name: "Aniplex".into(), is_main: false, is_animation_studio: false },
                    StudioRef { id: 13, name: "TOHO animation".into(), is_main: false, is_animation_studio: false },
                ],
                tags: TAGS
                    .iter()
                    .enumerate()
                    .map(|(n, tag)| MediaTag { name: tag.to_string(), rank: Some(95 - n as u32 * 6), is_spoiler: n == 3 })
                    .collect(),
                rankings: vec![
                    MediaRanking { rank: 3, kind: "RATED".into(), all_time: false, season: Some("FALL".into()), year: Some(2023), context: "highest rated".into() },
                    MediaRanking { rank: 41, kind: "POPULAR".into(), all_time: true, season: None, year: None, context: "most popular all time".into() },
                ],
            },
        })
        .collect();
    db.put_media_metadata_many(now, &known).expect("write the related anime");
    seasons_and_weeks(&db, now, &entries, &known[0].metadata);
    let actor = |n: i64, language: &str| VoiceActor {
        id: 500 + n,
        name: format!("{language} Voice {n}"),
        name_native: Some("声 優".into()),
        image: Some(COVERS[n as usize % 4].into()),
        language: language.into(),
    };
    for (i, item) in known.iter().enumerate() {
        let details = MediaDetails {
            characters: (0..25)
                .map(|n| CharacterRole {
                    id: 100 + n,
                    name: if n == 1 { "A character with a name long enough for two lines".into() } else { format!("Character {n}") },
                    name_native: None,
                    image: Some(COVERS[(i + n as usize) % 4].into()),
                    role: if n < 3 { "MAIN" } else { "SUPPORTING" }.into(),
                    voice_actors: if n % 7 == 6 { vec![] } else { vec![actor(n, "Japanese"), actor(n + 50, "English")] },
                })
                .collect(),
            characters_page: 1,
            characters_has_more: false,
            staff: (0..14)
                .map(|n| StaffRole {
                    id: 300 + n,
                    name: format!("Staff Member {n}"),
                    name_native: None,
                    image: Some(COVERS[n as usize % 4].into()),
                    role: ["Director", "Series Composition", "Music", "Theme Song Performance (OP1)"][n as usize % 4].into(),
                })
                .collect(),
            staff_has_more: true,
            recommendations: (0..6)
                .map(|n| MediaRecommendation {
                    rating: 60 - n * 9,
                    media: relation(entries[(i + 11 * n as usize + 1) % entries.len()].id, "RECOMMENDATION", "Another one", 2015),
                })
                .collect(),
            recommendations_fetched: true,
        };
        db.put_media_details(item.entry.id, now, &details).expect("write the details");
    }
    // Watched over the last 300 days, more in some weeks than in others
    let mut rows = Vec::new();
    for (i, e) in entries.iter().take(120).enumerate() {
        let start = now - 86_400 * (300 - (i as i64 * 37) % 290);
        for episode in 1..=e.user_progress.min(24) {
            let at = start + (episode as i64 - 1) * 86_400 * (1 + i as i64 % 4) + (i as i64 * 977) % 20_000;
            rows.push((e, episode, at));
        }
        if i == 3 {
            rows.extend((1..=e.user_progress.min(5)).map(|episode| (e, episode, now - 86_400 * (6 - episode as i64))));
        }
    }
    rows.retain(|(_, _, at)| *at < now);
    let account = rusqlite::Connection::open(dir.join("accounts/local.db")).expect("open the account's database");
    for (n, (e, episode, at)) in rows.iter().enumerate() {
        let player = ["mpv", "Manual", "IINA", "VLC"][n % 4];
        let id = db
            .record_watch_history(Some(e.id), &e.title_romaji, *episode, player, "", true)
            .expect("write the history");
        account.execute("UPDATE watch_history SET timestamp_unix = ?1 WHERE id = ?2", (at, id)).expect("date the history");
    }
    drop(account);
    let names: Vec<String> = LISTS.iter().map(|n| n.to_string()).collect();
    let on_lists: HashMap<i64, RemoteListMembership> = entries
        .iter()
        .step_by(7)
        .enumerate()
        .map(|(i, e)| (e.id, RemoteListMembership { lists: vec![names[i % names.len()].clone()], hidden_from_status_lists: i % 11 == 10 }))
        .collect();
    db.merge_remote_custom_lists(&names, &on_lists).expect("write the custom lists");
    if let Some(library) = args.iter().position(|a| a == "--library").and_then(|i| args.get(i + 1)) {
        let library = std::path::Path::new(library);
        for (i, e) in entries.iter().take(80).enumerate() {
            // Windows allows no ":" in a name
            let title = e.title_romaji.replace(':', "");
            let folder = library.join(&title);
            std::fs::create_dir_all(&folder).expect("make a library folder");
            let last = e.episodes.unwrap_or(6).min(if i % 3 == 0 { 26 } else { e.user_progress + 2 });
            for episode in 1..=last {
                let name = format!("[Group{}] {} - {episode:02} (1080p) [HEVC].mkv", i % 3, title);
                std::fs::write(folder.join(name), vec![0u8; 4096]).expect("write a file");
            }
        }
        db.add_library_folder(&library.to_string_lossy(), None).expect("add the library folder");
        db.scan_all_library_folders().expect("scan the library folder");
    }
    // Activity from before Tora: `--import done`, or `half` for one that was paused
    if let Some(how) = args.iter().position(|a| a == "--import").and_then(|i| args.get(i + 1)) {
        let mut items = Vec::new();
        for (i, e) in entries.iter().take(150).enumerate() {
            let start = now - 86_400 * (400 + (i as i64 * 53) % 1500);
            for part in 0..(e.user_progress / 3).min(8) {
                let (from, to) = (part * 3 + 1, part * 3 + 3);
                items.push(RemoteListActivity {
                    id: (i as i64) * 100 + part as i64 + 1,
                    media_id: e.id,
                    status: if i % 9 == 0 { "rewatched episode" } else { "watched episode" }.into(),
                    progress_from: Some(from),
                    progress_to: Some(to),
                    created_at: start + part as i64 * 86_400 * 7 + (i as i64 * 1931) % 40_000,
                    media: ActivityMedia {
                        title_romaji: e.title_romaji.clone(),
                        title_english: None,
                        title_native: None,
                        cover: String::new(),
                        format: None,
                        episodes: e.episodes,
                    },
                });
            }
        }
        let times = || items.iter().map(|i| i.created_at);
        let (oldest, newest) = (times().min().unwrap_or(now), times().max().unwrap_or(now));
        let done = how == "done";
        let state = AniListHistoryState {
            status: if done { ImportStatus::Done } else { ImportStatus::Paused },
            cursor: Some(if done { oldest } else { (oldest + newest) / 2 }),
            newest_at: Some(newest),
            earliest_at: Some(oldest),
            fetched: items.len() as u32,
            finished_at: done.then_some(now - 7200),
            ..AniListHistoryState::default()
        };
        db.store_anilist_activities(&items, Some(&state)).expect("write the imported activity");
    }
    if args.iter().any(|a| a == "--accounts") {
        // The last one is in use, and the first to sign in takes over the list
        for (tracker, user_id, username) in [("anilist", 1, "tester"), ("mal", 2, "someone_else"), ("anilist", 1, "tester")] {
            db.switch_account(&ListOwner::new(tracker, user_id)).expect("switch the account");
            db.set_tracker_account(&TrackerAccount {
                tracker: tracker.into(),
                user_id,
                username: username.into(),
                avatar_url: None,
                access_token: "made-up".into(),
                refresh_token: None,
                expires_at: None,
            })
            .expect("write the account");
        }
    }
    println!("{} synthetic entries in {}", entries.len(), dir.display());
}
