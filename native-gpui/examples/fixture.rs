//! Writes a synthetic data folder for smoke tests (no one's real list): `cargo run --release --example
//! fixture -- <empty folder> [count] [--distinct]`, then `tora-native-gpui --data <folder>`. With
//! `--distinct` every cover URL differs (`?n=<i>`), so each one is downloaded and decoded on its own, as a
//! real list's covers are (memory of the cover cache). Ids start at 9,000,000
//! (anime-relations has rules for small real ids). Covers point at a few AniList CDN pictures, repeated.

use tora_core::db::{AnimeEntry, Database};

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
                genres: vec!["Drama".into(), "Slice of Life".into()],
                studios: vec![["Madhouse", "Kyoto Animation", "Studio 雲"][i % 3].into()],
                next_airing_episode: None,
                next_airing_at: None,
                trailer_url: None,
                site_url: None,
                source_material: None,
                start_date: None,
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
    println!("{} synthetic entries in {}", entries.len(), dir.display());
}
