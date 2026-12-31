//! The commands the frontend calls (`src/lib/api.ts`). Each one only hands over to the engine
//! ([`AppCore`]); what belongs to this window or to WebView2 is here or in `tray`.
//!
//! Every command that does anything is `async`: a sync one would run on the main (window) thread.

use crate::{memory, tray};
use std::collections::HashMap;
use std::sync::Arc;
use tauri::State;
use tora_core::app::{AppCore, AppInfo, FilenameTestResult, TrackerState, WatchStats};
use tora_core::db::storage::StoredAccount;
use tora_core::db::{
    AccountInfo, AniListHistoryStatus, AnimeEntry, AppSettings, BatchAnimeUpdatePatch, CachedSeason, CustomListChange,
    CustomListsState, HistoryQuery, HistoryRow, HistorySource, HistoryTitleFilter, HistoryTitles, LibraryFolder,
    ListOwner, ListStats, LocalEpisodeFile, MonthCount, SettingsBackupInfo, TimelineEpisode, WatchHistoryEntry,
};
use tora_core::detection::anisthesia::DetectedMediaSession;
use tora_core::library::progress::ScanProgress;
use tora_core::library::scanner::{DriveStorageSummary, LibraryStatus, ScanSummary};
use tora_core::sync::{
    AiringScheduleResult, AnimePageData, AnimePageRequest, ChangeSource, SagaGraph, SagaRequest, SeasonResult,
    SignOutOutcome, SyncStatus, SyncSummary, UserStateChange,
};
use tora_core::torrents::board::TorrentBoard;
use tora_core::torrents::client::DetectedApp;
use tora_core::torrents::config::{BoardOptions, FansubOverride, PriorityConfig, SearchFeed, TorrentFeed, TorrentFilter};
use tora_core::torrents::query::{ParsedQuery, Query};
use tora_core::torrents::remote::{RemoteClientInfo, RemoteClientInput};
use tora_core::torrents::{self, BoardSource, DownloadRequest, DownloadSummary};
use tora_core::trackers::{MediaDetails, SeasonalAnime, TrackerDescriptor};
use tora_core::updates::{self, RelationsInfo, ReleaseNote};
use tora_core::system;

type Core<'a> = State<'a, Arc<AppCore>>;

/// Window, tray and startup entry after the settings changed (a registry write: off the async threads).
async fn apply_to_window(app: tauri::AppHandle, settings: &AppSettings) {
    let settings = settings.clone();
    let _ = tauri::async_runtime::spawn_blocking(move || tray::apply_settings(&app, &settings)).await;
}

#[tauri::command]
pub async fn get_anime_list(core: Core<'_>) -> Result<Vec<AnimeEntry>, String> {
    core.blocking(|db| db.list_anime_entries()).await
}

/// Only these entries (ids that no longer exist are skipped); used to apply scan / scrobble deltas.
#[tauri::command]
pub async fn get_anime_entries(core: Core<'_>, ids: Vec<i64>) -> Result<Vec<AnimeEntry>, String> {
    core.blocking(move |db| db.get_anime_entries_by_ids(&ids)).await
}

#[tauri::command]
pub async fn update_anime_entry(
    core: Core<'_>,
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
    core.sync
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
pub async fn batch_update_anime_entries(
    core: Core<'_>,
    patch: BatchAnimeUpdatePatch,
) -> Result<Vec<AnimeEntry>, String> {
    core.sync.apply_batch(patch).await
}

#[tauri::command]
pub async fn get_custom_lists(core: Core<'_>) -> Result<CustomListsState, String> {
    core.blocking(|db| db.get_custom_lists()).await
}

/// The list owner's AniList score format (`POINT_100`, `POINT_10_DECIMAL`, …); pulls keep it current.
#[tauri::command]
pub async fn get_score_format(core: Core<'_>) -> Result<String, String> {
    core.blocking(|db| db.score_format()).await
}

/// The anime page's data (metadata, details, followed users): stored while fresh, else one AniList request.
#[tauri::command]
pub async fn get_anime_page(
    core: Core<'_>,
    anilist_id: i64,
    request: AnimePageRequest,
) -> Result<AnimePageData, String> {
    core.sync.anime_page(anilist_id, request).await
}

/// The saga of an anime: its franchise as a graph, from stored rows (a request per ring for missing or old ones).
#[tauri::command]
pub async fn get_saga(core: Core<'_>, anilist_id: i64, request: SagaRequest) -> Result<SagaGraph, String> {
    core.sync.saga(anilist_id, request).await
}

/// Fetches and stores the next page of an anime's characters.
#[tauri::command]
pub async fn load_more_characters(core: Core<'_>, anilist_id: i64) -> Result<MediaDetails, String> {
    core.sync.load_more_characters(anilist_id).await
}

#[tauri::command]
pub async fn get_release_preferences(core: Core<'_>) -> Result<HashMap<i64, String>, String> {
    core.blocking(|db| db.release_preferences()).await
}

#[tauri::command]
pub async fn set_release_preference(core: Core<'_>, anime_id: i64, release: Option<String>) -> Result<(), String> {
    core.blocking(move |db| db.set_release_preference(anime_id, release.as_deref())).await
}

#[tauri::command]
pub async fn get_not_interested(core: Core<'_>) -> Result<Vec<i64>, String> {
    core.blocking(|db| db.not_interested_ids()).await
}

#[tauri::command]
pub async fn set_not_interested(core: Core<'_>, anime_ids: Vec<i64>, hidden: bool) -> Result<(), String> {
    core.blocking(move |db| db.set_not_interested(&anime_ids, hidden)).await
}

#[tauri::command]
pub async fn set_anime_custom_lists(core: Core<'_>, change: CustomListChange) -> Result<CustomListsState, String> {
    core.sync.set_custom_lists(change).await
}

#[tauri::command]
pub async fn create_custom_list(core: Core<'_>, name: String) -> Result<CustomListsState, String> {
    core.sync.create_custom_list(name).await
}

#[tauri::command]
pub async fn delete_custom_list(core: Core<'_>, name: String) -> Result<CustomListsState, String> {
    core.sync.delete_custom_list(name).await
}

#[tauri::command]
pub async fn rename_custom_list(core: Core<'_>, old: String, new: String) -> Result<CustomListsState, String> {
    core.sync.rename_custom_list(old, new).await
}

#[tauri::command]
pub async fn batch_delete_anime_entries(core: Core<'_>, anime_ids: Vec<i64>) -> Result<(), String> {
    core.sync.delete_entries(anime_ids).await
}

#[tauri::command]
pub async fn add_or_upsert_anime(core: Core<'_>, entry: AnimeEntry) -> Result<AnimeEntry, String> {
    core.sync.add_entry(entry).await
}

#[tauri::command]
pub async fn delete_anime_entry(core: Core<'_>, anime_id: i64) -> Result<(), String> {
    core.sync.delete_entries(vec![anime_id]).await
}

/// Every tracker Tora can sync with (name, sign-in method, link templates).
#[tauri::command]
pub async fn get_trackers(core: Core<'_>) -> Result<Vec<TrackerDescriptor>, String> {
    Ok(core.trackers.descriptors())
}

#[tauri::command]
pub async fn get_tracker_state(core: Core<'_>) -> Result<TrackerState, String> {
    core.tracker_state().await
}

/// Every account with a database on this computer (never a token): Settings → Tracker's account list.
#[tauri::command]
pub async fn get_stored_accounts(core: Core<'_>) -> Result<Vec<StoredAccount>, String> {
    core.blocking(|db| db.stored_accounts()).await
}

/// Switch to an account whose sign-in is stored on this computer (no new sign-in), then sync it.
#[tauri::command]
pub async fn switch_tracker_account(core: Core<'_>, tracker: String, user_id: i64) -> Result<AccountInfo, String> {
    core.switch_account(&tracker, user_id).await
}

/// Delete another account's database from this computer (Settings → Tracker). Never the account in use.
#[tauri::command]
pub async fn remove_stored_account(core: Core<'_>, tracker: String, user_id: i64) -> Result<(), String> {
    let owner = ListOwner::new(&tracker, user_id);
    core.blocking(move |db| db.remove_stored_account(&owner)).await
}

/// Fetch the signed-in account's name and avatar again (the list and tokens stay as they are).
#[tauri::command]
pub async fn refresh_tracker_profile(core: Core<'_>) -> Result<Option<AccountInfo>, String> {
    core.sync.refresh_profile().await
}

#[tauri::command]
pub async fn sync_tracker_list(core: Core<'_>) -> Result<SyncSummary, String> {
    core.sync.pull("manual").await
}

#[tauri::command]
pub async fn get_sync_status(core: Core<'_>) -> Result<SyncStatus, String> {
    let sync = core.sync.clone();
    core.blocking(move |_| Ok(sync.status())).await
}

#[tauri::command]
pub async fn search_remote_anime(
    core: Core<'_>,
    query: String,
    season: Option<String>,
    year: Option<u32>,
) -> Result<Vec<AnimeEntry>, String> {
    core.sync.search_anime(&query, season.as_deref(), year).await
}

#[tauri::command]
pub async fn get_season(
    core: Core<'_>,
    season: String,
    year: u32,
    force_refresh: bool,
) -> Result<SeasonResult, String> {
    core.sync.fetch_season(&season, year, force_refresh).await
}

#[tauri::command]
pub async fn get_airing_schedule(
    core: Core<'_>,
    from: i64,
    to: i64,
    force_refresh: bool,
) -> Result<AiringScheduleResult, String> {
    core.sync.fetch_airing_schedule(from, to, force_refresh).await
}

#[tauri::command]
pub async fn list_cached_seasons(core: Core<'_>) -> Result<Vec<CachedSeason>, String> {
    core.blocking(|db| db.list_cached_seasons()).await
}

#[tauri::command]
pub async fn get_library_folders(core: Core<'_>) -> Result<Vec<LibraryFolder>, String> {
    core.blocking(|db| db.list_library_folders()).await
}

#[tauri::command]
pub async fn add_library_folder(
    core: Core<'_>,
    path: String,
    label: Option<String>,
) -> Result<Vec<LibraryFolder>, String> {
    core.add_library_folder(path, label).await
}

#[tauri::command]
pub async fn remove_library_folder(core: Core<'_>, folder_id: i64) -> Result<Vec<LibraryFolder>, String> {
    core.remove_library_folder(folder_id).await
}

#[tauri::command]
pub async fn get_drive_summaries(core: Core<'_>) -> Result<Vec<DriveStorageSummary>, String> {
    core.blocking(|db| db.list_drive_summaries()).await
}

#[tauri::command]
pub async fn scan_library(core: Core<'_>) -> Result<ScanSummary, String> {
    core.scan_library().await
}

#[tauri::command]
pub async fn quick_scan_library(core: Core<'_>) -> Result<ScanSummary, String> {
    core.quick_scan_library().await
}

/// The library scan running right now (`library-scan-progress` sends the rest), if any.
#[tauri::command]
pub async fn get_scan_progress(core: Core<'_>) -> Result<Option<ScanProgress>, String> {
    Ok(core.db.scan_progress.running())
}

/// Which library folders can't be read right now.
#[tauri::command]
pub async fn get_library_status(core: Core<'_>) -> Result<LibraryStatus, String> {
    Ok(core.db.library_status())
}

/// Checks the offline library folders (and the watched ones on network drives) now; a change arrives as
/// `library-status-changed`.
#[tauri::command]
pub async fn retry_offline_folders(core: Core<'_>) -> Result<(), String> {
    core.monitor.retry_now();
    Ok(())
}

#[tauri::command]
pub async fn get_local_episodes(core: Core<'_>, anime_id: Option<i64>) -> Result<Vec<LocalEpisodeFile>, String> {
    core.blocking(move |db| db.list_local_episodes(anime_id)).await
}

#[tauri::command]
pub async fn bind_title_alias(core: Core<'_>, normalized_alias: String, anime_id: i64) -> Result<usize, String> {
    core.blocking(move |db| db.bind_title_alias(&normalized_alias, anime_id)).await
}

#[tauri::command]
pub async fn play_episode_file(core: Core<'_>, file_path: String) -> Result<String, String> {
    core.play_file(file_path.clone()).await?;
    Ok(format!("Playing {}", file_path))
}

#[tauri::command]
pub async fn reveal_in_explorer(core: Core<'_>, file_path: String) -> Result<(), String> {
    core.blocking(move |_| system::reveal(&file_path)).await
}

#[tauri::command]
pub async fn create_demo_library_files(core: Core<'_>) -> Result<ScanSummary, String> {
    core.create_demo_library().await
}

#[tauri::command]
pub async fn test_parse_filename(core: Core<'_>, input: String) -> Result<FilenameTestResult, String> {
    core.test_filename(input).await
}

#[tauri::command]
pub async fn dismiss_playback_session(core: Core<'_>) -> Result<(), String> {
    core.dismiss_playback_session()
}

/// What is playing right now; changes arrive as `playback-changed`.
#[tauri::command]
pub async fn get_playback_session(core: Core<'_>) -> Result<Option<DetectedMediaSession>, String> {
    Ok(core.playback_session())
}

/// Manual mode's "Update" button.
#[tauri::command]
pub async fn confirm_playback_update(core: Core<'_>) -> Result<Option<DetectedMediaSession>, String> {
    core.confirm_playback_update().await
}

#[tauri::command]
pub async fn link_detected_episode_to_anime(
    core: Core<'_>,
    anime_id: i64,
    alias_title: String,
) -> Result<Option<DetectedMediaSession>, String> {
    core.link_playing_episode(anime_id, alias_title).await
}

#[tauri::command]
pub async fn get_watch_history(
    core: Core<'_>,
    limit: Option<u32>,
    offset: Option<u32>,
) -> Result<Vec<WatchHistoryEntry>, String> {
    let (limit, offset) = (limit.unwrap_or(100).min(500), offset.unwrap_or(0));
    core.blocking(move |db| db.list_watch_history(limit, offset)).await
}

/// The Windows regional locale (Region → Regional format), e.g. "es-ES". The webview only knows the
/// display language, which can differ. Empty if it can't be read.
#[tauri::command]
pub async fn get_system_locale(core: Core<'_>) -> Result<String, String> {
    core.blocking(|_| Ok(system::locale())).await
}

/// One page of the History tab (local rows, imported AniList-only rows or both; keyset paginated).
#[tauri::command]
pub async fn list_history(core: Core<'_>, query: HistoryQuery) -> Result<Vec<HistoryRow>, String> {
    core.blocking(move |db| db.list_history(&query)).await
}

/// Watched episodes per local month for the History period picker (same source / title filter as the list).
#[tauri::command]
pub async fn get_history_month_counts(
    core: Core<'_>,
    source: HistorySource,
    title_filter: Option<HistoryTitleFilter>,
) -> Result<Vec<MonthCount>, String> {
    core.blocking(move |db| db.history_month_counts(source, title_filter.as_ref())).await
}

/// The titles of every anime in the History, for the fuzzy title search in the frontend.
#[tauri::command]
pub async fn get_history_titles(core: Core<'_>) -> Result<Vec<HistoryTitles>, String> {
    core.blocking(|db| db.history_titles()).await
}

/// Every watched episode of one anime with its time and source (History's per-anime view).
#[tauri::command]
pub async fn get_history_timeline(core: Core<'_>, media_id: i64) -> Result<Vec<TimelineEpisode>, String> {
    core.blocking(move |db| db.history_timeline(media_id)).await
}

#[tauri::command]
pub async fn get_anilist_history_status(core: Core<'_>) -> Result<AniListHistoryStatus, String> {
    core.sync.history_status().await
}

/// Start (or resume) the AniList activity import in the background; progress arrives as
/// `anilist-history-progress` events.
#[tauri::command]
pub async fn start_anilist_history_import(core: Core<'_>) -> Result<AniListHistoryStatus, String> {
    core.start_history_import().await
}

#[tauri::command]
pub async fn pause_anilist_history_import(core: Core<'_>) -> Result<(), String> {
    core.sync.pause_history_import();
    Ok(())
}

/// Fetch AniList activity newer than the stored history now (History's refresh button).
#[tauri::command]
pub async fn refresh_anilist_history(core: Core<'_>) -> Result<usize, String> {
    core.sync.refresh_history("manual").await
}

#[tauri::command]
pub async fn clear_anilist_history(core: Core<'_>) -> Result<(), String> {
    core.sync.clear_history_import().await
}

#[tauri::command]
pub async fn get_watch_stats(core: Core<'_>) -> Result<WatchStats, String> {
    core.watch_stats().await
}

/// List, activity and backlog numbers for the Stats tab (activity covers the last 366 days;
/// `include_anilist` adds imported AniList-only episodes).
#[tauri::command]
pub async fn get_stats(core: Core<'_>, include_anilist: Option<bool>) -> Result<ListStats, String> {
    core.list_stats(include_anilist.unwrap_or(false)).await
}

/// Where Tora keeps its data (Settings → About).
#[tauri::command]
pub async fn get_app_info(core: Core<'_>) -> Result<AppInfo, String> {
    core.app_info().await
}

/// The last `lines` lines of the log file (Settings → Diagnostics, "Copy recent log").
#[tauri::command]
pub async fn get_recent_logs(core: Core<'_>, lines: usize) -> Result<String, String> {
    core.recent_logs(lines).await
}

/// Memory of the core and each WebView2 process (Settings → Diagnostics → Memory).
#[tauri::command]
pub async fn get_process_memory(app: tauri::AppHandle) -> Result<Vec<memory::ProcessMemory>, String> {
    #[cfg(windows)]
    {
        use tauri::Manager;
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

#[tauri::command]
pub async fn check_relations_update(core: Core<'_>) -> Result<Option<String>, String> {
    core.update_relations().await
}

#[tauri::command]
pub async fn get_relations_info(core: Core<'_>) -> Result<RelationsInfo, String> {
    core.blocking(|_| Ok(updates::relations_info())).await
}

/// Published Tora releases from GitHub (changelog modal).
#[tauri::command]
pub async fn get_changelog() -> Result<Vec<ReleaseNote>, String> {
    updates::fetch_changelog().await
}

/// Tags, studios, rankings etc. of one media. Served from `media_metadata`; fetched once if missing.
#[tauri::command]
pub async fn get_media_metadata(core: Core<'_>, anilist_id: i64) -> Result<Option<SeasonalAnime>, String> {
    core.sync.media_metadata(anilist_id).await
}

#[tauri::command]
pub async fn get_torrent_board(
    core: Core<'_>,
    source: BoardSource,
    force: Option<bool>,
) -> Result<TorrentBoard, String> {
    torrents::get_board(core.db.clone(), core.torrents.clone(), source, force.unwrap_or(false)).await
}

#[tauri::command]
pub async fn download_releases(core: Core<'_>, releases: Vec<DownloadRequest>) -> Result<DownloadSummary, String> {
    torrents::download_releases(core.db.clone(), core.torrents.clone(), releases).await
}

#[tauri::command]
pub async fn get_torrent_feeds(core: Core<'_>) -> Result<Vec<TorrentFeed>, String> {
    core.blocking(|db| torrents::config::load_feeds(db)).await
}

#[tauri::command]
pub async fn save_torrent_feeds(core: Core<'_>, feeds: Vec<TorrentFeed>) -> Result<Vec<TorrentFeed>, String> {
    core.blocking(move |db| torrents::config::save_feeds(db, feeds)).await
}

#[tauri::command]
pub async fn get_torrent_search_feeds(core: Core<'_>) -> Result<Vec<SearchFeed>, String> {
    core.blocking(|db| torrents::config::load_search_feeds(db)).await
}

#[tauri::command]
pub async fn save_torrent_search_feeds(core: Core<'_>, feeds: Vec<SearchFeed>) -> Result<Vec<SearchFeed>, String> {
    core.blocking(move |db| torrents::config::save_search_feeds(db, feeds)).await
}

#[tauri::command]
pub async fn get_torrent_filters(core: Core<'_>) -> Result<Vec<TorrentFilter>, String> {
    core.blocking(|db| torrents::config::load_filters(db)).await
}

#[tauri::command]
pub async fn save_torrent_filters(core: Core<'_>, filters: Vec<TorrentFilter>) -> Result<Vec<TorrentFilter>, String> {
    core.blocking(move |db| torrents::config::save_filters(db, filters)).await
}

#[tauri::command]
pub async fn get_torrent_priority(core: Core<'_>) -> Result<PriorityConfig, String> {
    core.blocking(|db| torrents::config::load_priority(db)).await
}

#[tauri::command]
pub async fn save_torrent_priority(core: Core<'_>, priority: PriorityConfig) -> Result<PriorityConfig, String> {
    core.blocking(move |db| torrents::config::save_priority(db, priority)).await
}

#[tauri::command]
pub async fn get_torrent_fansubs(core: Core<'_>) -> Result<Vec<FansubOverride>, String> {
    core.blocking(|db| torrents::config::load_fansubs(db)).await
}

#[tauri::command]
pub async fn set_anime_fansubs(
    core: Core<'_>,
    anime_id: i64,
    groups: Vec<String>,
) -> Result<Vec<FansubOverride>, String> {
    core.blocking(move |db| torrents::config::set_anime_fansubs(db, anime_id, groups)).await
}

#[tauri::command]
pub async fn get_torrent_board_options(core: Core<'_>) -> Result<BoardOptions, String> {
    core.blocking(|db| torrents::config::load_board_options(db)).await
}

#[tauri::command]
pub async fn save_torrent_board_options(core: Core<'_>, options: BoardOptions) -> Result<BoardOptions, String> {
    core.blocking(move |db| torrents::config::save_board_options(db, options)).await
}

#[tauri::command]
pub fn parse_torrent_query(query: String) -> Result<ParsedQuery, String> {
    Query::parse(&query).map(|q| ParsedQuery::from(&q))
}

#[tauri::command]
pub async fn detect_torrent_app(core: Core<'_>, custom_path: Option<String>) -> Result<DetectedApp, String> {
    core.blocking(move |_| Ok(torrents::client::detect_app(custom_path.as_deref().unwrap_or(""))))
        .await
}

/// The remote qBittorrent's connection, as the frontend may see it (no secrets, the URL's path hidden).
#[tauri::command]
pub async fn get_torrent_remote(core: Core<'_>) -> Result<RemoteClientInfo, String> {
    core.torrent_remote().await
}

/// Saves the remote qBittorrent's connection; a URL or secret left out keeps the stored one.
#[tauri::command]
pub async fn save_torrent_remote(core: Core<'_>, input: RemoteClientInput) -> Result<RemoteClientInfo, String> {
    core.save_torrent_remote(input).await
}

/// Connects to the saved remote qBittorrent: its version, or why it can't be reached.
#[tauri::command]
pub async fn test_torrent_remote(core: Core<'_>) -> Result<String, String> {
    core.test_torrent_remote().await
}

#[tauri::command]
pub async fn list_settings_backups(core: Core<'_>) -> Result<Vec<SettingsBackupInfo>, String> {
    core.blocking(|db| db.list_settings_backups()).await
}

#[tauri::command]
pub async fn backup_settings_now(core: Core<'_>) -> Result<Vec<SettingsBackupInfo>, String> {
    core.blocking(|db| {
        db.backup_settings_now()?;
        db.list_settings_backups()
    })
    .await
}

#[tauri::command]
pub async fn restore_settings_backup(
    app: tauri::AppHandle,
    core: Core<'_>,
    file_name: String,
) -> Result<AppSettings, String> {
    let settings = core.blocking(move |db| db.restore_settings_backup(&file_name)).await?;
    apply_to_window(app, &settings).await;
    Ok(settings)
}

#[tauri::command]
pub async fn get_app_settings(core: Core<'_>) -> Result<AppSettings, String> {
    core.blocking(|db| db.get_settings()).await
}

#[tauri::command]
pub async fn save_app_settings(
    app: tauri::AppHandle,
    core: Core<'_>,
    settings: AppSettings,
) -> Result<AppSettings, String> {
    let saved = core.save_settings(settings).await?;
    apply_to_window(app, &saved).await;
    Ok(saved)
}

#[tauri::command]
pub async fn open_external_url(core: Core<'_>, url: String) -> Result<(), String> {
    core.blocking(move |_| system::open_url(&url)).await
}

#[tauri::command]
pub async fn sign_out_tracker(core: Core<'_>) -> Result<SignOutOutcome, String> {
    core.sync.sign_out().await
}

/// Start signing in to `tracker` the way its descriptor says. Browser flows open the tracker's page and
/// finish on the local listener (`tracker-auth-updated` once the account is stored).
#[tauri::command]
pub async fn start_tracker_sign_in(core: Core<'_>, tracker: String) -> Result<(), String> {
    core.start_sign_in(&tracker).await
}
