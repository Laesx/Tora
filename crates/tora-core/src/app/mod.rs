//! The running engine: [`AppCore`] owns the database, the trackers and every background loop, and an app
//! (Tauri, GPUI) is an interface over it. It reports through [`CoreEvent`]s.
//!
//! Its async methods run on any executor except where they call `sync` or `torrents`, which need the
//! engine's tokio runtime: from an app with another executor, start them with [`AppCore::runtime`].

mod library;
mod playback;
mod settings;
mod sign_in;

use crate::db::{AccountInfo, Database, ListStats};
use crate::detection::anitomy::{parse_filename, AnitomyElements};
use crate::detection::source::{AnisthesiaSource, PlaybackSource};
use crate::discord::DiscordPresence;
use crate::events::{CoreEvent, EventSink};
use crate::library::scanner::LibraryMonitorHandle;
use crate::sync::TrackerSyncService;
use crate::torrents::{self, TorrentCache};
use crate::trackers::{TrackerDescriptor, TrackerFeature, TrackerRegistry};
use crate::{db::AniListHistoryStatus, logging, updates};
use serde::Serialize;
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};
use tokio::runtime::Handle;

const DB_FILE: &str = "tora_library.db";

pub struct AppCore {
    pub db: Arc<Database>,
    pub trackers: Arc<TrackerRegistry>,
    /// Watches the library folders
    pub monitor: LibraryMonitorHandle,
    /// Single owner of user-list mutations and tracker push / pull
    pub sync: Arc<TrackerSyncService>,
    /// RAM cache of fetched torrent feeds + releases sent this session
    pub torrents: Arc<TorrentCache>,
    /// Discord Rich Presence for the playing anime
    discord: DiscordPresence,
    playback: playback::Playback,
    sign_in_listening: AtomicBool,
    events: EventSink,
    rt: Handle,
    data_dir: PathBuf,
    log_dir: PathBuf,
}

pub struct CoreConfig {
    /// Holds the databases, backups and downloaded files
    pub data_dir: PathBuf,
    pub log_dir: PathBuf,
}

impl AppCore {
    /// Opens the database in `data_dir` and starts everything that runs in the background: the library
    /// watcher, player detection, torrent and network folder refreshes, the sign-in listener, the startup
    /// sync. `events` is called from the first of those on, before this returns.
    pub fn start(config: CoreConfig, rt: Handle, events: EventSink) -> Result<Arc<Self>, String> {
        Self::start_with_source(config, rt, events, Arc::new(AnisthesiaSource))
    }

    /// Same, with another way to see what players show.
    pub fn start_with_source(
        config: CoreConfig,
        rt: Handle,
        events: EventSink,
        source: Arc<dyn PlaybackSource>,
    ) -> Result<Arc<Self>, String> {
        let core = Self::open(config, rt, events, source)?;
        core.spawn_background();
        Ok(core)
    }

    /// Everything but the loops, the network and the sign-in listener.
    fn open(
        config: CoreConfig,
        rt: Handle,
        events: EventSink,
        source: Arc<dyn PlaybackSource>,
    ) -> Result<Arc<Self>, String> {
        let CoreConfig { data_dir, log_dir } = config;
        let db = Arc::new(Database::open(&data_dir.join(DB_FILE)).map_err(|e| e.to_string())?);
        // Snapshot the settings as they were at startup (a known-good restore point)
        if let Err(e) = db.backup_settings_if_changed(None) {
            log::warn!(target: "settings", "startup backup failed: {}", e);
        }
        // A newer anime-relations downloaded on a previous run, before anything parses filenames
        updates::load_cached_relations(&data_dir);

        let sink = events.clone();
        db.scan_progress
            .set_emitter(Box::new(move |progress| sink(CoreEvent::ScanProgress(progress.clone()))));
        let (on_change, on_status) = (events.clone(), events.clone());
        let monitor = LibraryMonitorHandle::start(
            db.clone(),
            move |summary| on_change(CoreEvent::LibraryChanged(summary)),
            move |status| on_status(CoreEvent::LibraryStatusChanged(status)),
        );

        let trackers = Arc::new(TrackerRegistry::new());
        // The sync service mirrors progress changes into the live playback session
        let session = Arc::new(Mutex::new(None));
        let sync = Arc::new(TrackerSyncService::new(
            db.clone(),
            trackers.clone(),
            events.clone(),
            session.clone(),
        ));
        Ok(Arc::new(Self {
            torrents: Arc::new(TorrentCache::new(data_dir.join("torrents"))),
            db,
            trackers,
            monitor,
            sync,
            discord: DiscordPresence::start(),
            playback: playback::Playback::new(source, session),
            sign_in_listening: AtomicBool::new(false),
            events,
            rt,
            data_dir,
            log_dir,
        }))
    }

    fn spawn_background(self: &Arc<Self>) {
        // `tokio::spawn` in the loops needs it on this thread
        let _runtime = self.rt.enter();
        self.listen_for_sign_in();
        self.spawn_playback_loop();
        torrents::spawn_refresh_loop(self.db.clone(), self.torrents.clone(), self.events.clone());
        // A mount such as rclone reports no change made on its server: finished remote downloads and a
        // periodic rescan of the network folders find those files instead
        let (db, monitor) = (self.db.clone(), self.monitor.clone());
        torrents::spawn_finished_watch(
            db.clone(),
            Arc::new(move |paths: Vec<PathBuf>| monitor.paths_appeared(&db, &paths).unwrap_or(0)),
        );
        library::spawn_network_rescan_loop(self.db.clone(), self.monitor.clone());

        // Startup two-way sync. Without a token `pull` returns early (before sending any event), so a
        // signed-out user sees no failure
        let sync = self.sync.clone();
        self.rt.spawn(async move {
            let _ = sync.pull("startup").await;
            // An AniList history import the app was closed during (or a dropped connection paused)
            sync.resume_history_import_if_interrupted().await;
        });
        let core = self.clone();
        self.rt.spawn(async move {
            let settings = core.blocking(|db| db.get_settings()).await.unwrap_or_default();
            if !settings.check_updates_on_startup {
                return;
            }
            if let Err(e) = core.update_relations().await {
                log::warn!(target: "relations", "startup update check failed: {}", e);
            }
        });
    }

    /// The tokio runtime the engine runs on.
    pub fn runtime(&self) -> &Handle {
        &self.rt
    }

    /// Runs database, disk or window work off the async threads.
    pub async fn blocking<T, F>(&self, work: F) -> Result<T, String>
    where
        T: Send + 'static,
        F: FnOnce(&Database) -> Result<T, String> + Send + 'static,
    {
        let db = self.db.clone();
        self.rt
            .spawn_blocking(move || work(&db))
            .await
            .map_err(|e| e.to_string())?
    }

    fn emit(&self, event: CoreEvent) {
        (self.events)(event);
    }

    /// The active tracker (the signed-in account's, else the list owner's) and the signed-in account, if any.
    pub async fn tracker_state(&self) -> Result<TrackerState, String> {
        let (tracker_id, account) = self
            .blocking(|db| Ok((db.active_tracker_id()?, db.tracker_account()?)))
            .await?;
        let tracker = self
            .trackers
            .get(&tracker_id)
            .ok_or_else(|| format!("Unknown tracker `{}`", tracker_id))?
            .descriptor();
        Ok(TrackerState {
            tracker,
            account: account.map(|a| a.info()),
        })
    }

    /// Start (or resume) the AniList activity import in the background; progress arrives as
    /// [`CoreEvent::HistoryProgress`].
    pub async fn start_history_import(&self) -> Result<AniListHistoryStatus, String> {
        self.sync.require_feature(TrackerFeature::ActivityHistory).await?;
        self.sync.start_history_import();
        self.sync.history_status().await
    }

    /// Episodes watched (scrobbled or logged manually) in the last 7 days and the 7 days before.
    pub async fn watch_stats(&self) -> Result<WatchStats, String> {
        self.blocking(|db| {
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
    }

    /// List, activity and backlog numbers for the Stats tab (activity covers the last 366 days;
    /// `include_anilist` adds imported AniList-only episodes).
    pub async fn list_stats(&self, include_anilist: bool) -> Result<ListStats, String> {
        self.blocking(move |db| {
            let since = chrono::Utc::now().timestamp() - 366 * 24 * 60 * 60;
            let skip_op_ed = db.get_settings().map(|s| s.skip_op_ed).unwrap_or(false);
            db.list_stats(since, include_anilist, skip_op_ed)
        })
        .await
    }

    /// What the parser and the matcher make of a file name (Settings → Diagnostics).
    pub async fn test_filename(&self, input: String) -> Result<FilenameTestResult, String> {
        self.blocking(move |db| {
            let mut parsed = parse_filename(&input);
            let (matched_anime_id, matched_anime_title, matched_cover_image) =
                match db.match_episode_to_anime(&mut parsed, None) {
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
    }

    /// Where Tora keeps its data (Settings → About).
    pub async fn app_info(&self) -> Result<AppInfo, String> {
        let (data_dir, log_dir) = (self.data_dir.clone(), self.log_dir.clone());
        self.blocking(move |_| {
            let db_path = data_dir.join(DB_FILE);
            let size = |p: PathBuf| std::fs::metadata(p).map(|m| m.len()).unwrap_or(0);
            Ok(AppInfo {
                data_dir: data_dir.to_string_lossy().into_owned(),
                db_path: db_path.to_string_lossy().into_owned(),
                db_size_bytes: size(db_path) + size(data_dir.join(format!("{}-wal", DB_FILE))),
                log_dir: log_dir.to_string_lossy().into_owned(),
            })
        })
        .await
    }

    /// The last lines of the log file, for bug reports.
    pub async fn recent_logs(&self, lines: usize) -> Result<String, String> {
        let dir = self.log_dir.clone();
        self.blocking(move |_| logging::tail(&dir, lines.min(5000))).await
    }

    /// Download `anime-relations.txt` from GitHub and use it at once when newer. Returns its date then.
    pub async fn update_relations(&self) -> Result<Option<String>, String> {
        let updated = updates::update_relations(self.data_dir.clone()).await?;
        if let Some(date) = &updated {
            self.emit(CoreEvent::RelationsUpdated {
                last_modified: date.clone(),
            });
        }
        Ok(updated)
    }
}

/// What the app shows about tracking. Never a token.
#[derive(Debug, Clone, Serialize)]
pub struct TrackerState {
    pub tracker: TrackerDescriptor,
    pub account: Option<AccountInfo>,
}

#[derive(Debug, Clone, Serialize)]
pub struct WatchStats {
    pub episodes_last_week: u32,
    pub minutes_last_week: u32,
    pub episodes_prev_week: u32,
}

#[derive(Debug, Clone, Serialize)]
pub struct FilenameTestResult {
    pub parsed: AnitomyElements,
    pub matched_anime_id: Option<i64>,
    pub matched_anime_title: Option<String>,
    pub matched_cover_image: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct AppInfo {
    pub data_dir: String,
    pub db_path: String,
    /// Database file plus its WAL.
    pub db_size_bytes: u64,
    /// Folder of `tora.log` and its rotated copies.
    pub log_dir: String,
}
