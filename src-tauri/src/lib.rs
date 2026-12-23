pub mod data_migration;
pub mod db;
pub mod detection;
pub mod discord;
pub mod library;
pub mod logging;
pub mod memory;
pub mod sign_in;
pub mod trackers;
pub mod sync;
pub mod torrents;
pub mod tray;
pub mod updates;
pub mod webview_failures;

use crate::db::{
    AccountInfo, AniListHistoryStatus, AnimeEntry, AppSettings, BatchAnimeUpdatePatch, CachedSeason,
    CustomListChange, CustomListsState, Database, HistoryQuery, HistoryRow, HistorySource, HistoryTitleFilter,
    HistoryTitles, LibraryFolder,
    ListStats, LocalEpisodeFile, MonthCount, SettingsBackupInfo, TimelineEpisode, WatchHistoryEntry,
};
use crate::detection::anisthesia::{
    detect_active_media_player, foreground_process_id, DetectedMediaSession, UpdatePolicy,
};
use crate::detection::anitomy::{parse_filename, AnitomyElements};
use crate::discord::{DiscordPresence, PresenceAnime, PresenceInfo};
use crate::library::progress::{ScanProgress, EVENT_SCAN_PROGRESS};
use crate::library::scanner::{DriveStorageSummary, LibraryMonitorHandle, LibraryStatus, ScanSummary};
use crate::trackers::{
    AccessTokens, AuthMethod, SeasonalAnime, TrackerDescriptor, TrackerFeature, TrackerRegistry, TrackerUserProfile,
};
use crate::sync::{
    AiringScheduleResult, ChangeSource, SeasonResult, SignOutOutcome, SyncEmitter, SyncStatus, SyncSummary,
    TrackerSyncService, UserStateChange,
};
use crate::torrents::board::TorrentBoard;
use crate::torrents::client::DetectedApp;
use crate::torrents::config::{
    BoardOptions, FansubOverride, PriorityConfig, SearchFeed, TorrentFeed, TorrentFilter,
};
use crate::torrents::query::{ParsedQuery, Query};
use crate::torrents::remote::{RemoteClient, RemoteClientInfo, RemoteClientInput, TORRENT_REMOTE_KEY};
use crate::torrents::{BoardSource, DownloadRequest, DownloadSummary, TorrentCache};
use crate::updates::{RelationsInfo, ReleaseNote};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use tauri::{Emitter, Manager, State};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

/// HTTP user agent for every request Tora makes (AniList, feeds, .torrent downloads, GitHub).
pub const USER_AGENT: &str = concat!("Tora/", env!("CARGO_PKG_VERSION"), " (Anime Library Manager)");

/// App identifier of debug builds (`pnpm tauri dev`): their data lives apart from the release build's.
#[cfg(debug_assertions)]
const DEV_IDENTIFIER: &str = "ToraDev";

pub struct AppState {
    pub db: Arc<Database>,
    pub trackers: Arc<TrackerRegistry>,
    pub monitor: LibraryMonitorHandle,
    pub active_session: Arc<Mutex<Option<DetectedMediaSession>>>,
    pub oauth_listener_active: Arc<AtomicBool>,
    /// Single owner of user-list mutations and AniList push/pull.
    pub sync: Arc<TrackerSyncService>,
    /// `Database::matcher_generation` at the last match attempt for the active (unmatched) session.
    /// A continuing unmatched session is only re-matched once the matcher data changed since then.
    pub unmatched_check_generation: AtomicU64,
    /// `recognition_library_only`: the last media found outside the library (player + title) and when it
    /// was checked, so the poll skips the query for it for `IGNORED_MEDIA_RECHECK_SECS`.
    pub ignored_media: Mutex<Option<(String, i64)>>,
    /// RAM cache of fetched torrent feeds + releases sent this session.
    pub torrents: Arc<TorrentCache>,
    /// Discord Rich Presence for the playing anime (fed by the media poll).
    pub discord: DiscordPresence,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FilenameTestResult {
    pub parsed: AnitomyElements,
    pub matched_anime_id: Option<i64>,
    pub matched_anime_title: Option<String>,
    pub matched_cover_image: Option<String>,
}

#[tauri::command]
async fn get_anime_list(state: State<'_, AppState>) -> Result<Vec<AnimeEntry>, String> {
    let db = state.db.clone();
    tokio::task::spawn_blocking(move || db.list_anime_entries())
        .await
        .map_err(|e| e.to_string())?
}

/// Only these entries (ids that no longer exist are skipped); used to apply scan / scrobble deltas.
#[tauri::command]
async fn get_anime_entries(state: State<'_, AppState>, ids: Vec<i64>) -> Result<Vec<AnimeEntry>, String> {
    let db = state.db.clone();
    tokio::task::spawn_blocking(move || db.get_anime_entries_by_ids(&ids))
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn update_anime_entry(
    state: State<'_, AppState>,
    anime_id: i64,
    user_status: String,
    user_progress: u32,
    user_score: f64,
    user_repeats: u32,
    user_notes: String,
    custom_folder: Option<String>,
    synonyms: Option<Vec<String>>,
    user_started_at: Option<String>,
    user_completed_at: Option<String>,
) -> Result<AnimeEntry, String> {
    // The sync service validates, derives status/dates, writes SQLite, refreshes the active playback
    // session and pushes to AniList in the background.
    state
        .sync
        .apply_local_update(UserStateChange {
            status: Some(user_status),
            progress: Some(user_progress),
            score: Some(user_score),
            repeats: Some(user_repeats),
            notes: Some(user_notes),
            started_at: user_started_at,
            completed_at: user_completed_at,
            custom_folder: Some(custom_folder),
            synonyms,
            ..UserStateChange::new(anime_id, ChangeSource::Manual)
        })
        .await
}

#[tauri::command]
async fn batch_update_anime_entries(
    state: State<'_, AppState>,
    patch: BatchAnimeUpdatePatch,
) -> Result<Vec<AnimeEntry>, String> {
    state.sync.apply_batch(patch).await
}

#[tauri::command]
async fn get_custom_lists(state: State<'_, AppState>) -> Result<CustomListsState, String> {
    let db = state.db.clone();
    tokio::task::spawn_blocking(move || db.get_custom_lists())
        .await
        .map_err(|e| e.to_string())?
}

/// The list owner's AniList score format (`POINT_100`, `POINT_10_DECIMAL`, …); pulls keep it current.
#[tauri::command]
async fn get_score_format(state: State<'_, AppState>) -> Result<String, String> {
    let db = state.db.clone();
    tokio::task::spawn_blocking(move || db.score_format())
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn get_release_preferences(
    state: State<'_, AppState>,
) -> Result<std::collections::HashMap<i64, String>, String> {
    let db = state.db.clone();
    tokio::task::spawn_blocking(move || db.release_preferences())
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn set_release_preference(
    state: State<'_, AppState>,
    anime_id: i64,
    release: Option<String>,
) -> Result<(), String> {
    let db = state.db.clone();
    tokio::task::spawn_blocking(move || db.set_release_preference(anime_id, release.as_deref()))
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn get_not_interested(state: State<'_, AppState>) -> Result<Vec<i64>, String> {
    let db = state.db.clone();
    tokio::task::spawn_blocking(move || db.not_interested_ids())
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn set_not_interested(
    state: State<'_, AppState>,
    anime_ids: Vec<i64>,
    hidden: bool,
) -> Result<(), String> {
    let db = state.db.clone();
    tokio::task::spawn_blocking(move || db.set_not_interested(&anime_ids, hidden))
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn set_anime_custom_lists(
    state: State<'_, AppState>,
    change: CustomListChange,
) -> Result<CustomListsState, String> {
    state.sync.set_custom_lists(change).await
}

#[tauri::command]
async fn create_custom_list(
    state: State<'_, AppState>,
    name: String,
) -> Result<CustomListsState, String> {
    state.sync.create_custom_list(name).await
}

#[tauri::command]
async fn delete_custom_list(
    state: State<'_, AppState>,
    name: String,
) -> Result<CustomListsState, String> {
    state.sync.delete_custom_list(name).await
}

#[tauri::command]
async fn rename_custom_list(
    state: State<'_, AppState>,
    old: String,
    new: String,
) -> Result<CustomListsState, String> {
    state.sync.rename_custom_list(old, new).await
}

#[tauri::command]
async fn batch_delete_anime_entries(
    state: State<'_, AppState>,
    anime_ids: Vec<i64>,
) -> Result<(), String> {
    state.sync.delete_entries(anime_ids).await
}

#[tauri::command]
async fn add_or_upsert_anime(
    state: State<'_, AppState>,
    entry: AnimeEntry,
) -> Result<AnimeEntry, String> {
    state.sync.add_entry(entry).await
}

#[tauri::command]
async fn delete_anime_entry(
    state: State<'_, AppState>,
    anime_id: i64,
) -> Result<(), String> {
    state.sync.delete_entries(vec![anime_id]).await
}

/// Every tracker Tora can sync with (name, sign-in method, link templates).
#[tauri::command]
async fn get_trackers(state: State<'_, AppState>) -> Result<Vec<TrackerDescriptor>, String> {
    Ok(state.trackers.descriptors())
}

/// What the app shows about tracking: the active tracker (the signed-in account's, else the list owner's)
/// and the signed-in account, if any. Never a token.
#[derive(Debug, Clone, Serialize)]
pub struct TrackerState {
    pub tracker: TrackerDescriptor,
    pub account: Option<AccountInfo>,
}

#[tauri::command]
async fn get_tracker_state(state: State<'_, AppState>) -> Result<TrackerState, String> {
    let db = state.db.clone();
    let (tracker_id, account) = tokio::task::spawn_blocking(move || {
        Ok::<_, String>((db.active_tracker_id()?, db.tracker_account()?))
    })
    .await
    .map_err(|e| e.to_string())??;
    let tracker = state
        .trackers
        .get(&tracker_id)
        .ok_or_else(|| format!("Unknown tracker `{}`", tracker_id))?
        .descriptor();
    Ok(TrackerState {
        tracker,
        account: account.map(|a| a.info()),
    })
}

/// Every account with a database on this computer (never a token): Settings → Tracker's account list.
#[tauri::command]
async fn get_stored_accounts(state: State<'_, AppState>) -> Result<Vec<crate::db::storage::StoredAccount>, String> {
    let db = state.db.clone();
    tokio::task::spawn_blocking(move || db.stored_accounts())
        .await
        .map_err(|e| e.to_string())?
}

/// Switch to an account whose sign-in is stored on this computer (no new sign-in), then sync it.
#[tauri::command]
async fn switch_tracker_account(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    tracker: String,
    user_id: i64,
) -> Result<AccountInfo, String> {
    let outcome = state.sync.switch_to_stored_account(&tracker, user_id).await?;
    let account = outcome.account.ok_or_else(|| "That account has no stored sign-in".to_string())?;
    if outcome.account_switched || outcome.new_account {
        after_sign_in(&app, state.sync.clone(), &account);
    }
    Ok(account)
}

/// Delete another account's database from this computer (Settings → Tracker). Never the account in use.
#[tauri::command]
async fn remove_stored_account(state: State<'_, AppState>, tracker: String, user_id: i64) -> Result<(), String> {
    let db = state.db.clone();
    let owner = crate::db::ListOwner::new(&tracker, user_id);
    tokio::task::spawn_blocking(move || db.remove_stored_account(&owner))
        .await
        .map_err(|e| e.to_string())?
}

/// Fetch the signed-in account's name and avatar again (the list and tokens stay as they are).
#[tauri::command]
async fn refresh_tracker_profile(state: State<'_, AppState>) -> Result<Option<AccountInfo>, String> {
    state.sync.refresh_profile().await
}

#[tauri::command]
async fn sync_tracker_list(state: State<'_, AppState>) -> Result<SyncSummary, String> {
    state.sync.pull("manual").await
}

#[tauri::command]
async fn get_sync_status(state: State<'_, AppState>) -> Result<SyncStatus, String> {
    let sync = state.sync.clone();
    tokio::task::spawn_blocking(move || sync.status())
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn search_remote_anime(
    state: State<'_, AppState>,
    query: String,
    season: Option<String>,
    year: Option<u32>,
) -> Result<Vec<AnimeEntry>, String> {
    state.sync.search_anime(&query, season.as_deref(), year).await
}

#[tauri::command]
async fn get_season(
    state: State<'_, AppState>,
    season: String,
    year: u32,
    force_refresh: bool,
) -> Result<SeasonResult, String> {
    state.sync.fetch_season(&season, year, force_refresh).await
}

#[tauri::command]
async fn get_airing_schedule(
    state: State<'_, AppState>,
    from: i64,
    to: i64,
    force_refresh: bool,
) -> Result<AiringScheduleResult, String> {
    state.sync.fetch_airing_schedule(from, to, force_refresh).await
}

#[tauri::command]
async fn list_cached_seasons(state: State<'_, AppState>) -> Result<Vec<CachedSeason>, String> {
    let db = state.db.clone();
    tokio::task::spawn_blocking(move || db.list_cached_seasons())
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn get_library_folders(state: State<'_, AppState>) -> Result<Vec<LibraryFolder>, String> {
    let db = state.db.clone();
    tokio::task::spawn_blocking(move || db.list_library_folders())
        .await
        .map_err(|e| e.to_string())?
}

/// Which library folders can't be read right now.
#[tauri::command]
async fn get_library_status(state: State<'_, AppState>) -> Result<LibraryStatus, String> {
    Ok(state.db.library_status())
}

/// Checks the offline library folders (and the watched ones on network drives) now; a change arrives as
/// `library-status-changed`.
#[tauri::command]
async fn retry_offline_folders(state: State<'_, AppState>) -> Result<(), String> {
    state.monitor.retry_now();
    Ok(())
}

#[tauri::command]
async fn add_library_folder(
    state: State<'_, AppState>,
    path: String,
    label: Option<String>,
) -> Result<Vec<LibraryFolder>, String> {
    let db = state.db.clone();
    let monitor = state.monitor.clone();
    tokio::task::spawn_blocking(move || {
        db.add_library_folder(&path, label)?;
        let _ = db.scan_all_library_folders();
        monitor.reload();
        db.list_library_folders()
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn remove_library_folder(
    state: State<'_, AppState>,
    folder_id: i64,
) -> Result<Vec<LibraryFolder>, String> {
    let db = state.db.clone();
    let monitor = state.monitor.clone();
    tokio::task::spawn_blocking(move || {
        let folders = db.remove_library_folder(folder_id)?;
        monitor.reload();
        Ok(folders)
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn get_drive_summaries(state: State<'_, AppState>) -> Result<Vec<DriveStorageSummary>, String> {
    let db = state.db.clone();
    tokio::task::spawn_blocking(move || db.list_drive_summaries())
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn scan_library(state: State<'_, AppState>) -> Result<ScanSummary, String> {
    // A rescan also checks now which library folders can be read (offline ones, watched network ones)
    state.monitor.retry_now();
    let db = state.db.clone();
    let summary = tokio::task::spawn_blocking(move || db.scan_all_library_folders())
        .await
        .map_err(|e| e.to_string())??;
    log_scan("full scan", &summary);
    Ok(summary)
}

fn log_scan(kind: &str, s: &ScanSummary) {
    log::info!(
        target: "library",
        "{}: {} folders, {} files ({} parsed, {} removed, {} matched) in {}ms",
        kind,
        s.folders_scanned,
        s.total_files_indexed,
        s.newly_parsed,
        s.removed_files,
        s.matched_files,
        s.elapsed_ms
    );
}

#[tauri::command]
async fn quick_scan_library(state: State<'_, AppState>) -> Result<ScanSummary, String> {
    let db = state.db.clone();
    let summary = tokio::task::spawn_blocking(move || db.quick_scan_library_folders())
        .await
        .map_err(|e| e.to_string())??;
    log_scan("quick scan", &summary);
    Ok(summary)
}

/// The library scan running right now (`library-scan-progress` sends the rest), if any.
#[tauri::command]
async fn get_scan_progress(state: State<'_, AppState>) -> Result<Option<ScanProgress>, String> {
    Ok(state.db.scan_progress.running())
}

#[tauri::command]
async fn get_local_episodes(
    state: State<'_, AppState>,
    anime_id: Option<i64>,
) -> Result<Vec<LocalEpisodeFile>, String> {
    let db = state.db.clone();
    tokio::task::spawn_blocking(move || db.list_local_episodes(anime_id))
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn bind_title_alias(
    state: State<'_, AppState>,
    normalized_alias: String,
    anime_id: i64,
) -> Result<usize, String> {
    let db = state.db.clone();
    tokio::task::spawn_blocking(move || db.bind_title_alias(&normalized_alias, anime_id))
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn play_episode_file(state: State<'_, AppState>, file_path: String) -> Result<String, String> {
    let db = state.db.clone();
    tokio::task::spawn_blocking(move || {
        // A file in an offline library folder, or one that can't be read (a network drive answering from a
        // cached listing): say so instead of handing the player a file it can't open
        if let Some((folder_id, folder_path)) = db.folder_of_file(&file_path) {
            if db.offline_folders().contains_key(&folder_id) {
                return Err(format!("{} can't be reached right now", folder_path));
            }
        }
        crate::library::scanner::check_readable(std::path::Path::new(&file_path), std::time::Duration::from_secs(5))?;

        let settings = db.get_settings()?;
        let custom_player = settings.custom_media_player_path.trim();

        if !custom_player.is_empty() {
            Command::new(custom_player)
                .arg(&file_path)
                .spawn()
                .map_err(|e| format!("Failed to launch custom media player: {}", e))?;
        } else if let Err(e) = tauri_plugin_opener::open_path(&file_path, None::<&str>) {
            #[cfg(windows)]
            {
                use std::os::windows::process::CommandExt;
                const CREATE_NO_WINDOW: u32 = 0x08000000;
                Command::new("cmd")
                    .creation_flags(CREATE_NO_WINDOW)
                    .args(["/C", "start", "", &file_path])
                    .spawn()
                    .map_err(|err| format!("Failed to open file with system player: {} (opener error: {})", err, e))?;
            }
            #[cfg(not(windows))]
            {
                return Err(format!("Failed to open file with system player: {}", e));
            }
        }

        Ok(format!("Playing {}", file_path))
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn reveal_in_explorer(file_path: String) -> Result<(), String> {
    tokio::task::spawn_blocking(move || {
        let p = std::path::Path::new(&file_path);

        // If it's a directory, open the directory itself
        if p.is_dir() {
            #[cfg(windows)]
            {
                if tauri_plugin_opener::open_path(p, None::<&str>).is_ok() {
                    return Ok(());
                }
                let clean = file_path.replace('/', "\\");
                Command::new("explorer.exe")
                    .arg(&clean)
                    .spawn()
                    .map_err(|e| e.to_string())?;
                return Ok(());
            }
            #[cfg(not(windows))]
            {
                return tauri_plugin_opener::open_path(p, None::<&str>).map_err(|e| e.to_string());
            }
        }

        // If it's a file, reveal and select it in its parent directory
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;

            if p.exists() {
                // First try native Shell API via tauri_plugin_opener (SHOpenFolderAndSelectItems)
                if tauri_plugin_opener::reveal_item_in_dir(p).is_ok() {
                    return Ok(());
                }

                // Fallback to explorer.exe /select,"<path>" using raw_arg so Rust doesn't quote /select
                let clean = file_path.replace('/', "\\");
                Command::new("explorer.exe")
                    .raw_arg(format!("/select,\"{}\"", clean))
                    .spawn()
                    .map_err(|e| e.to_string())?;
                return Ok(());
            } else if let Some(parent) = p.parent().filter(|par| par.exists()) {
                // If the file was moved or deleted, fall back to opening its containing directory
                if tauri_plugin_opener::open_path(parent, None::<&str>).is_ok() {
                    return Ok(());
                }
                let clean = parent.to_string_lossy().replace('/', "\\");
                Command::new("explorer.exe")
                    .arg(&clean)
                    .spawn()
                    .map_err(|e| e.to_string())?;
                return Ok(());
            } else {
                return Err(format!("Path does not exist: {}", file_path));
            }
        }

        #[cfg(not(windows))]
        {
            if p.exists() {
                tauri_plugin_opener::reveal_item_in_dir(p).map_err(|e| e.to_string())
            } else if let Some(parent) = p.parent().filter(|par| par.exists()) {
                tauri_plugin_opener::open_path(parent, None::<&str>).map_err(|e| e.to_string())
            } else {
                Err(format!("Path does not exist: {}", file_path))
            }
        }
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn create_demo_library_files(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
) -> Result<ScanSummary, String> {
    let app_dir = app.path().app_data_dir().map_err(|e| e.to_string())?;
    let db = state.db.clone();
    let monitor = state.monitor.clone();

    tokio::task::spawn_blocking(move || {
        let demo_drive_a = app_dir.join("DemoLibrary_DriveA_Seasonal");
        let demo_drive_b = app_dir.join("DemoLibrary_DriveB_Archive");

        std::fs::create_dir_all(&demo_drive_a).map_err(|e| e.to_string())?;
        std::fs::create_dir_all(&demo_drive_b).map_err(|e| e.to_string())?;

        let sample_files_a = [
            "[SubsPlease] Sousou no Frieren - 24 (1080p) [F02B9C1A].mkv",
            "[SubsPlease] Sousou no Frieren - 25 (1080p) [A12B3C4D].mkv",
            "[SubsPlease] Sousou no Frieren - 26 (1080p) [B23C4D5E].mkv",
            "[SubsPlease] Sousou no Frieren - 27 (1080p) [C34D5E6F].mkv",
            "[SubsPlease] Sousou no Frieren - 28 (1080p) [D45E6F70].mkv",
            "[Erai-raws] Dandadan - 07 [1080p][HEVC 10bit][Multiple Subtitle][11223344].mkv",
            "[Erai-raws] Dandadan - 08 [1080p][HEVC 10bit][Multiple Subtitle][55667788].mkv",
            "[Erai-raws] Dandadan - 09 [1080p][HEVC 10bit][Multiple Subtitle][99AABBCC].mkv",
            "[SubsPlease] Dungeon Meshi - 18 (1080p) [AABBCCDD].mkv",
            "[SubsPlease] Dungeon Meshi - 19 (1080p) [BBCCDDEE].mkv",
            "[SubsPlease] Dungeon Meshi - 20 (1080p) [CCDDEEFF].mkv",
        ];

        let sample_files_b = [
            "[EMBER] Bocchi the Rock! - S01E11 [1080p] [HEVC WEBRip 10bit] [Dual-Audio].mkv",
            "[EMBER] Bocchi the Rock! - S01E12 [1080p] [HEVC WEBRip 10bit] [Dual-Audio].mkv",
            "[Judas] Kusuriya no Hitorigoto - 23 [1080p][HEVC x265 10bit].mkv",
            "[Judas] Kusuriya no Hitorigoto - 24 [1080p][HEVC x265 10bit].mkv",
            "[Coalgirls] Toradora! - 01 (1920x1080 Blu-ray FLAC) [1234ABCD].mkv",
            "[Coalgirls] Toradora! - 25 (1920x1080 Blu-ray FLAC) [ABCD1234].mkv",
        ];

        for name in &sample_files_a {
            let p = demo_drive_a.join(name);
            if !p.exists() {
                std::fs::write(&p, b"TORA_DEMO_MEDIA_STREAM").map_err(|e| e.to_string())?;
            }
        }
        for name in &sample_files_b {
            let p = demo_drive_b.join(name);
            if !p.exists() {
                std::fs::write(&p, b"TORA_DEMO_MEDIA_STREAM").map_err(|e| e.to_string())?;
            }
        }

        db.add_library_folder(
            &demo_drive_a.to_string_lossy(),
            Some("Seasonal Anime (Demo Folder A)".into()),
        )?;
        db.add_library_folder(
            &demo_drive_b.to_string_lossy(),
            Some("BD Archive (Demo Folder B)".into()),
        )?;

        let summary = db.scan_all_library_folders()?;
        monitor.reload();
        Ok(summary)
    })
    .await
    .map_err(|e| e.to_string())?
}

/// The media file of a detected session: Anisthesia reports a file path for players it can read open
/// files from, and only the process name otherwise.
fn media_file_path(executable_path: &str) -> Option<String> {
    executable_path
        .contains(['\\', '/'])
        .then(|| executable_path.to_string())
}

#[tauri::command]
async fn test_parse_filename(
    state: State<'_, AppState>,
    input: String,
) -> Result<FilenameTestResult, String> {
    let db = state.db.clone();
    tokio::task::spawn_blocking(move || {
        let mut parsed = parse_filename(&input);
        let matched = db.match_episode_to_anime(&mut parsed, None);
        let (matched_anime_id, matched_anime_title, matched_cover_image) = match matched {
            Some((id, title, cover, _, _)) => (Some(id), Some(title), Some(cover)),
            None => (None, None, None),
        };
        Ok(FilenameTestResult {
            parsed,
            matched_anime_id,
            matched_anime_title,
            matched_cover_image,
        })
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn dismiss_playback_session(state: State<'_, AppState>) -> Result<(), String> {
    *state.active_session.lock().map_err(|e| e.to_string())? = None;
    Ok(())
}

/// A scrobble decided under the `active_session` lock and executed after it is released.
struct PendingScrobble {
    anime_id: i64,
    episode: u32,
    title: String,
    player: String,
    file: String,
}

impl PendingScrobble {
    /// The session's matched anime and episode (None when unmatched or without an episode number).
    fn of(session: &DetectedMediaSession) -> Option<Self> {
        Some(Self {
            anime_id: session.matched_anime_id?,
            episode: session.parsed.episode_number?,
            title: session
                .matched_anime_title
                .clone()
                .unwrap_or_else(|| session.parsed.anime_title.clone()),
            player: session.player_name.clone(),
            file: session.cleaned_media_title.clone(),
        })
    }
}

fn update_policy(settings: &AppSettings) -> UpdatePolicy {
    UpdatePolicy {
        manual: settings.update_mode == "manual",
        delay_seconds: settings.recognition_delay_seconds,
        wait_for_close: settings.update_wait_for_close,
        require_focus: settings.update_require_focus,
    }
}

/// Record the watch and set the progress through the sync service, unless the list already reached
/// the episode meanwhile. Returns whether the list was updated. Never call with `active_session` held.
async fn run_scrobble(state: &AppState, pending: PendingScrobble) -> Result<bool, String> {
    let PendingScrobble { anime_id, episode, title, player, file } = pending;
    let db = state.db.clone();
    // Record the watch as not-yet-scrobbled; the sync service marks it scrobbled once AniList accepts it.
    let history_id = tokio::task::spawn_blocking(move || {
        let entry = db.get_anime_entry_by_id(anime_id)?;
        if episode <= entry.user_progress {
            log::debug!(target: "scrobble", "{} episode {} already watched, skipped", title, episode);
            return Ok::<_, String>(None);
        }
        let history = db
            .record_watch_history(Some(anime_id), &title, episode, &player, &file, false)
            .map_err(|e| log::warn!(target: "scrobble", "failed to record watch history: {}", e))
            .ok();
        Ok(Some(history))
    })
    .await
    .map_err(|e| e.to_string())??;
    let Some(history_id) = history_id else {
        return Ok(false);
    };

    // The service derives status (PLANNING -> CURRENT, COMPLETED at total) and dates, writes SQLite,
    // refreshes `active_session.matched_current_progress` and pushes to AniList in the background.
    let change = UserStateChange {
        progress: Some(episode),
        ..UserStateChange::new(anime_id, ChangeSource::Scrobble)
    };
    state
        .sync
        .apply_local_update_with_history(change, history_id)
        .await
        .map_err(|e| format!("failed to update anime {}: {}", anime_id, e))?;
    log::info!(target: "scrobble", "anime {} updated to episode {}", anime_id, episode);
    Ok(true)
}

/// A session is over (player closed or another file started): it is gone in every mode. Only an
/// update held for the player to close still runs (`playback-scrobbled` tells the frontend); an
/// update offered in manual mode is dropped with the session.
async fn end_session(app: &tauri::AppHandle, state: &AppState, ended: Option<DetectedMediaSession>) {
    if let Some(s) = &ended {
        log::info!(target: "playback", "session ended: {:?} in {}", s.cleaned_media_title, s.player_name);
    }
    let Some(mut session) = ended.filter(|s| s.waiting_for_close && !s.auto_synced) else {
        return;
    };
    let Some(pending) = PendingScrobble::of(&session) else {
        return;
    };
    match run_scrobble(state, pending).await {
        Ok(true) => {
            session.auto_synced = true;
            session.waiting_for_close = false;
            let _ = app.emit("playback-scrobbled", &session);
        }
        Ok(false) => {}
        Err(e) => log::warn!(target: "scrobble", "update failed: {}", e),
    }
}

#[tauri::command]
async fn poll_media_recognition(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
) -> Result<Option<DetectedMediaSession>, String> {
    let db = state.db.clone();
    let settings = tokio::task::spawn_blocking(move || db.get_settings())
        .await
        .map_err(|e| e.to_string())??;
    let session = poll_session(&app, &state, &settings).await;

    // Discord and the tray show a matched episode while its player is open; anything else clears them
    let playing = match session.as_ref() {
        Ok(Some(s)) if settings.discord_presence_enabled || settings.tray_icon_enabled => {
            match s.matched_anime_id {
                Some(id) => presence_anime_for(&state, id, &settings.title_language)
                    .await
                    .map(|anime| (s, anime)),
                None => None,
            }
        }
        _ => None,
    };
    tray::set_now_playing(
        &app,
        playing
            .as_ref()
            .map(|(s, anime)| tray::now_playing_label(&anime.title, s.parsed.episode_number)),
    );
    let presence = playing
        .filter(|_| settings.discord_presence_enabled)
        .map(|(s, anime)| PresenceInfo {
            anime,
            episode: s.parsed.episode_number,
            total_episodes: s.matched_total_episodes,
            started_at_unix: s.detected_at_unix,
        });
    state.discord.update(presence);
    session
}

/// The matched anime's display data (title in the user's language, cover, link), cached per
/// (id, language) by `DiscordPresence`. Shared by Discord and the tray tooltip.
async fn presence_anime_for(
    state: &AppState,
    anime_id: i64,
    title_language: &str,
) -> Option<PresenceAnime> {
    let anime = match state.discord.cached_anime(anime_id, title_language) {
        Some(anime) => anime,
        None => {
            let db = state.db.clone();
            let trackers = state.trackers.clone();
            let lang = title_language.to_string();
            let anime = tokio::task::spawn_blocking(move || {
                let tracker = db
                    .active_tracker_id()
                    .ok()
                    .and_then(|id| trackers.get(&id))
                    .map(|t| t.descriptor());
                db.get_anime_entry_by_id(anime_id)
                    .ok()
                    .map(|entry| PresenceAnime::from_entry(&entry, &lang, tracker.as_ref()))
            })
            .await
            .ok()??;
            state.discord.cache_anime(anime_id, title_language, anime.clone());
            anime
        }
    };
    Some(anime)
}

/// How long media found outside the library stays ignored before the poll checks it again (a file
/// that is being downloaded into a library folder gets indexed meanwhile).
const IGNORED_MEDIA_RECHECK_SECS: i64 = 30;

/// `recognition_library_only`: whether the media a player shows belongs to the library. A miss is
/// remembered for [`IGNORED_MEDIA_RECHECK_SECS`] and logged once per file.
async fn is_library_media_cached(
    state: &AppState,
    player_name: &str,
    cleaned_title: &str,
    media_path: Option<String>,
    now: i64,
) -> Result<bool, String> {
    let key = format!("{}\u{1f}{}", player_name, cleaned_title);
    let known_miss = {
        let ignored = state.ignored_media.lock().map_err(|e| e.to_string())?;
        match ignored.as_ref() {
            Some((k, at)) if *k == key => Some(now - at < IGNORED_MEDIA_RECHECK_SECS),
            _ => None,
        }
    };
    if known_miss == Some(true) {
        return Ok(false);
    }
    let db = state.db.clone();
    let title = cleaned_title.to_string();
    let in_library =
        tokio::task::spawn_blocking(move || db.is_library_media(media_path.as_deref(), &title))
            .await
            .map_err(|e| e.to_string())?;
    let mut ignored = state.ignored_media.lock().map_err(|e| e.to_string())?;
    if in_library {
        *ignored = None;
    } else {
        if known_miss.is_none() {
            log::info!(
                target: "playback",
                "ignored (not in the library): {:?} in {}",
                cleaned_title,
                player_name
            );
        }
        *ignored = Some((key, now));
    }
    Ok(in_library)
}

async fn poll_session(
    app: &tauri::AppHandle,
    state: &AppState,
    settings: &AppSettings,
) -> Result<Option<DetectedMediaSession>, String> {
    if !settings.recognition_enabled {
        let mut active = state.active_session.lock().map_err(|e| e.to_string())?;
        *active = None;
        return Ok(None);
    }

    let now = chrono::Utc::now().timestamp();
    let players = settings.players.clone();
    let policy = update_policy(settings);
    let check_focus = policy.require_focus && !policy.manual;

    // Run Win32 window enumeration on blocking pool so main thread is never touched
    let (detected_candidate, foreground_pid) = tokio::task::spawn_blocking(move || {
        let candidate = detect_active_media_player(&players).map(|(player, win, cleaned, parsed)| {
            (
                player.id,
                player.name,
                win.process_id,
                win.exe_path,
                win.window_title,
                cleaned,
                parsed,
            )
        });
        let foreground = if check_focus { foreground_process_id() } else { None };
        (candidate, foreground)
    })
    .await
    .map_err(|e| e.to_string())?;

    let Some((player_id, player_name, pid, exe_path, raw_title, cleaned_title, parsed)) =
        detected_candidate
    else {
        let ended = state.active_session.lock().map_err(|e| e.to_string())?.take();
        end_session(app, state, ended).await;
        return Ok(None);
    };

    let is_same_session = |s: &DetectedMediaSession| {
        s.cleaned_media_title == cleaned_title && s.player_name == player_name
    };

    // Snapshot the continuing session (if any), or take the one this file replaces.
    // DB work happens without holding the lock.
    let (continuing, replaced) = {
        let mut guard = state.active_session.lock().map_err(|e| e.to_string())?;
        match guard.as_ref().filter(|s| is_same_session(s)) {
            Some(s) => (
                Some((s.matched_anime_id, s.parsed.clone(), media_file_path(&s.executable_path))),
                None,
            ),
            None => (None, guard.take()),
        }
    };

    let Some((snapshot_matched_id, mut session_parsed, session_media_path)) = continuing else {
        // New playback session detected; the previous one may still owe its held update
        end_session(app, state, replaced).await;

        // A file on a share comes as `\\server\share\…`: the library has it under its drive letter
        let exe_path = if exe_path.starts_with(r"\\") {
            let db = state.db.clone();
            tokio::task::spawn_blocking(move || db.library_path_form(&exe_path))
                .await
                .map_err(|e| e.to_string())?
        } else {
            exe_path
        };
        let media_path = media_file_path(&exe_path);
        if settings.recognition_library_only
            && !is_library_media_cached(state, &player_name, &cleaned_title, media_path.clone(), now)
                .await?
        {
            return Ok(None);
        }

        let db = state.db.clone();
        let (parsed, matched, generation) = tokio::task::spawn_blocking(move || {
            let mut parsed = parsed;
            // Read before matching: a change that lands meanwhile triggers one more attempt later.
            let generation = db.matcher_generation();
            let matched = db.match_playback(&mut parsed, media_path.as_deref());
            (parsed, matched, generation)
        })
        .await
        .map_err(|e| e.to_string())?;
        state
            .unmatched_check_generation
            .store(generation, Ordering::SeqCst);
        let (
            matched_anime_id,
            matched_anime_title,
            matched_cover_image,
            matched_current_progress,
            matched_total_episodes,
        ) = match matched {
            Some((id, title, cover, prog, total)) => {
                (Some(id), Some(title), Some(cover), Some(prog), total)
            }
            None => (None, None, None, None, None),
        };

        let mut new_session = DetectedMediaSession {
            player_id,
            player_name,
            process_id: pid,
            executable_path: exe_path,
            raw_window_title: raw_title,
            cleaned_media_title: cleaned_title,
            parsed,
            matched_anime_id,
            matched_anime_title,
            matched_cover_image,
            matched_current_progress,
            matched_total_episodes,
            detected_at_unix: now,
            auto_synced: false,
            update_due_at: None,
            update_remaining_seconds: None,
            awaiting_confirmation: false,
            waiting_for_close: false,
        };
        // Start the countdown now (or, in manual mode, offer the update right away)
        if new_session.matched_anime_id.is_some() {
            let focused = foreground_pid == Some(new_session.process_id);
            new_session.advance_update(&policy, focused, now);
        }

        match new_session.matched_anime_id {
            Some(id) => log::info!(
                target: "playback",
                "session started: {:?} in {} -> anime {} episode {:?}",
                new_session.cleaned_media_title,
                new_session.player_name,
                id,
                new_session.parsed.episode_number
            ),
            None => log::info!(
                target: "playback",
                "session started: {:?} in {} -> no match (title {:?})",
                new_session.cleaned_media_title,
                new_session.player_name,
                new_session.parsed.anime_title
            ),
        }
        *state.active_session.lock().map_err(|e| e.to_string())? = Some(new_session.clone());
        return Ok(Some(new_session));
    };

    // Same session continuing: re-check an unmatched session (the user may have just added the anime or
    // bound an alias) and load the matched entry's current progress, off the async worker.
    // Only re-run matching when the matcher data (entries / aliases) changed since the last attempt.
    let db = state.db.clone();
    let last_checked_generation = state.unmatched_check_generation.load(Ordering::SeqCst);
    let (rematch, entry, checked_generation) = tokio::task::spawn_blocking(move || {
        let generation = db.matcher_generation();
        let mut checked_generation = None;
        let rematch = if snapshot_matched_id.is_none() && generation != last_checked_generation {
            checked_generation = Some(generation);
            db.match_playback(&mut session_parsed, session_media_path.as_deref())
                .map(|m| (m, session_parsed))
        } else {
            None
        };
        let aid = snapshot_matched_id.or_else(|| rematch.as_ref().map(|(m, _)| m.0));
        let entry = aid.and_then(|id| db.get_anime_entry_by_id(id).ok());
        (rematch, entry, checked_generation)
    })
    .await
    .map_err(|e| e.to_string())?;

    // Under the lock: update countdown state and only DECIDE whether to scrobble.
    let mut scrobble: Option<PendingScrobble> = None;
    let session_now = {
        let mut guard = state.active_session.lock().map_err(|e| e.to_string())?;
        let Some(existing) = guard.as_mut().filter(|s| is_same_session(s)) else {
            // The session changed while we were querying; report whatever is current.
            return Ok(guard.clone());
        };
        if let Some(generation) = checked_generation {
            state
                .unmatched_check_generation
                .store(generation, Ordering::SeqCst);
        }

        if existing.matched_anime_id.is_none() {
            if let Some(((id, title, cover, prog, total), new_parsed)) = rematch {
                existing.parsed = new_parsed;
                existing.matched_anime_id = Some(id);
                existing.matched_anime_title = Some(title);
                existing.matched_cover_image = Some(cover);
                existing.matched_current_progress = Some(prog);
                existing.matched_total_episodes = total;
                existing.restart_countdown(now);
                log::info!(target: "playback", "{:?} now matches anime {}", existing.cleaned_media_title, id);
            }
        }

        if let Some(aid) = existing.matched_anime_id {
            // Ignore the loaded entry if the match changed concurrently (e.g. linked meanwhile).
            let entry = entry.filter(|e| e.id == aid);
            if let Some(entry) = entry.as_ref() {
                existing.matched_current_progress = Some(entry.user_progress);
                existing.matched_total_episodes = entry.episodes;
            }

            // Already-seen episodes (detected <= progress) never count down. In auto mode the update
            // is due once the delay passed (held instead while waiting for the player to close);
            // manual mode only offers it.
            let focused = foreground_pid == Some(existing.process_id);
            let due = existing.advance_update(&policy, focused, now);
            if due && entry.is_some() {
                existing.auto_synced = true;
                scrobble = PendingScrobble::of(existing);
            }
        } else {
            // Unmatched media never counts down or updates
            let detected_at = existing.detected_at_unix;
            existing.restart_countdown(detected_at);
        }

        existing.clone()
    }; // active_session lock released here: never held across an `.await`.

    let Some(pending) = scrobble else {
        return Ok(Some(session_now));
    };
    if let Err(e) = run_scrobble(state, pending).await {
        log::warn!(target: "scrobble", "update failed: {}", e);
    }

    let current = state.active_session.lock().map_err(|e| e.to_string())?.clone();
    Ok(current)
}

/// Manual mode's "Update" button.
#[tauri::command]
async fn confirm_playback_update(
    state: State<'_, AppState>,
) -> Result<Option<DetectedMediaSession>, String> {
    let pending = {
        let mut guard = state.active_session.lock().map_err(|e| e.to_string())?;
        let Some(session) = guard.as_mut() else {
            return Ok(None);
        };
        if session.auto_synced {
            return Ok(Some(session.clone()));
        }
        let pending = PendingScrobble::of(session).ok_or("No matched episode to update")?;
        session.auto_synced = true;
        session.awaiting_confirmation = false;
        session.waiting_for_close = false;
        pending
    };
    let file = pending.file.clone();
    if let Err(e) = run_scrobble(&state, pending).await {
        // Offer it again
        if let Some(session) = state
            .active_session
            .lock()
            .map_err(|e| e.to_string())?
            .as_mut()
            .filter(|s| s.cleaned_media_title == file)
        {
            session.auto_synced = false;
            session.awaiting_confirmation = true;
        }
        return Err(e);
    }
    let current = state.active_session.lock().map_err(|e| e.to_string())?.clone();
    Ok(current)
}

#[tauri::command]
async fn link_detected_episode_to_anime(
    state: State<'_, AppState>,
    anime_id: i64,
    alias_title: String,
) -> Result<Option<DetectedMediaSession>, String> {
    let db = state.db.clone();
    let entry = tokio::task::spawn_blocking(move || db.link_alias_to_anime(anime_id, &alias_title))
        .await
        .map_err(|e| e.to_string())??;

    let now = chrono::Utc::now().timestamp();
    let mut active_guard = state.active_session.lock().map_err(|e| e.to_string())?;
    if let Some(existing) = active_guard.as_mut() {
        existing.matched_anime_id = Some(entry.id);
        existing.matched_anime_title = Some(entry.title_romaji.clone());
        existing.matched_cover_image = Some(entry.cover_image.clone());
        existing.matched_current_progress = Some(entry.user_progress);
        existing.matched_total_episodes = entry.episodes;
        existing.restart_countdown(now);
        return Ok(Some(existing.clone()));
    }
    Ok(None)
}

#[tauri::command]
async fn get_watch_history(
    state: State<'_, AppState>,
    limit: Option<u32>,
    offset: Option<u32>,
) -> Result<Vec<WatchHistoryEntry>, String> {
    let db = state.db.clone();
    let (limit, offset) = (limit.unwrap_or(100).min(500), offset.unwrap_or(0));
    tokio::task::spawn_blocking(move || db.list_watch_history(limit, offset))
        .await
        .map_err(|e| e.to_string())?
}

/// The Windows regional locale (Region → Regional format), e.g. "es-ES". The webview only knows the
/// display language, which can differ. Empty if it can't be read.
#[tauri::command]
async fn get_system_locale() -> String {
    #[cfg(windows)]
    {
        use windows_sys::Win32::Globalization::GetUserDefaultLocaleName;
        let mut name = [0u16; 85]; // LOCALE_NAME_MAX_LENGTH
        let len = unsafe { GetUserDefaultLocaleName(name.as_mut_ptr(), name.len() as i32) };
        if len > 1 {
            return String::from_utf16_lossy(&name[..len as usize - 1]);
        }
    }
    String::new()
}

/// One page of the History tab (local rows, imported AniList-only rows or both; keyset paginated).
#[tauri::command]
async fn list_history(state: State<'_, AppState>, query: HistoryQuery) -> Result<Vec<HistoryRow>, String> {
    let db = state.db.clone();
    tokio::task::spawn_blocking(move || db.list_history(&query))
        .await
        .map_err(|e| e.to_string())?
}

/// Watched episodes per local month for the History period picker (same source / title filter as the list).
#[tauri::command]
async fn get_history_month_counts(
    state: State<'_, AppState>,
    source: HistorySource,
    title_filter: Option<HistoryTitleFilter>,
) -> Result<Vec<MonthCount>, String> {
    let db = state.db.clone();
    tokio::task::spawn_blocking(move || db.history_month_counts(source, title_filter.as_ref()))
        .await
        .map_err(|e| e.to_string())?
}

/// The titles of every anime in the History, for the fuzzy title search in the frontend.
#[tauri::command]
async fn get_history_titles(state: State<'_, AppState>) -> Result<Vec<HistoryTitles>, String> {
    let db = state.db.clone();
    tokio::task::spawn_blocking(move || db.history_titles())
        .await
        .map_err(|e| e.to_string())?
}

/// Every watched episode of one anime with its time and source (History's per-anime view).
#[tauri::command]
async fn get_history_timeline(
    state: State<'_, AppState>,
    media_id: i64,
) -> Result<Vec<TimelineEpisode>, String> {
    let db = state.db.clone();
    tokio::task::spawn_blocking(move || db.history_timeline(media_id))
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn get_anilist_history_status(state: State<'_, AppState>) -> Result<AniListHistoryStatus, String> {
    state.sync.history_status().await
}

/// Start (or resume) the AniList activity import in the background; progress arrives as
/// `anilist-history-progress` events.
#[tauri::command]
async fn start_anilist_history_import(
    state: State<'_, AppState>,
) -> Result<AniListHistoryStatus, String> {
    state.sync.require_feature(TrackerFeature::ActivityHistory).await?;
    state.sync.start_history_import();
    state.sync.history_status().await
}

#[tauri::command]
async fn pause_anilist_history_import(state: State<'_, AppState>) -> Result<(), String> {
    state.sync.pause_history_import();
    Ok(())
}

/// Fetch AniList activity newer than the stored history now (History's refresh button).
#[tauri::command]
async fn refresh_anilist_history(state: State<'_, AppState>) -> Result<usize, String> {
    state.sync.refresh_history("manual").await
}

#[tauri::command]
async fn clear_anilist_history(state: State<'_, AppState>) -> Result<(), String> {
    state.sync.clear_history_import().await
}

/// Episodes watched (scrobbled or logged manually) in the last 7 days and the 7 days before.
#[derive(Debug, Clone, Serialize)]
struct WatchStats {
    episodes_last_week: u32,
    minutes_last_week: u32,
    episodes_prev_week: u32,
}

#[tauri::command]
async fn get_watch_stats(state: State<'_, AppState>) -> Result<WatchStats, String> {
    let db = state.db.clone();
    tokio::task::spawn_blocking(move || {
        let now = chrono::Utc::now().timestamp();
        let week = 7 * 24 * 60 * 60;
        let (episodes_last_week, minutes_last_week) = db.watch_history_totals(now - week, now + 1)?;
        let (episodes_prev_week, _) = db.watch_history_totals(now - 2 * week, now - week)?;
        Ok(WatchStats {
            episodes_last_week,
            minutes_last_week,
            episodes_prev_week,
        })
    })
    .await
    .map_err(|e| e.to_string())?
}

/// List, activity and backlog numbers for the Stats tab (activity covers the last 366 days;
/// `include_anilist` adds imported AniList-only episodes).
#[tauri::command]
async fn get_stats(
    state: State<'_, AppState>,
    include_anilist: Option<bool>,
) -> Result<ListStats, String> {
    let db = state.db.clone();
    tokio::task::spawn_blocking(move || {
        let since = chrono::Utc::now().timestamp() - 366 * 24 * 60 * 60;
        let skip_op_ed = db.get_settings().map(|s| s.skip_op_ed).unwrap_or(false);
        db.list_stats(since, include_anilist.unwrap_or(false), skip_op_ed)
    })
    .await
    .map_err(|e| e.to_string())?
}

#[derive(Debug, Clone, Serialize)]
struct AppInfo {
    data_dir: String,
    db_path: String,
    /// Database file plus its WAL.
    db_size_bytes: u64,
    /// Folder of `tora.log` and its rotated copies.
    log_dir: String,
}

/// Where Tora keeps its data (Settings → About).
#[tauri::command]
async fn get_app_info(app: tauri::AppHandle) -> Result<AppInfo, String> {
    let data_dir = app.path().app_data_dir().map_err(|e| e.to_string())?;
    let log_dir = logging::log_dir(&app.config().identifier);
    tokio::task::spawn_blocking(move || {
        let db_path = data_dir.join("tora_library.db");
        let size = |p: std::path::PathBuf| std::fs::metadata(p).map(|m| m.len()).unwrap_or(0);
        Ok(AppInfo {
            data_dir: data_dir.to_string_lossy().into_owned(),
            db_path: db_path.to_string_lossy().into_owned(),
            db_size_bytes: size(db_path.clone()) + size(data_dir.join("tora_library.db-wal")),
            log_dir: log_dir.to_string_lossy().into_owned(),
        })
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Memory of the core and each WebView2 process (Settings → Diagnostics → Memory).
#[tauri::command]
async fn get_process_memory(app: tauri::AppHandle) -> Result<Vec<memory::ProcessMemory>, String> {
    #[cfg(windows)]
    {
        // The WebView2 process list is read on the main thread, the counters off it.
        let (tx, rx) = tokio::sync::oneshot::channel();
        if let Some(window) = app.get_webview_window("main") {
            window
                .with_webview(move |webview| {
                    let _ = tx.send(memory::webview_processes(&webview));
                })
                .map_err(|e| e.to_string())?;
        }
        let webview = rx.await.unwrap_or_default();
        tokio::task::spawn_blocking(move || {
            std::iter::once((std::process::id(), "core"))
                .chain(webview)
                .filter_map(|(pid, kind)| memory::process_memory(pid, kind))
                .collect()
        })
        .await
        .map_err(|e| e.to_string())
    }
    #[cfg(not(windows))]
    {
        let _ = app;
        Ok(Vec::new())
    }
}

/// The last `lines` lines of the log file (Settings → Diagnostics, "Copy recent log").
#[tauri::command]
async fn get_recent_logs(app: tauri::AppHandle, lines: usize) -> Result<String, String> {
    let dir = logging::log_dir(&app.config().identifier);
    tokio::task::spawn_blocking(move || logging::tail(&dir, lines.min(5000)))
        .await
        .map_err(|e| e.to_string())?
}

/// Tags, studios, rankings etc. of one media. Served from `media_metadata`; fetched once if missing.
#[tauri::command]
async fn get_media_metadata(
    state: State<'_, AppState>,
    anilist_id: i64,
) -> Result<Option<SeasonalAnime>, String> {
    state.sync.media_metadata(anilist_id).await
}

/// The anime page's data (metadata, details, followed users): stored while fresh, else one AniList request.
#[tauri::command]
async fn get_anime_page(
    state: State<'_, AppState>,
    anilist_id: i64,
    request: crate::sync::AnimePageRequest,
) -> Result<crate::sync::AnimePageData, String> {
    state.sync.anime_page(anilist_id, request).await
}

/// The saga of an anime: its franchise as a graph, from stored rows (a request per ring for missing or old ones).
#[tauri::command]
async fn get_saga(
    state: State<'_, AppState>,
    anilist_id: i64,
    request: crate::sync::SagaRequest,
) -> Result<crate::sync::SagaGraph, String> {
    state.sync.saga(anilist_id, request).await
}

/// Fetches and stores the next page of an anime's characters.
#[tauri::command]
async fn load_more_characters(
    state: State<'_, AppState>,
    anilist_id: i64,
) -> Result<crate::trackers::MediaDetails, String> {
    state.sync.load_more_characters(anilist_id).await
}

#[tauri::command]
async fn get_torrent_board(
    state: State<'_, AppState>,
    source: BoardSource,
    force: Option<bool>,
) -> Result<TorrentBoard, String> {
    torrents::get_board(state.db.clone(), state.torrents.clone(), source, force.unwrap_or(false)).await
}

#[tauri::command]
async fn download_releases(
    state: State<'_, AppState>,
    releases: Vec<DownloadRequest>,
) -> Result<DownloadSummary, String> {
    torrents::download_releases(state.db.clone(), state.torrents.clone(), releases).await
}

#[tauri::command]
async fn get_torrent_feeds(state: State<'_, AppState>) -> Result<Vec<TorrentFeed>, String> {
    let db = state.db.clone();
    tokio::task::spawn_blocking(move || torrents::config::load_feeds(&db))
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn save_torrent_feeds(
    state: State<'_, AppState>,
    feeds: Vec<TorrentFeed>,
) -> Result<Vec<TorrentFeed>, String> {
    let db = state.db.clone();
    tokio::task::spawn_blocking(move || torrents::config::save_feeds(&db, feeds))
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn get_torrent_search_feeds(state: State<'_, AppState>) -> Result<Vec<SearchFeed>, String> {
    let db = state.db.clone();
    tokio::task::spawn_blocking(move || torrents::config::load_search_feeds(&db))
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn save_torrent_search_feeds(
    state: State<'_, AppState>,
    feeds: Vec<SearchFeed>,
) -> Result<Vec<SearchFeed>, String> {
    let db = state.db.clone();
    tokio::task::spawn_blocking(move || torrents::config::save_search_feeds(&db, feeds))
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn get_torrent_filters(state: State<'_, AppState>) -> Result<Vec<TorrentFilter>, String> {
    let db = state.db.clone();
    tokio::task::spawn_blocking(move || torrents::config::load_filters(&db))
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn save_torrent_filters(
    state: State<'_, AppState>,
    filters: Vec<TorrentFilter>,
) -> Result<Vec<TorrentFilter>, String> {
    let db = state.db.clone();
    tokio::task::spawn_blocking(move || torrents::config::save_filters(&db, filters))
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn get_torrent_priority(state: State<'_, AppState>) -> Result<PriorityConfig, String> {
    let db = state.db.clone();
    tokio::task::spawn_blocking(move || torrents::config::load_priority(&db))
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn save_torrent_priority(
    state: State<'_, AppState>,
    priority: PriorityConfig,
) -> Result<PriorityConfig, String> {
    let db = state.db.clone();
    tokio::task::spawn_blocking(move || torrents::config::save_priority(&db, priority))
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn get_torrent_fansubs(state: State<'_, AppState>) -> Result<Vec<FansubOverride>, String> {
    let db = state.db.clone();
    tokio::task::spawn_blocking(move || torrents::config::load_fansubs(&db))
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn set_anime_fansubs(
    state: State<'_, AppState>,
    anime_id: i64,
    groups: Vec<String>,
) -> Result<Vec<FansubOverride>, String> {
    let db = state.db.clone();
    tokio::task::spawn_blocking(move || torrents::config::set_anime_fansubs(&db, anime_id, groups))
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn get_torrent_board_options(state: State<'_, AppState>) -> Result<BoardOptions, String> {
    let db = state.db.clone();
    tokio::task::spawn_blocking(move || torrents::config::load_board_options(&db))
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn save_torrent_board_options(
    state: State<'_, AppState>,
    options: BoardOptions,
) -> Result<BoardOptions, String> {
    let db = state.db.clone();
    tokio::task::spawn_blocking(move || torrents::config::save_board_options(&db, options))
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
fn parse_torrent_query(query: String) -> Result<ParsedQuery, String> {
    Query::parse(&query).map(|q| ParsedQuery::from(&q))
}

#[tauri::command]
async fn detect_torrent_app(custom_path: Option<String>) -> Result<DetectedApp, String> {
    tokio::task::spawn_blocking(move || torrents::client::detect_app(custom_path.as_deref().unwrap_or("")))
        .await
        .map_err(|e| e.to_string())
}

/// The remote qBittorrent's connection, as the frontend may see it (no secrets, the URL's path hidden).
#[tauri::command]
async fn get_torrent_remote(state: State<'_, AppState>) -> Result<RemoteClientInfo, String> {
    let db = state.db.clone();
    tokio::task::spawn_blocking(move || {
        let client: RemoteClient = db.get_config_json(TORRENT_REMOTE_KEY)?.unwrap_or_default();
        Ok(client.info())
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Saves the remote qBittorrent's connection; a URL or secret left out keeps the stored one.
#[tauri::command]
async fn save_torrent_remote(state: State<'_, AppState>, input: RemoteClientInput) -> Result<RemoteClientInfo, String> {
    let db = state.db.clone();
    tokio::task::spawn_blocking(move || {
        let mut client: RemoteClient = db.get_config_json(TORRENT_REMOTE_KEY)?.unwrap_or_default();
        client.apply(input);
        db.set_config_json(TORRENT_REMOTE_KEY, &client)?;
        torrents::remote::forget_session();
        Ok(client.info())
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Connects to the saved remote qBittorrent: its version, or why it can't be reached.
#[tauri::command]
async fn test_torrent_remote(state: State<'_, AppState>) -> Result<String, String> {
    let db = state.db.clone();
    let client: RemoteClient = tokio::task::spawn_blocking(move || db.get_config_json(TORRENT_REMOTE_KEY))
        .await
        .map_err(|e| e.to_string())??
        .unwrap_or_default();
    let remote = torrents::remote::Remote::new(&client)?;
    let version = remote.version().await?;
    log::info!(target: "torrents", "{}: qBittorrent {}", remote.label(), version);
    Ok(version)
}

#[tauri::command]
async fn list_settings_backups(state: State<'_, AppState>) -> Result<Vec<SettingsBackupInfo>, String> {
    let db = state.db.clone();
    tokio::task::spawn_blocking(move || db.list_settings_backups())
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn backup_settings_now(state: State<'_, AppState>) -> Result<Vec<SettingsBackupInfo>, String> {
    let db = state.db.clone();
    tokio::task::spawn_blocking(move || {
        db.backup_settings_now()?;
        db.list_settings_backups()
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn restore_settings_backup(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    file_name: String,
) -> Result<AppSettings, String> {
    let db = state.db.clone();
    tokio::task::spawn_blocking(move || {
        let settings = db.restore_settings_backup(&file_name)?;
        tray::apply_settings(&app, &settings);
        Ok(settings)
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn get_app_settings(state: State<'_, AppState>) -> Result<AppSettings, String> {
    let db = state.db.clone();
    tokio::task::spawn_blocking(move || db.get_settings())
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn save_app_settings(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    settings: AppSettings,
) -> Result<AppSettings, String> {
    let db = state.db.clone();
    let monitor = state.monitor.clone();
    tokio::task::spawn_blocking(move || {
        let previous_folder = db.get_settings().map(|s| s.torrent_download_folder).unwrap_or_default();
        db.save_settings(&settings)?;
        let folder = settings.torrent_download_folder.trim();
        if !folder.is_empty() && !folder.eq_ignore_ascii_case(previous_folder.trim()) {
            ensure_library_folder(&db, &monitor, folder);
        }
        let saved = db.get_settings()?;
        tray::apply_settings(&app, &saved);
        Ok(saved)
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Adds `folder` as a library folder (and starts watching it) unless an enabled library folder already
/// contains it, so files downloaded there are indexed and matched.
fn ensure_library_folder(db: &Database, monitor: &LibraryMonitorHandle, folder: &str) {
    let norm = |p: &str| p.trim().trim_end_matches(['\\', '/']).replace('/', "\\").to_lowercase();
    let target = norm(folder);
    let covered = db.library_folder_rows().unwrap_or_default().iter().any(|f| {
        let root = norm(&f.path);
        f.enabled && (target == root || target.starts_with(&format!("{}\\", root)))
    });
    if covered {
        return;
    }
    match db.add_library_folder(folder, None) {
        Ok(_) => {
            let _ = db.quick_scan_library_folders();
            monitor.reload();
        }
        Err(e) => log::warn!(target: "torrents", "couldn't add the download folder to the library: {}", e),
    }
}

/// Download `anime-relations.txt` from GitHub and hot-swap it when newer. Emits `relations-updated`.
async fn run_relations_update(app: &tauri::AppHandle) -> Result<Option<String>, String> {
    let data_dir = app.path().app_data_dir().map_err(|e| e.to_string())?;
    let updated = updates::update_relations(data_dir).await?;
    if let Some(date) = &updated {
        let _ = app.emit("relations-updated", serde_json::json!({ "last_modified": date }));
    }
    Ok(updated)
}

#[tauri::command]
async fn check_relations_update(app: tauri::AppHandle) -> Result<Option<String>, String> {
    run_relations_update(&app).await
}

#[tauri::command]
async fn get_relations_info() -> Result<RelationsInfo, String> {
    tokio::task::spawn_blocking(updates::relations_info)
        .await
        .map_err(|e| e.to_string())
}

/// Published Tora releases from GitHub (changelog modal).
#[tauri::command]
async fn get_changelog() -> Result<Vec<ReleaseNote>, String> {
    updates::fetch_changelog().await
}

#[tauri::command]
async fn open_external_url(url: String) -> Result<(), String> {
    if tauri_plugin_opener::open_url(&url, None::<&str>).is_ok() {
        return Ok(());
    }
    #[cfg(windows)]
    {
        Command::new("rundll32")
            .args(["url.dll,FileProtocolHandler", &url])
            .spawn()
            .map_err(|e| format!("Failed to open URL: {}", e))?;
    }
    Ok(())
}

#[tauri::command]
async fn sign_out_tracker(state: State<'_, AppState>) -> Result<SignOutOutcome, String> {
    state.sync.sign_out().await
}

const OAUTH_CALLBACK_HTML: &str = r#"<!DOCTYPE html>
<html lang="en">
<head>
  <meta charset="utf-8" />
  <meta name="viewport" content="width=device-width, initial-scale=1" />
  <title>Tora — AniList Authorization</title>
  <style>
    * { box-sizing: border-box; margin: 0; padding: 0; }
    body {
      font-family: -apple-system, BlinkMacSystemFont, "Segoe UI", Roboto, sans-serif;
      background: #0c0e14;
      color: #f1f5f9;
      display: flex;
      align-items: center;
      justify-content: center;
      min-height: 100vh;
      padding: 24px;
    }
    .card {
      background: #141824;
      border: 1px solid #262d40;
      border-radius: 18px;
      padding: 32px;
      max-width: 420px;
      width: 100%;
      text-align: center;
      box-shadow: 0 20px 50px rgba(0, 0, 0, 0.5);
    }
    .logo {
      width: 52px;
      height: 52px;
      border-radius: 14px;
      background: linear-gradient(135deg, #f59e0b, #ea580c);
      display: inline-flex;
      align-items: center;
      justify-content: center;
      font-weight: 900;
      font-size: 24px;
      color: #fff;
      margin-bottom: 16px;
      box-shadow: 0 6px 20px rgba(245, 158, 11, 0.35);
    }
    h1 { font-size: 18px; font-weight: 800; margin-bottom: 8px; }
    p { font-size: 13px; color: #94a3b8; line-height: 1.5; }
    .avatar {
      width: 56px;
      height: 56px;
      border-radius: 50%;
      object-fit: cover;
      border: 2px solid #f59e0b;
      margin: 14px auto 8px;
      display: none;
    }
    .badge {
      display: inline-block;
      margin-top: 16px;
      padding: 6px 14px;
      border-radius: 999px;
      font-size: 12px;
      font-weight: 700;
      background: rgba(16, 185, 129, 0.15);
      color: #34d399;
      border: 1px solid rgba(16, 185, 129, 0.3);
    }
    .error {
      background: rgba(239, 68, 68, 0.15);
      color: #f87171;
      border-color: rgba(239, 68, 68, 0.3);
    }
  </style>
</head>
<body>
  <div class="card">
    <div class="logo">虎</div>
    <img id="avatar" class="avatar" alt="Avatar" />
    <h1 id="title">Signing in…</h1>
    <p id="desc">Finishing AniList sign-in.</p>
    <div id="status" class="badge">Connecting…</div>
  </div>
  <script>
    (async function() {
      const titleEl = document.getElementById("title");
      const descEl = document.getElementById("desc");
      const statusEl = document.getElementById("status");
      const avatarEl = document.getElementById("avatar");

      const hashParams = new URLSearchParams(window.location.hash.replace(/^#/, ""));
      const queryParams = new URLSearchParams(window.location.search);
      const token = hashParams.get("access_token") || queryParams.get("access_token");

      if (window.history && window.history.replaceState) {
        window.history.replaceState(null, "", "/AniSync/authCallback");
      }

      if (!token) {
        titleEl.textContent = "Sign-in incomplete";
        descEl.textContent = "No access token received. Start sign-in again from Tora.";
        statusEl.textContent = "Not signed in";
        statusEl.className = "badge error";
        return;
      }

      try {
        const res = await fetch("/AniSync/token?access_token=" + encodeURIComponent(token));
        const data = await res.json();
        if (res.ok && data.ok) {
          if (data.avatar_url) {
            avatarEl.src = data.avatar_url;
            avatarEl.style.display = "block";
          }
          titleEl.textContent = "Signed in as @" + (data.username || "AniList User");
          descEl.textContent = "You can close this tab.";
          statusEl.textContent = "Signed in";
          setTimeout(() => { try { window.close(); } catch (_) {} }, 1500);
        } else {
          throw new Error(data.error || "Failed to verify AniList account");
        }
      } catch (err) {
        titleEl.textContent = "Sign-in failed";
        descEl.textContent = String(err.message || err);
        statusEl.textContent = "Not signed in";
        statusEl.className = "badge error";
      }
    })();
  </script>
</body>
</html>"#;

fn extract_query_param(query: &str, key: &str) -> Option<String> {
    for pair in query.split('&') {
        let mut parts = pair.splitn(2, '=');
        let k = parts.next()?.trim();
        let v = parts.next().unwrap_or("").trim();
        if k == key && !v.is_empty() {
            return Some(
                urlencoding::decode(v)
                    .map(|c| c.into_owned())
                    .unwrap_or_else(|_| v.to_string()),
            );
        }
    }
    None
}

async fn handle_oauth_http_stream(
    mut stream: tokio::net::TcpStream,
    app_handle: tauri::AppHandle,
    trackers: Arc<TrackerRegistry>,
    sync: Arc<TrackerSyncService>,
) {
    let mut buf = vec![0u8; 8192];
    let n = match tokio::time::timeout(
        std::time::Duration::from_secs(5),
        stream.read(&mut buf),
    )
    .await
    {
        Ok(Ok(n)) if n > 0 => n,
        _ => return,
    };

    let req_str = String::from_utf8_lossy(&buf[..n]);
    let first_line = req_str.lines().next().unwrap_or("");
    let mut parts = first_line.split_whitespace();
    let _method = parts.next().unwrap_or("GET");
    let full_path = parts.next().unwrap_or("/");

    if full_path.starts_with("/favicon.ico") {
        let resp = "HTTP/1.1 204 No Content\r\nConnection: close\r\n\r\n";
        let _ = stream.write_all(resp.as_bytes()).await;
        let _ = stream.shutdown().await;
        return;
    }

    let (path, query) = match full_path.split_once('?') {
        Some((p, q)) => (p, q),
        None => (full_path, ""),
    };

    // Authorization-code trackers (MyAnimeList) redirect here with `code` and `state`
    let redirect_paths: Vec<String> = trackers
        .descriptors()
        .into_iter()
        .filter_map(|d| match d.auth {
            AuthMethod::BrowserCode { redirect_path, .. } => Some(redirect_path),
            _ => None,
        })
        .collect();
    let state = extract_query_param(query, "state");
    match sign_in::take(path, state.as_deref(), &redirect_paths) {
        sign_in::Callback::NotOurs => {}
        sign_in::Callback::Stale => {
            // A refusal may come back without the state
            let page = if extract_query_param(query, "error").as_deref() == Some("access_denied") {
                sign_in::result_page(false, "Sign-in was cancelled", "You can close this tab.")
            } else {
                sign_in::result_page(
                    false,
                    "This sign-in link has expired",
                    "Start signing in again from Tora (Settings → Tracker).",
                )
            };
            write_html(&mut stream, "400 Bad Request", &page).await;
            return;
        }
        sign_in::Callback::Pending(pending) => {
            match finish_code_sign_in(&pending, query, &trackers, &sync).await {
                Ok(account) => {
                    let page = sign_in::result_page(
                        true,
                        &format!("Signed in as @{}", account.username),
                        "You can close this tab.",
                    );
                    write_html(&mut stream, "200 OK", &page).await;
                    after_sign_in(&app_handle, sync, &account);
                }
                Err(err) => {
                    log::warn!(target: "sync", "{} sign-in failed: {}", pending.tracker, err);
                    let page = sign_in::result_page(false, "Sign-in failed", &err);
                    write_html(&mut stream, "400 Bad Request", &page).await;
                }
            }
            return;
        }
    }

    // AniList's browser-token flow: the callback page below reads the token from the URL fragment and
    // sends it here
    if path.starts_with("/AniSync/token") || query.contains("access_token=") {
        if let Some(token) = extract_query_param(query, "access_token") {
            let result: Result<(AccountInfo, TrackerUserProfile), String> = async {
                let tracker = trackers
                    .get("anilist")
                    .ok_or_else(|| "AniList is not available".to_string())?;
                let profile = sync.fetch_profile(&tracker.descriptor().id, &token).await?;

                // Keeps the list for the same account; a different account wipes the previous one's list.
                let outcome = sync.sign_in("anilist", AccessTokens::access_only(&token), &profile).await?;
                let account = outcome.account.ok_or_else(|| "Sign-in stored no account".to_string())?;
                Ok((account, profile))
            }
            .await;

            match result {
                Ok((account, profile)) => {
                    let body = serde_json::json!({
                        "ok": true,
                        "username": profile.username,
                        "avatar_url": profile.avatar_url,
                    })
                    .to_string();
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json; charset=utf-8\r\nCache-Control: no-store\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{}",
                        body.len(),
                        body
                    );
                    let _ = stream.write_all(resp.as_bytes()).await;
                    let _ = stream.shutdown().await;
                    after_sign_in(&app_handle, sync, &account);
                    return;
                }
                Err(err) => {
                    let body = serde_json::json!({
                        "ok": false,
                        "error": err,
                    })
                    .to_string();
                    let resp = format!(
                        "HTTP/1.1 400 Bad Request\r\nContent-Type: application/json; charset=utf-8\r\nCache-Control: no-store\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{}",
                        body.len(),
                        body
                    );
                    let _ = stream.write_all(resp.as_bytes()).await;
                    let _ = stream.shutdown().await;
                    return;
                }
            }
        }
    }

    // Serve the HTML callback page that reads `#access_token=...` from `window.location.hash`
    let body = OAUTH_CALLBACK_HTML.as_bytes();
    let headers = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nCache-Control: no-store\r\nConnection: close\r\nContent-Length: {}\r\n\r\n",
        body.len()
    );
    let _ = stream.write_all(headers.as_bytes()).await;
    let _ = stream.write_all(body).await;
    let _ = stream.shutdown().await;
}

async fn write_html(stream: &mut tokio::net::TcpStream, status: &str, page: &str) {
    let head = format!(
        "HTTP/1.1 {}
Content-Type: text/html; charset=utf-8
Cache-Control: no-store
Connection: close
Content-Length: {}

",
        status,
        page.len()
    );
    let _ = stream.write_all(head.as_bytes()).await;
    let _ = stream.write_all(page.as_bytes()).await;
    let _ = stream.shutdown().await;
}

/// The tracker's redirect of a code sign-in: trade the code for tokens and sign the account in.
async fn finish_code_sign_in(
    pending: &sign_in::PendingSignIn,
    query: &str,
    trackers: &TrackerRegistry,
    sync: &TrackerSyncService,
) -> Result<AccountInfo, String> {
    let tracker = trackers
        .get(&pending.tracker)
        .ok_or_else(|| format!("Unknown tracker `{}`", pending.tracker))?;
    let name = tracker.descriptor().name;
    if let Some(error) = extract_query_param(query, "error") {
        return Err(if error == "access_denied" {
            format!("{} sign-in was cancelled.", name)
        } else {
            extract_query_param(query, "message")
                .or_else(|| extract_query_param(query, "hint"))
                .unwrap_or(error)
        });
    }
    // The state ties the redirect to the sign-in Tora started (no other page can sign an account in)
    if extract_query_param(query, "state").as_deref() != Some(pending.state.as_str()) {
        return Err("Sign-in session mismatch. Try signing in again.".into());
    }
    let code = extract_query_param(query, "code").ok_or_else(|| format!("{} sent no authorization code.", name))?;
    let tokens = sync.exchange_code(&pending.tracker, &code, &pending.verifier).await?;
    let profile = sync.fetch_profile(&pending.tracker, &tokens.access_token).await?;
    let outcome = sync.sign_in(&pending.tracker, tokens, &profile).await?;
    outcome.account.ok_or_else(|| "Sign-in stored no account".to_string())
}

/// Tell the app, bring its window forward and sync the newly linked account in the background (the service
/// emits `tracker-sync-started` and `tracker-list-synced` / `tracker-sync-failed`).
fn after_sign_in(app_handle: &tauri::AppHandle, sync: Arc<TrackerSyncService>, account: &AccountInfo) {
    // The cached now-playing anime may be the previous account's (ids are per tracker)
    app_handle.state::<AppState>().discord.clear_cache();
    let _ = app_handle.emit("tracker-auth-updated", account);
    if let Some(win) = app_handle.get_webview_window("main") {
        let _ = win.unminimize();
        let _ = win.set_focus();
    }
    tokio::spawn(async move {
        let _ = sync.pull("post_auth").await;
    });
}

fn ensure_oauth_callback_listener(
    app_handle: tauri::AppHandle,
    trackers: Arc<TrackerRegistry>,
    sync: Arc<TrackerSyncService>,
    active_flag: Arc<AtomicBool>,
) {
    if active_flag
        .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
        .is_err()
    {
        return;
    }

    tauri::async_runtime::spawn(async move {
        match tokio::net::TcpListener::bind("127.0.0.1:8096").await {
            Ok(listener) => {
                while let Ok((stream, _addr)) = listener.accept().await {
                    let app_c = app_handle.clone();
                    let trackers_c = trackers.clone();
                    let sync_c = sync.clone();
                    tokio::spawn(async move {
                        handle_oauth_http_stream(stream, app_c, trackers_c, sync_c).await;
                    });
                }
                active_flag.store(false, Ordering::SeqCst);
            }
            Err(_) => {
                active_flag.store(false, Ordering::SeqCst);
            }
        }
    });
}

/// Start signing in to `tracker` the way its descriptor says. Browser flows open the tracker's page and
/// finish on the local listener (`tracker-auth-updated` once the account is stored).
#[tauri::command]
async fn start_tracker_sign_in(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    tracker: String,
) -> Result<(), String> {
    let descriptor = state
        .trackers
        .get(&tracker)
        .ok_or_else(|| format!("Unknown tracker `{}`", tracker))?
        .descriptor();
    match descriptor.auth {
        AuthMethod::BrowserToken { authorize_url } => {
            ensure_oauth_callback_listener(
                app.clone(),
                state.trackers.clone(),
                state.sync.clone(),
                state.oauth_listener_active.clone(),
            );
            open_external_url(authorize_url).await
        }
        AuthMethod::BrowserCode {
            authorize_url,
            redirect_path,
        } => {
            ensure_oauth_callback_listener(
                app.clone(),
                state.trackers.clone(),
                state.sync.clone(),
                state.oauth_listener_active.clone(),
            );
            let url = sign_in::begin(&descriptor.id, &authorize_url, &redirect_path)?;
            open_external_url(url).await
        }
    }
}

fn start_library_monitor(
    app_handle: tauri::AppHandle,
    db: Arc<Database>,
) -> LibraryMonitorHandle {
    // Start zero-polling Win32 IOCP ReadDirectoryChangesW monitor (0.00% idle CPU)
    let status_handle = app_handle.clone();
    LibraryMonitorHandle::start(
        db,
        move |summary| {
            let _ = app_handle.emit("library-changed", &summary);
        },
        move |status| {
            let _ = status_handle.emit("library-status-changed", &status);
        },
    )
}

/// Every minute: once `library_network_rescan_minutes` have passed since the last rescan (the startup scan
/// counts as one), quick-scans the library folders on network drives that can be read, through the
/// watcher's worker. A mount such as rclone reports no change made on its server.
fn spawn_network_rescan_loop(db: Arc<Database>, monitor: LibraryMonitorHandle) {
    tauri::async_runtime::spawn(async move {
        let mut tick = tokio::time::interval(std::time::Duration::from_secs(60));
        tick.tick().await;
        let mut last = std::time::Instant::now();
        loop {
            tick.tick().await;
            let db_c = db.clone();
            let Ok(Ok(minutes)) =
                tokio::task::spawn_blocking(move || db_c.get_settings().map(|s| s.library_network_rescan_minutes))
                    .await
            else {
                continue;
            };
            if minutes == 0 || last.elapsed() < std::time::Duration::from_secs(minutes as u64 * 60) {
                continue;
            }
            last = std::time::Instant::now();
            let db_c = db.clone();
            let Ok(Ok(ids)) = tokio::task::spawn_blocking(move || db_c.network_folder_ids()).await else {
                continue;
            };
            if !ids.is_empty() {
                log::debug!(target: "library", "periodic rescan of {} network folders", ids.len());
                monitor.rescan_folders(&ids);
            }
        }
    });
}

/// Release builds: WebView2 stops handling browser shortcuts (Ctrl+J downloads, Ctrl+F find, Ctrl+P
/// print, Ctrl+R reload, zoom, DevTools…). Keys still reach the page, so the app's own shortcuts work;
/// clipboard and undo keys are unaffected. Debug builds keep them for DevTools.
#[cfg(windows)]
fn disable_browser_accelerator_keys(app: &tauri::App) {
    let Some(window) = app.get_webview_window("main") else {
        return;
    };
    let result = window.with_webview(|webview| {
        use webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2Settings3;
        use windows_core::Interface;
        let apply = || -> windows_core::Result<()> {
            unsafe {
                let settings: ICoreWebView2Settings3 =
                    webview.controller().CoreWebView2()?.Settings()?.cast()?;
                settings.SetAreBrowserAcceleratorKeysEnabled(false)
            }
        };
        if let Err(e) = apply() {
            log::warn!(target: "webview", "failed to disable browser accelerator keys: {}", e);
        }
    });
    if let Err(e) = result {
        log::warn!(target: "webview", "with_webview failed: {}", e);
    }
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    #[allow(unused_mut)]
    let mut context = tauri::generate_context!();
    // Debug builds keep their own data (`%APPDATA%\ToraDev`, `%LOCALAPPDATA%\ToraDev`): Tauri derives
    // every data folder, the WebView2 profile and the single-instance lock from the identifier, so a dev
    // build never migrates or rewrites the release build's library and both can run side by side
    #[cfg(debug_assertions)]
    {
        let config = context.config_mut();
        config.identifier = DEV_IDENTIFIER.to_string();
        for window in &mut config.app.windows {
            window.title = format!("{} (dev)", window.title);
        }
    }
    let log_dir = logging::log_dir(&context.config().identifier);
    logging::install_panic_hook();
    // Before the builder: Tauri creates the main window (and its WebView2 profile) before `setup`.
    // Release builds only: the legacy folders belong to the installed app
    if !cfg!(debug_assertions) {
        data_migration::migrate_legacy_data_dirs(&context.config().identifier);
    }

    tauri::Builder::default()
        // First (the plugin requires it): a second launch focuses this instance and exits, so a window
        // hidden in the tray never ends up with two processes writing the same database
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            tray::show_main_window(app)
        }))
        // Next, so every other plugin and `setup` can log
        .plugin(logging::plugin(log_dir))
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .plugin(tauri_plugin_process::init())
        .plugin(tauri_plugin_autostart::init(
            tauri_plugin_autostart::MacosLauncher::LaunchAgent,
            Some(vec![tray::AUTOSTART_ARG]),
        ))
        // Size, position and maximized state of the main window, restored before `setup` shows it
        // (never its visibility: `setup` decides that, start in the tray included)
        .plugin(
            tauri_plugin_window_state::Builder::new()
                .with_state_flags(tray::WINDOW_STATE_FLAGS)
                .build(),
        )
        .setup(|app| {
            let app_data = app
                .path()
                .app_data_dir()
                .unwrap_or_else(|_| std::path::PathBuf::from("."));
            log::info!(
                target: "app",
                "Tora {} starting ({} build), data in {}",
                app.package_info().version,
                if cfg!(debug_assertions) { "debug" } else { "release" },
                app_data.display()
            );
            let db_path = app_data.join("tora_library.db");
            let db = Arc::new(Database::open(&db_path).expect("Failed to initialize Tora SQLite DB"));
            // Snapshot the settings as they were at startup (a known-good restore point).
            if let Err(e) = db.backup_settings_if_changed(None) {
                log::warn!(target: "settings", "startup backup failed: {}", e);
            }
            // A newer anime-relations downloaded on a previous run, before anything parses filenames.
            updates::load_cached_relations(&app_data);
            let startup_settings = db.get_settings().unwrap_or_default();
            let check_updates = startup_settings.check_updates_on_startup;
            let torrent_cache = Arc::new(TorrentCache::new(app_data.join("torrents")));
            let trackers = Arc::new(TrackerRegistry::new());

            let scan_handle = app.handle().clone();
            db.scan_progress.set_emitter(Box::new(move |progress| {
                let _ = scan_handle.emit(EVENT_SCAN_PROGRESS, progress);
            }));
            let monitor = start_library_monitor(app.handle().clone(), db.clone());
            let oauth_listener_active = Arc::new(AtomicBool::new(false));
            let active_session: Arc<Mutex<Option<DetectedMediaSession>>> =
                Arc::new(Mutex::new(None));

            // The sync service shares the same active-session handle as AppState so it can mirror
            // progress changes into the live playback session.
            let emit_handle = app.handle().clone();
            let emit: SyncEmitter = Arc::new(move |name: &str, payload: Value| {
                let _ = emit_handle.emit(name, payload);
            });
            let sync = Arc::new(TrackerSyncService::new(
                db.clone(),
                trackers.clone(),
                emit,
                active_session.clone(),
            ));

            ensure_oauth_callback_listener(
                app.handle().clone(),
                trackers.clone(),
                sync.clone(),
                oauth_listener_active.clone(),
            );

            // The main window is created hidden (tauri.conf.json): shown here unless Windows started
            // Tora with "Start in the tray" on, so it never flashes before hiding
            if let Err(e) = tray::init(app.handle(), &startup_settings) {
                log::warn!(target: "app", "tray icon failed: {}", e);
            }
            if let Some(window) = app.get_webview_window("main") {
                // A crashed WebView2 leaves a black window: log it, reload or restart
                #[cfg(windows)]
                webview_failures::watch(&window);
                if tray::starts_hidden(&startup_settings) {
                    log::info!(target: "app", "started in the tray");
                    #[cfg(windows)]
                    memory::set_low_memory_target(&window, true);
                } else {
                    let _ = window.show();
                }
            }
            let autostart_handle = app.handle().clone();
            let start_with_windows = startup_settings.start_with_windows;
            tauri::async_runtime::spawn_blocking(move || {
                tray::sync_autostart(&autostart_handle, start_with_windows)
            });

            app.manage(AppState {
                db,
                trackers,
                monitor,
                active_session,
                oauth_listener_active,
                sync: sync.clone(),
                unmatched_check_generation: AtomicU64::new(u64::MAX),
                ignored_media: Mutex::new(None),
                torrents: torrent_cache.clone(),
                discord: DiscordPresence::start(),
            });

            let torrent_emit_handle = app.handle().clone();
            torrents::spawn_refresh_loop(
                app.state::<AppState>().db.clone(),
                torrent_cache,
                Arc::new(move |name: &str, payload: Value| {
                    let _ = torrent_emit_handle.emit(name, payload);
                }),
            );
            // A mount such as rclone reports no change made on its server: finished remote downloads and a
            // periodic rescan of the network folders find those files instead
            let finished_db = app.state::<AppState>().db.clone();
            let finished_monitor = app.state::<AppState>().monitor.clone();
            torrents::spawn_finished_watch(
                finished_db.clone(),
                Arc::new(move |paths: Vec<std::path::PathBuf>| {
                    finished_monitor.paths_appeared(&finished_db, &paths).unwrap_or(0)
                }),
            );
            spawn_network_rescan_loop(app.state::<AppState>().db.clone(), app.state::<AppState>().monitor.clone());

            // Startup two-way sync. Without a token `pull` returns early (before emitting any event),
            // so a signed-out user sees no failure toast.
            tauri::async_runtime::spawn(async move {
                let _ = sync.pull("startup").await;
                // An AniList history import the app was closed during (or a dropped connection paused)
                sync.resume_history_import_if_interrupted().await;
            });

            // The app-update check runs in the frontend (it prompts); relations update silently.
            #[cfg(windows)]
            if !cfg!(debug_assertions) {
                disable_browser_accelerator_keys(app);
            }

            if check_updates {
                let relations_handle = app.handle().clone();
                tauri::async_runtime::spawn(async move {
                    if let Err(e) = run_relations_update(&relations_handle).await {
                        log::warn!(target: "relations", "startup update check failed: {}", e);
                    }
                });
            }

            Ok(())
        })
        .on_window_event(|window, event| match event {
            // Close to tray (atomics only: this runs on the main thread)
            tauri::WindowEvent::CloseRequested { api, .. } => {
                if tray::close_to_tray(window.app_handle()) {
                    api.prevent_close();
                    tray::hide_to_tray(window);
                }
            }
            // Minimizing sends a 0×0 resize, restoring the real size
            tauri::WindowEvent::Resized(_) => {
                let minimized = window.is_minimized().unwrap_or(false);
                #[cfg(windows)]
                if let Some(webview) = window.app_handle().get_webview_window(window.label()) {
                    memory::set_low_memory_target(&webview, minimized);
                }
                if minimized && tray::minimize_to_tray(window.app_handle()) {
                    tray::hide_to_tray(window);
                }
            }
            _ => {}
        })
        .invoke_handler(tauri::generate_handler![
            get_anime_list,
            get_anime_entries,
            update_anime_entry,
            batch_update_anime_entries,
            get_custom_lists,
            get_score_format,
            get_anime_page,
            get_saga,
            load_more_characters,
            get_release_preferences,
            set_release_preference,
            get_not_interested,
            set_not_interested,
            set_anime_custom_lists,
            create_custom_list,
            delete_custom_list,
            rename_custom_list,
            batch_delete_anime_entries,
            add_or_upsert_anime,
            delete_anime_entry,
            get_trackers,
            get_tracker_state,
            get_stored_accounts,
            switch_tracker_account,
            remove_stored_account,
            refresh_tracker_profile,
            sync_tracker_list,
            get_sync_status,
            search_remote_anime,
            get_season,
            get_airing_schedule,
            list_cached_seasons,
            get_library_folders,
            add_library_folder,
            remove_library_folder,
            get_drive_summaries,
            scan_library,
            quick_scan_library,
            get_scan_progress,
            get_library_status,
            retry_offline_folders,
            get_local_episodes,
            bind_title_alias,
            play_episode_file,
            reveal_in_explorer,
            create_demo_library_files,
            test_parse_filename,
            dismiss_playback_session,
            poll_media_recognition,
            confirm_playback_update,
            link_detected_episode_to_anime,
            get_watch_history,
            get_system_locale,
            list_history,
            get_history_month_counts,
            get_history_titles,
            get_history_timeline,
            get_anilist_history_status,
            start_anilist_history_import,
            pause_anilist_history_import,
            refresh_anilist_history,
            clear_anilist_history,
            get_watch_stats,
            get_stats,
            get_app_info,
            get_recent_logs,
            get_process_memory,
            check_relations_update,
            get_relations_info,
            get_changelog,
            get_media_metadata,
            get_torrent_board,
            download_releases,
            get_torrent_feeds,
            save_torrent_feeds,
            get_torrent_search_feeds,
            save_torrent_search_feeds,
            get_torrent_filters,
            save_torrent_filters,
            get_torrent_priority,
            save_torrent_priority,
            get_torrent_fansubs,
            set_anime_fansubs,
            get_torrent_board_options,
            save_torrent_board_options,
            parse_torrent_query,
            detect_torrent_app,
            get_torrent_remote,
            save_torrent_remote,
            test_torrent_remote,
            list_settings_backups,
            backup_settings_now,
            restore_settings_backup,
            get_app_settings,
            save_app_settings,
            open_external_url,
            sign_out_tracker,
            start_tracker_sign_in,
        ])
        .run(context)
        .expect("error while running Tora application");
}
