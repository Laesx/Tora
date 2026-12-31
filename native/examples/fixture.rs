//! Writes a synthetic data folder for smoke tests (no one's real list): `cargo run --release --example
//! fixture -- <empty folder> [count] [--distinct] [--library <empty folder>] [--accounts]`, then
//! `tora-native --data <folder>`. `--library` also writes tiny made-up video files there. With
//! `--distinct` every cover URL differs (`?n=<i>`), so each one is downloaded and decoded on its own, as a
//! real list's covers are (memory of the cover cache). Ids start at 9,000,000
//! (anime-relations has rules for small real ids).
//! `--accounts` adds two made-up signed-in accounts: only run such a folder with the network blocked, or their
//! sign-in fails at once.
//! Covers point at a few AniList CDN pictures, repeated.

use std::collections::HashMap;

use tora_core::db::{AnimeEntry, Database, ListOwner, TrackerAccount};
use tora_core::trackers::{MediaMetadata, MediaRelation, RemoteListMembership, SeasonalAnime};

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
const LISTS: &[&str] = &["Rewatch someday", "With friends", "Favorites"];
const STATUSES: &[&str] = &["CURRENT", "CURRENT", "PLANNING", "COMPLETED", "COMPLETED", "PAUSED", "DROPPED", "REPEATING"];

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
                relations: Some(vec![
                    relation(entries[(i + 6) % entries.len()].id, "SEQUEL", "The one after", 2011),
                    relation(8_000_000 + i as i64, "SIDE_STORY", "A story on the side", 2012),
                    relation(7_000_000 + i as i64, "SOURCE", "The manga", 2005),
                ]),
                ..Default::default()
            },
        })
        .collect();
    db.put_media_metadata_many(now, &known).expect("write the related anime");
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
            let folder = library.join(&e.title_romaji);
            std::fs::create_dir_all(&folder).expect("make a library folder");
            let last = e.episodes.unwrap_or(6).min(if i % 3 == 0 { 26 } else { e.user_progress + 2 });
            for episode in 1..=last {
                let name = format!("[Group{}] {} - {episode:02} (1080p) [HEVC].mkv", i % 3, e.title_romaji);
                std::fs::write(folder.join(name), vec![0u8; 4096]).expect("write a file");
            }
        }
        db.add_library_folder(&library.to_string_lossy(), None).expect("add the library folder");
        db.scan_all_library_folders().expect("scan the library folder");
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
