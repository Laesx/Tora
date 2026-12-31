//! Unified tracker sync service.
//!
//! `TrackerSyncService` is the single owner of user-list state changes:
//! validation and status/date derivation ([`normalize_change`]), local SQLite writes, keeping the active
//! playback session in sync, pushing to the active tracker (save + delete through tombstones), pulling the
//! remote list with newest-wins conflict resolution, retries and error reporting via events. The active
//! tracker is the signed-in account's, else the list owner's (`Database::active_tracker_id`); the token
//! comes from the stored account (`Database::tracker_account`), never from the settings.
//!
//! Events emitted (names are a frontend contract):
//! - `tracker-sync-started`  `{ reason }`
//! - `tracker-list-synced`   [`SyncSummary`]
//! - `tracker-sync-failed`   `{ reason, message }`
//! - `tracker-sync-error`    `{ anime_id, media_id, title, kind, message, operation: "save" | "delete" }`
//! - `tracker-auth-invalid`  `{ message }`
//! - `tracker-entry-synced`  `{ entry }`
//! - `library-changed`       `ScanSummary` (after a pull, when background matching bound new local files)
//! - `tracker-account-switched` `{ previous_tracker, previous_user_id, tracker, user_id, username,
//!   new_account }`
//! - `anilist-history-progress` / `anilist-history-updated` (see [`history`])
//!
//! Edits and deletes are always queued (`sync_pending` / tombstones), signed in or not; they are only sent
//! while signed in, so changes made while signed out reach the tracker on the owner's next sign-in. Without
//! an account `pull` fails with "Not signed in". The local list belongs to one account
//! (`Database::list_owner`): a different account signing in switches to that account's own database, and
//! the previous one stays on this computer as it was ([`TrackerSyncService::sign_in`]).

use crate::db::{
    AccountInfo, AnimeEntry, BatchAnimeUpdatePatch, CustomListChange, CustomListsState, Database, ListOwner,
    TrackerAccount,
};
use crate::detection::anisthesia::DetectedMediaSession;
use crate::events::{AccountSwitch, CoreEvent, EventSink, SyncErrorInfo};
use crate::library::scanner::ScanSummary;
use crate::trackers::{
    AccessTokens, AiringScheduleItem, SeasonalAnime, Tracker, TrackerEntryUpdate, TrackerError, TrackerFeature,
    TrackerRegistry, TrackerUserProfile, MEDIA_DETAILS_CHUNK,
};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub use crate::db::ResolvedState;

mod details;
pub use details::{AnimePageData, AnimePageRequest};
mod saga;
pub use saga::{
    build_saga, link_kind, SagaColumn, SagaEdge, SagaGraph, SagaLine, SagaLineLink, SagaLinkKind, SagaNode, SagaRequest,
};
mod history;
mod progress;
use progress::PullProgress;
pub use progress::{SyncProgress, SyncStep};

const MAX_RETRY_AFTER_SECS: u64 = 90;

pub const STATUS_CURRENT: &str = "CURRENT";
pub const STATUS_PLANNING: &str = "PLANNING";
pub const STATUS_COMPLETED: &str = "COMPLETED";
pub const STATUS_DROPPED: &str = "DROPPED";
pub const STATUS_PAUSED: &str = "PAUSED";
pub const STATUS_REPEATING: &str = "REPEATING";
pub const VALID_STATUSES: [&str; 6] = [
    STATUS_CURRENT,
    STATUS_PLANNING,
    STATUS_COMPLETED,
    STATUS_DROPPED,
    STATUS_PAUSED,
    STATUS_REPEATING,
];

// ---------------------------------------------------------------------------------------------
// Rate limiter
// ---------------------------------------------------------------------------------------------

/// Serializes one tracker's requests with a minimum spacing and waits out one `RateLimited` response.
pub struct RateLimiter {
    /// The tracker's name, for the log
    name: String,
    min_interval: Duration,
    last_request: tokio::sync::Mutex<Option<Instant>>,
    /// Told when a wait the tracker asked for starts (unix ms it ends) and when it is over
    on_wait: Option<Box<dyn Fn(Option<i64>) + Send + Sync>>,
}

impl RateLimiter {
    pub fn new(name: impl Into<String>, min_interval: Duration) -> Self {
        Self {
            name: name.into(),
            min_interval,
            last_request: tokio::sync::Mutex::new(None),
            on_wait: None,
        }
    }

    fn with_wait_notice(mut self, on_wait: impl Fn(Option<i64>) + Send + Sync + 'static) -> Self {
        self.on_wait = Some(Box::new(on_wait));
        self
    }

    fn notify_wait(&self, until_ms: Option<i64>) {
        if let Some(on_wait) = &self.on_wait {
            on_wait(until_ms);
        }
    }

    async fn wait_turn(&self) {
        let mut last = self.last_request.lock().await;
        if let Some(prev) = *last {
            let elapsed = prev.elapsed();
            if elapsed < self.min_interval {
                tokio::time::sleep(self.min_interval - elapsed).await;
            }
        }
        *last = Some(Instant::now());
    }

    /// Run `op` after waiting for our turn. On `RateLimited`, sleep `retry_after_secs` (capped at 90s)
    /// and retry exactly once.
    pub async fn run<T, F, Fut>(&self, mut op: F) -> Result<T, TrackerError>
    where
        F: FnMut() -> Fut,
        Fut: Future<Output = Result<T, TrackerError>>,
    {
        self.wait_turn().await;
        match op().await {
            Err(TrackerError::RateLimited { retry_after_secs }) => {
                let wait = retry_after_secs.clamp(1, MAX_RETRY_AFTER_SECS);
                log::warn!(target: "sync", "{} rate limited, retrying in {}s", self.name, wait);
                self.notify_wait(Some(chrono::Utc::now().timestamp_millis() + wait as i64 * 1000));
                tokio::time::sleep(Duration::from_secs(wait)).await;
                self.wait_turn().await;
                self.notify_wait(None);
                op().await
            }
            other => other,
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Change model + pure normalization
// ---------------------------------------------------------------------------------------------

/// Where a user-state change came from. Scrobble/Step always get status derivation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum ChangeSource {
    #[default]
    Manual,
    Step,
    Batch,
    Add,
    Scrobble,
    /// Undo: the state is written exactly as given, nothing is derived from it.
    Restore,
}

/// A requested change to one entry's user state. `None` fields are left unchanged.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct UserStateChange {
    pub anime_id: i64,
    pub status: Option<String>,
    /// Absolute progress (wins over `progress_delta`).
    pub progress: Option<u32>,
    pub progress_delta: Option<i32>,
    /// Set progress to the episode total (when known).
    pub mark_completed_progress: bool,
    /// 0..=100.
    pub score: Option<f64>,
    pub repeats: Option<u32>,
    pub notes: Option<String>,
    /// Append `notes` on a new line instead of replacing.
    pub notes_mode_append: bool,
    /// `Some("")` clears, `Some("YYYY-MM-DD")` sets.
    pub started_at: Option<String>,
    /// `Some("")` clears, `Some("YYYY-MM-DD")` sets.
    pub completed_at: Option<String>,
    /// `Some(None)` clears, `Some(Some(path))` sets.
    pub custom_folder: Option<Option<String>>,
    /// Replaces the synonym list.
    pub synonyms: Option<Vec<String>>,
    pub source: ChangeSource,
}

impl UserStateChange {
    pub fn new(anime_id: i64, source: ChangeSource) -> Self {
        Self {
            anime_id,
            source,
            ..Default::default()
        }
    }

    /// Puts an entry back to how it was: every user field, its folder and its own aliases.
    pub fn restore(before: &AnimeEntry) -> Self {
        Self {
            status: Some(before.user_status.clone()),
            progress: Some(before.user_progress),
            score: Some(before.user_score),
            repeats: Some(before.user_repeats),
            notes: Some(before.user_notes.clone()),
            started_at: Some(before.user_started_at.clone().unwrap_or_default()),
            completed_at: Some(before.user_completed_at.clone().unwrap_or_default()),
            custom_folder: Some(before.custom_folder.clone()),
            synonyms: Some(before.custom_synonyms.clone()),
            ..Self::new(before.id, ChangeSource::Restore)
        }
    }

    /// One entry's slice of a batch patch.
    pub fn from_batch_patch(patch: &BatchAnimeUpdatePatch, anime_id: i64) -> Self {
        Self {
            anime_id,
            status: patch.user_status.clone(),
            progress: patch.user_progress,
            progress_delta: patch.progress_delta,
            mark_completed_progress: patch.mark_completed_progress == Some(true),
            score: patch.user_score,
            repeats: patch.user_repeats,
            notes: patch.user_notes.clone(),
            notes_mode_append: patch.notes_mode.as_deref() == Some("append"),
            started_at: patch.user_started_at.clone(),
            completed_at: patch.user_completed_at.clone(),
            custom_folder: None,
            synonyms: None,
            source: ChangeSource::Batch,
        }
    }
}

fn is_valid_date(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() == 10
        && b[4] == b'-'
        && b[7] == b'-'
        && chrono::NaiveDate::parse_from_str(s, "%Y-%m-%d").is_ok()
}

/// `None` = not provided, `Some(None)` = clear, `Some(Some(d))` = set.
fn parse_date_change(value: Option<&str>, field: &str) -> Result<Option<Option<String>>, String> {
    match value {
        None => Ok(None),
        Some(raw) => {
            let t = raw.trim();
            if t.is_empty() {
                Ok(Some(None))
            } else if is_valid_date(t) {
                Ok(Some(Some(t.to_string())))
            } else {
                Err(format!(
                    "Invalid {} date '{}': expected YYYY-MM-DD",
                    field, raw
                ))
            }
        }
    }
}

fn clean_opt(value: Option<&str>) -> Option<String> {
    value
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.to_string())
}

/// Validate a change and resolve the final user state. PURE (no I/O); `today` is `YYYY-MM-DD`.
///
/// Rules:
/// - status must be one of [`VALID_STATUSES`];
/// - progress = explicit or current + delta, clamped to `[0, episodes]` when the total is known;
///   `mark_completed_progress` sets it to the total; score is clamped to `0..=100`;
/// - a Manual/Batch status change that leaves progress alone moves it too: entering REPEATING → 0,
///   entering COMPLETED → the total (when known);
/// - dates must be `YYYY-MM-DD` (empty clears);
/// - when progress changes and the caller did not explicitly change the status (always for Scrobble/Step):
///   reaching the total → COMPLETED, else PLANNING with progress ≥ 1 → CURRENT;
/// - REPEATING → COMPLETED increments repeats (unless the caller changed repeats explicitly);
/// - an explicit date (one that differs from the stored value) always wins; otherwise the first watched
///   episode (0 → ≥1) sets an empty `started_at` to today, and entering COMPLETED sets an empty `completed_at` to
///   today (and an empty `started_at` to today too);
/// - a Restore change (undo) derives nothing.
pub fn normalize_change(
    current: &AnimeEntry,
    change: &UserStateChange,
    today: &str,
) -> Result<ResolvedState, String> {
    let requested_status = match &change.status {
        Some(s) => {
            let up = s.trim().to_ascii_uppercase();
            if !VALID_STATUSES.contains(&up.as_str()) {
                return Err(format!(
                    "Invalid list status '{}' (expected one of {})",
                    s,
                    VALID_STATUSES.join(", ")
                ));
            }
            Some(up)
        }
        None => None,
    };
    let started_req = parse_date_change(change.started_at.as_deref(), "start")?;
    let completed_req = parse_date_change(change.completed_at.as_deref(), "completion")?;
    if let Some(score) = change.score {
        if !score.is_finite() {
            return Err("Score must be a finite number".into());
        }
    }

    // Progress
    let total = current.episodes.filter(|&e| e > 0);
    let old_progress = current.user_progress;
    let mut progress: i64 = old_progress as i64;
    if let Some(p) = change.progress {
        progress = p as i64;
    } else if let Some(delta) = change.progress_delta {
        progress = old_progress as i64 + delta as i64;
    }
    if change.mark_completed_progress {
        if let Some(t) = total {
            progress = t as i64;
        }
    }
    // The modal always re-sends the old progress, so that counts as leaving it alone
    let progress_untouched =
        change.progress.map_or(true, |p| p == old_progress) && change.progress_delta.is_none();
    if progress_untouched && matches!(change.source, ChangeSource::Manual | ChangeSource::Batch) {
        match requested_status.as_deref() {
            Some(s) if s == current.user_status => {}
            Some(STATUS_REPEATING) if !change.mark_completed_progress => progress = 0,
            Some(STATUS_COMPLETED) => {
                if let Some(t) = total {
                    progress = t as i64;
                }
            }
            _ => {}
        }
    }
    progress = progress.max(0);
    if let Some(t) = total {
        progress = progress.min(t as i64);
    }
    let progress = progress.min(u32::MAX as i64) as u32;

    // Status
    let prev_status = current.user_status.as_str();
    let derives_always = matches!(change.source, ChangeSource::Scrobble | ChangeSource::Step);
    let restore = change.source == ChangeSource::Restore;
    let status_explicit = !derives_always
        && requested_status
            .as_deref()
            .map_or(false, |s| s != prev_status);
    let mut status = requested_status.unwrap_or_else(|| prev_status.to_string());
    if !status_explicit && !restore && progress != old_progress {
        if total.map_or(false, |t| progress >= t) {
            status = STATUS_COMPLETED.to_string();
        } else if status == STATUS_PLANNING && progress >= 1 {
            status = STATUS_CURRENT.to_string();
        }
    }
    let entering_completed = !restore && status == STATUS_COMPLETED && prev_status != STATUS_COMPLETED;

    // Repeats
    let repeats_explicit = change
        .repeats
        .map_or(false, |r| r != current.user_repeats);
    let mut repeats = change.repeats.unwrap_or(current.user_repeats);
    if entering_completed && prev_status == STATUS_REPEATING && !repeats_explicit {
        repeats = repeats.saturating_add(1);
    }

    // Score / notes
    let score = change.score.unwrap_or(current.user_score).clamp(0.0, 100.0);
    let notes = match &change.notes {
        Some(new_text) if change.notes_mode_append => {
            let trimmed_new = new_text.trim();
            if trimmed_new.is_empty() {
                current.user_notes.clone()
            } else if current.user_notes.trim().is_empty() {
                trimmed_new.to_string()
            } else {
                format!("{}\n{}", current.user_notes.trim(), trimmed_new)
            }
        }
        Some(new_text) => new_text.clone(),
        None => current.user_notes.clone(),
    };

    // Dates
    let cur_started = clean_opt(current.user_started_at.as_deref());
    let cur_completed = clean_opt(current.user_completed_at.as_deref());
    let started_explicit = started_req.as_ref().map_or(false, |v| *v != cur_started);
    let completed_explicit = completed_req.as_ref().map_or(false, |v| *v != cur_completed);
    let mut started_at = match started_req {
        Some(v) if started_explicit => v,
        _ => cur_started,
    };
    let mut completed_at = match completed_req {
        Some(v) if completed_explicit => v,
        _ => cur_completed,
    };
    if !started_explicit && !restore && started_at.is_none() && old_progress == 0 && progress >= 1 {
        started_at = Some(today.to_string());
    }
    if entering_completed {
        if !completed_explicit && completed_at.is_none() {
            completed_at = Some(today.to_string());
        }
        if !started_explicit && started_at.is_none() {
            started_at = Some(today.to_string());
        }
    }

    let custom_folder = match &change.custom_folder {
        Some(v) => {
            let new = clean_opt(v.as_deref());
            // Every save sends the folder back: one whose name ends in a space keeps it
            let unchanged = new.as_deref() == current.custom_folder.as_deref().map(str::trim);
            if unchanged { current.custom_folder.clone() } else { new }
        }
        None => current.custom_folder.clone(),
    };

    Ok(ResolvedState {
        user_status: status,
        user_progress: progress,
        user_score: score,
        user_repeats: repeats,
        user_notes: notes,
        user_started_at: started_at,
        user_completed_at: completed_at,
        custom_folder,
        synonyms: change.synonyms.clone(),
    })
}

/// Local calendar date (`YYYY-MM-DD`) used for automatic start/completion dates.
pub fn today_string() -> String {
    chrono::Local::now().format("%Y-%m-%d").to_string()
}

/// Refresh a token this long before it expires (MyAnimeList tokens last 30 days).
const TOKEN_REFRESH_MARGIN: i64 = 3 * 24 * 3600;

/// The account's token expires within [`TOKEN_REFRESH_MARGIN`] and can be refreshed.
fn needs_refresh(account: &TrackerAccount, now: i64) -> bool {
    account.refresh_token.as_deref().is_some_and(|t| !t.trim().is_empty())
        && account.expires_at.is_some_and(|at| at - now < TOKEN_REFRESH_MARGIN)
}

/// Whether the account `viewer` (the id the tracker resolved for the token) may read and write the local
/// list: it must be the stored account's user (when known) and the list owner (when there is one, on the
/// same tracker).
fn owns_list(account: &TrackerAccount, owner: Option<&ListOwner>, viewer: i64) -> bool {
    account.known_user_id().is_none_or(|id| id == viewer)
        && owner.is_none_or(|o| o.tracker == account.tracker && o.user_id == viewer)
}

/// "anilist user 7" (or "another account" when there is no owner), for ownership errors.
fn owner_text(owner: Option<&ListOwner>) -> String {
    owner
        .map(|o| format!("{} user {}", o.tracker, o.user_id))
        .unwrap_or_else(|| "another account".into())
}

/// Blocking: normalize + write one change. Rematches local episodes if folder/synonyms changed.
/// `sync_pending` only takes effect when a user field actually changed.
pub fn write_local_change(
    db: &Database,
    change: &UserStateChange,
    today: &str,
    sync_pending: bool,
) -> Result<AnimeEntry, String> {
    let current = db.get_anime_entry_by_id(change.anime_id)?;
    let st = normalize_change(&current, change, today)?;
    let (mut entry, needs_rematch) = db.update_anime_user_state(
        change.anime_id,
        &st.user_status,
        st.user_progress,
        st.user_score,
        st.user_repeats,
        &st.user_notes,
        st.custom_folder.clone(),
        st.synonyms.clone(),
        Some(st.user_started_at.clone().unwrap_or_default()),
        Some(st.user_completed_at.clone().unwrap_or_default()),
        sync_pending,
    )?;
    if needs_rematch {
        let _ = db.rematch_all_local_episodes();
        entry = db.get_anime_entry_by_id(change.anime_id)?;
    }
    if logs_manual_history(change.source) {
        db.record_manual_progress(&[(
            current.id,
            current.title_romaji.clone(),
            current.user_progress,
            st.user_progress,
        )])?;
    }
    Ok(entry)
}

/// Manual progress changes are logged to `watch_history` (scrobbles log themselves; adds are not watching).
fn logs_manual_history(source: ChangeSource) -> bool {
    matches!(source, ChangeSource::Manual | ChangeSource::Step | ChangeSource::Batch | ChangeSource::Restore)
}

/// Blocking: normalize every id of a batch patch and write all states in one transaction.
/// Unknown ids are skipped; an invalid patch (bad status/date) rejects the whole batch.
pub fn write_batch_change(
    db: &Database,
    patch: &BatchAnimeUpdatePatch,
    today: &str,
    sync_pending: bool,
) -> Result<Vec<AnimeEntry>, String> {
    let mut states = Vec::with_capacity(patch.anime_ids.len());
    let mut progressed = Vec::new();
    for &id in &patch.anime_ids {
        let Ok(current) = db.get_anime_entry_by_id(id) else {
            continue;
        };
        let change = UserStateChange::from_batch_patch(patch, id);
        let st = normalize_change(&current, &change, today)?;
        if st.user_progress != current.user_progress {
            progressed.push((id, current.title_romaji.clone(), current.user_progress, st.user_progress));
        }
        states.push((id, st));
    }
    if db.write_resolved_states(&states, sync_pending)? {
        let _ = db.rematch_all_local_episodes();
    }
    db.record_manual_progress(&progressed)?;
    Ok(states
        .iter()
        .filter_map(|(id, _)| db.get_anime_entry_by_id(*id).ok())
        .collect())
}

// ---------------------------------------------------------------------------------------------
// Summaries
// ---------------------------------------------------------------------------------------------

/// Result of a pull, sent as the `sync_tracker_list` result and the `tracker-list-synced` payload.
/// It is a delta: the frontend upserts `changed` and drops `removed_ids` instead of reloading the list.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SyncSummary {
    pub added: usize,
    pub updated_from_remote: usize,
    pub kept_local: usize,
    pub deleted: usize,
    pub pushed: usize,
    pub push_failed: usize,
    pub remote_deleted: usize,
    pub deletion_skipped_reason: Option<String>,
    /// Entries inserted or whose stored row changed in this sync (full rows incl. local episodes).
    pub changed: Vec<AnimeEntry>,
    /// Local entry ids deleted because they are missing on the tracker.
    pub removed_ids: Vec<i64>,
    /// Custom list names or memberships changed; the frontend refetches `get_custom_lists`.
    pub custom_lists_changed: bool,
    /// The owner's score format after this pull (`Database::score_format`).
    pub score_format: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct SyncStatus {
    pub in_progress: bool,
    pub last_synced_at: Option<i64>,
    pub pending_count: usize,
    pub pending_deletions: usize,
    /// What the running pull is doing
    pub progress: Option<SyncProgress>,
}

/// Result of [`TrackerSyncService::sign_in`].
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SignInOutcome {
    /// A different account than the list owner signed in (another user, or another tracker): its database
    /// is now the account database; the previous account's stays as it was, unsent changes included.
    pub account_switched: bool,
    pub previous_owner: Option<ListOwner>,
    /// The account had no database yet (its list is imported by the next pull).
    pub new_account: bool,
    /// The account now signed in.
    pub account: Option<AccountInfo>,
}

/// Result of [`TrackerSyncService::sign_out`], returned by the `sign_out_tracker` command.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SignOutOutcome {
    pub pushed: usize,
    pub deleted: usize,
    /// Changes still queued after the final flush; they are sent when the same account signs in again.
    pub unsent: usize,
}

#[derive(Debug, Default)]
struct FlushOutcome {
    succeeded: usize,
    failed: usize,
    /// Set when the token was rejected; flushing stops at the first such error.
    auth_error: Option<TrackerError>,
}

struct PullFailure {
    error: TrackerError,
    /// `tracker-auth-invalid` was already emitted (from a per-entry error).
    auth_reported: bool,
}

struct InProgressGuard<'a>(&'a AtomicBool, &'a PullProgress);

impl Drop for InProgressGuard<'_> {
    fn drop(&mut self) {
        self.1.end();
        self.0.store(false, Ordering::SeqCst);
    }
}

// ---------------------------------------------------------------------------------------------
// Service
// ---------------------------------------------------------------------------------------------

/// A custom-list change sent to the tracker immediately (see `TrackerSyncService::edit_custom_lists`).
enum ListEdit {
    Create(String),
    Delete(String),
    Rename { old: String, new: String },
}

/// Membership edits wait this long for more before they are pushed, so a burst (a move between lists,
/// a few toggles) becomes one save per entry.
const CUSTOM_LIST_PUSH_DELAY: Duration = Duration::from_millis(1500);

pub struct TrackerSyncService {
    db: Arc<Database>,
    trackers: Arc<TrackerRegistry>,
    emit: EventSink,
    active_session: Arc<Mutex<Option<DetectedMediaSession>>>,
    /// Serializes everything that talks to the tracker (pushes, deletion flushes, pulls).
    op_lock: tokio::sync::Mutex<()>,
    /// One rate limiter per tracker id, made on first use from [`Tracker::min_request_interval`]
    limiters: Mutex<HashMap<String, Arc<RateLimiter>>>,
    /// Tests: every limiter uses this spacing instead
    min_interval_override: Option<Duration>,
    in_progress: AtomicBool,
    pull_progress: Arc<PullProgress>,
    last_synced_at: Mutex<Option<i64>>,
    /// An AniList history import or refresh is running (one at a time).
    history_running: AtomicBool,
    /// Asks the running import to stop after its current page.
    history_pause: AtomicBool,
    history_page_interval: Duration,
    /// Multiplies the import's retry waits (0 in tests).
    history_retry_scale: u64,
    /// Followed users' entries per media: `(fetched, token, page)` (`details::following_entries`).
    following_cache: Mutex<HashMap<i64, (Instant, String, crate::trackers::FollowingPage)>>,
    /// Serializes anime page reads, so a repeated call is served by the first one's stored results.
    page_lock: tokio::sync::Mutex<()>,
    /// Serializes saga walks, so a repeated call reads the rows the first one stored.
    saga_lock: tokio::sync::Mutex<()>,
    /// One token refresh at a time: refresh tokens rotate, so a second refresh with the old one would fail.
    token_refresh_lock: tokio::sync::Mutex<()>,
    custom_list_push_delay: Duration,
    /// Latest membership edit per entry: a delayed push that isn't the latest leaves it to that one.
    custom_list_edits: Mutex<HashMap<i64, u64>>,
    custom_list_edit_seq: AtomicU64,
}

impl TrackerSyncService {
    pub fn new(
        db: Arc<Database>,
        trackers: Arc<TrackerRegistry>,
        emit: EventSink,
        active_session: Arc<Mutex<Option<DetectedMediaSession>>>,
    ) -> Self {
        Self {
            db,
            trackers,
            pull_progress: Arc::new(PullProgress::new(emit.clone())),
            emit,
            active_session,
            op_lock: tokio::sync::Mutex::new(()),
            limiters: Mutex::new(HashMap::new()),
            min_interval_override: None,
            in_progress: AtomicBool::new(false),
            last_synced_at: Mutex::new(None),
            history_running: AtomicBool::new(false),
            history_pause: AtomicBool::new(false),
            history_page_interval: history::HISTORY_PAGE_INTERVAL,
            history_retry_scale: 1,
            following_cache: Mutex::new(HashMap::new()),
            page_lock: tokio::sync::Mutex::new(()),
            saga_lock: tokio::sync::Mutex::new(()),
            token_refresh_lock: tokio::sync::Mutex::new(()),
            custom_list_push_delay: CUSTOM_LIST_PUSH_DELAY,
            custom_list_edits: Mutex::new(HashMap::new()),
            custom_list_edit_seq: AtomicU64::new(0),
        }
    }

    /// Override how long membership edits wait before they are pushed (tests).
    pub fn with_custom_list_push_delay(mut self, delay: Duration) -> Self {
        self.custom_list_push_delay = delay;
        self
    }

    /// Override the AniList history import's page spacing and retry waits (tests).
    pub fn with_history_pacing(mut self, page_interval: Duration, retry_scale: u64) -> Self {
        self.history_page_interval = page_interval;
        self.history_retry_scale = retry_scale;
        self
    }

    /// Override the minimum spacing between tracker requests (tests).
    pub fn with_min_request_interval(mut self, interval: Duration) -> Self {
        self.min_interval_override = Some(interval);
        self
    }

    /// The rate limiter of `tracker`: every request to a tracker goes through its own.
    fn limiter(&self, tracker: &Arc<dyn Tracker>) -> Arc<RateLimiter> {
        let descriptor = tracker.descriptor();
        let mut limiters = self.limiters.lock().unwrap_or_else(|e| e.into_inner());
        limiters
            .entry(descriptor.id)
            .or_insert_with(|| {
                let interval = self.min_interval_override.unwrap_or_else(|| tracker.min_request_interval());
                let progress = self.pull_progress.clone();
                Arc::new(
                    RateLimiter::new(descriptor.name, interval).with_wait_notice(move |until| progress.waiting(until)),
                )
            })
            .clone()
    }

    async fn blocking<T, F>(&self, f: F) -> Result<T, String>
    where
        F: FnOnce(&Database) -> Result<T, String> + Send + 'static,
        T: Send + 'static,
    {
        let db = self.db.clone();
        tokio::task::spawn_blocking(move || f(&db))
            .await
            .map_err(|e| e.to_string())?
    }

    /// [`Self::blocking`] for a write made after waiting on the tracker: refused with
    /// [`ACCOUNT_CHANGED`](crate::db::storage::ACCOUNT_CHANGED) when another account was switched to since
    /// `epoch` ([`Database::account_epoch`], read before the work resolved its tracker or token), so one
    /// account's data never lands in another's database.
    async fn blocking_for<T, F>(&self, epoch: u64, f: F) -> Result<T, String>
    where
        F: FnOnce(&Database) -> Result<T, String> + Send + 'static,
        T: Send + 'static,
    {
        self.blocking(move |db| db.for_account(epoch, f)).await
    }

    /// The signed-in account (`None` when signed out). A token about to expire is refreshed first
    /// ([`TOKEN_REFRESH_MARGIN`]), so every caller gets one that works.
    async fn current_account(&self) -> Result<Option<TrackerAccount>, String> {
        let account = self.blocking(|db| db.tracker_account()).await?;
        match account {
            Some(a) if needs_refresh(&a, chrono::Utc::now().timestamp()) => self.refresh_tokens(a).await,
            other => Ok(other),
        }
    }

    /// Trade the account's refresh token for new tokens and store them. Never fails the caller: when the
    /// tracker refuses, the stored account is returned and the request that uses it reports the sign-in
    /// problem the usual way (`tracker-auth-invalid`).
    async fn refresh_tokens(&self, stale: TrackerAccount) -> Result<Option<TrackerAccount>, String> {
        let _turn = self.token_refresh_lock.lock().await;
        // Another call may have refreshed it (or another account signed in) while this one waited
        let Some(account) = self.blocking(|db| db.tracker_account()).await? else {
            return Ok(None);
        };
        let same = |a: &TrackerAccount, b: &TrackerAccount| a.tracker == b.tracker && a.user_id == b.user_id;
        let now = chrono::Utc::now().timestamp();
        if !same(&account, &stale) || !needs_refresh(&account, now) {
            return Ok(Some(account));
        }
        let (Some(refresh), Ok(tracker)) = (account.refresh_token.clone(), self.tracker_by_id(&account.tracker)) else {
            return Ok(Some(account));
        };
        let name = tracker.descriptor().name;
        match self.limiter(&tracker).run(|| tracker.auth().refresh_tokens(&refresh)).await {
            Ok(tokens) => {
                let mut fresh = account.clone();
                fresh.access_token = tokens.access_token;
                fresh.refresh_token = tokens.refresh_token.or(fresh.refresh_token);
                fresh.expires_at = tokens.expires_at;
                let to_store = fresh.clone();
                // Only over the same account: a sign-in that switched accounts meanwhile keeps its own
                let stored = self
                    .blocking(move |db| match db.tracker_account()? {
                        Some(current) if same(&current, &to_store) => db.set_tracker_account(&to_store).map(|_| true),
                        _ => Ok(false),
                    })
                    .await?;
                if stored {
                    log::info!(target: "sync", "{} token refreshed", name);
                    Ok(Some(fresh))
                } else {
                    self.blocking(|db| db.tracker_account()).await
                }
            }
            Err(e) => {
                log::warn!(target: "sync", "refreshing the {} token failed: {}", name, e);
                Ok(Some(account))
            }
        }
    }

    async fn current_token(&self) -> Result<Option<String>, String> {
        Ok(self
            .current_account()
            .await?
            .map(|a| a.access_token.trim().to_string())
            .filter(|t| !t.is_empty()))
    }

    /// The tracker with this id (an unknown id is an error, never another tracker).
    fn tracker_by_id(&self, id: &str) -> Result<Arc<dyn Tracker>, TrackerError> {
        self.trackers
            .get(id)
            .ok_or_else(|| TrackerError::Api(format!("Unknown tracker `{}`", id)))
    }

    /// The active tracker: the signed-in account's, else the list owner's, else the default.
    async fn tracker(&self) -> Result<Arc<dyn Tracker>, TrackerError> {
        let id = self.blocking(|db| db.active_tracker_id()).await.map_err(TrackerError::Api)?;
        self.tracker_by_id(&id)
    }

    /// `Ok` when the active tracker has `feature`, else its "doesn't support" message.
    pub async fn require_feature(&self, feature: TrackerFeature) -> Result<(), String> {
        let tracker = self.tracker().await.map_err(|e| e.to_string())?;
        tracker.descriptor().require(feature).map_err(|e| e.to_string())
    }

    /// Whether the active tracker has `feature` (false when it can't be resolved).
    pub async fn supports(&self, feature: TrackerFeature) -> bool {
        self.require_feature(feature).await.is_ok()
    }

    /// The profile of `token`'s account on `tracker`, through its rate limiter (sign-in).
    pub async fn fetch_profile(&self, tracker: &str, token: &str) -> Result<TrackerUserProfile, TrackerError> {
        let tracker = self.tracker_by_id(tracker)?;
        self.limiter(&tracker).run(|| tracker.auth().profile(token)).await
    }

    /// Trade a sign-in's authorization code for tokens, through `tracker`'s rate limiter.
    pub async fn exchange_code(&self, tracker: &str, code: &str, verifier: &str) -> Result<AccessTokens, TrackerError> {
        let tracker = self.tracker_by_id(tracker)?;
        self.limiter(&tracker).run(|| tracker.auth().exchange_code(code, verifier)).await
    }

    /// Every registered tracker's descriptor.
    pub fn trackers(&self) -> &TrackerRegistry {
        &self.trackers
    }

    fn emit(&self, event: CoreEvent) {
        (self.emit)(event);
    }

    fn emit_entry_error(
        &self,
        anime_id: Option<i64>,
        media_id: Option<i64>,
        title: &str,
        err: &TrackerError,
        operation: &str,
    ) {
        log::warn!(
            target: "sync",
            "{} of {:?} (anime {:?}, media {:?}) failed: {}",
            operation,
            title,
            anime_id,
            media_id,
            err
        );
        self.emit(CoreEvent::SyncError(SyncErrorInfo {
            anime_id,
            media_id,
            title: title.to_string(),
            kind: err.kind(),
            message: err.to_string(),
            operation: operation.to_string(),
        }));
        if matches!(err, TrackerError::Unauthorized(_)) {
            self.emit(CoreEvent::AuthInvalid { message: err.to_string() });
        }
    }

    /// Mirror updated entries into the active playback session. Locks `active_session` briefly:
    /// callers must NOT hold that lock when calling any service method.
    fn sync_active_session(&self, entries: &[AnimeEntry]) {
        if let Ok(mut guard) = self.active_session.lock() {
            if let Some(session) = guard.as_mut() {
                if let Some(matched) = session.matched_anime_id {
                    if let Some(e) = entries.iter().find(|e| e.id == matched) {
                        session.matched_current_progress = Some(e.user_progress);
                        session.matched_total_episodes = e.episodes;
                    }
                }
            }
        }
    }

    fn unmatch_active_session(&self, deleted_ids: &[i64]) {
        if let Ok(mut guard) = self.active_session.lock() {
            if let Some(session) = guard.as_mut() {
                if session
                    .matched_anime_id
                    .map_or(false, |id| deleted_ids.contains(&id))
                {
                    session.matched_anime_id = None;
                    session.matched_anime_title = None;
                    session.matched_cover_image = None;
                    session.matched_current_progress = None;
                    session.matched_total_episodes = None;
                    let detected_at = session.detected_at_unix;
                    session.restart_countdown(detected_at);
                }
            }
        }
    }

    // ----------------------------------------------------------------- local mutations (push)

    /// Apply one user-state change locally (always queued) and, when signed in, push it to AniList in the
    /// background. Returns the updated entry immediately. Callers must not hold the `active_session` lock.
    pub async fn apply_local_update(
        self: &Arc<Self>,
        change: UserStateChange,
    ) -> Result<AnimeEntry, String> {
        self.apply_local_update_with_history(change, None).await
    }

    /// Like [`apply_local_update`](Self::apply_local_update); on a successful push the given
    /// `watch_history` row is marked as scrobbled (used by the auto-scrobbler).
    pub async fn apply_local_update_with_history(
        self: &Arc<Self>,
        change: UserStateChange,
        history_id: Option<i64>,
    ) -> Result<AnimeEntry, String> {
        let today = today_string();
        let (entry, signed_in) = self
            .blocking(move |db| {
                let signed_in = db.tracker_account()?.is_some();
                let entry = write_local_change(db, &change, &today, true)?;
                Ok((entry, signed_in))
            })
            .await?;

        self.sync_active_session(std::slice::from_ref(&entry));

        if signed_in && entry.sync_pending {
            let this = Arc::clone(self);
            let id = entry.id;
            tokio::spawn(async move {
                this.push_entry_with_history(id, history_id).await;
            });
        }
        Ok(entry)
    }

    /// Apply a batch patch (all ids in one transaction), then push the changed entries sequentially.
    pub async fn apply_batch(
        self: &Arc<Self>,
        patch: BatchAnimeUpdatePatch,
    ) -> Result<Vec<AnimeEntry>, String> {
        let today = today_string();
        let (entries, signed_in) = self
            .blocking(move |db| {
                let signed_in = db.tracker_account()?.is_some();
                let entries = write_batch_change(db, &patch, &today, true)?;
                Ok((entries, signed_in))
            })
            .await?;

        self.sync_active_session(&entries);

        if signed_in {
            let ids: Vec<i64> = entries
                .iter()
                .filter(|e| e.sync_pending)
                .map(|e| e.id)
                .collect();
            if !ids.is_empty() {
                let this = Arc::clone(self);
                tokio::spawn(async move {
                    for id in ids {
                        this.push_entry(id).await;
                    }
                });
            }
        }
        Ok(entries)
    }

    /// Add entries to / remove them from custom lists, or toggle "hidden from status lists". Changed entries
    /// are queued like any edit (`sync_pending` + a dirty membership row, written now) and pushed in the
    /// background when signed in, once no further edit of the entry came for `CUSTOM_LIST_PUSH_DELAY`.
    /// Returns the full custom-list state.
    pub async fn set_custom_lists(
        self: &Arc<Self>,
        change: CustomListChange,
    ) -> Result<CustomListsState, String> {
        self.require_feature(TrackerFeature::CustomLists).await?;
        let now = chrono::Utc::now().timestamp();
        let (state, ids, signed_in) = self
            .blocking(move |db| {
                let signed_in = db.tracker_account()?.is_some();
                let ids = db.apply_custom_list_change(&change, now)?;
                Ok((db.get_custom_lists()?, ids, signed_in))
            })
            .await?;

        if signed_in && !ids.is_empty() {
            let seq = self.custom_list_edit_seq.fetch_add(1, Ordering::Relaxed) + 1;
            {
                let mut latest = self.custom_list_edits.lock().unwrap();
                for &id in &ids {
                    latest.insert(id, seq);
                }
            }
            let this = Arc::clone(self);
            tokio::spawn(async move {
                tokio::time::sleep(this.custom_list_push_delay).await;
                // Entries edited again since are pushed by that edit's task
                let mine: Vec<i64> = {
                    let mut latest = this.custom_list_edits.lock().unwrap();
                    ids.into_iter()
                        .filter(|id| {
                            let is_latest = latest.get(id) == Some(&seq);
                            if is_latest {
                                latest.remove(id);
                            }
                            is_latest
                        })
                        .collect()
                };
                for id in mine {
                    this.push_entry(id).await;
                }
            });
        }
        Ok(state)
    }

    /// Create a custom list on AniList right away (signed in only; never queued) and store the
    /// tracker's resulting list names. Returns the full custom-list state.
    pub async fn create_custom_list(&self, name: String) -> Result<CustomListsState, String> {
        let name = name.trim().to_string();
        if name.is_empty() {
            return Err("List name can't be empty".into());
        }
        self.edit_custom_lists(ListEdit::Create(name)).await
    }

    /// Delete a custom list on AniList right away (signed in only; never queued). Its entries stay
    /// on the list; their membership in it is dropped locally too. Returns the full custom-list state.
    pub async fn delete_custom_list(&self, name: String) -> Result<CustomListsState, String> {
        self.edit_custom_lists(ListEdit::Delete(name)).await
    }

    /// Rename a custom list on AniList right away (signed in only; never queued). AniList keeps its
    /// entries, and so do the local memberships (unsent edits included). Returns the full custom-list state.
    pub async fn rename_custom_list(&self, old: String, new: String) -> Result<CustomListsState, String> {
        let new = new.trim().to_string();
        if new.is_empty() {
            return Err("List name can't be empty".into());
        }
        self.edit_custom_lists(ListEdit::Rename { old, new }).await
    }

    /// Shared create / delete / rename flow: validate against the local names, require a signed-in token whose
    /// account owns the local list (same guard as pulls), call the tracker through the rate limiter and
    /// store its resulting names.
    async fn edit_custom_lists(&self, edit: ListEdit) -> Result<CustomListsState, String> {
        let _op = self.op_lock.lock().await;
        let (account, owner, local) = self
            .blocking(|db| Ok((db.tracker_account()?, db.list_owner()?, db.get_custom_lists()?.names)))
            .await?;
        match &edit {
            ListEdit::Create(name) if local.iter().any(|n| n.trim().eq_ignore_ascii_case(name)) => {
                return Err(format!("A list named \"{}\" already exists", name));
            }
            ListEdit::Delete(name) | ListEdit::Rename { old: name, .. } if !local.contains(name) => {
                return Err(format!("There is no list named \"{}\"", name));
            }
            ListEdit::Rename { old, new } if new == old => return self.blocking(|db| db.get_custom_lists()).await,
            ListEdit::Rename { old, new }
                if local.iter().any(|n| n != old && n.trim().eq_ignore_ascii_case(new)) =>
            {
                return Err(format!("A list named \"{}\" already exists", new));
            }
            _ => {}
        }
        let Some(account) = account.filter(|a| !a.access_token.trim().is_empty()) else {
            return Err("Sign in to edit custom lists".into());
        };
        let token = account.access_token.trim().to_string();
        let tracker = self.tracker_by_id(&account.tracker)?;
        let viewer = self.limiter(&tracker).run(|| tracker.auth().viewer_id(&token)).await?;
        if !owns_list(&account, owner.as_ref(), viewer) {
            return Err(format!(
                "The signed-in {} account doesn't own this list; sign in again",
                tracker.descriptor().name
            ));
        }
        let extras = tracker.extras();
        let names = match self
            .limiter(&tracker)
            .run(|| match &edit {
                ListEdit::Create(name) => extras.create_custom_list(&token, name),
                ListEdit::Delete(name) => extras.delete_custom_list(&token, name),
                ListEdit::Rename { old, new } => extras.rename_custom_list(&token, old, new),
            })
            .await
        {
            Ok(names) => names,
            Err(e) => {
                if matches!(e, TrackerError::Unauthorized(_)) {
                    self.emit(CoreEvent::AuthInvalid { message: e.to_string() });
                }
                return Err(e.to_string());
            }
        };
        self.blocking(move |db| {
            match &edit {
                ListEdit::Rename { old, new } => db.rename_custom_list(old, new, &names)?,
                _ => db.set_custom_list_names(&names)?,
            }
            db.get_custom_lists()
        })
        .await
    }

    /// Add an anime (e.g. from Seasons). Its `id` is the active tracker's own id (AniList's, MyAnimeList's).
    /// If it is already in the list, its user state is kept and only metadata is refreshed (no push).
    /// Otherwise it is inserted with normalized status/dates and pushed. Returns the stored entry.
    pub async fn add_entry(self: &Arc<Self>, entry: AnimeEntry) -> Result<AnimeEntry, String> {
        let media_id = entry.id;
        if media_id <= 0 {
            return Err("Cannot add an anime without a tracker id".to_string());
        }
        let today = today_string();
        let (stored, push_id) = self
            .blocking(move |db| {
                let signed_in = db.tracker_account()?.is_some();
                let mut entry = entry;
                let push_id = if let Some(existing_id) = db.find_entry_id_by_anilist_id(media_id)? {
                    entry.id = existing_id;
                    db.refresh_entry_metadata(&entry)?;
                    None
                } else {
                    entry.id = media_id;
                    let mut base = entry.clone();
                    base.user_status = STATUS_PLANNING.into();
                    base.user_progress = 0;
                    base.user_score = 0.0;
                    base.user_repeats = 0;
                    base.user_notes = String::new();
                    base.user_started_at = None;
                    base.user_completed_at = None;
                    let change = UserStateChange {
                        anime_id: media_id,
                        status: Some(entry.user_status.clone()),
                        progress: Some(entry.user_progress),
                        score: Some(entry.user_score),
                        repeats: Some(entry.user_repeats),
                        notes: Some(entry.user_notes.clone()),
                        started_at: entry.user_started_at.clone(),
                        completed_at: entry.user_completed_at.clone(),
                        source: ChangeSource::Add,
                        ..Default::default()
                    };
                    let st = normalize_change(&base, &change, &today)?;
                    entry.user_status = st.user_status;
                    entry.user_progress = st.user_progress;
                    entry.user_score = st.user_score;
                    entry.user_repeats = st.user_repeats;
                    entry.user_notes = st.user_notes;
                    entry.user_started_at = st.user_started_at;
                    entry.user_completed_at = st.user_completed_at;
                    entry.updated_at = chrono::Utc::now().timestamp();
                    entry.sync_pending = true;
                    db.upsert_anime_entry(&entry)?;
                    if signed_in {
                        Some(media_id)
                    } else {
                        None
                    }
                };
                let id = entry.id;
                let _ = db.match_unmatched_episodes_for_anime(id);
                Ok((db.get_anime_entry_by_id(id)?, push_id))
            })
            .await?;

        if let Some(id) = push_id {
            let this = Arc::clone(self);
            tokio::spawn(async move {
                this.push_entry(id).await;
            });
        }
        Ok(stored)
    }

    /// Undo: puts entries back to an earlier state, deleted ones included (local right away, queued and pushed
    /// like any edit). Returns the stored entries.
    pub async fn restore_entries(self: &Arc<Self>, before: Vec<AnimeEntry>) -> Result<Vec<AnimeEntry>, String> {
        let today = today_string();
        let (entries, signed_in) = self
            .blocking(move |db| {
                let signed_in = db.tracker_account()?.is_some();
                let mut entries = Vec::with_capacity(before.len());
                for old in before {
                    if db.get_anime_entry_by_id(old.id).is_ok() {
                        entries.push(write_local_change(db, &UserStateChange::restore(&old), &today, true)?);
                        continue;
                    }
                    let mut entry = old;
                    entry.updated_at = chrono::Utc::now().timestamp();
                    entry.sync_pending = true;
                    db.upsert_anime_entry(&entry)?;
                    // Its queued deletion must not go out after the save below
                    db.remove_pending_deletion(entry.id)?;
                    let _ = db.match_unmatched_episodes_for_anime(entry.id);
                    entries.push(db.get_anime_entry_by_id(entry.id)?);
                }
                Ok((entries, signed_in))
            })
            .await?;
        self.sync_active_session(&entries);
        let ids: Vec<i64> = entries.iter().filter(|e| e.sync_pending).map(|e| e.id).collect();
        if signed_in && !ids.is_empty() {
            let this = Arc::clone(self);
            tokio::spawn(async move {
                for id in ids {
                    this.push_entry(id).await;
                }
            });
        }
        Ok(entries)
    }

    /// Delete entries locally right away. A tombstone per entry queues the AniList delete (flushed in the
    /// background now when signed in, otherwise on the next pull).
    pub async fn delete_entries(self: &Arc<Self>, ids: Vec<i64>) -> Result<(), String> {
        let deleted_ids = ids.clone();
        let queued = self
            .blocking(move |db| {
                let signed_in = db.tracker_account()?.is_some();
                let queued = !db.delete_entries_with_tombstones(&ids)?.is_empty();
                Ok(queued && signed_in)
            })
            .await?;

        self.unmatch_active_session(&deleted_ids);

        if queued {
            let this = Arc::clone(self);
            tokio::spawn(async move {
                let _ = this.flush_deletions().await;
            });
        }
        Ok(())
    }

    // ----------------------------------------------------------------- tracker I/O

    /// Push one entry's current state to AniList. Returns `true` if a save succeeded.
    /// Skips entries that are gone or no longer pending (already pushed by an earlier call).
    pub async fn push_entry(&self, anime_id: i64) -> bool {
        self.push_entry_with_history(anime_id, None).await
    }

    /// [`push_entry`](Self::push_entry) that also marks `history_id` as scrobbled once the state is on AniList.
    pub async fn push_entry_with_history(&self, anime_id: i64, history_id: Option<i64>) -> bool {
        let _op = self.op_lock.lock().await;
        let Ok(Some(token)) = self.current_token().await else {
            return false;
        };
        matches!(
            self.push_entry_inner(anime_id, history_id, &token).await,
            Ok(true)
        )
    }

    /// `Ok(true)` pushed, `Ok(false)` nothing to do, `Err` failed (already reported via events).
    async fn push_entry_inner(
        &self,
        anime_id: i64,
        history_id: Option<i64>,
        token: &str,
    ) -> Result<bool, TrackerError> {
        let Ok((entry, dirty_lists)) = self
            .blocking(move |db| {
                Ok((
                    db.get_anime_entry_by_id(anime_id)?,
                    db.dirty_custom_lists(anime_id)?,
                ))
            })
            .await
        else {
            return Ok(false);
        };

        if !entry.sync_pending {
            if let Some(h) = history_id {
                let _ = self
                    .blocking(move |db| db.mark_watch_history_scrobbled(h))
                    .await;
            }
            return Ok(false);
        }
        // The local id is the tracker's own id (AniList's has an `anilist_id` too, MyAnimeList's doesn't)
        let media_id = entry.id;

        let update = TrackerEntryUpdate {
            media_id,
            status: entry.user_status.clone(),
            progress: entry.user_progress,
            score: entry.user_score,
            repeat: entry.user_repeats,
            notes: entry.user_notes.clone(),
            started_at: clean_opt(entry.user_started_at.as_deref()),
            completed_at: clean_opt(entry.user_completed_at.as_deref()),
            // Membership is only sent with an unsent local edit, so AniList's stays authoritative otherwise
            custom_lists: dirty_lists.as_ref().map(|m| m.lists.clone()),
            hidden_from_status_lists: dirty_lists.as_ref().map(|m| m.hidden_from_status_lists),
        };

        let result = match self.tracker().await {
            Ok(tracker) => {
                self.limiter(&tracker)
                    .run(|| tracker.list().save_list_entry(token, &update))
                    .await
            }
            Err(e) => Err(e),
        };

        match result {
            Ok(remote) => {
                let pushed = entry.clone();
                let refreshed = self
                    .blocking(move |db| {
                        db.finish_push(
                            &pushed,
                            remote.updated_at,
                            remote.list_entry_id,
                            dirty_lists.as_ref(),
                        )?;
                        if let Some(h) = history_id {
                            db.mark_watch_history_scrobbled(h)?;
                        }
                        db.get_anime_entry_by_id(anime_id)
                    })
                    .await;
                if let Ok(updated) = refreshed {
                    self.emit(CoreEvent::EntrySynced(Box::new(updated)));
                }
                Ok(true)
            }
            Err(err) => {
                let _ = self
                    .blocking(move |db| db.set_sync_result(anime_id, true, None, None))
                    .await;
                self.emit_entry_error(
                    Some(anime_id),
                    Some(media_id),
                    &entry.title_romaji,
                    &err,
                    "save",
                );
                Err(err)
            }
        }
    }

    async fn flush_pending_inner(&self, token: &str) -> FlushOutcome {
        let mut out = FlushOutcome::default();
        let ids = match self.blocking(|db| db.list_pending_sync_ids()).await {
            Ok(ids) => ids,
            Err(_) => return out,
        };
        let total = ids.len();
        for (i, id) in ids.into_iter().enumerate() {
            match self.push_entry_inner(id, None, token).await {
                Ok(true) => out.succeeded += 1,
                Ok(false) => {}
                Err(e @ TrackerError::Unauthorized(_)) => {
                    out.failed += total - i;
                    out.auth_error = Some(e);
                    break;
                }
                Err(_) => out.failed += 1,
            }
            self.pull_progress.sent_one();
        }
        out
    }

    async fn flush_deletions_inner(&self, token: &str) -> FlushOutcome {
        let mut out = FlushOutcome::default();
        let tombstones = match self.blocking(|db| db.list_pending_deletions()).await {
            Ok(t) => t,
            Err(_) => return out,
        };
        if tombstones.is_empty() {
            return out;
        }
        let tracker = match self.tracker().await {
            Ok(t) => t,
            Err(e) => {
                out.failed = tombstones.len();
                for t in &tombstones {
                    self.emit_entry_error(None, Some(t.media_id), &t.title, &e, "delete");
                }
                return out;
            }
        };
        let total = tombstones.len();
        for (i, t) in tombstones.into_iter().enumerate() {
            let res = self
                .limiter(&tracker)
                .run(|| tracker.list().delete_list_entry(token, t.media_id, t.list_entry_id))
                .await;
            match res {
                Ok(()) => {
                    let media_id = t.media_id;
                    let _ = self
                        .blocking(move |db| db.remove_pending_deletion(media_id))
                        .await;
                    out.succeeded += 1;
                }
                Err(err) => {
                    self.emit_entry_error(None, Some(t.media_id), &t.title, &err, "delete");
                    if matches!(err, TrackerError::Unauthorized(_)) {
                        out.failed += total - i;
                        out.auth_error = Some(err);
                        break;
                    }
                    out.failed += 1;
                }
            }
            self.pull_progress.sent_one();
        }
        out
    }

    /// Retry every entry with `sync_pending`. Returns `(pushed, failed)`.
    pub async fn flush_pending(&self) -> Result<(usize, usize), String> {
        let _op = self.op_lock.lock().await;
        let token = self
            .current_token()
            .await?
            .ok_or_else(|| "Not signed in".to_string())?;
        let out = self.flush_pending_inner(&token).await;
        Ok((out.succeeded, out.failed))
    }

    /// Retry every queued tracker deletion (tombstone). Returns `(deleted, failed)`.
    pub async fn flush_deletions(&self) -> Result<(usize, usize), String> {
        let _op = self.op_lock.lock().await;
        let token = self
            .current_token()
            .await?
            .ok_or_else(|| "Not signed in".to_string())?;
        let out = self.flush_deletions_inner(&token).await;
        Ok((out.succeeded, out.failed))
    }

    /// Adopt a verified account of `tracker` and store it with its tokens (in its own database). If the list
    /// has no owner yet or belongs to this account, the local list and its queued changes are kept (the next
    /// pull sends them). A different account (another user, or another tracker) switches to that account's
    /// database ([`Database::switch_account`]: the previous one is kept, nothing is deleted), rematches the
    /// library against its list, clears the playback match and emits `tracker-account-switched`. Callers
    /// run `pull("post_auth")` after.
    pub async fn sign_in(
        &self,
        tracker: &str,
        tokens: AccessTokens,
        profile: &TrackerUserProfile,
    ) -> Result<SignInOutcome, String> {
        let _op = self.op_lock.lock().await;
        self.tracker_by_id(tracker)?;
        if tokens.access_token.trim().is_empty() {
            return Err("Sign-in requires an access token".into());
        }
        let account = TrackerAccount {
            tracker: tracker.to_string(),
            user_id: profile.user_id,
            username: profile.username.clone(),
            avatar_url: profile.avatar_url.clone(),
            access_token: tokens.access_token.trim().to_string(),
            refresh_token: tokens.refresh_token,
            expires_at: tokens.expires_at,
        };
        let outcome = self
            .blocking(move |db| {
                let previous = db.list_owner()?;
                let new_owner = ListOwner::new(&account.tracker, account.user_id);
                let mut outcome = SignInOutcome {
                    previous_owner: previous.clone(),
                    account: Some(account.info()),
                    ..Default::default()
                };
                if previous.as_ref() != Some(&new_owner) {
                    outcome.new_account = db.switch_account(&new_owner)?;
                    outcome.account_switched = previous.is_some();
                    // Library matches point at the previous list's anime ids
                    if outcome.account_switched {
                        db.rematch_from_index()?;
                    }
                }
                db.set_tracker_account(&account)?;
                Ok(outcome)
            })
            .await?;

        if outcome.account_switched {
            log::info!(
                target: "sync",
                "signed in as a different account ({:?} -> {} {}){}",
                outcome.previous_owner,
                tracker,
                profile.user_id,
                if outcome.new_account { ", new account database" } else { "" }
            );
            self.announce_account_switch(&outcome, tracker, profile.user_id, &profile.username);
        }
        Ok(outcome)
    }

    /// Switch to an account whose database is on this computer and whose sign-in is still stored, without
    /// signing in again (Settings → Tracker). The current account keeps its data and its sign-in.
    pub async fn switch_to_stored_account(&self, tracker: &str, user_id: i64) -> Result<SignInOutcome, String> {
        let _op = self.op_lock.lock().await;
        let name = self.tracker_by_id(tracker)?.descriptor().name;
        let owner = ListOwner::new(tracker, user_id);
        let wanted = owner.clone();
        let stored = self.blocking(|db| db.stored_accounts()).await?;
        let Some(target) = stored.into_iter().find(|a| a.tracker == wanted.tracker && a.user_id == wanted.user_id) else {
            return Err(format!("There is no {} account {} on this computer", name, user_id));
        };
        if target.active {
            return Ok(SignInOutcome {
                previous_owner: Some(owner),
                account: self.blocking(|db| db.tracker_account()).await?.map(|a| a.info()),
                ..Default::default()
            });
        }
        if !target.signed_in {
            return Err(format!("This {} account was signed out: sign in to it again", name));
        }
        let outcome = self
            .blocking(move |db| {
                let previous = db.list_owner()?;
                let new_account = db.switch_account(&owner)?;
                db.rematch_from_index()?;
                let account = db.tracker_account()?;
                Ok(SignInOutcome {
                    account_switched: previous.is_some(),
                    previous_owner: previous,
                    new_account,
                    account: account.map(|a| a.info()),
                })
            })
            .await?;
        let username = outcome.account.as_ref().map(|a| a.username.clone()).unwrap_or_default();
        log::info!(target: "sync", "switched to {} {} ({:?} before)", tracker, user_id, outcome.previous_owner);
        self.announce_account_switch(&outcome, tracker, user_id, &username);
        Ok(outcome)
    }

    /// After another account's database became the active one: forget the last sync time and the playing
    /// session's match (both were the previous account's), and tell the frontend to reload everything.
    fn announce_account_switch(&self, outcome: &SignInOutcome, tracker: &str, user_id: i64, username: &str) {
        if let Ok(mut last) = self.last_synced_at.lock() {
            *last = None;
        }
        let matched = self
            .active_session
            .lock()
            .ok()
            .and_then(|guard| guard.as_ref().and_then(|s| s.matched_anime_id));
        if let Some(id) = matched {
            self.unmatch_active_session(&[id]);
        }
        self.emit(CoreEvent::AccountSwitched(AccountSwitch {
            previous_tracker: outcome.previous_owner.as_ref().map(|o| o.tracker.clone()),
            previous_user_id: outcome.previous_owner.as_ref().map(|o| o.user_id),
            tracker: tracker.to_string(),
            user_id,
            username: username.to_string(),
            new_account: outcome.new_account,
        }));
    }

    /// Fetch the signed-in account's profile again and store its name and avatar (the tokens and the list
    /// are untouched). Fills in an account migrated without a user id. Returns the updated account.
    pub async fn refresh_profile(&self) -> Result<Option<AccountInfo>, String> {
        let epoch = self.db.account_epoch();
        let Some(account) = self.current_account().await? else {
            return Ok(None);
        };
        let tracker = self.tracker_by_id(&account.tracker)?;
        let profile = self
            .limiter(&tracker)
            .run(|| tracker.auth().profile(&account.access_token))
            .await
            .map_err(|e| e.to_string())?;
        if account.known_user_id().is_some_and(|id| id != profile.user_id) {
            return Err(format!(
                "The stored {} token belongs to another account; sign in again",
                tracker.descriptor().name
            ));
        }
        // Written onto the account stored now (a token refresh meanwhile keeps its new tokens), only while it
        // is still this one: never into another account's database, never over another sign-in
        let tracker_id = account.tracker.clone();
        self.blocking_for(epoch, move |db| {
            let Some(mut current) = db.tracker_account()? else {
                return Ok(None);
            };
            if current.tracker != tracker_id || current.known_user_id().is_some_and(|id| id != profile.user_id) {
                return Ok(None);
            }
            current.user_id = profile.user_id;
            current.username = profile.username;
            current.avatar_url = profile.avatar_url;
            db.set_tracker_account(&current)?;
            Ok(Some(current.info()))
        })
        .await
    }

    /// Send queued deletions and changes one last time, then forget the account and its tokens. The list
    /// and its owner stay, so anything that could not be sent goes out when the same account signs in again.
    pub async fn sign_out(&self) -> Result<SignOutOutcome, String> {
        let _op = self.op_lock.lock().await;
        let (mut pushed, mut deleted) = (0, 0);
        if let Some(token) = self.current_token().await? {
            let deletions = self.flush_deletions_inner(&token).await;
            deleted = deletions.succeeded;
            if deletions.auth_error.is_none() {
                pushed = self.flush_pending_inner(&token).await.succeeded;
            }
        }
        let unsent = self
            .blocking(|db| {
                let unsent = db.count_pending()? + db.count_pending_deletions()?;
                db.clear_tracker_account()?;
                Ok(unsent)
            })
            .await?;
        Ok(SignOutOutcome {
            pushed,
            deleted,
            unsent,
        })
    }

    /// Full two-way sync: flush queued deletions and pushes, fetch the tracker's list and merge it
    /// (newest wins; remote-missing entries are deleted unless pending). Only changed rows are written and
    /// returned (delta). Local files are matched afterwards in the background, and only for new entries or
    /// entries whose titles changed (`library-changed` is emitted if anything matched).
    /// Never runs two pulls at once: a pull requested while one is running waits for it and returns an
    /// empty delta (the running pull's `tracker-list-synced` event carries the changes).
    pub async fn pull(self: &Arc<Self>, reason: &str) -> Result<SyncSummary, String> {
        if self.current_token().await?.is_none() {
            return Err("Not signed in".into());
        }

        if self
            .in_progress
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_err()
        {
            let _op = self.op_lock.lock().await;
            return Ok(SyncSummary::default());
        }
        let progress_guard = InProgressGuard(&self.in_progress, &self.pull_progress);
        self.emit(CoreEvent::SyncStarted { reason: reason.to_string() });
        self.pull_progress.start(reason);
        // Refreshes a token about to expire, so the account read under the lock below has a working one
        let _ = self.current_account().await;

        let op = self.op_lock.lock().await;
        // Re-read under the lock: a sign-in may have switched the account while this pull was waiting.
        let result = match self
            .blocking(|db| Ok((db.tracker_account()?, db.list_owner()?)))
            .await
        {
            Ok((Some(account), owner)) if !account.access_token.trim().is_empty() => {
                self.pull_inner(&account, owner, reason).await
            }
            Ok(_) => Err(PullFailure {
                error: TrackerError::Unauthorized("Not signed in".into()),
                auth_reported: true,
            }),
            Err(m) => Err(PullFailure {
                error: TrackerError::Api(m),
                auth_reported: false,
            }),
        };
        drop(op);
        drop(progress_guard);

        match result {
            Ok((summary, rematch_ids)) => {
                if let Ok(mut last) = self.last_synced_at.lock() {
                    *last = Some(chrono::Utc::now().timestamp());
                }
                self.emit(CoreEvent::ListSynced(summary.clone()));
                self.spawn_targeted_matching(rematch_ids);
                // Imported AniList activity: after the list event, so the sync spinner never waits for it
                self.spawn_history_refresh(reason);
                Ok(summary)
            }
            Err(PullFailure {
                error,
                auth_reported,
            }) => {
                let message = error.to_string();
                log::warn!(target: "sync", "pull({}) failed: {}", reason, message);
                self.emit(CoreEvent::SyncFailed {
                    reason: reason.to_string(),
                    message: message.clone(),
                });
                if matches!(error, TrackerError::Unauthorized(_)) && !auth_reported {
                    self.emit(CoreEvent::AuthInvalid { message: message.clone() });
                }
                Err(message)
            }
        }
    }

    /// Returns the delta summary plus the ids whose local files should be matched in the background.
    /// `account` is the signed-in account and `owner` the account the local list belongs to (both set by
    /// [`sign_in`](Self::sign_in)). The token's real account is resolved first; if it isn't both of them,
    /// the local list must never reach it, so the pull stops before flushing or merging.
    async fn pull_inner(
        &self,
        account: &TrackerAccount,
        owner: Option<ListOwner>,
        reason: &str,
    ) -> Result<(SyncSummary, Vec<i64>), PullFailure> {
        let started = Instant::now();
        let token = account.access_token.trim();
        let fail = |error: TrackerError| PullFailure {
            error,
            auth_reported: false,
        };
        let tracker = self.tracker_by_id(&account.tracker).map_err(fail)?;
        let tracker_name = tracker.descriptor().name;
        // Resolve the token's account BEFORE anything is sent with it (cached per token by the tracker).
        let viewer = self
            .limiter(&tracker)
            .run(|| tracker.auth().viewer_id(token))
            .await
            .map_err(fail)?;
        if !owns_list(account, owner.as_ref(), viewer) {
            // Without an owner yet, the list is meant for the stored account
            let expected = owner
                .clone()
                .or_else(|| account.known_user_id().map(|id| ListOwner::new(&account.tracker, id)));
            return Err(fail(TrackerError::Api(format!(
                "The local list belongs to {} but the signed-in {} account is {}; sign in again to switch accounts",
                owner_text(expected.as_ref()),
                tracker_name,
                viewer
            ))));
        }
        if owner.is_none() {
            // A list from before owner tracking (or never signed in): it now belongs to this account.
            let new_owner = ListOwner::new(&account.tracker, viewer);
            self.blocking(move |db| db.set_list_owner(&new_owner))
                .await
                .map_err(|m| fail(TrackerError::Api(m)))?;
        }

        let queued = self
            .blocking(|db| Ok(db.count_pending()? + db.count_pending_deletions()?))
            .await
            .unwrap_or(0);
        if queued > 0 {
            self.pull_progress.step(SyncStep::Sending, Some(queued));
        }
        let phase = Instant::now();
        let deletions = self.flush_deletions_inner(token).await;
        let flush_del_ms = phase.elapsed().as_millis();
        if let Some(error) = deletions.auth_error {
            return Err(PullFailure {
                error,
                auth_reported: true,
            });
        }
        let phase = Instant::now();
        let pushes = self.flush_pending_inner(token).await;
        let flush_push_ms = phase.elapsed().as_millis();
        if let Some(error) = pushes.auth_error {
            return Err(PullFailure {
                error,
                auth_reported: true,
            });
        }

        let phase = Instant::now();
        self.pull_progress.step(SyncStep::Fetching, None);
        let on_page = |entries: usize| self.pull_progress.count(SyncStep::Fetching, entries);
        let snapshot = self
            .limiter(&tracker)
            .run(|| tracker.list().fetch_user_list(token, &on_page))
            .await
            .map_err(fail)?;
        let fetch_ms = phase.elapsed().as_millis();
        let fetched = snapshot.entries.len();

        if snapshot.viewer_id != viewer {
            return Err(fail(TrackerError::Api(format!(
                "{} sent the list of user {} instead of {}; nothing was merged",
                tracker_name, snapshot.viewer_id, viewer
            ))));
        }

        let remote_entries = snapshot.entries;
        let custom_list_names = snapshot.custom_lists;
        let memberships = snapshot.memberships;
        let remote_score_format = snapshot.score_format;
        let phase = Instant::now();
        self.pull_progress.step(SyncStep::Merging, Some(fetched));
        let (stats, custom_lists_changed, score_format) = self
            .blocking(move |db| {
                let skip: HashSet<i64> = db
                    .list_pending_deletions()?
                    .into_iter()
                    .map(|t| t.media_id)
                    .collect();
                let stats = db.merge_remote_list(&remote_entries, &skip, true)?;
                // Same guard as entry deletions: an empty remote list never wipes local memberships
                let lists_changed = !remote_entries.is_empty()
                    && db.merge_remote_custom_lists(&custom_list_names, &memberships)?;
                if let Some(format) = &remote_score_format {
                    if db.set_score_format(format)? {
                        log::info!(target: "sync", "score format is now {}", format);
                    }
                }
                Ok((stats, lists_changed, db.score_format()?))
            })
            .await
            .map_err(|m| fail(TrackerError::Api(format!("Failed to merge the {} list: {}", tracker_name, m))))?;
        let merge_ms = phase.elapsed().as_millis();

        // Heavy metadata (synopsis, genres, studios, …) only for entries new to the local list, and only
        // when the list didn't already carry it. Best effort: a failure leaves the light metadata in place
        // and never fails the sync.
        let phase = Instant::now();
        let mut details_written = 0usize;
        if !stats.new_ids.is_empty() && !tracker.list().list_has_details() {
            self.pull_progress.step(SyncStep::Details, Some(stats.new_ids.len()));
            let mut details: Vec<AnimeEntry> = Vec::with_capacity(stats.new_ids.len());
            for chunk in stats.new_ids.chunks(MEDIA_DETAILS_CHUNK) {
                match self
                    .limiter(&tracker)
                    .run(|| tracker.catalog().fetch_media_details(chunk))
                    .await
                {
                    Ok(mut part) => {
                        details.append(&mut part);
                        self.pull_progress.count(SyncStep::Details, details.len());
                    }
                    Err(e) => {
                        log::warn!(
                            target: "sync",
                            "fetching details for {} new entries failed: {}",
                            stats.new_ids.len(),
                            e
                        );
                        break;
                    }
                }
            }
            let new_set: HashSet<i64> = stats.new_ids.iter().copied().collect();
            details.retain(|d| new_set.contains(&d.id));
            if !details.is_empty() {
                match self
                    .blocking(move |db| db.refresh_existing_entries_metadata(&details))
                    .await
                {
                    Ok(n) => details_written = n,
                    Err(e) => log::warn!(target: "sync", "writing details for new entries failed: {}", e),
                }
            }
        }
        let details_ms = phase.elapsed().as_millis();

        let phase = Instant::now();
        let changed_ids = stats.changed_ids.clone();
        let changed = self
            .blocking(move |db| db.get_anime_entries_by_ids(&changed_ids))
            .await
            .map_err(|m| PullFailure {
                error: TrackerError::Api(format!("Failed to load synced entries: {}", m)),
                auth_reported: false,
            })?;
        let delta_ms = phase.elapsed().as_millis();

        self.sync_active_session(&changed);
        self.unmatch_active_session(&stats.removed_ids);

        log::info!(
            target: "sync",
            "pull({}): flush-del {}ms ({}/{}) · flush-push {}ms ({}/{}) · fetch {}ms ({} entries) · merge {}ms (+{} ~{} -{}, {} kept, {} rematch) · details {}ms ({}/{}) · delta {}ms ({}) · total {}ms",
            reason,
            flush_del_ms,
            deletions.succeeded,
            deletions.failed,
            flush_push_ms,
            pushes.succeeded,
            pushes.failed,
            fetch_ms,
            fetched,
            merge_ms,
            stats.added,
            stats.changed_ids.len().saturating_sub(stats.added),
            stats.deleted,
            stats.kept_local,
            stats.rematch_ids.len(),
            details_ms,
            details_written,
            stats.new_ids.len(),
            delta_ms,
            changed.len(),
            started.elapsed().as_millis(),
        );

        let summary = SyncSummary {
            added: stats.added,
            updated_from_remote: stats.updated_from_remote,
            kept_local: stats.kept_local,
            deleted: stats.deleted,
            pushed: pushes.succeeded,
            push_failed: pushes.failed,
            remote_deleted: deletions.succeeded,
            deletion_skipped_reason: stats.deletion_skipped_reason,
            changed,
            removed_ids: stats.removed_ids,
            custom_lists_changed,
            score_format: Some(score_format),
        };
        Ok((summary, stats.rematch_ids))
    }

    /// Match still-unmatched local files against `ids` (new entries / changed titles) in the background.
    /// Already matched files are never touched. Emits `library-changed` when something was bound.
    fn spawn_targeted_matching(&self, ids: Vec<i64>) {
        if ids.is_empty() {
            return;
        }
        let db = self.db.clone();
        let emit = self.emit.clone();
        // The ids are this account's: after a switch they would name another list's anime
        let epoch = self.db.account_epoch();
        tokio::spawn(async move {
            let started = Instant::now();
            let count = ids.len();
            let targets = ids.clone();
            let result = tokio::task::spawn_blocking(move || {
                db.for_account(epoch, |db| db.match_unmatched_episodes_for_ids(&targets))
            })
            .await;
            match result {
                Ok(Ok(matched)) => {
                    log::info!(
                        target: "sync",
                        "matched {} local files for {} entries in {}ms",
                        matched,
                        count,
                        started.elapsed().as_millis()
                    );
                    if matched > 0 {
                        let summary = ScanSummary {
                            matched_files: matched,
                            elapsed_ms: started.elapsed().as_millis(),
                            changed_anime_ids: ids,
                            ..Default::default()
                        };
                        emit(CoreEvent::LibraryChanged(summary));
                    }
                }
                // The switch rematched the whole library for the new account already
                Ok(Err(e)) if e == crate::db::storage::ACCOUNT_CHANGED => {
                    log::info!(target: "sync", "matching after sync skipped: {}", e)
                }
                Ok(Err(e)) => log::warn!(target: "sync", "matching local files after sync failed: {}", e),
                Err(e) => log::error!(target: "sync", "matching task panicked: {}", e),
            }
        });
    }

    /// Current sync state. Does two quick COUNT queries on the DB connection.
    pub fn status(&self) -> SyncStatus {
        SyncStatus {
            in_progress: self.in_progress.load(Ordering::SeqCst),
            last_synced_at: self.last_synced_at.lock().ok().and_then(|g| *g),
            pending_count: self.db.count_pending().unwrap_or(0),
            pending_deletions: self.db.count_pending_deletions().unwrap_or(0),
            progress: self.pull_progress.running(),
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Seasonal browsing (public data, snapshot per season in `seasonal_cache`)
// ---------------------------------------------------------------------------------------------

pub const SEASON_NAMES: [&str; 4] = ["WINTER", "SPRING", "SUMMER", "FALL"];
/// Current / upcoming seasons are refetched after this long; past seasons only on demand.
const SEASON_STALE_AFTER_SECS: i64 = 24 * 60 * 60;
/// Safety cap on pages per season (50 media each).
const MAX_SEASON_PAGES: u32 = 20;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SeasonResult {
    pub season: String,
    pub year: u32,
    pub fetched_at: i64,
    pub items: Vec<SeasonalAnime>,
    pub from_cache: bool,
    /// Served from cache, but old enough that the caller should refresh in the background.
    pub stale: bool,
}

/// Monotonic index (`year * 4 + quarter`) used to compare seasons. `None` for unknown names.
pub fn season_index(season: &str, year: u32) -> Option<u32> {
    let quarter = SEASON_NAMES
        .iter()
        .position(|s| s.eq_ignore_ascii_case(season))?;
    Some(year * 4 + quarter as u32)
}

/// Broadcast season containing `month` (1–12): Jan–Mar Winter, Apr–Jun Spring, Jul–Sep Summer, Oct–Dec Fall.
pub fn current_season(year: u32, month: u32) -> (&'static str, u32) {
    (SEASON_NAMES[((month.clamp(1, 12) - 1) / 3) as usize], year)
}

/// `true` when `season`/`year` ended before the season containing `today_year`/`today_month` started.
pub fn season_is_past(season: &str, year: u32, today_year: u32, today_month: u32) -> bool {
    let (cur, cur_year) = current_season(today_year, today_month);
    match (season_index(season, year), season_index(cur, cur_year)) {
        (Some(s), Some(c)) => s < c,
        _ => false,
    }
}

pub fn season_cache_is_stale(past: bool, fetched_at: i64, now: i64) -> bool {
    !past && now - fetched_at > SEASON_STALE_AFTER_SECS
}

impl TrackerSyncService {
    /// Search the active tracker's catalog (one request per submitted query, through its rate limiter).
    pub async fn search_anime(
        &self,
        query: &str,
        season: Option<&str>,
        year: Option<u32>,
    ) -> Result<Vec<AnimeEntry>, String> {
        let tracker = self.tracker().await?;
        Ok(self
            .limiter(&tracker)
            .run(|| tracker.catalog().search_anime(query, season, year))
            .await?)
    }

    /// Every anime of a season. Serves the cached snapshot unless `force_refresh` or none exists;
    /// otherwise fetches all pages (through the shared rate limiter) and replaces the snapshot.
    /// Never touches `anime_entries`.
    pub async fn fetch_season(
        &self,
        season: &str,
        year: u32,
        force_refresh: bool,
    ) -> Result<SeasonResult, String> {
        use chrono::Datelike;
        let epoch = self.db.account_epoch();

        let season = season.trim().to_uppercase();
        if season_index(&season, year).is_none() {
            return Err(format!("Unknown season '{}'", season));
        }
        let today = chrono::Local::now();
        let past = season_is_past(&season, year, today.year() as u32, today.month());
        let now = chrono::Utc::now().timestamp();

        if !force_refresh {
            let key = season.clone();
            if let Some((fetched_at, items)) = self
                .blocking(move |db| db.get_season_cache(&key, year))
                .await?
            {
                // Stored before prequels existed: one background refresh, even for a past season
                let outdated = items.iter().any(|m| m.metadata.prequels.is_none());
                let stale = outdated || season_cache_is_stale(past, fetched_at, now);
                return Ok(SeasonResult {
                    season,
                    year,
                    fetched_at,
                    items,
                    from_cache: true,
                    stale,
                });
            }
        }

        let tracker = self.tracker().await?;
        let phase = Instant::now();
        let mut items: Vec<SeasonalAnime> = Vec::new();
        let mut seen = HashSet::new();
        let mut page = 1;
        loop {
            let result = self
                .limiter(&tracker)
                .run(|| tracker.catalog().fetch_season_page(&season, year, page))
                .await?;
            items.extend(
                result
                    .items
                    .into_iter()
                    .filter(|m| seen.insert(m.entry.id)),
            );
            if !result.has_next_page || page >= MAX_SEASON_PAGES {
                break;
            }
            page += 1;
        }
        log::info!(
            target: "seasons",
            "fetched {} {}: {} media in {} page(s), {}ms",
            season,
            year,
            items.len(),
            page,
            phase.elapsed().as_millis()
        );

        let fetched_at = chrono::Utc::now().timestamp();
        let (key, to_store) = (season.clone(), items.clone());
        self.blocking_for(epoch, move |db| db.put_season_cache(&key, year, fetched_at, &to_store))
            .await?;

        Ok(SeasonResult {
            season,
            year,
            fetched_at,
            items,
            from_cache: false,
            stale: false,
        })
    }

    /// Stored metadata of one media (as written by season fetches). Only when none is stored yet is it
    /// fetched once (through the rate limiter) and stored; it is never refreshed here — season refreshes do that.
    pub async fn media_metadata(&self, anilist_id: i64) -> Result<Option<SeasonalAnime>, String> {
        let epoch = self.db.account_epoch();
        let stored = self
            .blocking(move |db| db.get_media_metadata(anilist_id))
            .await?
            .map(|(_, item)| item);
        // Stored before relations existed: fetched once more, the stored copy serves if that fails
        let stored = match stored {
            Some(item) if item.metadata.relations.is_some() => return Ok(Some(item)),
            other => other,
        };
        let fetched = match self.tracker().await {
            Ok(tracker) => self.limiter(&tracker).run(|| tracker.catalog().fetch_media_metadata(anilist_id)).await,
            Err(e) => Err(e),
        };
        let item = match (fetched, stored) {
            (Ok(Some(item)), _) => item,
            (Ok(None), stored) => return Ok(stored),
            (Err(e), Some(stored)) => {
                log::warn!(target: "sync", "metadata of {} not refreshed: {}", anilist_id, e);
                return Ok(Some(stored));
            }
            (Err(e), None) => return Err(e.into()),
        };
        let fetched_at = chrono::Utc::now().timestamp();
        let to_store = item.clone();
        self.blocking_for(epoch, move |db| db.put_media_metadata(fetched_at, &to_store))
            .await?;
        Ok(Some(item))
    }
}

// ---------------------------------------------------------------------------------------------
// Airing schedule (public data, snapshot per week in `airing_schedule_cache`)
// ---------------------------------------------------------------------------------------------

/// A cached range that hasn't ended yet is refetched after this long (delays and breaks move episodes).
const SCHEDULE_STALE_AFTER_SECS: i64 = 6 * 60 * 60;
/// Safety cap on pages per range (50 airings each).
const MAX_SCHEDULE_PAGES: u32 = 10;
/// Longest range a single request may cover (a calendar week, with slack for DST).
const MAX_SCHEDULE_RANGE_SECS: i64 = 8 * 24 * 60 * 60;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AiringScheduleResult {
    pub from: i64,
    pub to: i64,
    pub fetched_at: i64,
    /// Sorted by `airing_at`.
    pub items: Vec<AiringScheduleItem>,
    pub from_cache: bool,
    /// Served from cache, but old enough that the caller should refresh in the background.
    pub stale: bool,
}

/// Ranges that already ended never change; others go stale after [`SCHEDULE_STALE_AFTER_SECS`].
pub fn schedule_cache_is_stale(to: i64, fetched_at: i64, now: i64) -> bool {
    to > now && now - fetched_at > SCHEDULE_STALE_AFTER_SECS
}

impl TrackerSyncService {
    /// Every episode airing in `from..to` (unix seconds). Serves the cached snapshot unless
    /// `force_refresh` or none exists; otherwise fetches all pages (through the shared rate limiter)
    /// and replaces it. Never touches `anime_entries` or `media_metadata`.
    pub async fn fetch_airing_schedule(
        &self,
        from: i64,
        to: i64,
        force_refresh: bool,
    ) -> Result<AiringScheduleResult, String> {
        if to <= from || to - from > MAX_SCHEDULE_RANGE_SECS {
            return Err(format!("Invalid airing schedule range {}..{}", from, to));
        }
        let epoch = self.db.account_epoch();
        let now = chrono::Utc::now().timestamp();

        if !force_refresh {
            if let Some((fetched_at, items)) = self
                .blocking(move |db| db.get_airing_schedule_cache(from, to))
                .await?
            {
                return Ok(AiringScheduleResult {
                    from,
                    to,
                    fetched_at,
                    items,
                    from_cache: true,
                    stale: schedule_cache_is_stale(to, fetched_at, now),
                });
            }
        }

        let tracker = self.tracker().await?;
        let phase = Instant::now();
        let mut items: Vec<AiringScheduleItem> = Vec::new();
        let mut seen = HashSet::new();
        let mut page = 1;
        loop {
            let result = self
                .limiter(&tracker)
                .run(|| tracker.catalog().fetch_airing_schedule_page(from, to, page))
                .await?;
            items.extend(
                result
                    .items
                    .into_iter()
                    .filter(|it| it.airing_at >= from && it.airing_at < to)
                    .filter(|it| seen.insert((it.media.id, it.episode))),
            );
            if !result.has_next_page || page >= MAX_SCHEDULE_PAGES {
                break;
            }
            page += 1;
        }
        items.sort_by_key(|it| it.airing_at);
        log::info!(
            target: "schedule",
            "fetched {}..{}: {} airings in {} page(s), {}ms",
            from,
            to,
            items.len(),
            page,
            phase.elapsed().as_millis()
        );

        let fetched_at = chrono::Utc::now().timestamp();
        let to_store = items.clone();
        self.blocking_for(epoch, move |db| db.put_airing_schedule_cache(from, to, fetched_at, &to_store))
            .await?;

        Ok(AiringScheduleResult {
            from,
            to,
            fetched_at,
            items,
            from_cache: false,
            stale: false,
        })
    }
}

// ---------------------------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, Value};
    use crate::db::test_entry;
    use crate::db::CustomListToggle;
    use crate::db::{HistoryQuery, HistorySource, ImportStatus};
    use crate::trackers::{
        ActivityMedia, ActivityPage, ActivityPageQuery, BoxFuture, RemoteEntryState, RemoteListActivity,
        RemoteListMembership, RemoteListSnapshot, TrackerUserProfile,
    };
    use std::collections::HashMap;

    const TODAY: &str = "2026-10-27";

    fn entry(status: &str, progress: u32, episodes: Option<u32>) -> AnimeEntry {
        let mut e = test_entry(1, "Test");
        e.user_status = status.into();
        e.user_progress = progress;
        e.episodes = episodes;
        e
    }

    fn step(progress: u32) -> UserStateChange {
        UserStateChange {
            anime_id: 1,
            progress: Some(progress),
            source: ChangeSource::Step,
            ..Default::default()
        }
    }

    #[test]
    fn planning_to_current_and_started_today_on_first_episode() {
        let st = normalize_change(&entry("PLANNING", 0, Some(12)), &step(1), TODAY).unwrap();
        assert_eq!(st.user_status, "CURRENT");
        assert_eq!(st.user_progress, 1);
        assert_eq!(st.user_started_at.as_deref(), Some(TODAY));
        assert_eq!(st.user_completed_at, None);
    }

    #[test]
    fn a_restore_is_exact() {
        // Each of these would derive something as a manual change: dates, a repeat, progress 0
        for (before, after) in [
            (entry("COMPLETED", 12, Some(12)), entry("REPEATING", 0, Some(12))),
            (entry("REPEATING", 5, Some(12)), entry("PAUSED", 5, Some(12))),
            (entry("CURRENT", 12, Some(12)), entry("PLANNING", 0, Some(12))),
        ] {
            let st = normalize_change(&after, &UserStateChange::restore(&before), TODAY).unwrap();
            assert_eq!((st.user_status, st.user_progress, st.user_repeats), (
                before.user_status.clone(),
                before.user_progress,
                before.user_repeats
            ));
            assert_eq!((st.user_started_at, st.user_completed_at), (None, None));
        }
    }

    #[tokio::test]
    async fn undo_brings_back_edited_and_deleted_entries() {
        let db = Arc::new(Database::open_in_memory().unwrap());
        for id in [1, 2] {
            let mut e = test_entry(id, &format!("Show {id}"));
            e.user_status = "CURRENT".into();
            e.user_progress = 3;
            e.user_notes = "mine".into();
            db.upsert_anime_entry(&e).unwrap();
        }
        let before: Vec<AnimeEntry> = [1, 2].map(|id| db.get_anime_entry_by_id(id).unwrap()).into();
        let (svc, _events) = service(db.clone(), Arc::new(MockTracker::default()));
        let mut edit = UserStateChange::new(1, ChangeSource::Manual);
        edit.status = Some("COMPLETED".into());
        svc.apply_local_update(edit).await.unwrap();
        svc.delete_entries(vec![2]).await.unwrap();
        assert_eq!(db.count_pending_deletions().unwrap(), 1);

        let restored = svc.restore_entries(before).await.unwrap();
        assert_eq!(restored.len(), 2);
        for e in restored {
            assert_eq!((e.user_status.as_str(), e.user_progress, e.user_notes.as_str()), ("CURRENT", 3, "mine"));
            assert!(e.sync_pending && e.user_completed_at.is_none());
        }
        assert_eq!(db.count_pending_deletions().unwrap(), 0);
    }

    #[test]
    fn a_linked_folder_ending_in_a_space_is_kept_on_save() {
        let mut cur = entry("CURRENT", 1, Some(12));
        cur.custom_folder = Some("G:\\Anime\\Yome ".into());
        let save = |folder: Option<&str>| {
            let change = UserStateChange { custom_folder: Some(folder.map(Into::into)), ..step(2) };
            normalize_change(&cur, &change, TODAY).unwrap().custom_folder
        };
        assert_eq!(save(Some("G:\\Anime\\Yome")), cur.custom_folder);
        assert_eq!(save(Some(" G:\\Anime\\Other ")).as_deref(), Some("G:\\Anime\\Other"));
        assert_eq!(save(None), None);
    }

    #[test]
    fn completed_at_total_with_completed_today() {
        let mut cur = entry("CURRENT", 11, Some(12));
        cur.user_started_at = Some("2026-01-01".into());
        let st = normalize_change(&cur, &step(12), TODAY).unwrap();
        assert_eq!(st.user_status, "COMPLETED");
        assert_eq!(st.user_completed_at.as_deref(), Some(TODAY));
        // started_at is never overwritten once set
        assert_eq!(st.user_started_at.as_deref(), Some("2026-01-01"));

        // Straight to completed with no start date: both dates today
        let st = normalize_change(&entry("PLANNING", 0, Some(12)), &step(12), TODAY).unwrap();
        assert_eq!(st.user_status, "COMPLETED");
        assert_eq!(st.user_started_at.as_deref(), Some(TODAY));
        assert_eq!(st.user_completed_at.as_deref(), Some(TODAY));
    }

    #[test]
    fn started_not_overwritten_and_no_autodate_after_first_episode() {
        let mut cur = entry("CURRENT", 3, Some(12));
        cur.user_started_at = Some("2025-05-05".into());
        let st = normalize_change(&cur, &step(4), TODAY).unwrap();
        assert_eq!(st.user_started_at.as_deref(), Some("2025-05-05"));

        // progress 3 -> 4 with no start date does not invent one (only 0 -> >=1 does)
        let st = normalize_change(&entry("CURRENT", 3, Some(12)), &step(4), TODAY).unwrap();
        assert_eq!(st.user_started_at, None);
    }

    #[test]
    fn explicit_dates_win_over_auto_dates() {
        let change = UserStateChange {
            anime_id: 1,
            progress: Some(12),
            started_at: Some("2026-02-02".into()),
            completed_at: Some("2026-03-03".into()),
            ..Default::default()
        };
        let st = normalize_change(&entry("CURRENT", 0, Some(12)), &change, TODAY).unwrap();
        assert_eq!(st.user_status, "COMPLETED");
        assert_eq!(st.user_started_at.as_deref(), Some("2026-02-02"));
        assert_eq!(st.user_completed_at.as_deref(), Some("2026-03-03"));

        // Explicit clear wins too
        let mut cur = entry("CURRENT", 0, Some(12));
        cur.user_started_at = Some("2026-01-01".into());
        let change = UserStateChange {
            anime_id: 1,
            progress: Some(1),
            started_at: Some(String::new()),
            ..Default::default()
        };
        let st = normalize_change(&cur, &change, TODAY).unwrap();
        assert_eq!(st.user_started_at, None);

        // Modal re-sending the unchanged (empty) date is not explicit: auto date applies
        let change = UserStateChange {
            anime_id: 1,
            progress: Some(1),
            started_at: Some(String::new()),
            completed_at: Some(String::new()),
            ..Default::default()
        };
        let st = normalize_change(&entry("PLANNING", 0, Some(12)), &change, TODAY).unwrap();
        assert_eq!(st.user_started_at.as_deref(), Some(TODAY));
    }

    #[test]
    fn repeating_to_completed_increments_repeats() {
        let mut cur = entry("REPEATING", 11, Some(12));
        cur.user_repeats = 1;
        cur.user_started_at = Some("2020-01-01".into());
        cur.user_completed_at = Some("2020-03-01".into());
        let st = normalize_change(&cur, &step(12), TODAY).unwrap();
        assert_eq!(st.user_status, "COMPLETED");
        assert_eq!(st.user_repeats, 2);
        assert_eq!(st.user_completed_at.as_deref(), Some("2020-03-01"));
        assert_eq!(st.user_started_at.as_deref(), Some("2020-01-01"));
    }

    #[test]
    fn repeating_to_completed_with_empty_completed_at_sets_today() {
        let mut cur = entry("REPEATING", 11, Some(12));
        cur.user_repeats = 1;
        cur.user_started_at = Some("2020-01-01".into());
        cur.user_completed_at = None;
        let st = normalize_change(&cur, &step(12), TODAY).unwrap();
        assert_eq!(st.user_status, "COMPLETED");
        assert_eq!(st.user_repeats, 2);
        assert_eq!(st.user_completed_at.as_deref(), Some(TODAY));
        assert_eq!(st.user_started_at.as_deref(), Some("2020-01-01"));
    }

    #[test]
    fn repeating_to_completed_manual_keeps_existing_completed_at() {
        let mut cur = entry("REPEATING", 12, Some(12));
        cur.user_repeats = 1;
        cur.user_started_at = Some("2020-01-01".into());
        cur.user_completed_at = Some("2020-03-01".into());
        let change = status_change("COMPLETED", None, ChangeSource::Manual);
        let st = normalize_change(&cur, &change, TODAY).unwrap();
        assert_eq!(st.user_status, "COMPLETED");
        assert_eq!(st.user_repeats, 2);
        assert_eq!(st.user_completed_at.as_deref(), Some("2020-03-01"));
    }

    #[test]
    fn repeating_to_completed_explicit_completed_at_wins() {
        let mut cur = entry("REPEATING", 11, Some(12));
        cur.user_repeats = 1;
        cur.user_started_at = Some("2020-01-01".into());
        cur.user_completed_at = Some("2020-03-01".into());
        let change = UserStateChange {
            anime_id: 1,
            progress: Some(12),
            completed_at: Some("2026-04-01".into()),
            source: ChangeSource::Step,
            ..Default::default()
        };
        let st = normalize_change(&cur, &change, TODAY).unwrap();
        assert_eq!(st.user_status, "COMPLETED");
        assert_eq!(st.user_repeats, 2);
        assert_eq!(st.user_completed_at.as_deref(), Some("2026-04-01"));
    }

    fn status_change(status: &str, progress: Option<u32>, source: ChangeSource) -> UserStateChange {
        UserStateChange {
            anime_id: 1,
            status: Some(status.into()),
            progress,
            source,
            ..Default::default()
        }
    }

    #[test]
    fn entering_repeating_resets_progress() {
        let mut cur = entry("COMPLETED", 12, Some(12));
        cur.user_repeats = 1;
        cur.user_started_at = Some("2020-01-01".into());
        cur.user_completed_at = Some("2020-03-01".into());
        // Progress omitted (menus) and the old progress re-sent (modal)
        for progress in [None, Some(12)] {
            let change = status_change("REPEATING", progress, ChangeSource::Manual);
            let st = normalize_change(&cur, &change, TODAY).unwrap();
            assert_eq!(st.user_status, "REPEATING");
            assert_eq!(st.user_progress, 0);
            assert_eq!(st.user_repeats, 1);
            assert_eq!(st.user_started_at.as_deref(), Some("2020-01-01"));
            assert_eq!(st.user_completed_at.as_deref(), Some("2020-03-01"));
        }
        let change = status_change("REPEATING", None, ChangeSource::Batch);
        assert_eq!(normalize_change(&cur, &change, TODAY).unwrap().user_progress, 0);

        // Already rewatching: saving keeps the progress
        let change = status_change("REPEATING", Some(5), ChangeSource::Manual);
        let st = normalize_change(&entry("REPEATING", 5, Some(12)), &change, TODAY).unwrap();
        assert_eq!(st.user_progress, 5);

        // An explicit different progress wins
        let change = status_change("REPEATING", Some(3), ChangeSource::Manual);
        assert_eq!(normalize_change(&cur, &change, TODAY).unwrap().user_progress, 3);
    }

    #[test]
    fn entering_completed_fills_progress() {
        let cur = entry("CURRENT", 0, Some(12));
        for progress in [None, Some(0)] {
            let change = status_change("COMPLETED", progress, ChangeSource::Manual);
            let st = normalize_change(&cur, &change, TODAY).unwrap();
            assert_eq!(st.user_status, "COMPLETED");
            assert_eq!(st.user_progress, 12);
        }
        let change = status_change("COMPLETED", None, ChangeSource::Batch);
        assert_eq!(normalize_change(&cur, &change, TODAY).unwrap().user_progress, 12);

        // Unknown total: nothing to fill
        let change = status_change("COMPLETED", None, ChangeSource::Manual);
        let st = normalize_change(&entry("CURRENT", 0, None), &change, TODAY).unwrap();
        assert_eq!(st.user_status, "COMPLETED");
        assert_eq!(st.user_progress, 0);

        // Already completed below the total: re-saving keeps the progress
        let change = status_change("COMPLETED", Some(7), ChangeSource::Manual);
        let st = normalize_change(&entry("COMPLETED", 7, Some(12)), &change, TODAY).unwrap();
        assert_eq!(st.user_progress, 7);

        // An explicit different progress wins
        let change = status_change("COMPLETED", Some(4), ChangeSource::Manual);
        assert_eq!(normalize_change(&cur, &change, TODAY).unwrap().user_progress, 4);

        // Adds keep what they were given
        let change = status_change("COMPLETED", None, ChangeSource::Add);
        assert_eq!(normalize_change(&cur, &change, TODAY).unwrap().user_progress, 0);
    }

    #[test]
    fn progress_is_clamped() {
        let st = normalize_change(&entry("CURRENT", 5, Some(12)), &step(40), TODAY).unwrap();
        assert_eq!(st.user_progress, 12);
        let change = UserStateChange {
            anime_id: 1,
            progress_delta: Some(-10),
            ..Default::default()
        };
        let st = normalize_change(&entry("CURRENT", 5, Some(12)), &change, TODAY).unwrap();
        assert_eq!(st.user_progress, 0);
        // Unknown total: no upper clamp, no auto-complete
        let st = normalize_change(&entry("CURRENT", 5, None), &step(40), TODAY).unwrap();
        assert_eq!(st.user_progress, 40);
        assert_eq!(st.user_status, "CURRENT");
        // Score clamp
        let change = UserStateChange {
            anime_id: 1,
            score: Some(250.0),
            ..Default::default()
        };
        let st = normalize_change(&entry("CURRENT", 5, Some(12)), &change, TODAY).unwrap();
        assert_eq!(st.user_score, 100.0);
    }

    #[test]
    fn explicit_status_is_not_rederived() {
        let change = UserStateChange {
            anime_id: 1,
            status: Some("PAUSED".into()),
            progress: Some(12),
            ..Default::default()
        };
        let st = normalize_change(&entry("CURRENT", 3, Some(12)), &change, TODAY).unwrap();
        assert_eq!(st.user_status, "PAUSED");
        assert_eq!(st.user_completed_at, None);

        // Same status re-sent by the modal counts as unchanged -> derivation applies
        let change = UserStateChange {
            anime_id: 1,
            status: Some("CURRENT".into()),
            progress: Some(12),
            ..Default::default()
        };
        let st = normalize_change(&entry("CURRENT", 3, Some(12)), &change, TODAY).unwrap();
        assert_eq!(st.user_status, "COMPLETED");

        // Editing notes on an entry already at total does not flip status
        let change = UserStateChange {
            anime_id: 1,
            notes: Some("hi".into()),
            ..Default::default()
        };
        let st = normalize_change(&entry("CURRENT", 12, Some(12)), &change, TODAY).unwrap();
        assert_eq!(st.user_status, "CURRENT");
        assert_eq!(st.user_completed_at, None);
    }

    #[test]
    fn invalid_status_and_dates_are_rejected() {
        let cur = entry("CURRENT", 3, Some(12));
        let bad_status = UserStateChange {
            anime_id: 1,
            status: Some("WATCHING".into()),
            ..Default::default()
        };
        assert!(normalize_change(&cur, &bad_status, TODAY).is_err());
        for bad in ["2026/01/01", "2026-13-01", "26-01-01", "2026-02-30", "yesterday"] {
            let change = UserStateChange {
                anime_id: 1,
                started_at: Some(bad.into()),
                ..Default::default()
            };
            assert!(normalize_change(&cur, &change, TODAY).is_err(), "{bad}");
        }
        let lower = UserStateChange {
            anime_id: 1,
            status: Some("dropped".into()),
            ..Default::default()
        };
        assert_eq!(
            normalize_change(&cur, &lower, TODAY).unwrap().user_status,
            "DROPPED"
        );
    }

    #[test]
    fn batch_patch_goes_through_normalization() {
        let db = Database::open_in_memory().unwrap();
        let mut a = test_entry(1, "Alpha");
        a.episodes = Some(24);
        a.user_notes = "Queued.".into();
        let mut b = test_entry(2, "Beta");
        b.episodes = Some(12);
        b.user_status = "CURRENT".into();
        b.user_progress = 11;
        db.upsert_anime_entries_batch(&[a, b]).unwrap();

        let patch = BatchAnimeUpdatePatch {
            anime_ids: vec![1, 2, 999],
            user_status: None,
            user_progress: None,
            progress_delta: Some(2),
            mark_completed_progress: None,
            user_score: Some(88.0),
            user_repeats: None,
            user_notes: Some("Watching seasonal".into()),
            notes_mode: Some("append".into()),
            user_started_at: None,
            user_completed_at: None,
        };
        let updated = write_batch_change(&db, &patch, TODAY, true).unwrap();
        assert_eq!(updated.len(), 2);
        let a = db.get_anime_entry_by_id(1).unwrap();
        assert_eq!(a.user_status, "CURRENT");
        assert_eq!(a.user_progress, 2);
        assert_eq!(a.user_score, 88.0);
        assert_eq!(a.user_notes, "Queued.\nWatching seasonal");
        assert_eq!(a.user_started_at.as_deref(), Some(TODAY));
        assert!(a.sync_pending);
        let b = db.get_anime_entry_by_id(2).unwrap();
        assert_eq!(b.user_progress, 12);
        assert_eq!(b.user_status, "COMPLETED");
        assert_eq!(b.user_completed_at.as_deref(), Some(TODAY));

        let clear_patch = BatchAnimeUpdatePatch {
            anime_ids: vec![1],
            user_status: None,
            user_progress: None,
            progress_delta: None,
            mark_completed_progress: Some(true),
            user_score: None,
            user_repeats: None,
            user_notes: None,
            notes_mode: None,
            user_started_at: Some(String::new()),
            user_completed_at: Some("2026-03-30".into()),
        };
        write_batch_change(&db, &clear_patch, TODAY, false).unwrap();
        let a = db.get_anime_entry_by_id(1).unwrap();
        assert_eq!(a.user_started_at, None);
        assert_eq!(a.user_completed_at.as_deref(), Some("2026-03-30"));
        assert_eq!(a.user_progress, 24);
        assert_eq!(a.user_status, "COMPLETED");

        let bad = BatchAnimeUpdatePatch {
            user_status: Some("NOPE".into()),
            ..clear_patch
        };
        assert!(write_batch_change(&db, &bad, TODAY, false).is_err());
    }

    // ------------------------------------------------------------- service tests (mock tracker)

    #[derive(Default)]
    struct MockTracker {
        viewer_id: i64,
        /// `(id, parts)` of every `fetch_anime_page` call.
        page_calls: Mutex<Vec<(i64, crate::trackers::AnimePageParts)>>,
        /// `(id, page)` of every `fetch_characters_page` call.
        character_page_calls: Mutex<Vec<(i64, u32)>>,
        remote: Mutex<Vec<AnimeEntry>>,
        saves: Mutex<Vec<TrackerEntryUpdate>>,
        deletes: Mutex<Vec<(i64, Option<i64>)>>,
        save_error: Mutex<Option<TrackerError>>,
        fetch_error: Mutex<Option<TrackerError>>,
        /// Ids passed to every `fetch_media_details` call.
        details_calls: Mutex<Vec<Vec<i64>>>,
        /// Media returned by `fetch_season_page`, 2 per page.
        season_media: Mutex<Vec<AnimeEntry>>,
        /// `(season, year, page)` of every `fetch_season_page` call.
        season_calls: Mutex<Vec<(String, u32, u32)>>,
        /// Ids of every `fetch_media_metadata` call.
        metadata_calls: Mutex<Vec<i64>>,
        /// Airings returned by `fetch_airing_schedule_page`, 2 per page (unfiltered by range).
        schedule_items: Mutex<Vec<AiringScheduleItem>>,
        /// `(from, to, page)` of every `fetch_airing_schedule_page` call.
        schedule_calls: Mutex<Vec<(i64, i64, u32)>>,
        custom_lists: Mutex<Vec<String>>,
        /// By media id.
        memberships: Mutex<HashMap<i64, RemoteListMembership>>,
        score_format: Mutex<Option<String>>,
        /// The account's list activity; pages hold at most 2.
        activities: Mutex<Vec<RemoteListActivity>>,
        activity_calls: Mutex<Vec<ActivityPageQuery>>,
        /// `fetch_list_activities` fails with this from call number `.0` (0-based) on.
        activity_error: Mutex<Option<(usize, TrackerError)>>,
        /// Media `fetch_media_metadata_batch` knows, by id.
        saga_media: Mutex<HashMap<i64, SeasonalAnime>>,
        /// Ids of every `fetch_media_metadata_batch` call.
        batch_calls: Mutex<Vec<Vec<i64>>>,
        /// Replaces AniList's feature list (a tracker with fewer features).
        features: Option<Vec<crate::trackers::FeatureSupport>>,
        /// Refresh tokens passed to every `refresh_tokens` call.
        refresh_calls: Mutex<Vec<String>>,
        /// `refresh_tokens` fails with this.
        refresh_error: Mutex<Option<TrackerError>>,
    }

    impl Tracker for MockTracker {
        fn descriptor(&self) -> crate::trackers::TrackerDescriptor {
            // Registered in AniList's place
            let mut descriptor = crate::trackers::anilist::AniListPlugin::new().descriptor();
            if let Some(features) = &self.features {
                descriptor.features = features.clone();
            }
            descriptor
        }
        fn auth(&self) -> &dyn crate::trackers::TrackerAuth {
            self
        }
        fn list(&self) -> &dyn crate::trackers::ListSync {
            self
        }
        fn catalog(&self) -> &dyn crate::trackers::Catalog {
            self
        }
        fn extras(&self) -> &dyn crate::trackers::AccountExtras {
            self
        }
    }

    impl crate::trackers::TrackerAuth for MockTracker {
        fn profile<'a>(&'a self, _token: &'a str) -> BoxFuture<'a, Result<TrackerUserProfile, TrackerError>> {
            Box::pin(async { Err(TrackerError::Api("mock".into())) })
        }
        fn viewer_id<'a>(&'a self, _token: &'a str) -> BoxFuture<'a, Result<i64, TrackerError>> {
            Box::pin(async move { Ok(self.viewer_id) })
        }
        fn refresh_tokens<'a>(&'a self, refresh_token: &'a str) -> BoxFuture<'a, Result<AccessTokens, TrackerError>> {
            Box::pin(async move {
                let mut calls = self.refresh_calls.lock().unwrap();
                calls.push(refresh_token.to_string());
                if let Some(e) = self.refresh_error.lock().unwrap().clone() {
                    return Err(e);
                }
                // Rotates: each refresh hands out a new refresh token
                Ok(AccessTokens {
                    access_token: format!("access-{}", calls.len()),
                    refresh_token: Some(format!("refresh-{}", calls.len())),
                    expires_at: Some(chrono::Utc::now().timestamp() + 30 * 86_400),
                })
            })
        }
    }

    impl crate::trackers::ListSync for MockTracker {
        fn fetch_user_list<'a>(
            &'a self,
            _token: &'a str,
            _on_page: crate::trackers::OnListPage<'a>,
        ) -> BoxFuture<'a, Result<RemoteListSnapshot, TrackerError>> {
            Box::pin(async move {
                if let Some(e) = self.fetch_error.lock().unwrap().clone() {
                    return Err(e);
                }
                Ok(RemoteListSnapshot {
                    viewer_id: self.viewer_id,
                    entries: self.remote.lock().unwrap().clone(),
                    custom_lists: self.custom_lists.lock().unwrap().clone(),
                    memberships: self.memberships.lock().unwrap().clone(),
                    score_format: self.score_format.lock().unwrap().clone(),
                })
            })
        }
        fn save_list_entry<'a>(
            &'a self,
            _token: &'a str,
            update: &'a TrackerEntryUpdate,
        ) -> BoxFuture<'a, Result<RemoteEntryState, TrackerError>> {
            Box::pin(async move {
                if let Some(e) = self.save_error.lock().unwrap().clone() {
                    return Err(e);
                }
                self.saves.lock().unwrap().push(update.clone());
                Ok(RemoteEntryState {
                    list_entry_id: 5000 + update.media_id,
                    status: update.status.clone(),
                    progress: update.progress,
                    updated_at: 1_900_000_000,
                })
            })
        }
        fn delete_list_entry<'a>(
            &'a self,
            _token: &'a str,
            media_id: i64,
            list_entry_id: Option<i64>,
        ) -> BoxFuture<'a, Result<(), TrackerError>> {
            Box::pin(async move {
                self.deletes.lock().unwrap().push((media_id, list_entry_id));
                Ok(())
            })
        }
    }

    impl crate::trackers::Catalog for MockTracker {
        fn tracker_name(&self) -> &str {
            "Mock"
        }
        fn fetch_media_details<'a>(
            &'a self,
            ids: &'a [i64],
        ) -> BoxFuture<'a, Result<Vec<AnimeEntry>, TrackerError>> {
            Box::pin(async move {
                self.details_calls.lock().unwrap().push(ids.to_vec());
                Ok(self
                    .remote
                    .lock()
                    .unwrap()
                    .iter()
                    .filter(|e| ids.contains(&e.id))
                    .map(|e| {
                        let mut d = e.clone();
                        d.synopsis = format!("Details {}", e.id);
                        d.genres = vec!["Action".into()];
                        d.remote_entry_id = None;
                        d
                    })
                    .collect())
            })
        }
        fn search_anime<'a>(
            &'a self,
            _query: &'a str,
            _season: Option<&'a str>,
            _year: Option<u32>,
        ) -> BoxFuture<'a, Result<Vec<AnimeEntry>, TrackerError>> {
            Box::pin(async { Ok(vec![]) })
        }
        fn fetch_season_page<'a>(
            &'a self,
            season: &'a str,
            year: u32,
            page: u32,
        ) -> BoxFuture<'a, Result<crate::trackers::SeasonPage, TrackerError>> {
            Box::pin(async move {
                self.season_calls
                    .lock()
                    .unwrap()
                    .push((season.to_string(), year, page));
                let all = self.season_media.lock().unwrap().clone();
                let start = ((page - 1) * 2) as usize;
                let items = all
                    .iter()
                    .skip(start)
                    .take(2)
                    .map(|e| SeasonalAnime {
                        entry: e.clone(),
                        popularity: Some(1000 - e.id as u32),
                        metadata: crate::trackers::MediaMetadata {
                            prequels: Some(vec![]),
                            relations: Some(vec![]),
                            ..Default::default()
                        },
                    })
                    .collect();
                Ok(crate::trackers::SeasonPage {
                    items,
                    has_next_page: start + 2 < all.len(),
                })
            })
        }
        fn fetch_media_metadata<'a>(
            &'a self,
            id: i64,
        ) -> BoxFuture<'a, Result<Option<SeasonalAnime>, TrackerError>> {
            Box::pin(async move {
                self.metadata_calls.lock().unwrap().push(id);
                Ok(Some(SeasonalAnime {
                    entry: test_entry(id, "Fetched"),
                    popularity: Some(5),
                    metadata: crate::trackers::MediaMetadata {
                        favourites: Some(7),
                        relations: Some(vec![]),
                        ..Default::default()
                    },
                }))
            })
        }
        fn fetch_media_metadata_batch<'a>(
            &'a self,
            ids: &'a [i64],
        ) -> BoxFuture<'a, Result<Vec<SeasonalAnime>, TrackerError>> {
            Box::pin(async move {
                self.batch_calls.lock().unwrap().push(ids.to_vec());
                let known = self.saga_media.lock().unwrap();
                Ok(ids.iter().filter_map(|id| known.get(id).cloned()).collect())
            })
        }
        fn fetch_airing_schedule_page<'a>(
            &'a self,
            from: i64,
            to: i64,
            page: u32,
        ) -> BoxFuture<'a, Result<crate::trackers::AiringSchedulePage, TrackerError>> {
            Box::pin(async move {
                self.schedule_calls.lock().unwrap().push((from, to, page));
                let all = self.schedule_items.lock().unwrap().clone();
                let start = ((page - 1) * 2) as usize;
                Ok(crate::trackers::AiringSchedulePage {
                    items: all.iter().skip(start).take(2).cloned().collect(),
                    has_next_page: start + 2 < all.len(),
                })
            })
        }
        fn fetch_anime_page<'a>(
            &'a self,
            id: i64,
            parts: &'a crate::trackers::AnimePageParts,
            token: Option<&'a str>,
        ) -> BoxFuture<'a, Result<crate::trackers::AnimePageFetch, TrackerError>> {
            Box::pin(async move {
                self.page_calls.lock().unwrap().push((id, parts.clone()));
                if parts.following && token.is_none() {
                    return Err(TrackerError::Unauthorized("no token".into()));
                }
                Ok(crate::trackers::AnimePageFetch {
                    media: parts.metadata.then(|| SeasonalAnime {
                        entry: test_entry(id, "Fetched"),
                        popularity: Some(5),
                        metadata: crate::trackers::MediaMetadata {
                            relations: Some(vec![]),
                            ..Default::default()
                        },
                    }),
                    details: parts.details.then(|| crate::trackers::MediaDetails {
                        characters: vec![character(1), character(2)],
                        characters_page: 1,
                        characters_has_more: true,
                        ..Default::default()
                    }),
                    recommendations: parts.recommendations.then(Vec::new),
                    following: parts.following.then(|| crate::trackers::FollowingPage {
                        entries: vec![crate::trackers::FollowingEntry {
                            user_id: 7,
                            user_name: "friend".into(),
                            status: "CURRENT".into(),
                            progress: 3,
                            score: 85.0,
                            ..Default::default()
                        }],
                        has_more: false,
                    }),
                })
            })
        }
        fn fetch_characters_page<'a>(
            &'a self,
            id: i64,
            page: u32,
        ) -> BoxFuture<'a, Result<crate::trackers::CharactersPage, TrackerError>> {
            Box::pin(async move {
                self.character_page_calls.lock().unwrap().push((id, page));
                Ok(crate::trackers::CharactersPage {
                    // One already known (AniList pages can overlap), one new
                    characters: vec![character(2), character(3)],
                    has_more: false,
                })
            })
        }
    }

    impl crate::trackers::AccountExtras for MockTracker {
        fn tracker_name(&self) -> &str {
            "Mock"
        }
        fn create_custom_list<'a>(
            &'a self,
            _token: &'a str,
            name: &'a str,
        ) -> BoxFuture<'a, Result<Vec<String>, TrackerError>> {
            Box::pin(async move {
                let mut lists = self.custom_lists.lock().unwrap();
                if !lists.iter().any(|n| n == name) {
                    lists.push(name.to_string());
                }
                Ok(lists.clone())
            })
        }
        fn delete_custom_list<'a>(
            &'a self,
            _token: &'a str,
            name: &'a str,
        ) -> BoxFuture<'a, Result<Vec<String>, TrackerError>> {
            Box::pin(async move {
                let mut lists = self.custom_lists.lock().unwrap();
                lists.retain(|n| n != name);
                Ok(lists.clone())
            })
        }
        fn rename_custom_list<'a>(
            &'a self,
            _token: &'a str,
            old: &'a str,
            new: &'a str,
        ) -> BoxFuture<'a, Result<Vec<String>, TrackerError>> {
            Box::pin(async move {
                let mut lists = self.custom_lists.lock().unwrap();
                for n in lists.iter_mut().filter(|n| *n == old) {
                    *n = new.to_string();
                }
                Ok(lists.clone())
            })
        }
        fn fetch_list_activities<'a>(
            &'a self,
            _token: &'a str,
            query: &'a ActivityPageQuery,
        ) -> BoxFuture<'a, Result<ActivityPage, TrackerError>> {
            Box::pin(async move {
                let call = {
                    let mut calls = self.activity_calls.lock().unwrap();
                    calls.push(query.clone());
                    calls.len() - 1
                };
                if let Some((from, e)) = self.activity_error.lock().unwrap().clone() {
                    if call >= from {
                        return Err(e);
                    }
                }
                let mut all: Vec<RemoteListActivity> = self
                    .activities
                    .lock()
                    .unwrap()
                    .iter()
                    .filter(|a| query.created_before.map_or(true, |b| a.created_at < b))
                    .filter(|a| query.created_after.map_or(true, |b| a.created_at > b))
                    .cloned()
                    .collect();
                all.sort_by_key(|a| if query.oldest_first { a.id } else { -a.id });
                let n = query.per_page.min(2) as usize;
                Ok(ActivityPage {
                    has_next_page: all.len() > n,
                    items: all.into_iter().take(n).collect(),
                })
            })
        }
    }

    /// Name and payload, as the React front-end gets them
    type Events = Arc<Mutex<Vec<(String, Value)>>>;

    const EVENT_SYNC_STARTED: &str = "tracker-sync-started";
    const EVENT_SYNC_PROGRESS: &str = "tracker-sync-progress";
    const EVENT_LIST_SYNCED: &str = "tracker-list-synced";
    const EVENT_SYNC_FAILED: &str = "tracker-sync-failed";
    const EVENT_SYNC_ERROR: &str = "tracker-sync-error";
    const EVENT_AUTH_INVALID: &str = "tracker-auth-invalid";
    const EVENT_ENTRY_SYNCED: &str = "tracker-entry-synced";
    const EVENT_LIBRARY_CHANGED: &str = "library-changed";
    const EVENT_ACCOUNT_SWITCHED: &str = "tracker-account-switched";
    const EVENT_HISTORY_PROGRESS: &str = "anilist-history-progress";
    const EVENT_HISTORY_UPDATED: &str = "anilist-history-updated";

    fn service(db: Arc<Database>, mock: Arc<MockTracker>) -> (Arc<TrackerSyncService>, Events) {
        let mut trackers = TrackerRegistry::new();
        trackers.register(mock);
        let events: Events = Arc::new(Mutex::new(Vec::new()));
        let sink = events.clone();
        let emit: EventSink = Arc::new(move |event: CoreEvent| {
            sink.lock().unwrap().push((event.name().to_string(), event.payload()));
        });
        let svc = TrackerSyncService::new(db, Arc::new(trackers), emit, Arc::new(Mutex::new(None)))
            .with_min_request_interval(Duration::from_millis(0))
            .with_history_pacing(Duration::ZERO, 0)
            .with_custom_list_push_delay(Duration::ZERO);
        (Arc::new(svc), events)
    }

    /// The mock under another tracker id, with the default request spacing.
    struct OtherTracker(Arc<MockTracker>);

    impl Tracker for OtherTracker {
        fn descriptor(&self) -> crate::trackers::TrackerDescriptor {
            crate::trackers::TrackerDescriptor {
                id: "other".into(),
                name: "Other".into(),
                ..self.0.descriptor()
            }
        }
        fn auth(&self) -> &dyn crate::trackers::TrackerAuth {
            &*self.0
        }
        fn list(&self) -> &dyn crate::trackers::ListSync {
            &*self.0
        }
        fn catalog(&self) -> &dyn crate::trackers::Catalog {
            &*self.0
        }
        fn extras(&self) -> &dyn crate::trackers::AccountExtras {
            &*self.0
        }
    }

    #[test]
    fn each_tracker_gets_its_own_rate_limiter() {
        let db = Arc::new(Database::open_in_memory().unwrap());
        let anilist: Arc<dyn Tracker> = Arc::new(crate::trackers::anilist::AniListPlugin::new());
        let other: Arc<dyn Tracker> = Arc::new(OtherTracker(Arc::new(MockTracker::default())));
        let emit: EventSink = Arc::new(|_: CoreEvent| {});
        let svc = TrackerSyncService::new(db, Arc::new(TrackerRegistry::new()), emit, Arc::new(Mutex::new(None)));

        let a = svc.limiter(&anilist);
        assert!(Arc::ptr_eq(&a, &svc.limiter(&anilist)), "one tracker always gets the same limiter");
        let b = svc.limiter(&other);
        assert!(!Arc::ptr_eq(&a, &b), "another tracker never waits on AniList's");
        assert_eq!(a.min_interval, Duration::from_millis(700));
        assert_eq!(b.min_interval, crate::trackers::DEFAULT_MIN_REQUEST_INTERVAL);
    }

    fn character(id: i64) -> crate::trackers::CharacterRole {
        crate::trackers::CharacterRole {
            id,
            name: format!("Character {id}"),
            role: "MAIN".into(),
            ..Default::default()
        }
    }

    fn account(user_id: i64, token: &str) -> TrackerAccount {
        TrackerAccount {
            tracker: "anilist".into(),
            user_id,
            username: String::new(),
            avatar_url: None,
            access_token: token.into(),
            refresh_token: None,
            expires_at: None,
        }
    }

    fn sign_in(db: &Database, user_id: i64) {
        db.set_tracker_account(&account(user_id, "token")).unwrap();
    }

    fn names(events: &Events) -> Vec<String> {
        events.lock().unwrap().iter().map(|(n, _)| n.clone()).collect()
    }

    async fn wait_until(mut cond: impl FnMut() -> bool) {
        for _ in 0..200 {
            if cond() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("condition not reached");
    }

    #[test]
    fn season_helpers_follow_broadcast_quarters() {
        assert_eq!(current_season(2026, 1), ("WINTER", 2026));
        assert_eq!(current_season(2026, 6), ("SPRING", 2026));
        assert_eq!(current_season(2026, 9), ("SUMMER", 2026));
        assert_eq!(current_season(2026, 10), ("FALL", 2026));
        assert_eq!(current_season(2026, 12), ("FALL", 2026));

        assert!(season_index("fall", 2026) > season_index("SUMMER", 2026));
        assert!(season_index("WINTER", 2027) > season_index("FALL", 2026));
        assert_eq!(season_index("AUTUMN", 2026), None);

        // Today: 2026-10-28 → Fall 2026
        assert!(season_is_past("SUMMER", 2026, 2026, 10));
        assert!(season_is_past("FALL", 2025, 2026, 10));
        assert!(!season_is_past("FALL", 2026, 2026, 10));
        assert!(!season_is_past("WINTER", 2027, 2026, 10));

        let day = 24 * 60 * 60;
        assert!(!season_cache_is_stale(false, 1_000, 1_000 + day - 1));
        assert!(season_cache_is_stale(false, 1_000, 1_000 + day + 1));
        assert!(!season_cache_is_stale(true, 1_000, 1_000 + 100 * day));
    }

    #[tokio::test]
    async fn fetch_season_pages_through_and_caches() {
        let db = Arc::new(Database::open_in_memory().unwrap());
        let mock = Arc::new(MockTracker::default());
        *mock.season_media.lock().unwrap() = (1..=5)
            .map(|id| test_entry(id, &format!("Show {}", id)))
            .collect();
        let (svc, _events) = service(db.clone(), mock.clone());

        let first = svc.fetch_season("summer", 2025, false).await.unwrap();
        assert!(!first.from_cache);
        assert_eq!(first.season, "SUMMER");
        assert_eq!(first.items.len(), 5);
        assert_eq!(first.items[0].popularity, Some(999));
        assert_eq!(mock.season_calls.lock().unwrap().len(), 3);
        // Browsing never creates list entries
        assert!(db.list_anime_entries().unwrap().is_empty());

        // Second call is served from the cache without touching the tracker (past season → never stale)
        let cached = svc.fetch_season("SUMMER", 2025, false).await.unwrap();
        assert!(cached.from_cache);
        assert!(!cached.stale);
        assert_eq!(cached.items.len(), 5);
        assert_eq!(cached.items[2].entry.title_romaji, "Show 3");
        assert_eq!(mock.season_calls.lock().unwrap().len(), 3);

        // Forced refresh refetches and replaces the snapshot
        mock.season_media.lock().unwrap().truncate(1);
        let refreshed = svc.fetch_season("SUMMER", 2025, true).await.unwrap();
        assert!(!refreshed.from_cache);
        assert_eq!(refreshed.items.len(), 1);
        assert_eq!(db.get_season_cache("SUMMER", 2025).unwrap().unwrap().1.len(), 1);
        assert_eq!(
            db.list_cached_seasons().unwrap(),
            vec![crate::db::CachedSeason {
                season: "SUMMER".into(),
                year: 2025,
                fetched_at: refreshed.fetched_at,
            }]
        );

        assert!(svc.fetch_season("AUTUMN", 2025, false).await.is_err());
    }

    #[tokio::test]
    async fn season_cached_without_prequels_refreshes_once() {
        let db = Arc::new(Database::open_in_memory().unwrap());
        let mock = Arc::new(MockTracker::default());
        *mock.season_media.lock().unwrap() = vec![test_entry(1, "Show")];
        let (svc, _events) = service(db.clone(), mock.clone());

        // A payload written before the field existed reads as `None`, past season or not
        let old = SeasonalAnime {
            entry: test_entry(1, "Show"),
            popularity: Some(1),
            metadata: Default::default(),
        };
        db.put_season_cache("SUMMER", 2025, 1_000, &[old]).unwrap();
        assert!(svc.fetch_season("SUMMER", 2025, false).await.unwrap().stale);

        // The refresh the frontend then runs stores it, and it isn't stale again
        svc.fetch_season("SUMMER", 2025, true).await.unwrap();
        assert!(!svc.fetch_season("SUMMER", 2025, false).await.unwrap().stale);
    }

    #[test]
    fn schedule_staleness_only_applies_to_unfinished_ranges() {
        let h = 60 * 60;
        // Range still running: stale after 6h
        assert!(!schedule_cache_is_stale(10_000_000, 1_000, 1_000 + 6 * h - 1));
        assert!(schedule_cache_is_stale(10_000_000, 1_000, 1_000 + 6 * h + 1));
        // Range already over: never stale
        assert!(!schedule_cache_is_stale(5_000, 1_000, 1_000 + 100 * h));
    }

    #[tokio::test]
    async fn fetch_airing_schedule_pages_through_and_caches() {
        let db = Arc::new(Database::open_in_memory().unwrap());
        let mock = Arc::new(MockTracker::default());
        let (from, to) = (1_000_000, 1_000_000 + 7 * 86_400);
        let airing = |id: i64, ep: u32, at: i64| AiringScheduleItem {
            episode: ep,
            airing_at: at,
            media: test_entry(id, &format!("Show {}", id)),
            country: Some("JP".into()),
        };
        *mock.schedule_items.lock().unwrap() = vec![
            airing(1, 3, from + 7_200),
            airing(2, 1, from + 3_600),
            airing(1, 3, from + 7_200), // duplicate across pages
            airing(3, 9, to),           // outside the range (end is exclusive)
            airing(4, 2, from),
        ];
        let (svc, _events) = service(db.clone(), mock.clone());

        let first = svc.fetch_airing_schedule(from, to, false).await.unwrap();
        assert!(!first.from_cache);
        let order: Vec<_> = first.items.iter().map(|it| (it.media.id, it.episode)).collect();
        assert_eq!(order, vec![(4, 2), (2, 1), (1, 3)]);
        assert_eq!(mock.schedule_calls.lock().unwrap().len(), 3);
        // Browsing never creates list entries or metadata rows
        assert!(db.list_anime_entries().unwrap().is_empty());
        assert!(db.get_media_metadata(1).unwrap().is_none());

        // Served from the cache without touching the tracker
        let cached = svc.fetch_airing_schedule(from, to, false).await.unwrap();
        assert!(cached.from_cache);
        assert_eq!(cached.items.len(), 3);
        assert_eq!(cached.items[2].media.title_romaji, "Show 1");
        assert_eq!(mock.schedule_calls.lock().unwrap().len(), 3);

        // A different end for the same start is a miss; a forced refresh replaces the snapshot
        mock.schedule_items.lock().unwrap().truncate(1);
        let refreshed = svc.fetch_airing_schedule(from, to, true).await.unwrap();
        assert!(!refreshed.from_cache);
        assert_eq!(refreshed.items.len(), 1);
        assert!(db.get_airing_schedule_cache(from, to - 3_600).unwrap().is_none());

        assert!(svc.fetch_airing_schedule(to, from, false).await.is_err());
        assert!(svc.fetch_airing_schedule(from, from + 30 * 86_400, false).await.is_err());
    }

    #[tokio::test]
    async fn pull_flushes_queues_then_merges() {
        let db = Arc::new(Database::open_in_memory().unwrap());
        sign_in(&db, 42);
        let mut pending = test_entry(1, "Pending");
        pending.user_status = "CURRENT".into();
        pending.user_progress = 3;
        pending.sync_pending = true;
        let gone = test_entry(2, "Gone Remotely");
        let mut to_delete = test_entry(3, "Deleted Locally");
        to_delete.remote_entry_id = Some(333);
        db.upsert_anime_entries_batch(&[pending, gone, to_delete]).unwrap();
        db.delete_entries_with_tombstones(&[3]).unwrap();

        let mock = Arc::new(MockTracker {
            viewer_id: 42,
            ..Default::default()
        });
        let mut remote_pending = test_entry(1, "Pending");
        remote_pending.user_progress = 1;
        remote_pending.updated_at = 1_000;
        let mut remote_new = test_entry(4, "New Remote");
        remote_new.updated_at = 1_000;
        // Remote still has the locally-deleted entry (its delete is flushed first, but the mock snapshot is static)
        let remote_tomb = test_entry(3, "Deleted Locally");
        *mock.remote.lock().unwrap() = vec![remote_pending, remote_new, remote_tomb];

        let (svc, events) = service(db.clone(), mock.clone());
        let summary = svc.pull("startup").await.unwrap();

        assert_eq!(summary.remote_deleted, 1);
        assert_eq!(summary.pushed, 1);
        assert_eq!(summary.push_failed, 0);
        assert_eq!(summary.added, 2); // entry 4, plus entry 3 again since its tombstone is gone
        assert_eq!(summary.deleted, 1); // entry 2
        assert_eq!(*mock.deletes.lock().unwrap(), vec![(3, Some(333))]);
        assert_eq!(mock.saves.lock().unwrap()[0].progress, 3);
        // No local membership edit: AniList's custom lists are left alone
        assert_eq!(mock.saves.lock().unwrap()[0].custom_lists, None);
        assert_eq!(mock.saves.lock().unwrap()[0].hidden_from_status_lists, None);

        // Pushed entry: no longer pending, adopted remote updatedAt, kept local progress
        let e1 = db.get_anime_entry_by_id(1).unwrap();
        assert!(!e1.sync_pending);
        assert_eq!(e1.user_progress, 3);
        assert_eq!(e1.remote_entry_id, Some(5001));
        assert!(db.get_anime_entry_by_id(2).is_err());
        // Delta: entry 1 kept local and had nothing to write; 3 and 4 were inserted; 2 removed
        let mut changed: Vec<i64> = summary.changed.iter().map(|e| e.id).collect();
        changed.sort_unstable();
        assert_eq!(changed, vec![3, 4]);
        assert_eq!(summary.removed_ids, vec![2]);
        assert_eq!(summary.kept_local, 1);
        let mut detail_ids: Vec<i64> = mock.details_calls.lock().unwrap().concat();
        detail_ids.sort_unstable();
        assert_eq!(detail_ids, vec![3, 4]);
        assert!(summary.changed.iter().all(|e| e.synopsis.starts_with("Details ")));

        let n = names(&events);
        assert_eq!(n.first().map(String::as_str), Some(EVENT_SYNC_STARTED));
        assert_eq!(n.last().map(String::as_str), Some(EVENT_LIST_SYNCED));
        assert!(n.iter().any(|x| x == EVENT_ENTRY_SYNCED));
        let status = svc.status();
        assert!(!status.in_progress);
        assert!(status.last_synced_at.is_some());
        assert_eq!(status.pending_count, 0);
        assert_eq!(status.pending_deletions, 0);
    }

    #[tokio::test]
    async fn create_custom_list_needs_owner_sign_in_and_keeps_remote_lists() {
        let db = Arc::new(Database::open_in_memory().unwrap());
        let mock = Arc::new(MockTracker {
            viewer_id: 42,
            ..Default::default()
        });
        let (svc, _events) = service(db.clone(), mock.clone());

        // Signed out / empty name: nothing is sent
        assert!(svc.create_custom_list("Favs".into()).await.is_err());
        sign_in(&db, 42);
        assert!(svc.create_custom_list("   ".into()).await.is_err());
        assert!(mock.custom_lists.lock().unwrap().is_empty());

        // A list made on AniList since the last pull survives (the tracker's names are stored)
        *mock.custom_lists.lock().unwrap() = vec!["Made elsewhere".into()];
        let state = svc.create_custom_list("  Favs ".into()).await.unwrap();
        assert_eq!(state.names, vec!["Made elsewhere", "Favs"]);
        assert_eq!(db.get_custom_lists().unwrap().names, vec!["Made elsewhere", "Favs"]);

        // Duplicates (ignoring case) are rejected locally
        assert!(svc.create_custom_list("favs".into()).await.is_err());
        assert_eq!(mock.custom_lists.lock().unwrap().len(), 2);

        // Another account's token never writes
        sign_in(&db, 7);
        assert!(svc.create_custom_list("Other".into()).await.is_err());
        assert!(svc.delete_custom_list("Favs".into()).await.is_err());
        assert_eq!(mock.custom_lists.lock().unwrap().len(), 2);
        sign_in(&db, 42);

        // Deleting drops the list and its memberships locally, without queueing a push
        db.upsert_anime_entry(&test_entry(1, "Alpha")).unwrap();
        svc.set_custom_lists(CustomListChange {
            anime_ids: vec![1],
            toggles: vec![
                CustomListToggle { name: "Favs".into(), enabled: true },
                CustomListToggle { name: "Made elsewhere".into(), enabled: true },
            ],
            hidden_from_status_lists: Some(true),
        })
        .await
        .unwrap();
        wait_until(|| !db.get_anime_entry_by_id(1).unwrap().sync_pending).await;
        assert!(svc.delete_custom_list("Nope".into()).await.is_err());
        let state = svc.delete_custom_list("Favs".into()).await.unwrap();
        assert_eq!(state.names, vec!["Made elsewhere"]);
        assert_eq!(state.members[0].lists, vec!["Made elsewhere"]);
        assert!(state.members[0].hidden_from_status_lists);
        let state = svc.delete_custom_list("Made elsewhere".into()).await.unwrap();
        assert!(state.names.is_empty() && state.members.is_empty());
        assert!(mock.custom_lists.lock().unwrap().is_empty());
        assert!(!db.get_anime_entry_by_id(1).unwrap().sync_pending);
    }

    #[tokio::test]
    async fn rename_custom_list_keeps_memberships_and_unsent_edits() {
        let db = Arc::new(Database::open_in_memory().unwrap());
        let mock = Arc::new(MockTracker {
            viewer_id: 42,
            ..Default::default()
        });
        let (svc, _events) = service(db.clone(), mock.clone());
        sign_in(&db, 42);
        svc.create_custom_list("Favs".into()).await.unwrap();
        svc.create_custom_list("Later".into()).await.unwrap();
        db.upsert_anime_entry(&test_entry(1, "Alpha")).unwrap();
        db.upsert_anime_entry(&test_entry(2, "Beta")).unwrap();
        svc.set_custom_lists(CustomListChange {
            anime_ids: vec![1],
            toggles: vec![CustomListToggle { name: "Favs".into(), enabled: true }],
            hidden_from_status_lists: None,
        })
        .await
        .unwrap();
        wait_until(|| !db.get_anime_entry_by_id(1).unwrap().sync_pending).await;
        // An edit made signed out stays unsent (dirty) and must follow the rename too
        db.apply_custom_list_change(
            &CustomListChange {
                anime_ids: vec![2],
                toggles: vec![CustomListToggle { name: "Favs".into(), enabled: true }],
                hidden_from_status_lists: None,
            },
            0,
        )
        .unwrap();
        let saves_before = mock.saves.lock().unwrap().len();

        // Taken (ignoring case) or missing: rejected before anything is sent
        assert!(svc.rename_custom_list("Favs".into(), "later".into()).await.is_err());
        assert!(svc.rename_custom_list("Nope".into(), "New".into()).await.is_err());
        assert!(svc.rename_custom_list("Favs".into(), "  ".into()).await.is_err());

        let state = svc.rename_custom_list("Favs".into(), " Best ".into()).await.unwrap();
        assert_eq!(state.names, vec!["Best", "Later"]);
        assert_eq!(*mock.custom_lists.lock().unwrap(), vec!["Best", "Later"]);
        let lists_of = |id: i64| state.members.iter().find(|m| m.anime_id == id).unwrap().lists.clone();
        assert_eq!(lists_of(1), vec!["Best"]);
        assert_eq!(lists_of(2), vec!["Best"]);
        assert_eq!(db.dirty_custom_lists(2).unwrap().unwrap().lists, vec!["Best"]);
        // Nothing is pushed: AniList moved the entries itself
        assert_eq!(mock.saves.lock().unwrap().len(), saves_before);
    }

    #[tokio::test]
    async fn custom_list_edits_in_a_burst_are_one_push() {
        let db = Arc::new(Database::open_in_memory().unwrap());
        let mock = Arc::new(MockTracker {
            viewer_id: 42,
            ..Default::default()
        });
        let (svc, _events) = service(db.clone(), mock.clone());
        let svc = Arc::new(
            Arc::try_unwrap(svc)
                .ok()
                .unwrap()
                .with_custom_list_push_delay(Duration::from_millis(100)),
        );
        sign_in(&db, 42);
        svc.create_custom_list("Favs".into()).await.unwrap();
        svc.create_custom_list("Later".into()).await.unwrap();
        db.upsert_anime_entry(&test_entry(1, "Alpha")).unwrap();
        let toggle = |name: &str, enabled: bool| CustomListChange {
            anime_ids: vec![1],
            toggles: vec![CustomListToggle { name: name.into(), enabled }],
            hidden_from_status_lists: None,
        };
        svc.set_custom_lists(toggle("Favs", true)).await.unwrap();
        svc.set_custom_lists(toggle("Favs", false)).await.unwrap();
        svc.set_custom_lists(toggle("Later", true)).await.unwrap();
        // Written locally right away
        assert_eq!(db.dirty_custom_lists(1).unwrap().unwrap().lists, vec!["Later"]);
        wait_until(|| !db.get_anime_entry_by_id(1).unwrap().sync_pending).await;
        tokio::time::sleep(Duration::from_millis(150)).await;
        let saves = mock.saves.lock().unwrap();
        assert_eq!(saves.len(), 1);
        assert_eq!(saves[0].custom_lists, Some(vec!["Later".to_string()]));
    }

    #[tokio::test]
    async fn pull_stores_score_format_and_account_switch_clears_it() {
        let db = Arc::new(Database::open_in_memory().unwrap());
        sign_in(&db, 42);
        let mock = Arc::new(MockTracker {
            viewer_id: 42,
            ..Default::default()
        });
        *mock.remote.lock().unwrap() = vec![test_entry(1, "Alpha")];
        let (svc, _events) = service(db.clone(), mock.clone());

        // Not reported: the stored (default) format stays
        let summary = svc.pull("startup").await.unwrap();
        assert_eq!(summary.score_format.as_deref(), Some("POINT_100"));

        *mock.score_format.lock().unwrap() = Some("POINT_10_DECIMAL".into());
        let summary = svc.pull("manual").await.unwrap();
        assert_eq!(summary.score_format.as_deref(), Some("POINT_10_DECIMAL"));
        assert_eq!(db.score_format().unwrap(), "POINT_10_DECIMAL");
        assert!(!db.set_score_format("POINT_10_DECIMAL").unwrap());

        db.switch_account(&crate::db::ListOwner::new("anilist", 7)).unwrap();
        assert_eq!(db.score_format().unwrap(), "POINT_100");
    }

    #[tokio::test]
    async fn custom_lists_pull_diff_only_edit_push_and_keep_unsent_edits() {
        let db = Arc::new(Database::open_in_memory().unwrap());
        sign_in(&db, 42);
        let mock = Arc::new(MockTracker {
            viewer_id: 42,
            ..Default::default()
        });
        let mut a = test_entry(1, "Alpha");
        a.updated_at = 1_000;
        let mut b = test_entry(2, "Beta");
        b.updated_at = 1_000;
        *mock.remote.lock().unwrap() = vec![a, b];
        *mock.custom_lists.lock().unwrap() = vec!["Favs".into(), "Later".into()];
        mock.memberships.lock().unwrap().insert(
            1,
            RemoteListMembership {
                lists: vec!["Favs".into()],
                hidden_from_status_lists: false,
            },
        );
        let (svc, _events) = service(db.clone(), mock.clone());

        let summary = svc.pull("startup").await.unwrap();
        assert!(summary.custom_lists_changed);
        let state = db.get_custom_lists().unwrap();
        assert_eq!(state.names, vec!["Favs", "Later"]);
        assert_eq!(state.members.len(), 1);
        assert_eq!(state.members[0].anime_id, 1);
        assert_eq!(state.members[0].lists, vec!["Favs"]);

        // Nothing changed remotely: nothing to write
        let summary = svc.pull("manual").await.unwrap();
        assert!(!summary.custom_lists_changed);
        assert!(summary.changed.is_empty());

        // Unknown list names are rejected
        let bad = CustomListChange {
            anime_ids: vec![2],
            toggles: vec![CustomListToggle {
                name: "Nope".into(),
                enabled: true,
            }],
            hidden_from_status_lists: None,
        };
        assert!(svc.set_custom_lists(bad).await.is_err());

        // A local edit is queued, pushed with the full set and then no longer dirty
        let state = svc
            .set_custom_lists(CustomListChange {
                anime_ids: vec![2],
                toggles: vec![CustomListToggle {
                    name: "Later".into(),
                    enabled: true,
                }],
                hidden_from_status_lists: Some(true),
            })
            .await
            .unwrap();
        let member = state.members.iter().find(|m| m.anime_id == 2).unwrap();
        assert_eq!(member.lists, vec!["Later"]);
        assert!(member.hidden_from_status_lists);
        wait_until(|| mock.saves.lock().unwrap().iter().any(|s| s.media_id == 2)).await;
        let save = mock.saves.lock().unwrap().last().cloned().unwrap();
        assert_eq!(save.custom_lists, Some(vec!["Later".to_string()]));
        assert_eq!(save.hidden_from_status_lists, Some(true));
        wait_until(|| !db.get_anime_entry_by_id(2).unwrap().sync_pending).await;
        assert_eq!(db.dirty_custom_lists(2).unwrap(), None);

        // An unsent edit (push fails) survives a pull whose remote state differs
        *mock.save_error.lock().unwrap() = Some(TrackerError::Network("offline".into()));
        svc.set_custom_lists(CustomListChange {
            anime_ids: vec![1],
            toggles: vec![
                CustomListToggle {
                    name: "Favs".into(),
                    enabled: false,
                },
                CustomListToggle {
                    name: "Later".into(),
                    enabled: true,
                },
            ],
            hidden_from_status_lists: None,
        })
        .await
        .unwrap();
        svc.pull("manual").await.unwrap();
        let state = db.get_custom_lists().unwrap();
        let m1 = state.members.iter().find(|m| m.anime_id == 1).unwrap();
        assert_eq!(m1.lists, vec!["Later"]);
        assert!(db.dirty_custom_lists(1).unwrap().is_some());
        assert!(db.get_anime_entry_by_id(1).unwrap().sync_pending);

        // A list deleted on AniList drops out of unsent edits; removed from every list = not hidden
        *mock.custom_lists.lock().unwrap() = vec!["Favs".into()];
        mock.memberships.lock().unwrap().remove(&1);
        svc.pull("manual").await.unwrap();
        let state = db.get_custom_lists().unwrap();
        assert_eq!(state.names, vec!["Favs"]);
        assert!(state.members.iter().all(|m| m.anime_id != 1));
        assert_eq!(
            db.dirty_custom_lists(1).unwrap().map(|m| m.lists),
            Some(Vec::<String>::new())
        );
    }

    fn insert_local_file(db: &Database, file: &str, title: &str, ep: u32, matched: Option<i64>) {
        let conn = db.conn.lock().unwrap();
        conn.execute(
            "INSERT OR IGNORE INTO library_folders (id, path, label, drive_root) VALUES (1, 'C:/lib', 'lib', 'C:')",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO local_episodes (folder_id, file_path, file_name, drive_root, parsed_title, normalized_title, episode_number, matched_anime_id, match_kind)
             VALUES (1, ?1, ?1, 'C:', ?2, ?3, ?4, ?5, ?6)",
            rusqlite::params![
                file,
                title,
                crate::detection::anitomy::normalize_anime_title(title),
                ep,
                matched,
                matched.map(|_| "title")
            ],
        )
        .unwrap();
    }

    fn matched_of(db: &Database, file: &str) -> Option<i64> {
        db.conn
            .lock()
            .unwrap()
            .query_row(
                "SELECT matched_anime_id FROM local_episodes WHERE file_path = ?1",
                [file],
                |r| r.get(0),
            )
            .unwrap()
    }

    #[tokio::test]
    async fn pull_progress_counts_sent_changes_and_rate_limit_waits() {
        let events: Events = Arc::new(Mutex::new(Vec::new()));
        let sink = events.clone();
        let progress = PullProgress::new(Arc::new(move |event: CoreEvent| {
            sink.lock().unwrap().push((event.name().to_string(), event.payload()));
        }));
        // A flush outside a pull reports nothing
        progress.sent_one();
        assert!(events.lock().unwrap().is_empty());

        progress.start("manual");
        progress.sent_one(); // not sending yet: not counted
        progress.step(SyncStep::Sending, Some(2));
        progress.sent_one();
        progress.waiting(Some(5_000));
        let now = progress.running().unwrap();
        assert_eq!((now.done, now.total, now.waiting_until_ms), (1, Some(2), Some(5_000)));
        progress.waiting(None);
        // A late page count of another step doesn't show
        let sent = events.lock().unwrap().len();
        progress.step(SyncStep::Merging, None);
        progress.count(SyncStep::Fetching, 100);
        assert_eq!(progress.running().unwrap().done, 0);
        assert_eq!(events.lock().unwrap().len(), sent + 1);
        progress.end();
        assert!(progress.running().is_none());
    }

    #[tokio::test]
    async fn pull_returns_delta_and_matches_only_new_entries_in_background() {
        let db = Arc::new(Database::open_in_memory().unwrap());
        sign_in(&db, 42);
        let mut alpha = test_entry(1, "Alpha Show");
        alpha.user_status = "CURRENT".into();
        alpha.user_progress = 2;
        alpha.updated_at = 100;
        alpha.synopsis = "Stored synopsis".into();
        db.upsert_anime_entries_batch(&[alpha.clone(), test_entry(5, "Old Entry")])
            .unwrap();
        // A file already matched by its title (to an id the new entry would not change) + unmatched files
        insert_local_file(&db, "C:/lib/alpha-01.mkv", "Brand New Show", 1, Some(1));
        insert_local_file(&db, "C:/lib/[Group] Brand New Show - 02.mkv", "Brand New Show", 2, None);
        insert_local_file(&db, "C:/lib/other-01.mkv", "Unrelated Thing", 1, None);

        let mock = Arc::new(MockTracker {
            viewer_id: 42,
            ..Default::default()
        });
        let mut remote_alpha = alpha.clone();
        remote_alpha.synopsis = String::new(); // light fetch carries no synopsis
        let mut remote_new = test_entry(2, "Brand New Show");
        remote_new.user_status = "CURRENT".into();
        remote_new.updated_at = 1_000;
        *mock.remote.lock().unwrap() = vec![remote_alpha.clone(), remote_new];
        let (svc, events) = service(db.clone(), mock.clone());

        let summary = svc.pull("manual").await.unwrap();
        assert_eq!(summary.added, 1);
        assert_eq!(summary.deleted, 1);
        assert_eq!(summary.changed.len(), 1);
        assert_eq!(summary.changed[0].id, 2);
        assert_eq!(summary.changed[0].synopsis, "Details 2");
        assert_eq!(summary.removed_ids, vec![5]);
        assert_eq!(*mock.details_calls.lock().unwrap(), vec![vec![2]]);
        assert_eq!(db.get_anime_entry_by_id(1).unwrap().synopsis, "Stored synopsis");

        // Its progress: nothing was queued, so there is no sending step
        let mut steps: Vec<String> = events
            .lock()
            .unwrap()
            .iter()
            .filter(|(n, _)| n == EVENT_SYNC_PROGRESS)
            .map(|(_, v)| v["step"].as_str().unwrap().to_string())
            .collect();
        steps.dedup();
        assert_eq!(steps, vec!["connecting", "fetching", "merging", "details"]);
        assert!(svc.status().progress.is_none());

        // The event carries the same delta
        let synced = events
            .lock()
            .unwrap()
            .iter()
            .find(|(n, _)| n == EVENT_LIST_SYNCED)
            .map(|(_, v)| v.clone())
            .unwrap();
        assert_eq!(synced["changed"][0]["id"], 2);
        assert_eq!(synced["removed_ids"], json!([5]));
        assert!(synced.get("entries").is_none());

        // Background matching binds the unmatched file to the new entry; matched files are untouched
        wait_until(|| names(&events).iter().any(|n| n == EVENT_LIBRARY_CHANGED)).await;
        assert_eq!(matched_of(&db, "C:/lib/[Group] Brand New Show - 02.mkv"), Some(2));
        assert_eq!(matched_of(&db, "C:/lib/alpha-01.mkv"), Some(1));
        assert_eq!(matched_of(&db, "C:/lib/other-01.mkv"), None);
        let lib_event = events
            .lock()
            .unwrap()
            .iter()
            .find(|(n, _)| n == EVENT_LIBRARY_CHANGED)
            .map(|(_, v)| v.clone())
            .unwrap();
        assert_eq!(lib_event["matched_files"], 1);
        assert_eq!(lib_event["newly_parsed"], 0);

        // Second pull with an unchanged remote list: empty delta, no detail fetch, no matching
        events.lock().unwrap().clear();
        let summary = svc.pull("manual").await.unwrap();
        assert!(summary.changed.is_empty());
        assert!(summary.removed_ids.is_empty());
        assert_eq!(summary.added + summary.updated_from_remote + summary.deleted, 0);
        assert_eq!(mock.details_calls.lock().unwrap().len(), 1);
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert!(!names(&events).iter().any(|n| n == EVENT_LIBRARY_CHANGED));
    }

    #[tokio::test]
    async fn pull_refuses_viewer_mismatch_and_requires_token() {
        let db = Arc::new(Database::open_in_memory().unwrap());
        let mock = Arc::new(MockTracker {
            viewer_id: 7,
            ..Default::default()
        });
        let (svc, _events) = service(db.clone(), mock.clone());
        assert_eq!(svc.pull("manual").await.unwrap_err(), "Not signed in");

        // Token belongs to viewer 7 but the stored account is 42: nothing is flushed or merged
        sign_in(&db, 42);
        let mut local = test_entry(2, "Local");
        local.sync_pending = true;
        db.upsert_anime_entry(&local).unwrap();
        *mock.remote.lock().unwrap() = vec![test_entry(9, "Other")];
        assert!(svc.pull("manual").await.unwrap_err().contains("belongs to anilist user 42"));
        assert!(db.get_anime_entry_by_id(2).unwrap().sync_pending);
        assert!(db.get_anime_entry_by_id(9).is_err());
        assert!(mock.saves.lock().unwrap().is_empty());

        // Same for a list owned by another account than the signed-in one
        sign_in(&db, 7);
        db.set_list_owner(&crate::db::ListOwner::new("anilist", 42)).unwrap();
        assert!(svc.pull("manual").await.unwrap_err().contains("belongs to anilist user 42"));
        assert!(mock.saves.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn failed_push_stays_pending_and_reports_auth() {
        let db = Arc::new(Database::open_in_memory().unwrap());
        sign_in(&db, 42);
        let mut e = test_entry(1, "Alpha");
        e.episodes = Some(12);
        db.upsert_anime_entry(&e).unwrap();
        let mock = Arc::new(MockTracker {
            viewer_id: 42,
            ..Default::default()
        });
        *mock.save_error.lock().unwrap() = Some(TrackerError::Unauthorized("bad token".into()));
        let (svc, events) = service(db.clone(), mock.clone());

        let updated = svc.apply_local_update(step_for(1, 1)).await.unwrap();
        assert!(updated.sync_pending);
        assert_eq!(updated.user_status, "CURRENT");
        wait_until(|| names(&events).iter().any(|n| n == EVENT_AUTH_INVALID)).await;
        let n = names(&events);
        assert!(n.iter().any(|x| x == EVENT_SYNC_ERROR));
        let err = events
            .lock()
            .unwrap()
            .iter()
            .find(|(n, _)| n == EVENT_SYNC_ERROR)
            .map(|(_, v)| v.clone())
            .unwrap();
        assert_eq!(err["kind"], "unauthorized");
        assert_eq!(err["operation"], "save");
        assert_eq!(err["anime_id"], 1);
        assert!(db.get_anime_entry_by_id(1).unwrap().sync_pending);

        // Pull aborts on the rejected token without a duplicate auth event
        events.lock().unwrap().clear();
        assert!(svc.pull("manual").await.is_err());
        let n = names(&events);
        assert!(n.iter().any(|x| x == EVENT_SYNC_FAILED));
        assert_eq!(n.iter().filter(|x| *x == EVENT_AUTH_INVALID).count(), 1);

        // Recovery: next flush pushes it and marks the scrobble
        *mock.save_error.lock().unwrap() = None;
        let hid = db
            .record_watch_history(Some(1), "Alpha", 1, "mpv", "a.mkv", false)
            .unwrap();
        assert!(svc.push_entry_with_history(1, Some(hid)).await);
        assert!(!db.get_anime_entry_by_id(1).unwrap().sync_pending);
        assert!(db.list_watch_history(5, 0).unwrap()[0].scrobbled_to_tracker);
    }

    fn step_for(anime_id: i64, progress: u32) -> UserStateChange {
        UserStateChange {
            anime_id,
            progress: Some(progress),
            source: ChangeSource::Scrobble,
            ..Default::default()
        }
    }

    #[tokio::test]
    async fn add_existing_keeps_user_state_and_delete_queues_tombstone() {
        let db = Arc::new(Database::open_in_memory().unwrap());
        sign_in(&db, 42);
        let mut existing = test_entry(10, "Existing");
        existing.user_status = "CURRENT".into();
        existing.user_progress = 5;
        db.upsert_anime_entry(&existing).unwrap();
        let mock = Arc::new(MockTracker {
            viewer_id: 42,
            ..Default::default()
        });
        let (svc, _events) = service(db.clone(), mock.clone());

        // Re-adding from Discover (PLANNING, 0) must not reset progress
        let mut readd = test_entry(10, "Existing (new title)");
        readd.cover_image = "https://example/cover.jpg".into();
        svc.add_entry(readd).await.unwrap();
        let e = db.get_anime_entry_by_id(10).unwrap();
        assert_eq!(e.user_progress, 5);
        assert_eq!(e.title_romaji, "Existing (new title)");
        assert!(!e.sync_pending);

        // Brand-new add as COMPLETED gets dates and is pushed
        let mut fresh = test_entry(11, "Fresh");
        fresh.user_status = "COMPLETED".into();
        fresh.user_progress = 12;
        svc.add_entry(fresh).await.unwrap();
        let f = db.get_anime_entry_by_id(11).unwrap();
        assert_eq!(f.user_completed_at.as_deref(), Some(today_string().as_str()));
        wait_until(|| !db.get_anime_entry_by_id(11).unwrap().sync_pending).await;

        // A MyAnimeList anime has no AniList id: added and pushed by its own id
        let mut mal_anime = test_entry(12, "MAL anime");
        mal_anime.anilist_id = None;
        mal_anime.mal_id = Some(12);
        svc.add_entry(mal_anime).await.unwrap();
        wait_until(|| !db.get_anime_entry_by_id(12).unwrap().sync_pending).await;
        let mut edit = UserStateChange::new(12, ChangeSource::Manual);
        edit.progress = Some(3);
        svc.apply_local_update(edit).await.unwrap();
        wait_until(|| !db.get_anime_entry_by_id(12).unwrap().sync_pending).await;

        svc.delete_entries(vec![10, 12]).await.unwrap();
        assert!(db.get_anime_entry_by_id(10).is_err());
        wait_until(|| db.count_pending_deletions().unwrap() == 0).await;
        let mut deletes = mock.deletes.lock().unwrap().clone();
        deletes.sort();
        // 12 was pushed, so its delete carries the list-entry id the push returned
        assert_eq!(deletes, vec![(10, None), (12, Some(5012))]);
    }

    fn profile(user_id: i64, username: &str) -> TrackerUserProfile {
        TrackerUserProfile {
            user_id,
            username: username.into(),
            avatar_url: None,
            anime_count: 0,
            episodes_watched: 0,
        }
    }

    #[tokio::test]
    async fn signed_out_edits_are_queued_and_sent_when_the_owner_signs_back_in() {
        let db = Arc::new(Database::open_in_memory().unwrap());
        let mock = Arc::new(MockTracker {
            viewer_id: 42,
            ..Default::default()
        });
        let (svc, _events) = service(db.clone(), mock.clone());
        svc.sign_in("anilist", AccessTokens::access_only("token"), &profile(42, "alice")).await.unwrap();
        assert_eq!(db.list_owner().unwrap(), Some(crate::db::ListOwner::new("anilist", 42)));
        let mut e = test_entry(1, "Alpha");
        e.episodes = Some(12);
        db.upsert_anime_entry(&e).unwrap();
        db.upsert_anime_entry(&test_entry(2, "Beta")).unwrap();

        let out = svc.sign_out().await.unwrap();
        assert_eq!(out.unsent, 0);
        assert!(db.tracker_account().unwrap().is_none());
        assert_eq!(db.list_owner().unwrap(), Some(crate::db::ListOwner::new("anilist", 42)));

        // Signed out: written locally and queued, nothing sent
        let updated = svc.apply_local_update(step_for(1, 3)).await.unwrap();
        assert!(updated.sync_pending);
        svc.delete_entries(vec![2]).await.unwrap();
        assert_eq!(db.count_pending_deletions().unwrap(), 1);
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert!(mock.saves.lock().unwrap().is_empty());
        assert!(mock.deletes.lock().unwrap().is_empty());

        // Same account signs back in: the list is kept and the next pull sends the queue
        let outcome = svc.sign_in("anilist", AccessTokens::access_only("token"), &profile(42, "alice")).await.unwrap();
        assert!(!outcome.account_switched);
        *mock.remote.lock().unwrap() = vec![e.clone()];
        let summary = svc.pull("post_auth").await.unwrap();
        assert_eq!((summary.pushed, summary.remote_deleted), (1, 1));
        assert_eq!(mock.saves.lock().unwrap()[0].progress, 3);
        assert_eq!(*mock.deletes.lock().unwrap(), vec![(2, None)]);
        assert_eq!(db.get_anime_entry_by_id(1).unwrap().user_progress, 3);
    }

    #[tokio::test]
    async fn sign_out_sends_the_queue_before_clearing_the_token() {
        let db = Arc::new(Database::open_in_memory().unwrap());
        let mock = Arc::new(MockTracker {
            viewer_id: 42,
            ..Default::default()
        });
        let (svc, _events) = service(db.clone(), mock.clone());
        svc.sign_in("anilist", AccessTokens::access_only("token"), &profile(42, "alice")).await.unwrap();
        let mut e = test_entry(1, "Alpha");
        e.sync_pending = true;
        db.upsert_anime_entry(&e).unwrap();

        *mock.save_error.lock().unwrap() = Some(TrackerError::Network("offline".into()));
        let out = svc.sign_out().await.unwrap();
        assert_eq!((out.pushed, out.unsent), (0, 1));
        assert!(db.tracker_account().unwrap().is_none());

        svc.sign_in("anilist", AccessTokens::access_only("token"), &profile(42, "alice")).await.unwrap();
        *mock.save_error.lock().unwrap() = None;
        let out = svc.sign_out().await.unwrap();
        assert_eq!((out.pushed, out.unsent), (1, 0));
    }

    #[tokio::test]
    async fn a_different_account_gets_its_own_database_and_switching_back_restores_everything() {
        let dir = std::env::temp_dir().join(format!("tora-sync-switch-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let db = Arc::new(Database::open(&dir.join("tora_library.db")).unwrap());
        let mock = Arc::new(MockTracker {
            viewer_id: 7,
            ..Default::default()
        });
        let (svc, events) = service(db.clone(), mock.clone());
        svc.sign_in("anilist", AccessTokens::access_only("token-a"), &profile(42, "alice")).await.unwrap();

        let mut a = test_entry(1, "Alpha");
        a.sync_pending = true;
        a.custom_folder = Some("C:/lib/Alpha".into());
        db.upsert_anime_entry(&a).unwrap();
        db.upsert_anime_entry(&test_entry(2, "Beta")).unwrap();
        db.bind_title_alias("alpha alias", 1).unwrap();
        db.delete_entries_with_tombstones(&[2]).unwrap();
        db.record_watch_history(Some(1), "Alpha", 1, "mpv", "alpha-01.mkv", true)
            .unwrap();
        insert_local_file(&db, "C:/lib/alpha-01.mkv", "Alpha", 1, Some(1));
        crate::torrents::config::set_anime_fansubs(&db, 1, vec!["Judas".into()]).unwrap();
        let generation = db.matcher_generation();

        let outcome = svc.sign_in("anilist", AccessTokens::access_only("token-b"), &profile(7, "bob")).await.unwrap();
        assert!(outcome.account_switched);
        assert!(outcome.new_account);
        assert_eq!(outcome.previous_owner, Some(crate::db::ListOwner::new("anilist", 42)));
        assert_eq!(db.list_owner().unwrap(), Some(crate::db::ListOwner::new("anilist", 7)));
        let stored = db.tracker_account().unwrap().unwrap();
        assert_eq!((stored.user_id, stored.access_token.as_str(), stored.username.as_str()), (7, "token-b", "bob"));

        // Bob's database is new: none of Alice's data…
        assert!(db.list_anime_entries().unwrap().is_empty());
        assert_eq!(db.count_pending_deletions().unwrap(), 0);
        assert!(db.list_watch_history(10, 0).unwrap().is_empty());
        assert_ne!(db.matcher_generation(), generation);
        assert!(db.matcher_index().unwrap().user_aliases.is_empty());
        assert!(crate::torrents::config::load_fansubs(&db).unwrap().is_empty());
        // …while the device's stays: the indexed file, rematched against Bob's (empty) list
        assert_eq!(matched_of(&db, "C:/lib/alpha-01.mkv"), None);
        let switched = events
            .lock()
            .unwrap()
            .iter()
            .find(|(n, _)| n == EVENT_ACCOUNT_SWITCHED)
            .map(|(_, v)| v.clone())
            .unwrap();
        assert_eq!(switched["new_account"], true);
        assert_eq!(switched["username"], "bob");

        // The new account's list is imported fresh; nothing from the old account was ever sent
        *mock.remote.lock().unwrap() = vec![test_entry(9, "Bob's anime")];
        let summary = svc.pull("post_auth").await.unwrap();
        assert_eq!(summary.added, 1);
        assert!(mock.saves.lock().unwrap().is_empty());
        assert!(mock.deletes.lock().unwrap().is_empty());

        // Back to Alice: everything as it was, her unsent changes included
        let outcome = svc.sign_in("anilist", AccessTokens::access_only("token-a"), &profile(42, "alice")).await.unwrap();
        assert!(outcome.account_switched);
        assert!(!outcome.new_account);
        let alpha = db.get_anime_entry_by_id(1).unwrap();
        assert!(alpha.sync_pending);
        assert_eq!(alpha.custom_folder.as_deref(), Some("C:/lib/Alpha"));
        assert!(db.get_anime_entry_by_id(9).is_err());
        assert_eq!(db.count_pending_deletions().unwrap(), 1);
        assert_eq!(db.list_watch_history(10, 0).unwrap().len(), 1);
        assert_eq!(db.matcher_index().unwrap().user_aliases.get("alpha alias"), Some(&1));
        assert_eq!(crate::torrents::config::load_fansubs(&db).unwrap().len(), 1);
        assert_eq!(matched_of(&db, "C:/lib/alpha-01.mkv"), Some(1));
        assert_eq!(db.tracker_account().unwrap().unwrap().access_token, "token-a");

        drop(svc);
        drop(db);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn a_stored_account_is_switched_to_without_signing_in_again() {
        let dir = std::env::temp_dir().join(format!("tora-sync-stored-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let db = Arc::new(Database::open(&dir.join("tora_library.db")).unwrap());
        let mock = Arc::new(MockTracker {
            viewer_id: 7,
            ..Default::default()
        });
        let (svc, events) = service(db.clone(), mock.clone());
        svc.sign_in("anilist", AccessTokens::access_only("token-a"), &profile(42, "alice")).await.unwrap();
        db.upsert_anime_entry(&test_entry(1, "Alpha")).unwrap();
        svc.sign_in("mal", AccessTokens::access_only("token-m"), &profile(7, "bob")).await.unwrap();
        db.upsert_anime_entry(&test_entry(5, "Bob's anime")).unwrap();
        db.upsert_anime_entry(&test_entry(6, "Bob's other")).unwrap();

        // Both accounts are listed, the active one first, with their list sizes and no tokens
        let stored = db.stored_accounts().unwrap();
        let summary: Vec<_> = stored
            .iter()
            .map(|a| (a.tracker.as_str(), a.user_id, a.username.as_deref(), a.signed_in, a.active, a.entries))
            .collect();
        assert_eq!(
            summary,
            vec![("mal", 7, Some("bob"), true, true, 2), ("anilist", 42, Some("alice"), true, false, 1)]
        );

        // Back to Alice with her stored sign-in: her list, her token, the app told to reload
        let outcome = svc.switch_to_stored_account("anilist", 42).await.unwrap();
        assert!(outcome.account_switched && !outcome.new_account);
        assert_eq!(outcome.account.unwrap().username, "alice");
        assert_eq!(db.tracker_account().unwrap().unwrap().access_token, "token-a");
        assert_eq!(db.list_owner().unwrap(), Some(crate::db::ListOwner::new("anilist", 42)));
        assert!(db.get_anime_entry_by_id(1).is_ok() && db.get_anime_entry_by_id(5).is_err());
        let last = events.lock().unwrap().last().cloned().unwrap();
        assert_eq!((last.0.as_str(), last.1["username"].as_str()), (EVENT_ACCOUNT_SWITCHED, Some("alice")));
        // The active account again: nothing to do
        assert!(!svc.switch_to_stored_account("anilist", 42).await.unwrap().account_switched);

        // Signed out: still listed by name, but switching to it needs a new sign-in
        svc.sign_out().await.unwrap();
        svc.switch_to_stored_account("mal", 7).await.unwrap();
        let alice = db.stored_accounts().unwrap().into_iter().find(|a| a.user_id == 42).unwrap();
        assert_eq!((alice.username.as_deref(), alice.signed_in), (Some("alice"), false));
        let err = svc.switch_to_stored_account("anilist", 42).await.unwrap_err();
        assert!(err.contains("signed out"), "{err}");
        assert!(svc.switch_to_stored_account("anilist", 99).await.is_err());
        assert_eq!(db.list_owner().unwrap(), Some(crate::db::ListOwner::new("mal", 7)));

        drop(svc);
        drop(db);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn manual_progress_increases_are_logged_once_per_episode() {
        let db = Database::open_in_memory().unwrap();
        let mut e = test_entry(1, "Alpha");
        e.user_status = "CURRENT".into();
        e.user_progress = 3;
        e.episodes = Some(12);
        db.upsert_anime_entry(&e).unwrap();

        // Step 3 → 5 logs episodes 4 and 5
        write_local_change(&db, &UserStateChange { anime_id: 1, ..step(5) }, TODAY, false).unwrap();
        let hist = db.list_watch_history(10, 0).unwrap();
        let mut eps: Vec<u32> = hist.iter().map(|h| h.episode_number).collect();
        eps.sort();
        assert_eq!(eps, vec![4, 5]);
        assert!(hist.iter().all(|h| h.player_name == crate::db::MANUAL_HISTORY_PLAYER));

        assert!(hist.iter().all(|h| h.progress_from.is_none()));

        // A decrease logs one correction row (5 → 2)
        write_local_change(&db, &UserStateChange { anime_id: 1, ..step(2) }, TODAY, false).unwrap();
        let hist = db.list_watch_history(10, 0).unwrap();
        assert_eq!(hist.len(), 3);
        let correction = hist.iter().find(|h| h.progress_from.is_some()).unwrap();
        assert_eq!((correction.progress_from, correction.episode_number), (Some(5), 2));

        // Scrobbles record their own row; the change itself is not logged again
        let scrobble = UserStateChange {
            anime_id: 1,
            progress: Some(3),
            source: ChangeSource::Scrobble,
            ..Default::default()
        };
        write_local_change(&db, &scrobble, TODAY, false).unwrap();
        assert_eq!(db.list_watch_history(10, 0).unwrap().len(), 3);

        // Batch +2 logs per entry
        let patch = BatchAnimeUpdatePatch {
            anime_ids: vec![1],
            user_status: None,
            user_progress: None,
            progress_delta: Some(2),
            mark_completed_progress: None,
            user_score: None,
            user_repeats: None,
            user_notes: None,
            notes_mode: None,
            user_started_at: None,
            user_completed_at: None,
        };
        write_batch_change(&db, &patch, TODAY, false).unwrap();
        assert_eq!(db.list_watch_history(10, 0).unwrap().len(), 5);

        // Batch -1 logs a correction too
        let patch = BatchAnimeUpdatePatch { progress_delta: Some(-1), ..patch };
        write_batch_change(&db, &patch, TODAY, false).unwrap();
        assert_eq!(db.list_watch_history(10, 0).unwrap().len(), 6);

        // Corrections are not watched episodes
        let now = chrono::Utc::now().timestamp();
        assert_eq!(db.watch_history_totals(now - 60, now + 1).unwrap().0, 4);
    }

    #[tokio::test]
    async fn media_metadata_is_fetched_once_then_served_from_store() {
        let db = Arc::new(Database::open_in_memory().unwrap());
        let mock = Arc::new(MockTracker::default());
        let (svc, _events) = service(db.clone(), mock.clone());

        let first = svc.media_metadata(42).await.unwrap().unwrap();
        assert_eq!(first.metadata.favourites, Some(7));
        let again = svc.media_metadata(42).await.unwrap().unwrap();
        assert_eq!(again.entry.title_romaji, "Fetched");
        assert_eq!(*mock.metadata_calls.lock().unwrap(), vec![42]);

        // Season fetches write the same store, so their media need no extra request
        *mock.season_media.lock().unwrap() = vec![test_entry(7, "Seasonal")];
        svc.fetch_season("SUMMER", 2025, false).await.unwrap();
        assert_eq!(svc.media_metadata(7).await.unwrap().unwrap().entry.title_romaji, "Seasonal");
        assert_eq!(*mock.metadata_calls.lock().unwrap(), vec![42]);
    }

    /// What each `fetch_anime_page` call asked for: (metadata, details, recommendations, following).
    fn page_parts(mock: &MockTracker) -> Vec<(bool, bool, bool, bool)> {
        mock.page_calls
            .lock()
            .unwrap()
            .iter()
            .map(|(_, p)| (p.metadata, p.details, p.recommendations, p.following))
            .collect()
    }

    #[tokio::test]
    async fn anime_page_asks_only_for_what_is_missing_in_one_request() {
        let db = Arc::new(Database::open_in_memory().unwrap());
        let mock = Arc::new(MockTracker::default());
        let (svc, _events) = service(db.clone(), mock.clone());
        let id = 9_000_010;
        let req = |recommendations: bool| AnimePageRequest { recommendations, ..Default::default() };

        // Never seen: metadata and details in one request; then served from the store
        let first = svc.anime_page(id, req(false)).await.unwrap();
        assert_eq!(first.media.unwrap().entry.title_romaji, "Fetched");
        let details = first.details.unwrap();
        assert_eq!(details.characters.len(), 2);
        assert!(!details.recommendations_fetched);
        svc.anime_page(id, req(false)).await.unwrap();
        assert_eq!(page_parts(&mock), vec![(true, true, false, false)]);

        // Opening Recommendations fetches only them, once, keeping the details' age
        let fetched_at = db.get_media_details(id).unwrap().unwrap().0;
        let with = svc.anime_page(id, req(true)).await.unwrap();
        assert!(with.details.unwrap().recommendations_fetched);
        svc.anime_page(id, req(true)).await.unwrap();
        assert_eq!(page_parts(&mock)[1..], [(false, false, true, false)]);
        assert_eq!(db.get_media_details(id).unwrap().unwrap().0, fetched_at);

        // A refresh with Recommendations closed keeps the stored ones; an old copy is fetched again
        svc.anime_page(id, AnimePageRequest { refresh_details: true, ..Default::default() }).await.unwrap();
        assert!(db.get_media_details(id).unwrap().unwrap().1.recommendations_fetched);
        db.put_media_details(id, 0, &details).unwrap();
        svc.anime_page(id, req(true)).await.unwrap();
        assert_eq!(page_parts(&mock)[2..], [(false, true, false, false), (false, true, true, false)]);

        // The next page of characters is appended once (overlaps dropped) and stored
        let more = svc.load_more_characters(id).await.unwrap();
        assert_eq!(more.characters.iter().map(|c| c.id).collect::<Vec<_>>(), vec![1, 2, 3]);
        assert_eq!((more.characters_page, more.characters_has_more), (2, false));
        assert_eq!(db.get_media_details(id).unwrap().unwrap().1, more);
        svc.load_more_characters(id).await.unwrap();
        assert_eq!(*mock.character_page_calls.lock().unwrap(), vec![(id, 2)]);
    }

    #[tokio::test]
    async fn anime_page_following_needs_a_token_and_is_cached_in_memory() {
        let db = Arc::new(Database::open_in_memory().unwrap());
        let mock = Arc::new(MockTracker::default());
        let (svc, _events) = service(db.clone(), mock.clone());
        let id = 9_000_020;
        let following = |refresh_following: bool| AnimePageRequest {
            following: true,
            refresh_following,
            pinned_users: vec![7],
            ..Default::default()
        };

        let signed_out = svc.anime_page(id, following(false)).await.unwrap();
        assert_eq!((signed_out.signed_in, signed_out.following), (false, None));
        sign_in(&db, 1);
        // Metadata, details and the followed users' entries in the same request
        let page = svc.anime_page(id, following(false)).await.unwrap().following.unwrap();
        assert_eq!(page.entries[0].user_name, "friend");
        assert_eq!(page_parts(&mock)[1..], [(false, false, false, true)]);
        assert_eq!(mock.page_calls.lock().unwrap()[1].1.pinned_users, vec![7]);
        svc.anime_page(id, following(false)).await.unwrap();
        // Closed section: nothing about followed users is sent or returned
        assert_eq!(svc.anime_page(id, AnimePageRequest::default()).await.unwrap().following, None);
        assert_eq!(mock.page_calls.lock().unwrap().len(), 2);
        svc.anime_page(id, following(true)).await.unwrap();
        assert_eq!(page_parts(&mock)[2..], [(false, false, false, true)]);
    }

    #[tokio::test]
    async fn a_tracker_is_never_asked_for_what_it_lacks() {
        let db = Arc::new(Database::open_in_memory().unwrap());
        let mock = Arc::new(MockTracker {
            features: Some(vec![]),
            ..Default::default()
        });
        let (svc, _events) = service(db.clone(), mock.clone());
        sign_in(&db, 1);
        let id = 9_000_030;

        // Only the metadata: no details, recommendations or followed users, whatever the page asks for
        let req = AnimePageRequest {
            recommendations: true,
            following: true,
            refresh_details: true,
            ..Default::default()
        };
        let page = svc.anime_page(id, req.clone()).await.unwrap();
        assert_eq!((page.details, page.following), (None, None));
        assert_eq!(page_parts(&mock), vec![(true, false, false, false)]);
        svc.anime_page(id, req).await.unwrap();
        assert_eq!(mock.page_calls.lock().unwrap().len(), 1);

        // Custom list edits and the activity import are refused with the tracker's name
        let err = svc
            .set_custom_lists(CustomListChange {
                anime_ids: vec![id],
                toggles: vec![],
                hidden_from_status_lists: Some(true),
            })
            .await
            .unwrap_err();
        assert_eq!(err, "AniList doesn't support custom lists.");
        assert!(svc.require_feature(TrackerFeature::ActivityHistory).await.is_err());

        // The device-wide history setting never makes another account's pull ask for activity
        let mut settings = db.get_settings().unwrap();
        settings.anilist_history_enabled = true;
        db.save_settings(&settings).unwrap();
        db.set_anilist_history_state(&crate::db::AniListHistoryState {
            status: ImportStatus::Done,
            ..Default::default()
        })
        .unwrap();
        assert_eq!(svc.refresh_history("manual").await.unwrap(), 0);
        assert!(mock.activity_calls.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn a_token_about_to_expire_is_refreshed_once_and_its_rotated_refresh_token_kept() {
        let db = Arc::new(Database::open_in_memory().unwrap());
        let mock = Arc::new(MockTracker::default());
        let (svc, _events) = service(db.clone(), mock.clone());
        let now = chrono::Utc::now().timestamp();
        let mut stored = account(1, "old-access");
        stored.refresh_token = Some("refresh-0".into());
        stored.expires_at = Some(now + 86_400);
        db.set_tracker_account(&stored).unwrap();

        // Two callers at once: one refresh, both get the new token
        let (a, b) = tokio::join!(svc.current_token(), svc.current_token());
        assert_eq!((a.unwrap(), b.unwrap()), (Some("access-1".into()), Some("access-1".into())));
        assert_eq!(*mock.refresh_calls.lock().unwrap(), vec!["refresh-0".to_string()]);
        let fresh = db.tracker_account().unwrap().unwrap();
        assert_eq!(fresh.refresh_token.as_deref(), Some("refresh-1"));
        assert!(fresh.expires_at.unwrap() > now + 29 * 86_400);
        assert_eq!((fresh.user_id, fresh.username.as_str()), (1, stored.username.as_str()));

        // Far from expiry, or nothing to refresh with: left alone
        assert_eq!(svc.current_token().await.unwrap().as_deref(), Some("access-1"));
        let mut no_refresh = account(1, "plain");
        no_refresh.expires_at = Some(now);
        db.set_tracker_account(&no_refresh).unwrap();
        assert_eq!(svc.current_token().await.unwrap().as_deref(), Some("plain"));
        assert_eq!(mock.refresh_calls.lock().unwrap().len(), 1);

        // A refused refresh keeps the stored account (its requests then report the sign-in problem)
        *mock.refresh_error.lock().unwrap() = Some(TrackerError::Unauthorized("revoked".into()));
        db.set_tracker_account(&stored).unwrap();
        assert_eq!(svc.current_token().await.unwrap().as_deref(), Some("old-access"));
        assert_eq!(db.tracker_account().unwrap().unwrap(), stored);
    }

    fn saga_media(id: i64, relations: &[(i64, &str)]) -> SeasonalAnime {
        let mut entry = test_entry(id, &format!("Media {id}"));
        entry.airing_status = "FINISHED".into();
        SeasonalAnime {
            entry,
            popularity: Some(1),
            metadata: crate::trackers::MediaMetadata {
                relations: Some(
                    relations
                        .iter()
                        .map(|(to, kind)| crate::trackers::MediaRelation {
                            id: *to,
                            relation_type: kind.to_string(),
                            media_type: "ANIME".into(),
                            ..Default::default()
                        })
                        .collect(),
                ),
                ..Default::default()
            },
        }
    }

    #[tokio::test]
    async fn saga_asks_once_per_ring_then_walks_stored_rows_for_free() {
        let db = Arc::new(Database::open_in_memory().unwrap());
        let mock = Arc::new(MockTracker::default());
        let (svc, _events) = service(db.clone(), mock.clone());
        *mock.saga_media.lock().unwrap() = [
            saga_media(1, &[(2, "SEQUEL")]),
            saga_media(2, &[(1, "PREQUEL"), (3, "SEQUEL")]),
            saga_media(3, &[(2, "PREQUEL"), (4, "OTHER")]),
            saga_media(4, &[]),
        ]
        .into_iter()
        .map(|m| (m.entry.id, m))
        .collect();
        let batches = || mock.batch_calls.lock().unwrap().clone();

        // One request per ring; the "other" link stays an end box, never fetched
        let g = svc.saga(2, SagaRequest::default()).await.unwrap();
        assert_eq!(batches(), vec![vec![2], vec![1, 3]]);
        assert_eq!((g.requests, g.nodes.len(), g.more, g.unwalked), (2, 4, false, 0));
        assert!(!g.nodes.iter().find(|n| n.media.id == 4).unwrap().walked);
        assert_eq!(g.lines[0].columns.iter().map(|c| c.head).collect::<Vec<_>>(), vec![1, 2, 3]);

        // From another of its anime: the stored rows, no request
        assert_eq!(svc.saga(1, SagaRequest::default()).await.unwrap().requests, 0);
        assert_eq!(batches().len(), 2);

        // An old row of an airing anime is fetched again; an expanded end box is walked
        let mut airing = saga_media(3, &[(2, "PREQUEL"), (4, "OTHER")]);
        airing.entry.airing_status = "RELEASING".into();
        db.put_media_metadata(0, &airing).unwrap();
        let g = svc.saga(1, SagaRequest { expand: vec![4], ..Default::default() }).await.unwrap();
        assert_eq!(batches()[2..], [vec![3], vec![4]]);
        assert!(g.nodes.iter().all(|n| n.walked));

        // A refresh fetches every walked anime again, ring by ring
        svc.saga(1, SagaRequest { refresh: true, ..Default::default() }).await.unwrap();
        assert_eq!(batches().len(), 7);
    }

    #[tokio::test]
    async fn saga_walks_a_spin_off_series_along_its_chain_only() {
        let db = Arc::new(Database::open_in_memory().unwrap());
        let mock = Arc::new(MockTracker::default());
        let (svc, _events) = service(db.clone(), mock.clone());
        // Fate (1 → 2) and its spin-off series (5 → 6 → 9), which has a side story (7) and a spin-off (8)
        *mock.saga_media.lock().unwrap() = [
            saga_media(1, &[(2, "SEQUEL"), (5, "SPIN_OFF")]),
            saga_media(2, &[(1, "PREQUEL")]),
            saga_media(5, &[(6, "SEQUEL"), (7, "SIDE_STORY"), (1, "PARENT")]),
            saga_media(6, &[(5, "PREQUEL"), (9, "SEQUEL"), (8, "SPIN_OFF")]),
            saga_media(9, &[(6, "PREQUEL")]),
            saga_media(7, &[]),
            saga_media(8, &[]),
        ]
        .into_iter()
        .map(|m| (m.entry.id, m))
        .collect();

        let g = svc.saga(1, SagaRequest::default()).await.unwrap();
        assert_eq!(*mock.batch_calls.lock().unwrap(), vec![vec![1], vec![2, 5], vec![6], vec![9]]);
        let walked = |id: i64| g.nodes.iter().find(|n| n.media.id == id).unwrap().walked;
        assert!([1, 2, 5, 6, 9].into_iter().all(walked));
        assert!(!walked(7) && !walked(8));
        let heads: Vec<Vec<i64>> = g.lines.iter().map(|l| l.columns.iter().map(|c| c.head).collect()).collect();
        assert_eq!(heads, vec![vec![1, 2], vec![5, 6, 9]]);

        // Seen from the spin-off, its own side story is a story link
        let g = svc.saga(5, SagaRequest::default()).await.unwrap();
        assert!(g.nodes.iter().find(|n| n.media.id == 7).unwrap().walked);
    }

    #[tokio::test]
    async fn media_metadata_stored_without_relations_is_fetched_once_more() {
        let db = Arc::new(Database::open_in_memory().unwrap());
        let mock = Arc::new(MockTracker::default());
        let (svc, _events) = service(db.clone(), mock.clone());
        let old = SeasonalAnime {
            entry: test_entry(9, "Stored"),
            popularity: None,
            metadata: crate::trackers::MediaMetadata::default(),
        };
        db.put_media_metadata(1, &old).unwrap();

        assert_eq!(svc.media_metadata(9).await.unwrap().unwrap().entry.title_romaji, "Fetched");
        assert_eq!(svc.media_metadata(9).await.unwrap().unwrap().entry.title_romaji, "Fetched");
        assert_eq!(*mock.metadata_calls.lock().unwrap(), vec![9]);
    }

    fn activity(id: i64, media_id: i64, status: &str, range: Option<(u32, u32)>, at: i64) -> RemoteListActivity {
        RemoteListActivity {
            id,
            media_id,
            status: status.into(),
            progress_from: range.map(|r| r.0),
            progress_to: range.map(|r| r.1),
            created_at: at,
            media: ActivityMedia {
                title_romaji: format!("Media {}", media_id),
                ..Default::default()
            },
        }
    }

    /// Ids 1..=7, one second apart in id order; 3 and 6 are status-only.
    fn activity_feed() -> Vec<RemoteListActivity> {
        vec![
            activity(1, 10, "watched episode", Some((1, 3)), 1_000),
            activity(2, 10, "watched episode", Some((4, 4)), 1_001),
            activity(3, 10, "completed", None, 1_002),
            activity(4, 20, "watched episode", Some((1, 2)), 1_003),
            activity(5, 20, "rewatched episode", Some((1, 1)), 1_004),
            activity(6, 30, "plans to watch", None, 1_005),
            activity(7, 30, "watched episode", Some((5, 5)), 1_006),
        ]
    }

    async fn wait_for_import(svc: &Arc<TrackerSyncService>) {
        wait_until(|| !svc.history_running.load(Ordering::SeqCst)).await;
        // The final status event follows the flag
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    #[tokio::test]
    async fn history_import_pauses_on_errors_and_resumes_from_its_cursor() {
        let db = Arc::new(Database::open_in_memory().unwrap());
        sign_in(&db, 42);
        db.set_list_owner(&crate::db::ListOwner::new("anilist", 42)).unwrap();
        let mock = Arc::new(MockTracker {
            viewer_id: 42,
            ..Default::default()
        });
        *mock.activities.lock().unwrap() = activity_feed();
        // Oldest lookup + 2 pages succeed, then the connection drops (3 retries fail too)
        *mock.activity_error.lock().unwrap() = Some((3, TrackerError::Network("offline".into())));
        let (svc, events) = service(db.clone(), mock.clone());

        svc.start_history_import();
        wait_for_import(&svc).await;
        let state = db.anilist_history_state().unwrap();
        assert_eq!(state.status, ImportStatus::Paused);
        assert_eq!(state.last_error.as_deref(), Some("offline"));
        assert_eq!((state.earliest_at, state.newest_at), (Some(1_000), Some(1_006)));
        assert_eq!(state.cursor, Some(1_004));
        assert_eq!(state.fetched, 3);
        assert_eq!(mock.activity_calls.lock().unwrap().len(), 3 + 4);
        assert!(names(&events).iter().any(|n| n == EVENT_HISTORY_PROGRESS));

        // An error-paused import resumes at startup and continues below its cursor
        *mock.activity_error.lock().unwrap() = None;
        mock.activity_calls.lock().unwrap().clear();
        svc.resume_history_import_if_interrupted().await;
        wait_for_import(&svc).await;
        let state = db.anilist_history_state().unwrap();
        assert_eq!(state.status, ImportStatus::Done);
        assert_eq!(state.last_error, None);
        assert_eq!(state.fetched, 7);
        let calls = mock.activity_calls.lock().unwrap().clone();
        assert_eq!(calls[0].created_before, Some(1_005));
        assert!(calls.iter().all(|c| !c.oldest_first));

        // Status-only activities are not stored; every episode is
        assert_eq!(db.anilist_history_counts().unwrap(), (5, 8));
        let rows = db
            .list_history(&HistoryQuery {
                source: HistorySource::Anilist,
                limit: 50,
                ..Default::default()
            })
            .unwrap();
        assert_eq!(rows.iter().map(|r| r.id).collect::<Vec<_>>(), vec![7, 5, 4, 2, 1]);
        assert!(rows.iter().find(|r| r.id == 5).unwrap().rewatch);

        // A finished import is not started again
        mock.activity_calls.lock().unwrap().clear();
        svc.start_history_import();
        wait_for_import(&svc).await;
        assert!(mock.activity_calls.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn history_import_refuses_another_account_and_user_pauses_stay() {
        let db = Arc::new(Database::open_in_memory().unwrap());
        sign_in(&db, 42);
        db.set_list_owner(&crate::db::ListOwner::new("anilist", 7)).unwrap();
        let mock = Arc::new(MockTracker {
            viewer_id: 42,
            ..Default::default()
        });
        *mock.activities.lock().unwrap() = activity_feed();
        let (svc, _events) = service(db.clone(), mock.clone());

        svc.start_history_import();
        wait_for_import(&svc).await;
        let state = db.anilist_history_state().unwrap();
        assert_eq!(state.status, ImportStatus::Paused);
        assert!(state.last_error.unwrap().contains("belongs to anilist user 7"));
        assert!(mock.activity_calls.lock().unwrap().is_empty());

        // Paused by the user (no error): startup leaves it alone
        let mut state = db.anilist_history_state().unwrap();
        state.last_error = None;
        db.set_anilist_history_state(&state).unwrap();
        db.set_list_owner(&crate::db::ListOwner::new("anilist", 42)).unwrap();
        svc.resume_history_import_if_interrupted().await;
        wait_for_import(&svc).await;
        assert!(mock.activity_calls.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn history_refresh_rereads_the_overlap_and_grows_merged_ranges() {
        let db = Arc::new(Database::open_in_memory().unwrap());
        sign_in(&db, 42);
        db.set_list_owner(&crate::db::ListOwner::new("anilist", 42)).unwrap();
        let mock = Arc::new(MockTracker {
            viewer_id: 42,
            ..Default::default()
        });
        *mock.activities.lock().unwrap() = activity_feed();
        let (svc, events) = service(db.clone(), mock.clone());
        svc.start_history_import();
        wait_for_import(&svc).await;
        assert_eq!(db.anilist_history_state().unwrap().status, ImportStatus::Done);

        // Off by default: refreshes do nothing
        mock.activity_calls.lock().unwrap().clear();
        assert_eq!(svc.refresh_history("manual").await.unwrap(), 0);
        assert!(mock.activity_calls.lock().unwrap().is_empty());

        let mut settings = db.get_settings().unwrap();
        settings.anilist_history_enabled = true;
        db.save_settings(&settings).unwrap();
        {
            let mut feed = mock.activities.lock().unwrap();
            feed[6].progress_to = Some(8); // "watched episode 5 - 8": the same activity grew
            feed.push(activity(8, 40, "watched episode", Some((1, 1)), 1_007));
        }
        assert_eq!(svc.refresh_history("manual").await.unwrap(), 2);
        let calls = mock.activity_calls.lock().unwrap().clone();
        assert_eq!(calls[0].created_after, Some(1_006 - 48 * 60 * 60));
        assert_eq!(db.anilist_history_counts().unwrap(), (6, 12));
        assert!(names(&events).iter().any(|n| n == EVENT_HISTORY_UPDATED));

        // Unchanged activities are not rewritten
        assert_eq!(svc.refresh_history("manual").await.unwrap(), 0);

        // Deleting drops activities and state
        svc.clear_history_import().await.unwrap();
        assert_eq!(db.anilist_history_counts().unwrap(), (0, 0));
        assert_eq!(db.anilist_history_state().unwrap().status, ImportStatus::Idle);
    }
}
