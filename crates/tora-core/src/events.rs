//! What the engine tells the app ([`CoreEvent`]), through the one [`EventSink`] given to
//! [`AppCore::start`](crate::app::AppCore::start).
//!
//! Each event has a name and a JSON payload ([`CoreEvent::name`], [`CoreEvent::payload`]): the contract
//! with the React front-end (`src/app/useAppEvents.ts`).

use crate::db::{AccountInfo, AniListHistoryStatus, AnimeEntry, AppSettings};
use crate::detection::anisthesia::DetectedMediaSession;
use crate::library::progress::ScanProgress;
use crate::library::scanner::{LibraryStatus, ScanSummary};
use crate::sync::{SyncProgress, SyncSummary};
use serde::Serialize;
use serde_json::{json, Value};
use std::sync::Arc;

/// Called on whichever thread the event happened, in order: it must not block.
pub type EventSink = Arc<dyn Fn(CoreEvent) + Send + Sync>;

#[derive(Debug, Clone)]
pub enum CoreEvent {
    /// Files or matches of some entries changed (watcher, rescans, matching after a pull)
    LibraryChanged(ScanSummary),
    /// The running scan's step and counters, at most ~10 a second
    ScanProgress(ScanProgress),
    /// A library folder went offline or came back
    LibraryStatusChanged(LibraryStatus),
    /// A pull started
    SyncStarted { reason: String },
    /// The running pull's step
    SyncProgress(SyncProgress),
    /// A pull finished: what it changed
    ListSynced(SyncSummary),
    SyncFailed { reason: String, message: String },
    /// A push or deletion failed; it stays queued
    SyncError(SyncErrorInfo),
    /// The tracker refused the token
    AuthInvalid { message: String },
    /// Another account's data is now the active one
    AccountSwitched(AccountSwitch),
    /// A push succeeded: the entry as stored now
    EntrySynced(Box<AnimeEntry>),
    /// A sign-in finished, or a stored account was switched to
    AuthUpdated(AccountInfo),
    /// The engine changed the settings itself (never sent for a save the app asked for)
    SettingsChanged(Box<AppSettings>),
    /// The playback session changed visibly: a file started, stopped, got matched, counts down, was
    /// updated. Not sent for changes the app made itself (dismiss, link, update): those calls return it
    PlaybackChanged(Option<Box<DetectedMediaSession>>),
    /// An update held until the player closed was applied (the session is already gone)
    PlaybackScrobbled(Box<DetectedMediaSession>),
    /// The line to show outside the window, e.g. in the tray ("Watching Frieren · Ep 5")
    NowPlayingLabel(Option<String>),
    TorrentFeedsRefreshed { at: i64 },
    TorrentsAutoDownloaded(AutoDownload),
    /// A newer anime-relations file was installed
    RelationsUpdated { last_modified: String },
    /// AniList activity import: state and counts
    HistoryProgress(AniListHistoryStatus),
    /// A refresh stored new AniList activity
    HistoryUpdated { added: usize },
}

#[derive(Debug, Clone, Serialize)]
pub struct SyncErrorInfo {
    pub anime_id: Option<i64>,
    pub media_id: Option<i64>,
    pub title: String,
    /// `TrackerError::kind`
    pub kind: &'static str,
    pub message: String,
    pub operation: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct AccountSwitch {
    pub previous_tracker: Option<String>,
    pub previous_user_id: Option<i64>,
    pub tracker: String,
    pub user_id: i64,
    pub username: String,
    /// Its database was just created: the first pull imports the list
    pub new_account: bool,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct AutoDownload {
    pub count: usize,
    pub failed: Vec<String>,
    pub titles: Vec<String>,
    pub bound_anime_ids: Vec<i64>,
}

impl CoreEvent {
    pub fn name(&self) -> &'static str {
        match self {
            Self::LibraryChanged(_) => "library-changed",
            Self::ScanProgress(_) => "library-scan-progress",
            Self::LibraryStatusChanged(_) => "library-status-changed",
            Self::SyncStarted { .. } => "tracker-sync-started",
            Self::SyncProgress(_) => "tracker-sync-progress",
            Self::ListSynced(_) => "tracker-list-synced",
            Self::SyncFailed { .. } => "tracker-sync-failed",
            Self::SyncError(_) => "tracker-sync-error",
            Self::AuthInvalid { .. } => "tracker-auth-invalid",
            Self::AccountSwitched(_) => "tracker-account-switched",
            Self::EntrySynced(_) => "tracker-entry-synced",
            Self::AuthUpdated(_) => "tracker-auth-updated",
            Self::SettingsChanged(_) => "settings-changed",
            Self::PlaybackChanged(_) => "playback-changed",
            Self::PlaybackScrobbled(_) => "playback-scrobbled",
            Self::NowPlayingLabel(_) => "now-playing-label",
            Self::TorrentFeedsRefreshed { .. } => "torrent-feeds-refreshed",
            Self::TorrentsAutoDownloaded(_) => "torrent-auto-downloaded",
            Self::RelationsUpdated { .. } => "relations-updated",
            Self::HistoryProgress(_) => "anilist-history-progress",
            Self::HistoryUpdated { .. } => "anilist-history-updated",
        }
    }

    pub fn payload(&self) -> Value {
        fn to_json(value: impl Serialize) -> Value {
            serde_json::to_value(value).unwrap_or(Value::Null)
        }
        match self {
            Self::LibraryChanged(summary) => to_json(summary),
            Self::ScanProgress(progress) => to_json(progress),
            Self::LibraryStatusChanged(status) => to_json(status),
            Self::SyncStarted { reason } => json!({ "reason": reason }),
            Self::SyncProgress(progress) => to_json(progress),
            Self::ListSynced(summary) => to_json(summary),
            Self::SyncFailed { reason, message } => json!({ "reason": reason, "message": message }),
            Self::SyncError(info) => to_json(info),
            Self::AuthInvalid { message } => json!({ "message": message }),
            Self::AccountSwitched(switch) => to_json(switch),
            Self::EntrySynced(entry) => json!({ "entry": entry }),
            Self::AuthUpdated(account) => to_json(account),
            Self::SettingsChanged(settings) => to_json(settings),
            Self::PlaybackChanged(session) => to_json(session),
            Self::PlaybackScrobbled(session) => to_json(session),
            Self::NowPlayingLabel(label) => to_json(label),
            Self::TorrentFeedsRefreshed { at } => json!({ "at": at }),
            Self::TorrentsAutoDownloaded(result) => to_json(result),
            Self::RelationsUpdated { last_modified } => json!({ "last_modified": last_modified }),
            Self::HistoryProgress(status) => to_json(status),
            Self::HistoryUpdated { added } => json!({ "added": added }),
        }
    }
}
