use crate::detection::anisthesia::{default_players, PlayerDefinition};
use crate::detection::anitomy::{extract_effective_season, normalize_anime_title, AnitomyElements};
use crate::detection::relations::{relations_db, EpisodeRedirection};
use crate::library::progress::ScanProgressHub;
use crate::trackers::{AiringScheduleItem, MediaDetails, RemoteListMembership, SeasonalAnime};
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use once_cell::sync::Lazy;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, RwLock};
use std::time::Duration;

mod accounts;
pub mod storage;
mod activity;
mod settings;

pub use accounts::{AccountInfo, ListOwner, TrackerAccount};
pub use activity::{
    AniListHistoryState, AniListHistoryStatus, HistoryCursor, HistoryQuery, HistoryRow, HistorySource,
    HistoryTitleFilter, HistoryTitles, ImportStatus, MonthCount, TimelineEpisode,
};
pub use settings::{
    SettingsBackupInfo, TORRENT_BOARD_OPTIONS_KEY, TORRENT_FANSUBS_KEY, TORRENT_FEEDS_KEY,
    TORRENT_FILTERS_KEY, TORRENT_PRIORITY_KEY, TORRENT_SEARCH_FEEDS_KEY,
};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AnimeEntry {
    pub id: i64,
    pub anilist_id: Option<i64>,
    pub mal_id: Option<i64>,
    pub title_romaji: String,
    pub title_english: Option<String>,
    pub title_native: Option<String>,
    /// Every matchable alternative title: AniList synonyms plus `custom_synonyms`.
    pub synonyms: Vec<String>,
    /// The user's own aliases (a subset of `synonyms`); the only ones shown and edited in the drawer.
    #[serde(default)]
    pub custom_synonyms: Vec<String>,
    pub format: String,
    pub airing_status: String,
    pub episodes: Option<u32>,
    pub duration: Option<u32>,
    pub season: Option<String>,
    pub season_year: Option<u32>,
    pub average_score: Option<u32>,
    pub cover_image: String,
    pub banner_image: Option<String>,
    pub cover_color: Option<String>,
    pub synopsis: String,
    pub genres: Vec<String>,
    pub studios: Vec<String>,
    pub next_airing_episode: Option<u32>,
    pub next_airing_at: Option<i64>,
    pub trailer_url: Option<String>,
    pub site_url: Option<String>,
    pub source_material: Option<String>,
    /// Airing start / end as AniList fuzzy dates: `YYYY`, `YYYY-MM` or `YYYY-MM-DD` (sorts lexicographically).
    #[serde(default)]
    pub start_date: Option<String>,
    #[serde(default)]
    pub end_date: Option<String>,
    // User list fields
    pub user_status: String,
    pub user_progress: u32,
    pub user_score: f64,
    pub user_repeats: u32,
    pub user_notes: String,
    #[serde(default)]
    pub user_started_at: Option<String>,
    #[serde(default)]
    pub user_completed_at: Option<String>,
    pub custom_folder: Option<String>,
    pub updated_at: i64,
    // Computed local library fields
    pub local_episode_count: u32,
    pub available_episodes: Vec<u32>,
    /// Episodes whose every copy is in a library folder that can't be read right now (computed, never stored).
    #[serde(default)]
    pub offline_episodes: Vec<u32>,
    // Tracker sync bookkeeping
    /// `true` while a local change has not been confirmed by the tracker yet.
    #[serde(default)]
    pub sync_pending: bool,
    /// The tracker's id of this list entry (AniList `MediaList.id`), needed for deletes. Stored in the
    /// `anilist_list_entry_id` column; cached payloads written before the rename use that name too.
    #[serde(default, alias = "anilist_list_entry_id")]
    pub remote_entry_id: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BatchAnimeUpdatePatch {
    pub anime_ids: Vec<i64>,
    pub user_status: Option<String>,
    pub user_progress: Option<u32>,
    pub progress_delta: Option<i32>,
    pub mark_completed_progress: Option<bool>,
    pub user_score: Option<f64>,
    pub user_repeats: Option<u32>,
    pub user_notes: Option<String>,
    pub notes_mode: Option<String>, // "replace" | "append"
    pub user_started_at: Option<String>, // Some("") clears, Some("YYYY-MM-DD") sets, None leaves unchanged
    pub user_completed_at: Option<String>, // Some("") clears, Some("YYYY-MM-DD") sets, None leaves unchanged
}

/// Fully resolved user-list state for one entry (output of `sync::normalize_change`), ready to be written.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ResolvedState {
    pub user_status: String,
    pub user_progress: u32,
    pub user_score: f64,
    pub user_repeats: u32,
    pub user_notes: String,
    /// Final value (`None` = no date).
    pub user_started_at: Option<String>,
    /// Final value (`None` = no date).
    pub user_completed_at: Option<String>,
    /// Final value (full replace).
    pub custom_folder: Option<String>,
    /// `Some` replaces the user's custom aliases (`custom_synonyms`); `None` leaves them unchanged.
    pub synonyms: Option<Vec<String>>,
}

/// Outcome of [`Database::merge_remote_list`].
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct MergeStats {
    pub added: usize,
    /// Existing entries whose user fields were replaced by (different) remote ones.
    pub updated_from_remote: usize,
    /// Existing entries whose (different) local user fields were kept (pending or newer locally).
    pub kept_local: usize,
    pub deleted: usize,
    pub deletion_skipped_reason: Option<String>,
    /// Local ids of every row inserted or written by this merge (new + changed).
    pub changed_ids: Vec<i64>,
    /// Local ids deleted because they are missing on the tracker.
    pub removed_ids: Vec<i64>,
    /// Local ids of newly inserted entries (need full metadata + matching).
    pub new_ids: Vec<i64>,
    /// Local ids whose matchable titles changed (new entries + title / synonym changes).
    pub rematch_ids: Vec<i64>,
}

/// A queued tracker-side deletion (tombstone) for an entry already deleted locally.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PendingDeletion {
    pub media_id: i64,
    pub list_entry_id: Option<i64>,
    pub title: String,
}

/// The tracker's custom lists and which entries are in them. Kept apart from [`AnimeEntry`] so search,
/// matching and the list reads never see it.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct CustomListsState {
    /// List names in the user's tracker order.
    pub names: Vec<String>,
    /// Entries in at least one list or hidden from status lists.
    pub members: Vec<CustomListMember>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct CustomListMember {
    pub anime_id: i64,
    /// In list order.
    pub lists: Vec<String>,
    pub hidden_from_status_lists: bool,
}

/// One custom-list membership edit applied to every id in `anime_ids`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct CustomListChange {
    pub anime_ids: Vec<i64>,
    /// Lists to add (`enabled = true`) or remove the entries from.
    #[serde(default)]
    pub toggles: Vec<CustomListToggle>,
    #[serde(default)]
    pub hidden_from_status_lists: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CustomListToggle {
    pub name: String,
    pub enabled: bool,
}

/// A season stored in `seasonal_cache` (without its payload).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CachedSeason {
    pub season: String,
    pub year: u32,
    pub fetched_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LibraryFolder {
    pub id: i64,
    pub path: String,
    pub label: String,
    pub drive_root: String,
    pub enabled: bool,
    pub file_count: u32,
    pub total_bytes: u64,
    pub last_scanned_at: Option<i64>,
    pub drive_total_bytes: u64,
    pub drive_free_bytes: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LocalEpisodeFile {
    pub id: i64,
    pub folder_id: i64,
    pub file_path: String,
    pub file_name: String,
    pub drive_root: String,
    pub file_size: u64,
    pub modified_unix: i64,
    pub parsed_title: String,
    pub normalized_title: String,
    pub episode_number: Option<u32>,
    pub anime_season: Option<u32>,
    pub release_group: Option<String>,
    pub resolution: Option<String>,
    pub video_terms: Vec<String>,
    pub audio_terms: Vec<String>,
    pub checksum: Option<String>,
    pub matched_anime_id: Option<i64>,
    pub matched_anime_title: Option<String>,
    pub watched: bool,
    /// Episode number as written in the file name (`episode_number` is the matched entry's episode).
    pub parsed_episode: Option<u32>,
    /// What decided the match: `alias`, `title`, `folder`, `directory`, `fuzzy` or `relation`.
    pub match_kind: Option<String>,
    /// Kind of extra the name says it is (`opening`, `ending`, `preview`, `special`, `recap`); only
    /// meaningful for files with no episode number.
    pub extra_kind: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WatchHistoryEntry {
    pub id: i64,
    pub anime_id: Option<i64>,
    pub anime_title: String,
    pub episode_number: u32,
    pub player_name: String,
    pub file_name: String,
    pub scrobbled_to_tracker: bool,
    pub timestamp_unix: i64,
    /// Set only on correction rows (a manual progress decrease): the progress before the change, with
    /// `episode_number` holding the new progress. Correction rows never count as watched episodes.
    #[serde(default)]
    pub progress_from: Option<u32>,
}

/// One watched-episode history row, as used by the Stats activity charts.
#[derive(Debug, Clone, Serialize)]
pub struct WatchEvent {
    pub t: i64,
    pub minutes: u32,
    pub player: String,
}

/// A list entry with downloaded episodes past the user's progress.
#[derive(Debug, Clone, Serialize)]
pub struct ReadyToWatch {
    pub anime_id: i64,
    pub unwatched_on_disk: u32,
    /// The very next episode (`progress + 1`) is on disk.
    pub next_episode_on_disk: bool,
}

/// Result of [`Database::list_stats`]. Episodes and minutes include rewatches; durations default to 24 min.
/// Planning / remaining minutes use [`remaining_minutes_per_episode`] (openings and endings skipped when asked).
#[derive(Debug, Clone, Default, Serialize)]
pub struct ListStats {
    pub total_entries: u32,
    pub status_counts: HashMap<String, u32>,
    pub episodes_watched: u64,
    pub minutes_watched: u64,
    /// Mean of non-zero scores (0–100).
    pub mean_score: Option<f64>,
    pub scored_count: u32,
    pub planning_episodes: u64,
    pub planning_minutes: u64,
    /// Episodes / minutes left on Watching and Rewatching entries with a known total.
    pub watching_remaining_episodes: u64,
    pub watching_remaining_minutes: u64,
    pub ready_to_watch: Vec<ReadyToWatch>,
    /// All-time watched-episode history rows and the first one's timestamp.
    pub logged_episodes: u32,
    pub first_logged_at: Option<i64>,
    pub watch_events: Vec<WatchEvent>,
}

/// Minutes of opening + ending left out of time-left estimates when `AppSettings.skip_op_ed` is on.
const OP_ED_MINUTES: u64 = 3;
/// Episodes shorter than this (shorts) have no full opening and ending, so nothing is left out.
const OP_ED_MIN_EPISODE: u64 = 20;

/// Minutes one unwatched episode adds to a time-left estimate: its duration (24 when unknown),
/// minus [`OP_ED_MINUTES`] on full-length episodes when `skip_op_ed`. Mirrored by
/// `remainingMinutesPerEpisode` in `src/lib/anime.ts`.
pub fn remaining_minutes_per_episode(duration: Option<u32>, skip_op_ed: bool) -> u64 {
    let minutes = duration.filter(|&d| d > 0).unwrap_or(24) as u64;
    if skip_op_ed && minutes >= OP_ED_MIN_EPISODE {
        minutes - OP_ED_MINUTES
    } else {
        minutes
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppSettings {
    pub theme: String,
    pub accent_color: String,
    pub view_mode: String, // "grid" | "compact" | "table"
    // The tracker account is not a setting: see `db::accounts` (`TrackerAccount`)
    pub recognition_enabled: bool,
    /// Only files in the library (under an enabled library folder, or an indexed file's name when the
    /// player gives no path) start a playback session; anything else counts as nothing playing.
    #[serde(default)]
    pub recognition_library_only: bool,
    /// Library folders on network drives are scanned every this many minutes (0 = never): a mount such as
    /// rclone reports no change made on its server, so new files there wait for a scan.
    #[serde(default = "default_library_network_rescan_minutes")]
    pub library_network_rescan_minutes: u32,
    /// A new session whose file matched an anime switches to the Now Playing tab.
    #[serde(default = "default_true")]
    pub now_playing_focus_matched: bool,
    /// A new session whose file matched nothing switches to the Now Playing tab (to link it).
    #[serde(default = "default_true")]
    pub now_playing_focus_unmatched: bool,
    pub recognition_delay_seconds: u64,
    /// "auto": count down, then update the list (default) | "manual": never update by itself, Now
    /// Playing offers an "Update" button.
    #[serde(default = "default_update_mode")]
    pub update_mode: String,
    /// Auto mode: hold the update until the media player closes (or plays another file).
    #[serde(default)]
    pub update_wait_for_close: bool,
    /// Auto mode: the countdown only advances while the media player is the foreground window.
    #[serde(default)]
    pub update_require_focus: bool,
    /// Show the playing anime as Discord Rich Presence ("Watching Tora").
    #[serde(default = "default_true")]
    pub discord_presence_enabled: bool,
    /// Time-left estimates (Continue Watching, Stats) leave out ~3 min of opening + ending per
    /// full-length episode (`remaining_minutes_per_episode`).
    #[serde(default)]
    pub skip_op_ed: bool,
    pub custom_media_player_path: String,
    /// Torrent application exe; empty = auto-detect (registry `.torrent` handler, then qBittorrent).
    #[serde(default)]
    pub torrent_app_path: String,
    /// qBittorrent `--category` (carried over from the old `qbittorrent_category`).
    #[serde(default = "default_torrent_category")]
    pub torrent_category: String,
    /// Default download location; per-anime subfolders are created inside it.
    #[serde(default)]
    pub torrent_download_folder: String,
    #[serde(default = "default_true")]
    pub torrent_create_subfolder: bool,
    /// Background feed refresh interval in minutes (0 = manual only).
    #[serde(default = "default_torrent_refresh_minutes")]
    pub torrent_refresh_minutes: u32,
    /// Download auto-selected releases after a background refresh.
    #[serde(default)]
    pub torrent_auto_download: bool,
    /// Where downloads go: `app` (the torrent application on this PC) | `remote` (qBittorrent's Web API; its
    /// address and sign-in are the `torrent_remote` key, never in these settings).
    #[serde(default = "default_torrent_send_to")]
    pub torrent_send_to: String,
    /// Folders on this PC → the same folders as the remote qBittorrent sees them.
    #[serde(default)]
    pub torrent_path_mappings: Vec<PathMapping>,
    pub players: Vec<PlayerDefinition>,
    /// Which title the UI shows: "romaji" | "english" | "native" (missing titles fall back to Romaji).
    /// Has a serde default so settings saved before it existed still deserialize.
    #[serde(default = "default_title_language")]
    pub title_language: String,
    /// What double-click / Enter open in browsing views: "page" (the full anime page) | "quick_edit" (the
    /// drawer); Space and Ctrl+click open the other one.
    #[serde(default = "default_open_anime_with")]
    pub open_anime_with: String,
    /// BCP 47 locale for dates and times (Settings → Appearance); empty = the Windows regional locale.
    #[serde(default)]
    pub date_locale: String,
    /// Clock for times: "auto" (what the date locale uses) | "24h" | "12h".
    #[serde(default = "default_time_format")]
    pub time_format: String,
    /// Check GitHub for a new Tora release and a newer `anime-relations.txt` on startup.
    #[serde(default = "default_true")]
    pub check_updates_on_startup: bool,
    /// The user imported their AniList activity history and wants it kept up to date after each sync
    /// (History → AniList, Stats toggle). Off by default; the import's state lives under its own key.
    #[serde(default)]
    pub anilist_history_enabled: bool,
    /// System tray icon (Settings → System); the to-tray options below need it.
    #[serde(default = "default_true")]
    pub tray_icon_enabled: bool,
    /// Minimizing hides the window to the tray.
    #[serde(default)]
    pub minimize_to_tray: bool,
    /// The close button hides the window to the tray (Quit from the tray menu exits).
    #[serde(default)]
    pub close_to_tray: bool,
    /// Windows startup entry (`tauri-plugin-autostart`, launched with `--autostart`).
    #[serde(default)]
    pub start_with_windows: bool,
    /// Launched with Windows: stay hidden in the tray.
    #[serde(default)]
    pub start_hidden: bool,
    /// Set when the stored settings were unreadable and defaults are in use (never read back from JSON).
    #[serde(default, skip_deserializing)]
    pub settings_recovered: bool,
}

fn default_update_mode() -> String {
    "auto".into()
}

fn default_title_language() -> String {
    "romaji".into()
}

fn default_open_anime_with() -> String {
    "page".into()
}

fn default_time_format() -> String {
    "auto".into()
}

fn default_true() -> bool {
    true
}

fn default_torrent_category() -> String {
    "anime".into()
}

fn default_library_network_rescan_minutes() -> u32 {
    30
}

fn default_torrent_refresh_minutes() -> u32 {
    30
}

fn default_torrent_send_to() -> String {
    "app".into()
}

/// A folder on this PC and the same folder as a remote torrent client sees it (`/mnt/pool/Anime`).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct PathMapping {
    #[serde(default)]
    pub local: String,
    #[serde(default)]
    pub remote: String,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            theme: "tora-midnight".into(),
            accent_color: "#f59e0b".into(),
            view_mode: "grid".into(),
            recognition_enabled: true,
            recognition_library_only: false,
            library_network_rescan_minutes: default_library_network_rescan_minutes(),
            now_playing_focus_matched: true,
            now_playing_focus_unmatched: true,
            recognition_delay_seconds: 120,
            update_mode: default_update_mode(),
            update_wait_for_close: false,
            update_require_focus: false,
            discord_presence_enabled: true,
            skip_op_ed: false,
            custom_media_player_path: String::new(),
            torrent_app_path: String::new(),
            torrent_category: default_torrent_category(),
            torrent_download_folder: String::new(),
            torrent_create_subfolder: true,
            torrent_refresh_minutes: default_torrent_refresh_minutes(),
            torrent_auto_download: false,
            torrent_send_to: default_torrent_send_to(),
            torrent_path_mappings: Vec::new(),
            players: default_players(),
            title_language: default_title_language(),
            open_anime_with: default_open_anime_with(),
            date_locale: String::new(),
            time_format: default_time_format(),
            check_updates_on_startup: true,
            anilist_history_enabled: false,
            tray_icon_enabled: true,
            minimize_to_tray: false,
            close_to_tray: false,
            start_with_windows: false,
            start_hidden: false,
            settings_recovered: false,
        }
    }
}

/// Strip a trailing season number token (e.g. `" 2"`, `" 3"`) from a normalized title to extract the core series title.
fn strip_trailing_season(norm: &str, season: u32) -> &str {
    if season > 1 {
        let suffix = format!(" {}", season);
        if let Some(stripped) = norm.strip_suffix(&suffix) {
            let trimmed = stripped.trim();
            if !trimmed.is_empty() {
                return trimmed;
            }
        }
    }
    norm.trim()
}

/// Byte bigrams of `s` packed as `u16`, sorted (the multiset [`dice`] compares).
fn sorted_bigrams(s: &str) -> Vec<u16> {
    let mut grams: Vec<u16> = s
        .as_bytes()
        .windows(2)
        .map(|w| (w[0] as u16) << 8 | w[1] as u16)
        .collect();
    grams.sort_unstable();
    grams
}

/// Size of the multiset intersection of two sorted bigram lists (one merge pass, no allocation).
fn common_bigrams(a: &[u16], b: &[u16]) -> usize {
    let (mut i, mut j, mut n) = (0, 0, 0);
    while i < a.len() && j < b.len() {
        match a[i].cmp(&b[j]) {
            std::cmp::Ordering::Less => i += 1,
            std::cmp::Ordering::Greater => j += 1,
            std::cmp::Ordering::Equal => {
                n += 1;
                i += 1;
                j += 1;
            }
        }
    }
    n
}

/// Character 2-gram Sorensen-Dice similarity in `[0.0, 1.0]` from precomputed sorted bigrams, or `0.0`
/// without comparing when even a full overlap could not reach `min` (dice <= 2 * min(na, nb) / (na + nb)).
fn dice(a: &str, a_grams: &[u16], b: &str, b_grams: &[u16], min: f64) -> f64 {
    if a == b {
        return 1.0;
    }
    if a_grams.is_empty() || b_grams.is_empty() {
        return 0.0;
    }
    let total = (a_grams.len() + b_grams.len()) as f64;
    if (2.0 * a_grams.len().min(b_grams.len()) as f64) / total < min {
        return 0.0;
    }
    (2.0 * common_bigrams(a_grams, b_grams) as f64) / total
}

/// A word of a [`PreparedTitle`]: its byte range in the text and its sorted bigrams.
#[derive(Debug, Clone)]
struct PreparedWord {
    start: usize,
    end: usize,
    grams: Vec<u16>,
}

/// Bit (0..64) of a bigram in a [`PreparedTitle::mask`].
fn gram_bit(gram: u16) -> u8 {
    ((gram as u32).wrapping_mul(0x9E37_79B1) >> 26) as u8
}

/// How many of `bits` are set in `mask`: an upper bound on how many of those bigrams the masked title has.
fn bits_in(bits: &[u8], mask: u64) -> usize {
    bits.iter().filter(|&&b| (mask >> b) & 1 == 1).count()
}

/// A core title with its bigrams and words precomputed, so fuzzy comparisons don't allocate.
#[derive(Debug, Clone)]
pub struct PreparedTitle {
    pub text: String,
    grams: Vec<u16>,
    words: Vec<PreparedWord>,
    /// Bloom-style set of all bigrams (one bit each, see [`gram_bit`]).
    mask: u64,
    /// [`gram_bit`] of every bigram, and of every bigram inside a word (no space), for [`bits_in`].
    bits: Vec<u8>,
    word_bits: Vec<u8>,
}

impl PreparedTitle {
    pub fn new(text: &str) -> Self {
        let words: Vec<PreparedWord> = text
            .split_whitespace()
            .map(|w| {
                let start = w.as_ptr() as usize - text.as_ptr() as usize;
                PreparedWord { start, end: start + w.len(), grams: sorted_bigrams(w) }
            })
            .collect();
        let grams = sorted_bigrams(text);
        let bits: Vec<u8> = grams.iter().map(|&g| gram_bit(g)).collect();
        let word_bits = words.iter().flat_map(|w| w.grams.iter().map(|&g| gram_bit(g))).collect();
        let mask = bits.iter().fold(0u64, |m, &b| m | 1 << b);
        Self { text: text.to_string(), grams, words, mask, bits, word_bits }
    }

    fn word(&self, w: &PreparedWord) -> &str {
        &self.text[w.start..w.end]
    }
}

/// Which rule of [`core_title_similarity_step`] produced the score.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FuzzyStep {
    None,
    Exact,
    /// The shorter title starts the longer one ("kusuriya" / "kusuriya no hitorigoto").
    Prefix,
    /// Every word of the shorter title is in the longer one ("frieren" / "sousou no frieren").
    Words,
    Substring,
    Dice,
}

/// Score similarity between a query core title and a candidate entry's core title (after season isolation).
/// Handles exact matches, abbreviated titles (e.g. `"kusuriya"` vs `"kusuriya no hitorigoto"`),
/// word-subset matches (e.g. `"frieren"` vs `"sousou no frieren"`), and fuzzy Romanization variants.
#[cfg(test)]
fn core_title_similarity(query: &PreparedTitle, cand: &PreparedTitle) -> f64 {
    core_title_similarity_step(query, cand).0
}

/// [`core_title_similarity`] with the rule that matched. Whether a score is accepted is decided by
/// [`AnimeMatcherIndex::fuzzy_match`]; this function only measures.
fn core_title_similarity_step(query: &PreparedTitle, cand: &PreparedTitle) -> (f64, FuzzyStep) {
    let (query_core, cand_core) = (query.text.as_str(), cand.text.as_str());
    if query_core.is_empty() || cand_core.is_empty() {
        return (0.0, FuzzyStep::None);
    }
    if query_core == cand_core {
        return (1.0, FuzzyStep::Exact);
    }

    let (shorter, longer) = if query_core.len() <= cand_core.len() {
        (query, cand)
    } else {
        (cand, query)
    };
    let (short_text, long_text) = (shorter.text.as_str(), longer.text.as_str());

    if short_text.len() < 4 {
        return (0.0, FuzzyStep::None);
    }

    let len_ratio = short_text.len() as f64 / long_text.len() as f64;

    // Cheap exact bounds that rule steps out before any string work (they never change a score):
    // a substring (steps 1 and 3) has all of its bigrams in the longer title, and step 2 needs at least
    // ~72.4% of the shorter title's in-word bigrams there (a word dice >= 0.84 shares >= 0.724 of its bigrams).
    let short_hits = bits_in(&shorter.bits, longer.mask);
    let substring_possible = short_hits == shorter.bits.len();
    let words_possible =
        bits_in(&shorter.word_bits, longer.mask) as f64 >= 0.72 * shorter.word_bits.len() as f64;

    // 1. Word-boundary prefix match (e.g. "kusuriya" -> "kusuriya no hitorigoto")
    if substring_possible
        && long_text.starts_with(short_text)
        && long_text.as_bytes().get(short_text.len()) == Some(&b' ')
    {
        return (0.92 + 0.07 * len_ratio, FuzzyStep::Prefix);
    }

    // 2. All words of the shorter title appear as complete words (or strong fuzzy word matches) in the longer title
    if words_possible && !shorter.words.is_empty() {
        let all_words_match = shorter.words.iter().all(|swp| {
            let sw = shorter.word(swp);
            longer.words.iter().any(|lwp| {
                let lw = longer.word(lwp);
                lw == sw
                    || (sw.len() >= 5 && lw.starts_with(sw))
                    || (sw.len() >= 5
                        && lw.len() >= 5
                        && dice(sw, &swp.grams, lw, &lwp.grams, 0.84) >= 0.84)
            })
        });
        if all_words_match {
            return (0.86 + 0.10 * len_ratio, FuzzyStep::Words);
        }
    }

    // 3. Contiguous substring match for titles >= 5 chars with reasonable length ratio
    if substring_possible && short_text.len() >= 5 && len_ratio >= 0.55 && long_text.contains(short_text) {
        return (0.78 + 0.10 * len_ratio, FuzzyStep::Substring);
    }

    // 4. Overall character bigram Sorensen-Dice fuzzy similarity (shared bigrams <= short_hits)
    let total = (shorter.grams.len() + longer.grams.len()) as f64;
    if total == 0.0 || (2.0 * short_hits as f64) / total < 0.74 {
        return (0.0, FuzzyStep::None);
    }
    let score = dice(query_core, &query.grams, cand_core, &cand.grams, 0.74);
    if score >= 0.74 {
        return (score, FuzzyStep::Dice);
    }

    (0.0, FuzzyStep::None)
}

/// Lowest fuzzy score that counts as a match.
const FUZZY_THRESHOLD: f64 = 0.74;
/// Two anime whose best scores are closer than this are rivals: the match is only accepted when one of
/// them is the base title the others extend.
const FUZZY_RIVAL_MARGIN: f64 = 0.03;
/// A single word found inside a longer title ("demo" in "chuunibyou demo koi ga shitai") must be at least
/// this share of it. A single word that starts the title ("kusuriya") is not affected.
const FUZZY_SINGLE_WORD_RATIO: f64 = 0.4;

/// Titles shorter than this only match by overall similarity (typos, romanization) with at least
/// [`FUZZY_SHORT_TITLE_SCORE`].
const FUZZY_SHORT_TITLE: usize = 10;
const FUZZY_SHORT_TITLE_SCORE: f64 = 0.9;

/// Overall similarity from which two titles count as the same string written differently.
const FUZZY_CLOSE_SCORE: f64 = 0.85;

/// How a fuzzy candidate relates to the name, strongest first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum FuzzyTier {
    /// Nearly the same string (a typo, another romanization).
    Close,
    /// The name is a shorter form of the title ("kusuriya").
    Abbreviation,
    /// The title is a shorter form of the name: the name says more ("... Traumend", "... (MDZS)").
    Extended,
    /// Only similar letters, neither the same words nor one inside the other ("... goddesses arc" and
    /// "... tenri arc"): taken only when nothing relates better.
    Similar,
}

/// The best fuzzy candidate title of one anime.
#[derive(Debug, Clone, Copy)]
struct FuzzyCandidate<'a> {
    tier: FuzzyTier,
    score: f64,
    anime_id: i64,
    /// Season-stripped candidate title.
    text: &'a str,
}

/// Normalized words that mark a file as a special, an extra or a film rather than an episode of the
/// series it is named after (see [`AnimeMatcherIndex::names_a_special`]).
const SPECIAL_MARKERS: &[&str] = &[
    "ova", "ona", "sp", "especial", "especiales", "mini", "extra", "extras", "movie", "pelicula",
    "gekijouban", "op", "ed", "opening", "ending", "ncop", "nced", "creditless", "pv", "cm", "omake",
    "intermission", "recap", "resumen", "trailer", "preview", "menu", "bonus", "drama",
];

/// One fuzzy-matchable normalized title in [`AnimeMatcherIndex::norms_by_season`].
#[derive(Debug, Clone)]
pub struct NormTitle {
    /// Full normalized title (e.g. `"kusuriya no hitorigoto 2"`).
    pub norm: String,
    /// Season-stripped core title with its bigrams, precomputed at build time (e.g. `"kusuriya no hitorigoto"`).
    pub core: PreparedTitle,
    /// Effective season of this title / entry.
    pub season: u32,
    pub anime_id: i64,
}

/// `(anime_id, title_romaji, cover, user_progress, episodes)` of a matched entry.
pub type TitleMatch = (i64, String, String, u32, Option<u32>);

/// What decided a match, strongest first. Stored in `local_episodes.match_kind`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MatchKind {
    /// A title the user linked to the anime.
    Alias,
    /// The name is exactly one of the anime's titles.
    Title,
    /// The file sits in a folder linked to the anime (`custom_folder`) and names no other anime.
    Folder,
    /// The parent folder's own name is one of the anime's titles.
    Directory,
    /// The name is close to one of the anime's titles.
    Fuzzy,
    /// `anime-relations` sent the episode to another anime (continuous numbering, a later season).
    Relation,
}

impl MatchKind {
    pub fn as_str(self) -> &'static str {
        match self {
            MatchKind::Alias => "alias",
            MatchKind::Title => "title",
            MatchKind::Folder => "folder",
            MatchKind::Directory => "directory",
            MatchKind::Fuzzy => "fuzzy",
            MatchKind::Relation => "relation",
        }
    }

    /// A match that proves the file's folder holds this anime (used to link folders automatically).
    pub fn is_title_evidence(self) -> bool {
        matches!(self, MatchKind::Alias | MatchKind::Title | MatchKind::Directory | MatchKind::Relation)
    }
}

/// Title step of a match: depends only on the normalized title, so callers match each distinct title once.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TitleCandidates {
    pub alias: Option<i64>,
    /// Every entry with exactly this normalized title, lowest id first.
    pub exact: Vec<i64>,
    /// Best unambiguous fuzzy match; only looked for when there is no alias and no exact title.
    pub fuzzy: Option<i64>,
    /// The fuzzy match is a title that the name extends ("Overlord II Especial", "Title (MDZS)").
    pub fuzzy_says_more: bool,
}

impl TitleCandidates {
    pub fn first(&self) -> Option<i64> {
        self.alias.or_else(|| self.exact.first().copied()).or(self.fuzzy)
    }
}

/// A resolved file: the list entry and which of its episodes the file is.
#[derive(Debug, Clone, PartialEq)]
pub struct EpisodeMatch {
    pub anime_id: i64,
    pub title: String,
    pub cover: String,
    pub progress: u32,
    pub episodes: Option<u32>,
    /// Episode of `anime_id` (after any relation redirect); `None` when the name has no episode number.
    pub episode: Option<u32>,
    pub episode_alt: Option<u32>,
    pub kind: MatchKind,
}

impl EpisodeMatch {
    pub fn into_title_match(self) -> TitleMatch {
        (self.anime_id, self.title, self.cover, self.progress, self.episodes)
    }
}

/// Key of a directory in [`AnimeMatcherIndex::custom_folders`]: Unicode lowercase (Windows paths are
/// case-insensitive, `Ñ` included), accents composed, `\` separators, no trailing separator.
pub fn normalize_dir_key(path: &str) -> String {
    let mut key: String = crate::detection::anitomy::compose(path)
        .chars()
        .map(|c| if c == '/' { '\\' } else { c })
        .flat_map(char::to_lowercase)
        .collect();
    while key.ends_with('\\') {
        key.pop();
    }
    key
}

/// `child_key` is strictly inside `dir_key` (both [`normalize_dir_key`] keys), by whole path segments.
pub fn key_within(child_key: &str, dir_key: &str) -> bool {
    !dir_key.is_empty()
        && child_key.len() > dir_key.len()
        && child_key.starts_with(dir_key)
        && child_key[dir_key.len()..].starts_with('\\')
}

/// Episode `n` exists in an anime with `episodes` episodes (unknown totals accept any number but 0).
fn is_valid_episode(n: u32, episodes: Option<u32>) -> bool {
    n != 0 && episodes.map_or(true, |max| max == 0 || n <= max)
}

/// Fast in-memory matcher index built from a single SQL pass so batch episode/torrent matching is O(1) with zero DB queries per item.
pub struct AnimeMatcherIndex {
    pub by_id: HashMap<i64, (String, String, u32, Option<u32>)>,
    pub external_ids: HashMap<i64, (Option<i64>, Option<i64>, u32)>,
    pub by_anilist_id: HashMap<i64, i64>,
    pub by_mal_id: HashMap<i64, i64>,
    pub user_aliases: HashMap<String, i64>,
    /// Every entry that has this normalized title, lowest id first (remakes and seasons can share one).
    /// Also holds `"<title> <start year>"`, so "Kanon (2006)" finds the right remake.
    pub exact_norm: HashMap<String, Vec<i64>>,
    /// Linked folders (`custom_folder`) by [`normalize_dir_key`]. Several entries may share a folder.
    pub custom_folders: HashMap<String, Vec<i64>>,
    /// Fuzzy-matchable titles by effective season, each bucket in build order (earlier wins ties).
    pub norms_by_season: HashMap<u32, Vec<NormTitle>>,
    /// Normalized titles of each entry.
    pub norms_by_id: HashMap<i64, Vec<String>>,
    /// Lowercased titles of each entry as written, to tell apart entries whose normalized titles are
    /// equal ("K-ON!" / "K-ON!!").
    pub raw_titles: HashMap<i64, Vec<String>>,
    /// Year each entry started airing, when known.
    pub start_years: HashMap<i64, u32>,
    /// Entries that are themselves an OVA, a special or an ONA (AniList format).
    pub special_formats: HashSet<i64>,
}

impl AnimeMatcherIndex {
    pub fn title_match_for(&self, aid: i64) -> Option<TitleMatch> {
        self.by_id
            .get(&aid)
            .map(|(t, cov, prog, eps)| (aid, t.clone(), cov.clone(), *prog, *eps))
    }

    fn entry_match(&self, aid: i64, episode: Option<u32>, episode_alt: Option<u32>, kind: MatchKind) -> Option<EpisodeMatch> {
        let (title, cover, progress, episodes) = self.by_id.get(&aid)?;
        Some(EpisodeMatch {
            anime_id: aid,
            title: title.clone(),
            cover: cover.clone(),
            progress: *progress,
            episodes: *episodes,
            episode,
            episode_alt,
            kind,
        })
    }

    fn season_of(&self, aid: i64) -> u32 {
        self.external_ids.get(&aid).map_or(1, |ids| ids.2)
    }

    /// Entries linked to the nearest linked folder above `file_path` (whole path segments, so
    /// `...\Fate Stay Night` never owns `...\Fate Stay Night Unlimited Blade Works\x.mkv`).
    pub fn folder_candidates(&self, file_path: &str) -> &[i64] {
        self.linked_folder(file_path).map_or(&[], |(_, ids)| ids)
    }

    /// Entries of every linked folder above `file_path`, nearest first.
    fn linked_folders(&self, file_path: &str) -> Vec<&[i64]> {
        let mut levels: Vec<&[i64]> = Vec::new();
        if self.custom_folders.is_empty() {
            return levels;
        }
        let mut key = normalize_dir_key(file_path);
        while let Some(pos) = key.rfind('\\') {
            key.truncate(pos);
            if let Some(ids) = self.custom_folders.get(&key) {
                levels.push(ids);
            }
        }
        levels
    }

    /// The nearest linked folder above `file_path` (its key) and the entries linked to it.
    pub fn linked_folder(&self, file_path: &str) -> Option<(String, &[i64])> {
        if self.custom_folders.is_empty() {
            return None;
        }
        let mut key = normalize_dir_key(file_path);
        while let Some(pos) = key.rfind('\\') {
            key.truncate(pos);
            if let Some(ids) = self.custom_folders.get(&key) {
                return Some((key, ids));
            }
        }
        None
    }

    /// Entries with exactly this normalized title (a user alias first).
    fn exact_ids(&self, norm: &str) -> Vec<i64> {
        if let Some(aid) = self.user_aliases.get(norm) {
            if self.by_id.contains_key(aid) {
                return vec![*aid];
            }
        }
        self.exact_norm.get(norm).cloned().unwrap_or_default()
    }

    /// Title step: user alias, exact normalized title, then season-isolated fuzzy matching.
    pub fn title_candidates(&self, normalized_title: &str) -> TitleCandidates {
        if normalized_title.is_empty() {
            return TitleCandidates::default();
        }
        let alias = self
            .user_aliases
            .get(normalized_title)
            .copied()
            .filter(|aid| self.by_id.contains_key(aid));
        let exact = self.exact_norm.get(normalized_title).cloned().unwrap_or_default();
        let fuzzy = if alias.is_none() && exact.is_empty() {
            self.fuzzy_match(normalized_title)
        } else {
            None
        };
        TitleCandidates {
            alias,
            exact,
            fuzzy: fuzzy.map(|f| f.0),
            fuzzy_says_more: fuzzy.map_or(false, |f| f.1 == FuzzyTier::Extended),
        }
    }

    /// The single entry a title points to on its own (no folder, no episode): alias, first exact title, fuzzy.
    pub fn match_title_only(&self, normalized_title: &str) -> Option<i64> {
        self.title_candidates(normalized_title).first()
    }

    /// Every anime a title is close to (same season only), each with its best candidate title.
    fn fuzzy_candidates(&self, normalized_title: &str) -> Vec<FuzzyCandidate<'_>> {
        let query_season = extract_effective_season(normalized_title);
        let query_core = strip_trailing_season(normalized_title, query_season);
        let mut best: Vec<FuzzyCandidate<'_>> = Vec::new();
        if query_core.len() < 4 {
            return best;
        }
        let query = PreparedTitle::new(query_core);

        for cand in self.norms_by_season.get(&query_season).into_iter().flatten() {
            let (score, step) = core_title_similarity_step(&query, &cand.core);
            if score < FUZZY_THRESHOLD {
                continue;
            }
            let text = cand.core.text.as_str();
            let query_is_shorter = query_core.len() <= text.len();
            // One changed letter in a short title is another anime ("nisekoi" / "kisekoi")
            if step == FuzzyStep::Dice
                && query_core.len().min(text.len()) < FUZZY_SHORT_TITLE
                && score < FUZZY_SHORT_TITLE_SCORE
            {
                continue;
            }
            if matches!(step, FuzzyStep::Words | FuzzyStep::Substring) {
                let (short, long) = if query_is_shorter { (query_core, text) } else { (text, query_core) };
                if !short.contains(' ') && (short.len() as f64) < FUZZY_SINGLE_WORD_RATIO * long.len() as f64 {
                    continue;
                }
            }
            let tier = match step {
                FuzzyStep::Exact => FuzzyTier::Close,
                FuzzyStep::Dice if score >= FUZZY_CLOSE_SCORE => FuzzyTier::Close,
                FuzzyStep::Dice => FuzzyTier::Similar,
                _ if query_is_shorter => FuzzyTier::Abbreviation,
                _ => FuzzyTier::Extended,
            };
            let found = FuzzyCandidate { tier, score, anime_id: cand.anime_id, text };
            match best.iter_mut().find(|b| b.anime_id == cand.anime_id) {
                Some(b) if (tier, -score) < (b.tier, -b.score) => *b = found,
                Some(_) => {}
                None => best.push(found),
            }
        }
        best
    }

    /// Season-isolated fuzzy match: never lets a Season 2/3 query (e.g. "kusuriya 3") reach a Season 1
    /// title, takes a nearly identical title over an abbreviation, and refuses to choose between
    /// different anime that fit about as well ("fate" against thirty Fate entries).
    fn fuzzy_match(&self, normalized_title: &str) -> Option<(i64, FuzzyTier)> {
        let cands = self.fuzzy_candidates(normalized_title);
        let tier = cands.iter().map(|c| c.tier).min()?;
        let pool: Vec<&FuzzyCandidate<'_>> = cands.iter().filter(|c| c.tier == tier).collect();

        // A name that shortens one title and extends another ("Sword Art Online Alicization" with only
        // "Sword Art Online" and "... Alicization War of Underworld" on the list) is an anime of its own
        if tier == FuzzyTier::Abbreviation
            && cands
                .iter()
                .any(|c| c.tier == FuzzyTier::Extended && !pool.iter().any(|p| p.anime_id == c.anime_id))
        {
            return None;
        }

        let top = pool.iter().copied().reduce(|a, b| if b.score > a.score { b } else { a })?;
        let near: Vec<&FuzzyCandidate<'_>> = pool
            .iter()
            .copied()
            .filter(|c| top.score - c.score < FUZZY_RIVAL_MARGIN)
            .collect();
        if near.len() == 1 {
            return Some((top.anime_id, tier));
        }

        // Rivals are fine when their titles form one chain ("kusuriya no hitorigoto" and its mini anime):
        // the base title for an abbreviation, the longest title when the name says even more than it.
        // Unrelated titles ("fate zero", "fate hf") mean the name is ambiguous.
        let extends = |long: &str, short: &str| {
            long.starts_with(short) && long.as_bytes().get(short.len()) == Some(&b' ')
        };
        let pick = near.iter().copied().reduce(|a, b| {
            let longer = b.text.len() > a.text.len();
            if (tier == FuzzyTier::Extended) == longer && b.text.len() != a.text.len() { b } else { a }
        })?;
        let one_chain = near.iter().all(|c| {
            c.anime_id == pick.anime_id
                || if tier == FuzzyTier::Extended { extends(pick.text, c.text) } else { extends(c.text, pick.text) }
        });
        one_chain.then_some((pick.anime_id, tier))
    }

    /// The name adds words to the titles of the anime it was matched to that make it something other
    /// than an episode: a special marker ("Overlord II - Especial 04", "Youjo Senki Mini Anime"), or,
    /// for a guess from a longer name, more than a short tag ("Kemono Friends - Friend Card 05").
    /// Such a file belongs to the anime but gets no episode number, so it never counts as watched.
    fn names_a_special(&self, parsed: &AnitomyElements, aid: i64, kind: MatchKind, guessed_from_longer_name: bool) -> bool {
        let no_titles = Vec::new();
        let titles = self.norms_by_id.get(&aid).unwrap_or(&no_titles);
        let mut known: HashSet<&str> = titles.iter().flat_map(|t| t.split(' ')).collect();
        if kind == MatchKind::Fuzzy && self.special_formats.contains(&aid) {
            // "Kiss X Sis OVA - 01" guessed as an entry that is itself the OVA: the marker names this entry.
            // Not for a folder's entry ("Especial 02" in a folder linked to a one-episode special).
            known.extend(["ova", "ona", "sp", "especial", "especiales"]);
        }
        // Title words written together are no added words: "Konnani" for "Konna ni", "Dainanaouji" for
        // "Dai Nana Ouji"
        let mut joined: HashSet<String> = HashSet::new();
        for title in titles {
            let words: Vec<&str> = title.split(' ').collect();
            for i in 0..words.len() {
                for j in i + 2..=(i + 4).min(words.len()) {
                    joined.insert(words[i..j].concat());
                }
            }
        }
        let extra: Vec<&str> = parsed
            .normalized_title
            .split(' ')
            .filter(|w| {
                !w.is_empty() && !known.contains(w) && !joined.contains(*w) && !w.chars().all(|c| c.is_ascii_digit())
            })
            .collect();
        if extra.iter().any(|w| SPECIAL_MARKERS.contains(w)) {
            return true;
        }
        let typed = parsed.anime_type.as_deref().map(normalize_anime_title).unwrap_or_default();
        if SPECIAL_MARKERS.contains(&typed.as_str()) && !known.contains(typed.as_str()) {
            return true;
        }
        guessed_from_longer_name && !(extra.is_empty() || (extra.len() == 1 && extra[0].len() <= 4))
    }

    /// Fuzzy candidates of a title, best first (diagnostics).
    #[cfg(test)]
    pub fn fuzzy_scores(&self, normalized_title: &str) -> Vec<(f64, i64, String)> {
        let mut cands = self.fuzzy_candidates(normalized_title);
        cands.sort_by(|a, b| (a.tier, -a.score).partial_cmp(&(b.tier, -b.score)).unwrap());
        cands
            .into_iter()
            .map(|c| (c.score, c.anime_id, format!("{} ({:?})", c.text, c.tier)))
            .collect()
    }

    /// The file's title only has words that a folder entry's longer title also has ("clannad" in the
    /// folder of "clannad after story"): the folder says more than the name does.
    fn is_shorter_form_of(&self, normalized_title: &str, folder: &[i64]) -> bool {
        let words: Vec<&str> = normalized_title.split(' ').collect();
        folder.iter().any(|aid| {
            self.norms_by_id.get(aid).map_or(false, |norms| {
                norms.iter().any(|n| {
                    n != normalized_title && {
                        let other: Vec<&str> = n.split(' ').collect();
                        other.len() > words.len() && words.iter().all(|w| other.contains(w))
                    }
                })
            })
        })
    }

    /// The name is exactly a title of other entries, but only a shorter form of a folder entry's title
    /// ("Clannad - 01" in the folder of "Clannad: After Story"). The folder is believed when the file's own
    /// folder is named after that entry, or when the number is no episode of the titled entries
    /// ("Black Lagoon 13" in the folder of the second season). A name that states season 1 means it.
    fn folder_says_more(
        &self,
        parsed: &AnitomyElements,
        titled: &[i64],
        episode: Option<u32>,
        folder: &[i64],
    ) -> bool {
        let norm = parsed.normalized_title.as_str();
        if parsed.anime_season == Some(1) || !self.is_shorter_form_of(norm, folder) {
            return false;
        }
        let folder_named_after_entry = parsed.parent_title.as_deref().map_or(false, |parent| {
            parent != norm
                && folder.iter().any(|aid| {
                    self.norms_by_id
                        .get(aid)
                        .map_or(false, |norms| norms.iter().any(|n| n == parent))
                })
        });
        let no_episode_of_titled = episode.map_or(false, |n| {
            titled
                .iter()
                .all(|aid| self.by_id.get(aid).map_or(true, |entry| !is_valid_episode(n, entry.3)))
        });
        folder_named_after_entry || no_episode_of_titled
    }

    /// Folder entries a file may fall back to. A name that asks for another season of an entry's own
    /// series ("Show S3" in the folder of "Show" and "Show 2") is not one of them: never a file of one
    /// season on the entry of another.
    fn folder_entries_for(&self, folder: &[i64], parsed: &AnitomyElements) -> Vec<i64> {
        let norm = parsed.normalized_title.as_str();
        let query_season = parsed
            .anime_season
            .filter(|s| *s > 1)
            .unwrap_or_else(|| extract_effective_season(norm));
        if query_season <= 1 {
            return folder.to_vec();
        }
        // The series as the name states it, and as the folders do when the season came only from a
        // season folder: "Show - Arc Name - NCED 01" in `Show\Season 3`
        let mut bases = vec![strip_trailing_season(norm, query_season)];
        if parsed.own_title.is_some() {
            if let Some(parent) = parsed.parent_title.as_deref() {
                if extract_effective_season(parent) == query_season {
                    bases.push(strip_trailing_season(parent, query_season));
                }
            }
        }
        folder
            .iter()
            .copied()
            .filter(|aid| {
                bases.iter().all(|base| {
                    // Seasons of the entry's titles that are this series ("show" / "show 2" for base "show")
                    let seasons: Vec<u32> = self
                        .norms_by_id
                        .get(aid)
                        .into_iter()
                        .flatten()
                        .filter_map(|n| {
                            let season = extract_effective_season(n);
                            (strip_trailing_season(n, season) == *base).then_some(season)
                        })
                        .collect();
                    seasons.is_empty() || seasons.contains(&query_season)
                })
            })
            .collect()
    }

    /// One entry out of several candidates: the season the name states, an episode number that exists,
    /// the title as written. Entries sharing a folder are never guessed between.
    fn pick(&self, mut set: Vec<i64>, parsed: &AnitomyElements, episode: Option<u32>, kind: MatchKind) -> Option<i64> {
        if set.len() <= 1 {
            return set.first().copied();
        }
        let narrow = |set: &mut Vec<i64>, keep: &dyn Fn(i64) -> bool| {
            let kept: Vec<i64> = set.iter().copied().filter(|aid| keep(*aid)).collect();
            if !kept.is_empty() {
                *set = kept;
            }
        };

        match parsed.anime_season.filter(|s| *s > 1) {
            Some(season) => narrow(&mut set, &|aid| self.season_of(aid) == season),
            // Entries sharing one title: without a season in the name, the first season is meant
            None if kind != MatchKind::Folder => narrow(&mut set, &|aid| self.season_of(aid) == 1),
            None => {}
        }
        if let Some(n) = episode {
            narrow(&mut set, &|aid| {
                self.by_id.get(&aid).map_or(false, |entry| is_valid_episode(n, entry.3))
            });
        }
        if set.len() > 1 {
            let written = parsed.anime_title.to_lowercase();
            narrow(&mut set, &|aid| {
                self.raw_titles.get(&aid).map_or(false, |titles| titles.contains(&written))
            });
        }
        match (set.len(), kind) {
            (1, _) => set.first().copied(),
            (_, MatchKind::Folder) => None,
            _ => set.first().copied(),
        }
    }

    /// List entry for the destination of a relation rule.
    fn entry_for_ids(&self, anilist_id: Option<i64>, mal_id: Option<i64>) -> Option<i64> {
        anilist_id
            .and_then(|id| self.by_anilist_id.get(&id).copied())
            .or_else(|| mal_id.and_then(|id| self.by_mal_id.get(&id).copied()))
    }

    /// Episode `n` is not an episode of `aid` (0, or past its total): where `anime-relations` or the
    /// list's own seasons say it belongs. Port of Taiga's `ValidateEpisodeNumber` redirection, by ID.
    fn redirect(&self, aid: i64, kind: MatchKind, parsed: &AnitomyElements, n: u32, alt: Option<u32>) -> Option<EpisodeMatch> {
        let relations = relations_db();
        let (anilist_id, mal_id, entry_season) = self.external_ids.get(&aid).copied().unwrap_or((None, None, 1));
        let destination = |red: EpisodeRedirection| -> Option<EpisodeMatch> {
            let dst = self.entry_for_ids(red.dst_anilist_id, red.dst_mal_id)?;
            let kind = if dst == aid { kind } else { MatchKind::Relation };
            self.entry_match(dst, Some(red.dst_episode), red.dst_episode_alt, kind)
        };

        // 1. Rules of the matched entry. A rule whose destination is not on the list ends the search.
        if let Some(red) = relations.find_by_id(anilist_id, mal_id, n, alt) {
            return destination(red);
        }

        // 2. The name states a season ("Shingeki no Kyojin Season 4 - 87"): the number may count from the
        //    first season, so try the rules of the base title's entries, then of the base title itself.
        let norm = parsed.normalized_title.as_str();
        let base = strip_trailing_season(norm, extract_effective_season(norm));
        if base != norm {
            for base_id in self.exact_ids(base) {
                if base_id == aid {
                    continue;
                }
                let (b_anilist, b_mal, _) = self.external_ids.get(&base_id).copied().unwrap_or((None, None, 1));
                if let Some(found) = relations.find_by_id(b_anilist, b_mal, n, alt).and_then(&destination) {
                    return Some(found);
                }
            }
            if let Some(found) = relations.find_by_exact_title(base, n, alt).and_then(&destination) {
                return Some(found);
            }
        }

        // 3. Continuous numbering across the list's own seasons: "<title> 2", "<title> 3"...
        let (_, _, _, episodes) = self.by_id.get(&aid)?;
        if let Some(first_max) = episodes.filter(|&m| m > 0 && n > m) {
            let mut remaining = n - first_max;
            let no_titles = Vec::new();
            let own_titles = self.norms_by_id.get(&aid).unwrap_or(&no_titles);
            for next_season in (entry_season + 1)..=10 {
                // "<name> 2", then "<any title of the entry> 2"
                let next_id = std::iter::once(norm)
                    .chain(own_titles.iter().map(String::as_str))
                    .find_map(|title| self.exact_ids(&format!("{} {}", title, next_season)).first().copied())?;
                let (_, _, _, next_episodes) = self.by_id.get(&next_id)?;
                let max = next_episodes.unwrap_or(u32::MAX);
                if max == 0 || remaining <= max {
                    return self.entry_match(next_id, Some(remaining), None, MatchKind::Relation);
                }
                remaining -= max;
            }
        }
        None
    }

    /// Rules that reach a list entry from a title that is not on the list itself (the first season was
    /// never added, but its continuation was).
    fn match_by_relations_only(&self, parsed: &AnitomyElements, episode: Option<u32>, alt: Option<u32>) -> Option<EpisodeMatch> {
        let relations = relations_db();
        let norm = parsed.normalized_title.as_str();
        let season = parsed
            .anime_season
            .filter(|s| *s > 1)
            .unwrap_or_else(|| extract_effective_season(norm));
        let base = strip_trailing_season(norm, season);

        if let Some(n) = episode {
            let redirected = relations
                .find_by_exact_title(norm, n, alt)
                .or_else(|| relations.find_by_exact_title(base, n, alt))
                .and_then(|red| {
                    let dst = self.entry_for_ids(red.dst_anilist_id, red.dst_mal_id)?;
                    self.entry_match(dst, Some(red.dst_episode), red.dst_episode_alt, MatchKind::Relation)
                });
            if redirected.is_some() {
                return redirected;
            }
        }

        // "Title S3": the entry that rules call the third season of the base title
        if season > 1 {
            let by_entry = self.exact_ids(base).into_iter().find_map(|base_id| {
                let (anilist_id, mal_id, _) = self.external_ids.get(&base_id).copied()?;
                relations.season_by_id(anilist_id, mal_id, season)
            });
            let (dst_anilist, dst_mal) = by_entry.or_else(|| relations.season_by_exact_title(base, season))?;
            let dst = self.entry_for_ids(dst_anilist, dst_mal)?;
            return self.finish(dst, MatchKind::Relation, parsed, episode, alt);
        }
        None
    }

    /// Episode step for the chosen entry: validate the number, follow redirections.
    fn finish(
        &self,
        aid: i64,
        kind: MatchKind,
        parsed: &AnitomyElements,
        episode: Option<u32>,
        episode_alt: Option<u32>,
    ) -> Option<EpisodeMatch> {
        let (_, _, _, episodes) = self.by_id.get(&aid)?;
        let episodes = *episodes;

        // "25 Spice Girl.mkv" in the anime's folder: the leading number is the episode
        let from_folder = matches!(kind, MatchKind::Folder | MatchKind::Directory);
        let leading = if episode.is_none() && from_folder { parsed.leading_number } else { None };

        let Some(n) = episode.or(leading) else {
            // A single-episode anime (a movie) needs no number
            return self.entry_match(aid, (episodes == Some(1)).then_some(1), None, kind);
        };
        if is_valid_episode(n, episodes) {
            return self.entry_match(aid, Some(n), episode_alt, kind);
        }
        if let Some(found) = self.redirect(aid, kind, parsed, n, episode_alt) {
            return Some(found);
        }
        if leading.is_some() {
            // The number was something else ("5 Centimeters per Second")
            return self.entry_match(aid, (episodes == Some(1)).then_some(1), None, kind);
        }
        // Not an episode of this entry. A title the user linked keeps the file anyway, as does episode 0.
        if kind == MatchKind::Alias || n == 0 {
            return self.entry_match(aid, Some(n), episode_alt, kind);
        }
        None
    }

    /// Entry and episode for a parsed name, given the title step for `parsed.normalized_title`
    /// ([`Self::title_candidates`]). `file_path` brings in the linked folders.
    ///
    /// 1. A user alias wins.
    /// 2. Title against folder: an exact title that the folder agrees with; a folder entry when the name
    ///    matches nothing or is only a shorter form of the folder entry's title; else the exact title.
    /// 3. An unambiguous fuzzy match, then the parent folder's own name.
    /// 4. Episode validation and `anime-relations` redirection by ID (see [`Self::finish`]).
    /// 5. A name between two episodes ("05.5") is matched as episode 5 would be, then is an extra: it is
    ///    a recap or an OVA, never episode 5 (which "play episode 5" would otherwise open).
    pub fn resolve(
        &self,
        cands: &TitleCandidates,
        parsed: &AnitomyElements,
        file_path: Option<&str>,
    ) -> Option<EpisodeMatch> {
        let found = self.resolve_numbered(cands, parsed, file_path)?;
        if parsed.between_episodes && found.episode.is_some() {
            return Some(EpisodeMatch { episode: None, episode_alt: None, ..found });
        }
        Some(found)
    }

    fn resolve_numbered(
        &self,
        cands: &TitleCandidates,
        parsed: &AnitomyElements,
        file_path: Option<&str>,
    ) -> Option<EpisodeMatch> {
        let norm = parsed.normalized_title.as_str();
        let levels: Vec<&[i64]> = file_path.map_or_else(Vec::new, |p| self.linked_folders(p));
        let folder: &[i64] = levels.first().copied().unwrap_or(&[]);
        let mut episode = parsed.episode_number;
        let mut episode_alt = parsed.episode_number_alt;
        let mut titled: Vec<i64> = cands.exact.clone();

        if cands.alias.is_none() {
            // The number and the episode title may be part of the anime's title
            // ("Zom 100 - Bucket List of the Dead"), as in Taiga's merged title lookup.
            let merged = match (episode, parsed.episode_title.as_deref(), parsed.anime_season.unwrap_or(1)) {
                (Some(n), Some(episode_title), 1) => {
                    self.exact_ids(&normalize_anime_title(&format!("{} {} {}", parsed.anime_title, n, episode_title)))
                }
                _ => Vec::new(),
            };
            if !merged.is_empty() {
                titled = merged;
                episode = None;
                episode_alt = None;
            } else {
                let mut title = norm;
                if let Some(own) = parsed.own_title.as_deref().filter(|_| titled.is_empty()) {
                    // The season came from a "Season 2" folder, but the name already is the sequel's title
                    // ("Season 2\\Non Non Biyori Repeat - 01")
                    titled = self.exact_ids(own);
                    title = own;
                }
                if let Some(year) = parsed.anime_year {
                    // "Kanon (2006)": the year picks the remake, and an entry that started in another year
                    // is another anime with the same title (Taiga looks up "Title (Year)" the same way).
                    // Also for the title without a folder's season ("Season 3\\Rozen Maiden (2013) - 01").
                    match self.exact_norm.get(&format!("{} {}", title, year)) {
                        Some(ids) => titled = ids.clone(),
                        None => titled.retain(|aid| !self.start_years.contains_key(aid)),
                    }
                }
            }
        }

        let mut fuzzy_says_more = cands.fuzzy_says_more;
        let chosen: Option<(Vec<i64>, MatchKind)> = if let Some(alias) = cands.alias {
            Some((vec![alias], MatchKind::Alias))
        } else {
            let agreed: Vec<i64> = titled.iter().copied().filter(|aid| folder.contains(aid)).collect();
            let folder_entries = if agreed.is_empty()
                && !folder.is_empty()
                && (titled.is_empty() || self.folder_says_more(parsed, &titled, episode, folder))
            {
                self.folder_entries_for(folder, parsed)
            } else {
                Vec::new()
            };
            if !agreed.is_empty() {
                Some((agreed, MatchKind::Title))
            } else if !folder_entries.is_empty() {
                match cands.fuzzy.filter(|aid| folder_entries.contains(aid)) {
                    Some(aid) => Some((vec![aid], MatchKind::Fuzzy)),
                    None => Some((folder_entries, MatchKind::Folder)),
                }
            } else if !titled.is_empty() {
                Some((titled, MatchKind::Title))
            } else if let Some(aid) = cands.fuzzy {
                Some((vec![aid], MatchKind::Fuzzy))
            } else if let Some((aid, says_more)) = self.own_title_fuzzy(parsed) {
                fuzzy_says_more = says_more;
                Some((vec![aid], MatchKind::Fuzzy))
            } else {
                parsed
                    .parent_title
                    .as_deref()
                    .filter(|parent| *parent != norm)
                    .map(|parent| self.exact_ids(parent))
                    .filter(|ids| !ids.is_empty())
                    .map(|ids| (ids, MatchKind::Directory))
            }
        };

        let Some((set, kind)) = chosen else {
            return self.match_by_relations_only(parsed, episode, episode_alt);
        };
        let aid = self.pick(set, parsed, episode, kind)?;
        // "Sword Art Online - S00E10": season 0 holds the specials, never an episode of the series
        let specials_season =
            parsed.anime_season == Some(0) && kind != MatchKind::Alias && !self.special_formats.contains(&aid);
        if specials_season
            || (matches!(kind, MatchKind::Fuzzy | MatchKind::Folder | MatchKind::Directory)
                && self.names_a_special(parsed, aid, kind, kind == MatchKind::Fuzzy && fuzzy_says_more))
        {
            return self.entry_match(aid, None, None, kind);
        }
        let found = self.finish(aid, kind, parsed, episode, episode_alt);
        if found.is_none() && matches!(kind, MatchKind::Folder | MatchKind::Fuzzy) {
            // The number is no episode of that anime (a guess that hit the one-episode OVA, a movie's
            // folder inside the series' folder): another entry of the folder, or of the folders above,
            // may hold it
            for (depth, level) in levels.iter().enumerate() {
                if depth == 0 && kind == MatchKind::Folder {
                    continue;
                }
                let mut entries = self.folder_entries_for(level, parsed);
                entries.retain(|other| *other != aid);
                let held = self
                    .pick(entries, parsed, episode, MatchKind::Folder)
                    .and_then(|aid| self.finish(aid, MatchKind::Folder, parsed, episode, episode_alt));
                if held.is_some() {
                    return held;
                }
            }
        }
        found
    }

    /// "Season 3\\Show - Arc Name - 01" when nothing has that title: the season came only from a folder,
    /// so the name is guessed without it ("Show - Arc Name"), among the entries that season does not rule
    /// out. Returns the entry and whether the name says more than its title.
    fn own_title_fuzzy(&self, parsed: &AnitomyElements) -> Option<(i64, bool)> {
        let own = parsed.own_title.as_deref()?;
        let cands = self.title_candidates(own);
        let aid = cands.fuzzy?;
        (!self.folder_entries_for(&[aid], parsed).is_empty()).then_some((aid, cands.fuzzy_says_more))
    }

    /// Match a parsed `AnitomyElements` against the index: [`Self::title_candidates`] then [`Self::resolve`].
    pub fn match_episode(&self, parsed: &AnitomyElements, file_path: Option<&str>) -> Option<EpisodeMatch> {
        let cands = self.title_candidates(&parsed.normalized_title);
        self.resolve(&cands, parsed, file_path)
    }
}

pub struct Database {
    /// Write connection (also used for reads that must see the caller's own open transaction).
    pub conn: Mutex<Connection>,
    /// Read-only (`PRAGMA query_only`) connection on the same WAL file for hot UI reads, so they don't queue
    /// behind sync / scan writes. `None` for in-memory databases (tests): reads then use `conn`.
    read_conn: Option<Mutex<Connection>>,
    /// Cached matcher index tagged with the `matcher_generation` it was built at.
    matcher_cache: RwLock<Option<(u64, Arc<AnimeMatcherIndex>)>>,
    /// Bumped by the SQLite update hook on every row change in `anime_entries` / `title_aliases`.
    matcher_generation: Arc<AtomicU64>,
    /// `app_dataackups` for settings snapshots (`None` for in-memory test databases).
    backup_dir: Option<PathBuf>,
    /// Folder of the account databases (`storage`); `None` for in-memory test databases.
    accounts_dir: Option<PathBuf>,
    /// Which account database is attached: bumped by every switch, which holds it for writing. Work that
    /// started for one account writes through [`Database::for_account`], so it never lands in another's.
    account_epoch: RwLock<u64>,
    /// Library folders the watcher can't read right now (folder id → unix second it went offline). A view
    /// state, never stored: nothing of an offline folder is deleted.
    offline_folders: RwLock<HashMap<i64, i64>>,
    /// One library scan at a time (`Database::run_scan`).
    pub(crate) scan_lock: Mutex<()>,
    /// What the running library scan is doing, for the frontend.
    pub scan_progress: Arc<ScanProgressHub>,
}

/// AniList ids of the demo entries the removed seed used to insert.
const SEEDED_ANIME_IDS: [i64; 8] = [
    195516, 154587, 171018, 153518, 161645, 130003, 4224, 176301,
];
/// Exact names of the demo torrent rules the removed seed used to insert.
const SEEDED_TORRENT_RULE_NAMES: [&str; 2] = [
    "SubsPlease 1080p (Watching)",
    "Dandadan - Erai-raws 1080p Auto",
];
const SEED_MARKER_KEY: &str = "seeded_kusuriya_s3";
/// Flat torrent rules from before filters / priority tiers; converted once by
/// `migrate_legacy_torrent_rules`, then dropped.
const LEGACY_TORRENT_RULES_TABLE: &str = "torrent_rules";
/// `app_settings` key holding the list owner's score format (`accounts` holds the owner itself), kept out
/// of `AppSettings` so a frontend settings save can never overwrite it. Written by pulls only.
const SCORE_FORMAT_KEY: &str = "tracker_score_format";
/// Shown until the first pull tells otherwise (scores are stored on this scale anyway).
pub const DEFAULT_SCORE_FORMAT: &str = "POINT_100";

/// `watch_history.player_name` of rows logged from manual progress changes (not a media player).
pub const MANUAL_HISTORY_PLAYER: &str = "Manual";

/// Column list used by every `anime_entries` insert (40 columns, bound as ?1..?40).
/// `custom_synonyms_json` is only written on insert, never by the conflict updates.
const ENTRY_INSERT_COLUMNS: &str = "id, anilist_id, mal_id, title_romaji, title_english, title_native,
    synonyms_json, normalized_titles_json, format, airing_status, episodes,
    duration, season, season_year, average_score, cover_image, banner_image,
    cover_color, synopsis, genres_json, studios_json, next_airing_episode,
    next_airing_at, trailer_url, site_url, source_material, user_status,
    user_progress, user_score, user_repeats, user_notes, user_started_at,
    user_completed_at, custom_folder, updated_at, sync_pending, anilist_list_entry_id,
    start_date, end_date, custom_synonyms_json";

/// Metadata refreshed on conflict regardless of who wins the user fields.
/// `custom_folder` is always preserved unless the incoming row sets one; `sync_pending` is never touched here.
const ENTRY_METADATA_UPDATE: &str = "anilist_id = COALESCE(excluded.anilist_id, anime_entries.anilist_id),
    mal_id = COALESCE(excluded.mal_id, anime_entries.mal_id),
    title_romaji = excluded.title_romaji,
    title_english = excluded.title_english,
    title_native = excluded.title_native,
    synonyms_json = excluded.synonyms_json,
    normalized_titles_json = excluded.normalized_titles_json,
    format = excluded.format,
    airing_status = excluded.airing_status,
    episodes = excluded.episodes,
    duration = excluded.duration,
    season = excluded.season,
    season_year = excluded.season_year,
    average_score = excluded.average_score,
    cover_image = CASE WHEN excluded.cover_image != '' THEN excluded.cover_image ELSE anime_entries.cover_image END,
    banner_image = COALESCE(excluded.banner_image, anime_entries.banner_image),
    cover_color = COALESCE(excluded.cover_color, anime_entries.cover_color),
    synopsis = CASE WHEN excluded.synopsis != '' THEN excluded.synopsis ELSE anime_entries.synopsis END,
    genres_json = excluded.genres_json,
    studios_json = excluded.studios_json,
    next_airing_episode = excluded.next_airing_episode,
    next_airing_at = excluded.next_airing_at,
    trailer_url = COALESCE(excluded.trailer_url, anime_entries.trailer_url),
    site_url = COALESCE(excluded.site_url, anime_entries.site_url),
    source_material = COALESCE(excluded.source_material, anime_entries.source_material),
    start_date = COALESCE(excluded.start_date, anime_entries.start_date),
    end_date = COALESCE(excluded.end_date, anime_entries.end_date),
    custom_folder = COALESCE(excluded.custom_folder, anime_entries.custom_folder),
    anilist_list_entry_id = COALESCE(excluded.anilist_list_entry_id, anime_entries.anilist_list_entry_id)";

/// User-list fields overwritten on conflict when the incoming row wins.
const ENTRY_USER_FIELDS_UPDATE: &str = "user_status = excluded.user_status,
    user_progress = excluded.user_progress,
    user_score = excluded.user_score,
    user_repeats = excluded.user_repeats,
    user_notes = excluded.user_notes,
    user_started_at = excluded.user_started_at,
    user_completed_at = excluded.user_completed_at,
    updated_at = excluded.updated_at";

static UPSERT_OVERWRITE_SQL: Lazy<String> = Lazy::new(|| {
    format!(
        "INSERT INTO anime_entries ({ENTRY_INSERT_COLUMNS}) VALUES ({}) ON CONFLICT(id) DO UPDATE SET {ENTRY_METADATA_UPDATE}, {ENTRY_USER_FIELDS_UPDATE}",
        placeholders(40)
    )
});

static UPSERT_KEEP_USER_SQL: Lazy<String> = Lazy::new(|| {
    format!(
        "INSERT INTO anime_entries ({ENTRY_INSERT_COLUMNS}) VALUES ({}) ON CONFLICT(id) DO UPDATE SET {ENTRY_METADATA_UPDATE}",
        placeholders(40)
    )
});

fn placeholders(n: usize) -> String {
    (1..=n).map(|i| format!("?{}", i)).collect::<Vec<_>>().join(", ")
}

/// Column list shared by every `AnimeEntry` read; see [`row_to_entry`].
const ENTRY_SELECT_COLUMNS: &str = "id, anilist_id, mal_id, title_romaji, title_english, title_native,
    synonyms_json, format, airing_status, episodes, duration, season,
    season_year, average_score, cover_image, banner_image, cover_color,
    synopsis, genres_json, studios_json, next_airing_episode, next_airing_at,
    trailer_url, site_url, source_material, user_status, user_progress,
    user_score, user_repeats, user_notes, custom_folder, updated_at,
    user_started_at, user_completed_at, sync_pending, anilist_list_entry_id,
    start_date, end_date, custom_synonyms_json";

/// An anime's episodes on disk from its `(episode, folder)` rows: every episode, and the ones whose every
/// copy is in an offline folder. Both sorted, without duplicates.
fn episode_availability(
    rows: impl IntoIterator<Item = (u32, i64)>,
    offline: &HashMap<i64, i64>,
) -> (Vec<u32>, Vec<u32>) {
    let mut all: Vec<u32> = Vec::new();
    let mut online: HashSet<u32> = HashSet::new();
    for (ep, folder) in rows {
        all.push(ep);
        if !offline.contains_key(&folder) {
            online.insert(ep);
        }
    }
    all.sort_unstable();
    all.dedup();
    let away = if offline.is_empty() {
        Vec::new()
    } else {
        all.iter().copied().filter(|ep| !online.contains(ep)).collect()
    };
    (all, away)
}

fn row_to_entry(row: &rusqlite::Row<'_>, avail: Vec<u32>, offline: Vec<u32>) -> rusqlite::Result<AnimeEntry> {
    let synonyms_str: String = row.get(6)?;
    let genres_str: String = row.get(18)?;
    let studios_str: String = row.get(19)?;
    Ok(AnimeEntry {
        id: row.get(0)?,
        anilist_id: row.get(1)?,
        mal_id: row.get(2)?,
        title_romaji: row.get(3)?,
        title_english: row.get(4)?,
        title_native: row.get(5)?,
        synonyms: serde_json::from_str(&synonyms_str).unwrap_or_default(),
        format: row.get(7)?,
        airing_status: row.get(8)?,
        episodes: row.get(9)?,
        duration: row.get(10)?,
        season: row.get(11)?,
        season_year: row.get(12)?,
        average_score: row.get(13)?,
        cover_image: row.get(14)?,
        banner_image: row.get(15)?,
        cover_color: row.get(16)?,
        synopsis: row.get(17)?,
        genres: serde_json::from_str(&genres_str).unwrap_or_default(),
        studios: serde_json::from_str(&studios_str).unwrap_or_default(),
        next_airing_episode: row.get(20)?,
        next_airing_at: row.get(21)?,
        trailer_url: row.get(22)?,
        site_url: row.get(23)?,
        source_material: row.get(24)?,
        user_status: row.get(25)?,
        user_progress: row.get(26)?,
        user_score: row.get(27)?,
        user_repeats: row.get(28)?,
        user_notes: row.get(29)?,
        custom_folder: row.get(30)?,
        updated_at: row.get(31)?,
        user_started_at: row.get(32)?,
        user_completed_at: row.get(33)?,
        sync_pending: row.get::<_, i64>(34)? != 0,
        remote_entry_id: row.get(35)?,
        start_date: row.get(36)?,
        end_date: row.get(37)?,
        // NULL = legacy row not split from AniList's synonyms yet (backfilled by the next pull)
        custom_synonyms: row
            .get::<_, Option<String>>(38)?
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default(),
        local_episode_count: avail.len() as u32,
        available_episodes: avail,
        offline_episodes: offline,
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum UserFieldsMode {
    /// Incoming user fields (status/progress/score/repeats/notes/dates/updated_at) replace local ones.
    Overwrite,
    /// Local user fields are kept; only metadata is refreshed.
    KeepExisting,
}

/// Insert or update one entry. Synonyms are merged with the stored ones; `custom_folder` is preserved.
/// On insert, `entry.sync_pending` is stored; on conflict `sync_pending` is left untouched.
fn write_entry_tx(conn: &Connection, entry: &AnimeEntry, mode: UserFieldsMode) -> Result<(), String> {
    let mut merged_synonyms = entry.synonyms.clone();
    if let Some(existing_syns_str) = conn
        .query_row(
            "SELECT synonyms_json FROM anime_entries WHERE id = ?1",
            params![entry.id],
            |r| r.get::<_, String>(0),
        )
        .optional()
        .map_err(|e| e.to_string())?
    {
        if let Ok(existing_syns) = serde_json::from_str::<Vec<String>>(&existing_syns_str) {
            for s in existing_syns {
                if !merged_synonyms.iter().any(|x| x.eq_ignore_ascii_case(&s)) {
                    merged_synonyms.push(s);
                }
            }
        }
    }

    let norm_titles = Database::build_normalized_titles(
        &entry.title_romaji,
        entry.title_english.as_deref(),
        entry.title_native.as_deref(),
        &merged_synonyms,
    );
    let synonyms_json = serde_json::to_string(&merged_synonyms).unwrap_or_else(|_| "[]".into());
    let norm_json = serde_json::to_string(&norm_titles).unwrap_or_else(|_| "[]".into());
    let genres_json = serde_json::to_string(&entry.genres).unwrap_or_else(|_| "[]".into());
    let studios_json = serde_json::to_string(&entry.studios).unwrap_or_else(|_| "[]".into());

    let sql: &str = match mode {
        UserFieldsMode::Overwrite => UPSERT_OVERWRITE_SQL.as_str(),
        UserFieldsMode::KeepExisting => UPSERT_KEEP_USER_SQL.as_str(),
    };
    let mut stmt = conn.prepare_cached(sql).map_err(|e| e.to_string())?;
    stmt.execute(params![
        entry.id,
        entry.anilist_id,
        entry.mal_id,
        entry.title_romaji,
        entry.title_english,
        entry.title_native,
        synonyms_json,
        norm_json,
        entry.format,
        entry.airing_status,
        entry.episodes,
        entry.duration,
        entry.season,
        entry.season_year,
        entry.average_score,
        entry.cover_image,
        entry.banner_image,
        entry.cover_color,
        entry.synopsis,
        genres_json,
        studios_json,
        entry.next_airing_episode,
        entry.next_airing_at,
        entry.trailer_url,
        entry.site_url,
        entry.source_material,
        entry.user_status,
        entry.user_progress,
        entry.user_score,
        entry.user_repeats,
        entry.user_notes,
        entry.user_started_at,
        entry.user_completed_at,
        entry.custom_folder,
        entry.updated_at,
        entry.sync_pending as i64,
        entry.remote_entry_id,
        entry.start_date,
        entry.end_date,
        serde_json::to_string(&entry.custom_synonyms).unwrap_or_else(|_| "[]".into()),
    ])
    .map_err(|e| e.to_string())?;
    Ok(())
}

/// Build an [`AnimeMatcherIndex`] from `conn` (two SELECTs, no writes).
/// Uses the stored `normalized_titles_json` and only re-normalizes rows where it is empty.
fn build_matcher_index_from(conn: &Connection) -> Result<AnimeMatcherIndex, String> {
    let mut by_id = HashMap::new();
    let mut external_ids = HashMap::new();
    let mut by_anilist_id = HashMap::new();
    let mut by_mal_id = HashMap::new();
    let mut user_aliases = HashMap::new();
    let mut exact_norm: HashMap<String, Vec<i64>> = HashMap::new();
    let mut custom_folders: HashMap<String, Vec<i64>> = HashMap::new();
    let mut norms_by_id: HashMap<i64, Vec<String>> = HashMap::new();
    let mut raw_titles: HashMap<i64, Vec<String>> = HashMap::new();
    let mut start_years: HashMap<i64, u32> = HashMap::new();
    let mut special_formats: HashSet<i64> = HashSet::new();
    let mut norm_list: Vec<NormTitle> = Vec::new();

    {
        let mut stmt = conn
            .prepare(
                "SELECT id, anilist_id, mal_id, title_romaji, title_english, title_native,
                        synonyms_json, cover_image, user_progress, episodes, custom_folder,
                        normalized_titles_json, start_date, format
                 FROM anime_entries ORDER BY id",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, Option<i64>>(1)?,
                    r.get::<_, Option<i64>>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, Option<String>>(4)?,
                    r.get::<_, Option<String>>(5)?,
                    r.get::<_, String>(6)?,
                    r.get::<_, String>(7)?,
                    r.get::<_, u32>(8)?,
                    r.get::<_, Option<u32>>(9)?,
                    r.get::<_, Option<String>>(10)?,
                    r.get::<_, String>(11)?,
                    r.get::<_, Option<String>>(12)?,
                    r.get::<_, Option<String>>(13)?,
                ))
            })
            .map_err(|e| e.to_string())?;

        for row in rows.flatten() {
            let (
                id,
                anilist_id,
                mal_id,
                romaji,
                english,
                native,
                syns_json,
                cover,
                prog,
                eps,
                cfolder,
                norms_json,
                start_date,
                format,
            ) = row;
            if matches!(format.as_deref(), Some("OVA" | "SPECIAL" | "ONA")) {
                special_formats.insert(id);
            }
            let syns: Vec<String> = serde_json::from_str(&syns_json).unwrap_or_default();
            let mut norms: Vec<String> = serde_json::from_str(&norms_json).unwrap_or_default();
            if norms.is_empty() {
                norms = Database::build_normalized_titles(
                    &romaji,
                    english.as_deref(),
                    native.as_deref(),
                    &syns,
                );
            }
            let mut written: Vec<String> = std::iter::once(romaji.as_str())
                .chain(english.as_deref())
                .chain(syns.iter().map(String::as_str))
                .map(str::to_lowercase)
                .collect();
            written.dedup();
            raw_titles.insert(id, written);
            let start_year = start_date
                .as_deref()
                .and_then(|d| d.get(..4))
                .filter(|y| y.len() == 4 && y.chars().all(|c| c.is_ascii_digit()))
                .map(str::to_string);
            if let Some(year) = start_year.as_deref().and_then(|y| y.parse::<u32>().ok()) {
                start_years.insert(id, year);
            }
            let mut effective_season = extract_effective_season(&romaji);
            if effective_season == 1 {
                if let Some(eng) = english.as_deref() {
                    effective_season = extract_effective_season(eng);
                }
            }

            by_id.insert(id, (romaji, cover, prog, eps));
            external_ids.insert(id, (anilist_id, mal_id, effective_season));
            if let Some(aid) = anilist_id {
                by_anilist_id.insert(aid, id);
            }
            if let Some(mid) = mal_id {
                by_mal_id.insert(mid, id);
            }
            if let Some(cf) = cfolder.filter(|s| !s.trim().is_empty()) {
                custom_folders.entry(normalize_dir_key(&cf)).or_default().push(id);
            }
            norms_by_id.insert(id, norms.clone());
            for n in norms {
                if !n.is_empty() {
                    let s = extract_effective_season(&n).max(effective_season);
                    exact_norm.entry(n.clone()).or_default().push(id);
                    // "<title> <year>" (Taiga adds the same alternative title)
                    if let Some(year) = start_year.as_deref().filter(|y| !n.split(' ').any(|w| w == *y)) {
                        let with_year = exact_norm.entry(format!("{} {}", n, year)).or_default();
                        if !with_year.contains(&id) {
                            with_year.push(id);
                        }
                    }
                    if n.len() >= 4 {
                        norm_list.push(NormTitle {
                            core: PreparedTitle::new(strip_trailing_season(&n, s)),
                            norm: n,
                            season: s,
                            anime_id: id,
                        });
                    }
                }
            }
        }
    }

    // Load explicit user title aliases (override exact_norm and include in norm_list)
    {
        let mut alias_stmt = conn
            .prepare("SELECT normalized_alias, anime_id FROM title_aliases")
            .map_err(|e| e.to_string())?;
        let rows = alias_stmt
            .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))
            .map_err(|e| e.to_string())?;
        for (alias, aid) in rows.flatten() {
            if by_id.contains_key(&aid) {
                let entry_season = external_ids.get(&aid).map(|x| x.2).unwrap_or(1);
                let s = extract_effective_season(&alias).max(entry_season);
                user_aliases.insert(alias.clone(), aid);
                if alias.len() >= 4 {
                    norm_list.push(NormTitle {
                        core: PreparedTitle::new(strip_trailing_season(&alias, s)),
                        norm: alias,
                        season: s,
                        anime_id: aid,
                    });
                }
            }
        }
    }

    let mut norms_by_season: HashMap<u32, Vec<NormTitle>> = HashMap::new();
    for n in norm_list {
        norms_by_season.entry(n.season).or_default().push(n);
    }

    Ok(AnimeMatcherIndex {
        by_id,
        external_ids,
        by_anilist_id,
        by_mal_id,
        user_aliases,
        exact_norm,
        custom_folders,
        norms_by_season,
        norms_by_id,
        raw_titles,
        start_years,
        special_formats,
    })
}

/// Unmatch local episodes, drop aliases and delete the entry row (inside the caller's transaction).
fn delete_entry_rows_tx(conn: &Connection, anime_id: i64) -> Result<(), String> {
    conn.execute(
        "UPDATE local_episodes SET matched_anime_id = NULL WHERE matched_anime_id = ?1",
        params![anime_id],
    )
    .map_err(|e| e.to_string())?;
    conn.execute(
        "DELETE FROM title_aliases WHERE anime_id = ?1",
        params![anime_id],
    )
    .map_err(|e| e.to_string())?;
    conn.execute("DELETE FROM anime_entries WHERE id = ?1", params![anime_id])
        .map_err(|e| e.to_string())?;
    Ok(())
}

fn normalize_opt_text(value: Option<&str>) -> Option<&str> {
    value.map(str::trim).filter(|s| !s.is_empty())
}

/// Write an already-resolved user state (inside the caller's transaction).
/// `updated_at` is bumped and `sync_pending` set (when requested) only if a user field actually changed.
/// Returns `true` when `custom_folder` or `synonyms` changed (caller should rematch local episodes).
fn write_resolved_state_tx(
    conn: &Connection,
    anime_id: i64,
    state: &ResolvedState,
    sync_pending: bool,
    now: i64,
) -> Result<bool, String> {
    let (old_folder, old_syns_json, old_custom_json, romaji, english, native, old_user): (
        Option<String>,
        String,
        Option<String>,
        String,
        Option<String>,
        Option<String>,
        LocalSyncRow,
    ) = conn
        .query_row(
            "SELECT custom_folder, synonyms_json, title_romaji, title_english, title_native,
                    updated_at, sync_pending, user_status, user_progress, user_score, user_repeats,
                    user_notes, user_started_at, user_completed_at, custom_synonyms_json
             FROM anime_entries WHERE id = ?1",
            params![anime_id],
            |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(14)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    LocalSyncRow {
                        id: anime_id,
                        updated_at: r.get(5)?,
                        sync_pending: r.get::<_, i64>(6)? != 0,
                        status: r.get(7)?,
                        progress: r.get(8)?,
                        score: r.get(9)?,
                        repeats: r.get(10)?,
                        notes: r.get(11)?,
                        started_at: r.get(12)?,
                        completed_at: r.get(13)?,
                    },
                ))
            },
        )
        .optional()
        .map_err(|e| e.to_string())?
        .ok_or_else(|| format!("Anime entry {} not found", anime_id))?;

    // Only a real user-state change bumps `updated_at` (used for newest-wins conflict resolution)
    // and queues a tracker push. Folder / synonym edits are local-only.
    let user_changed = old_user.differs_from_state(state);
    let new_updated_at = if user_changed { now } else { old_user.updated_at };
    let mark_pending = sync_pending && user_changed;

    let new_folder = normalize_opt_text(state.custom_folder.as_deref()).map(|s| s.to_string());
    let mut needs_rematch = normalize_opt_text(old_folder.as_deref()) != new_folder.as_deref();

    if let Some(custom) = &state.synonyms {
        let stored: Vec<String> = serde_json::from_str(&old_syns_json).unwrap_or_default();
        let old_custom: Vec<String> = old_custom_json
            .as_deref()
            .and_then(|s| serde_json::from_str(s).ok())
            .unwrap_or_default();
        let (custom, syns) = replace_custom_synonyms(&stored, &old_custom, custom);
        let syns_json = serde_json::to_string(&syns).unwrap_or_else(|_| "[]".into());
        let custom_json = serde_json::to_string(&custom).unwrap_or_else(|_| "[]".into());
        if syns_json != old_syns_json {
            needs_rematch = true;
            let norm = Database::build_normalized_titles(
                &romaji,
                english.as_deref(),
                native.as_deref(),
                &syns,
            );
            let norm_json = serde_json::to_string(&norm).unwrap_or_else(|_| "[]".into());
            conn.execute(
                "UPDATE anime_entries SET synonyms_json = ?1, normalized_titles_json = ?2 WHERE id = ?3",
                params![syns_json, norm_json, anime_id],
            )
            .map_err(|e| e.to_string())?;
        }
        if old_custom_json.as_deref() != Some(custom_json.as_str()) {
            conn.execute(
                "UPDATE anime_entries SET custom_synonyms_json = ?1 WHERE id = ?2",
                params![custom_json, anime_id],
            )
            .map_err(|e| e.to_string())?;
        }
    }

    let started = normalize_opt_text(state.user_started_at.as_deref());
    let completed = normalize_opt_text(state.user_completed_at.as_deref());

    conn.execute(
        "UPDATE anime_entries SET
            user_status = ?1,
            user_progress = ?2,
            user_score = ?3,
            user_repeats = ?4,
            user_notes = ?5,
            custom_folder = ?6,
            user_started_at = ?7,
            user_completed_at = ?8,
            updated_at = ?9,
            sync_pending = CASE WHEN ?10 THEN 1 ELSE sync_pending END
         WHERE id = ?11",
        params![
            state.user_status,
            state.user_progress,
            state.user_score,
            state.user_repeats,
            state.user_notes,
            new_folder,
            started,
            completed,
            new_updated_at,
            mark_pending,
            anime_id
        ],
    )
    .map_err(|e| e.to_string())?;

    // Fast O(1) indexed update of watched status for local episodes of this specific anime
    conn.execute(
        "UPDATE local_episodes
         SET watched = CASE WHEN episode_number IS NOT NULL AND episode_number <= ?1 THEN 1 ELSE 0 END
         WHERE matched_anime_id = ?2",
        params![state.user_progress, anime_id],
    )
    .map_err(|e| e.to_string())?;

    Ok(needs_rematch)
}

fn column_exists(conn: &Connection, schema: &str, table: &str, column: &str) -> Result<bool, String> {
    let mut stmt = conn
        .prepare(&format!("PRAGMA {}.table_info({})", schema, table))
        .map_err(|e| e.to_string())?;
    let names = stmt
        .query_map([], |r| r.get::<_, String>(1))
        .map_err(|e| e.to_string())?;
    for name in names {
        if name.map_err(|e| e.to_string())?.eq_ignore_ascii_case(column) {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Custom list names in the user's tracker order.
fn write_custom_list_names(conn: &Connection, names: &[String]) -> Result<(), String> {
    conn.execute("DELETE FROM tracker_custom_lists", [])
        .map_err(|e| e.to_string())?;
    for (i, name) in names.iter().enumerate() {
        conn.execute(
            "INSERT OR IGNORE INTO tracker_custom_lists (name, position) VALUES (?1, ?2)",
            params![name, i as i64],
        )
        .map_err(|e| e.to_string())?;
    }
    Ok(())
}

fn read_custom_list_names(conn: &Connection) -> Result<Vec<String>, String> {
    let mut stmt = conn
        .prepare_cached("SELECT name FROM tracker_custom_lists ORDER BY position, name")
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map([], |r| r.get::<_, String>(0))
        .map_err(|e| e.to_string())?;
    let mut out = Vec::new();
    for r in rows {
        out.push(r.map_err(|e| e.to_string())?);
    }
    Ok(out)
}

fn parse_list_names_json(json: &str) -> Vec<String> {
    serde_json::from_str(json).unwrap_or_default()
}

/// Order list names like the user's lists (unknown names last, in their current order).
fn sort_by_list_order(lists: &mut [String], names: &[String]) {
    lists.sort_by_key(|n| names.iter().position(|x| x == n).unwrap_or(usize::MAX));
}

fn add_column_if_missing(
    conn: &Connection,
    schema: &str,
    table: &str,
    column: &str,
    decl: &str,
) -> Result<(), String> {
    if !column_exists(conn, schema, table, column)? {
        conn.execute(
            &format!("ALTER TABLE {}.{} ADD COLUMN {} {}", schema, table, column, decl),
            [],
        )
        .map_err(|e| e.to_string())?;
    }
    Ok(())
}

fn table_exists(conn: &Connection, table: &str) -> Result<bool, String> {
    table_exists_in(conn, "main", table)
}

fn table_exists_in(conn: &Connection, schema: &str, table: &str) -> Result<bool, String> {
    conn.query_row(
        &format!("SELECT EXISTS(SELECT 1 FROM {schema}.sqlite_master WHERE type = 'table' AND name = ?1)"),
        params![table],
        |r| r.get(0),
    )
    .map_err(|e| e.to_string())
}

/// One-time / idempotent data migrations:
/// - drop season snapshots in the old inline format (media now live in `media_metadata`),
/// - purge the old demo seed if its marker is present.
fn run_data_migrations(conn: &mut Connection) -> Result<(), String> {
    let tx = conn.transaction().map_err(|e| e.to_string())?;

    tx.execute_batch(
        "DELETE FROM seasonal_cache WHERE payload_json LIKE '[{%';
         DELETE FROM airing_schedule_cache
           WHERE payload_json LIKE '[{%' AND payload_json NOT LIKE '%\"country\":%';",
    )
    .map_err(|e| e.to_string())?;

    let seeded: bool = tx
        .query_row(
            "SELECT 1 FROM app_settings WHERE key = ?1",
            params![SEED_MARKER_KEY],
            |_| Ok(()),
        )
        .optional()
        .map_err(|e| e.to_string())?
        .is_some();
    if seeded {
        for id in SEEDED_ANIME_IDS {
            delete_entry_rows_tx(&tx, id)?;
        }
        if table_exists(&tx, LEGACY_TORRENT_RULES_TABLE)? {
            for name in SEEDED_TORRENT_RULE_NAMES {
                tx.execute("DELETE FROM torrent_rules WHERE name = ?1", params![name])
                    .map_err(|e| e.to_string())?;
            }
        }
        tx.execute(
            "DELETE FROM app_settings WHERE key = ?1",
            params![SEED_MARKER_KEY],
        )
        .map_err(|e| e.to_string())?;
    }

    // After the owner migration (`migrate_legacy_owner`), which reads `anilist_user_id` from the settings
    accounts::migrate_account_out_of_settings(&tx)?;
    accounts::backfill_account_profile(&tx)?;

    tx.commit().map_err(|e| e.to_string())
}

/// Lists created before owner tracking belong to the account that was signed in at the time (a
/// single-file database, before its list moves into that account's file).
fn migrate_legacy_owner(tx: &Connection) -> Result<(), String> {
    let has_owner: bool = tx
        .query_row(
            "SELECT 1 FROM app_settings WHERE key = ?1",
            params![accounts::LIST_OWNER_KEY],
            |_| Ok(()),
        )
        .optional()
        .map_err(|e| e.to_string())?
        .is_some();
    if !has_owner {
        let signed_in_user: Option<i64> = tx
            .query_row(
                "SELECT value_json FROM app_settings WHERE key = 'main'",
                [],
                |r| r.get::<_, String>(0),
            )
            .optional()
            .map_err(|e| e.to_string())?
            .and_then(|json| serde_json::from_str::<serde_json::Value>(&json).ok())
            .and_then(|v| v.get("anilist_user_id").and_then(|id| id.as_i64()));
        let has_entries: bool = tx
            .query_row("SELECT EXISTS(SELECT 1 FROM anime_entries)", [], |r| r.get(0))
            .map_err(|e| e.to_string())?;
        if let (Some(user_id), true) = (signed_in_user, has_entries) {
            tx.execute(
                "INSERT INTO app_settings (key, value_json) VALUES (?1, ?2)",
                params![accounts::LIST_OWNER_KEY, user_id.to_string()],
            )
            .map_err(|e| e.to_string())?;
        }
    }
    Ok(())
}

fn read_release_preferences(conn: &Connection) -> Result<HashMap<i64, String>, String> {
    let raw = storage::read_setting(conn, settings::RELEASE_PREFERENCES_KEY)?;
    Ok(raw
        .and_then(|json| serde_json::from_str(&json).ok())
        .unwrap_or_default())
}

fn read_not_interested(conn: &Connection) -> Result<Vec<i64>, String> {
    let raw = storage::read_setting(conn, settings::SEASONS_NOT_INTERESTED_KEY)?;
    Ok(raw
        .and_then(|json| serde_json::from_str(&json).ok())
        .unwrap_or_default())
}

fn put_media_metadata_tx(conn: &Connection, fetched_at: i64, item: &SeasonalAnime) -> Result<(), String> {
    let json = serde_json::to_string(item).map_err(|e| e.to_string())?;
    conn.prepare_cached(
        "INSERT INTO media_metadata (anilist_id, fetched_at, payload_json) VALUES (?1, ?2, ?3)
         ON CONFLICT(anilist_id) DO UPDATE SET fetched_at = excluded.fetched_at, payload_json = excluded.payload_json",
    )
    .and_then(|mut s| s.execute(params![item.entry.id, fetched_at, json]))
    .map_err(|e| e.to_string())?;
    Ok(())
}

/// Per-entry local state used by [`Database::merge_remote_list`] for conflict resolution.
struct LocalSyncRow {
    id: i64,
    updated_at: i64,
    sync_pending: bool,
    status: String,
    progress: u32,
    score: f64,
    repeats: u32,
    notes: String,
    started_at: Option<String>,
    completed_at: Option<String>,
}

/// Local row as loaded once by [`Database::merge_remote_list`]: user state plus the "light" metadata the
/// list fetch carries (everything a sync can compare without the heavy per-media fields).
struct LocalMergeRow {
    user: LocalSyncRow,
    title_romaji: String,
    title_english: Option<String>,
    title_native: Option<String>,
    synonyms_json: String,
    normalized_titles_json: String,
    format: String,
    airing_status: String,
    episodes: Option<u32>,
    season: Option<String>,
    season_year: Option<u32>,
    average_score: Option<u32>,
    cover_image: String,
    cover_color: Option<String>,
    next_airing_episode: Option<u32>,
    next_airing_at: Option<i64>,
    remote_entry_id: Option<i64>,
    start_date: Option<String>,
    end_date: Option<String>,
    /// NULL until the legacy synonyms were split (see [`backfill_custom_synonyms`]).
    custom_synonyms_json: Option<String>,
}

const MERGE_LOCAL_SELECT_SQL: &str = "SELECT id, anilist_id, updated_at, sync_pending, user_status, user_progress,
        user_score, user_repeats, user_notes, user_started_at, user_completed_at,
        title_romaji, title_english, title_native, synonyms_json, normalized_titles_json,
        format, airing_status, episodes, season, season_year, average_score,
        cover_image, cover_color, next_airing_episode, next_airing_at, anilist_list_entry_id,
        start_date, end_date, custom_synonyms_json
     FROM anime_entries";

/// Light-metadata update used by the diff-only merge. Heavy metadata columns (synopsis, genres, studios,
/// banner, trailer, source, duration, site_url, mal_id) and `custom_folder` are never touched here.
/// `normalized_titles_json` is only replaced when ?16 is non-NULL (titles / synonyms changed).
const MERGE_UPDATE_META_SQL: &str = "UPDATE anime_entries SET
        title_romaji = ?1, title_english = ?2, title_native = ?3, format = ?4, airing_status = ?5,
        episodes = ?6, season = ?7, season_year = ?8, average_score = ?9, cover_image = ?10,
        cover_color = ?11, next_airing_episode = ?12, next_airing_at = ?13, anilist_list_entry_id = ?14,
        synonyms_json = ?15, normalized_titles_json = COALESCE(?16, normalized_titles_json),
        start_date = ?18, end_date = ?19
     WHERE id = ?17";

/// Remote-wins user-field update used by the diff-only merge (`sync_pending` untouched).
const MERGE_UPDATE_USER_SQL: &str = "UPDATE anime_entries SET
        user_status = ?1, user_progress = ?2, user_score = ?3, user_repeats = ?4, user_notes = ?5,
        user_started_at = ?6, user_completed_at = ?7, updated_at = ?8
     WHERE id = ?9";

const MERGE_UPDATE_WATCHED_SQL: &str = "UPDATE local_episodes
     SET watched = CASE WHEN episode_number IS NOT NULL AND episode_number <= ?1 THEN 1 ELSE 0 END
     WHERE matched_anime_id = ?2";

/// Union of `stored` and `remote` synonyms (case-insensitive), keeping the stored order and appending
/// remote-only ones. Returns the merged list and whether anything was appended.
fn merge_synonyms_keep_stored(stored: &[String], remote: &[String]) -> (Vec<String>, bool) {
    let mut merged = stored.to_vec();
    let mut appended = false;
    for s in remote {
        if !merged.iter().any(|x| x.eq_ignore_ascii_case(s)) {
            merged.push(s.clone());
            appended = true;
        }
    }
    (merged, appended)
}

fn contains_ci(list: &[String], s: &str) -> bool {
    list.iter().any(|x| x.eq_ignore_ascii_case(s))
}

/// Replace the user's custom aliases. Returns `(custom, synonyms)`: the cleaned new custom list
/// (trimmed, case-insensitively deduplicated) and the matchable union, i.e. `stored` without the old
/// custom aliases plus the new ones. An AniList synonym dropped this way comes back with the next pull.
fn replace_custom_synonyms(
    stored: &[String],
    old_custom: &[String],
    new_custom: &[String],
) -> (Vec<String>, Vec<String>) {
    let mut custom: Vec<String> = Vec::new();
    for s in new_custom.iter().map(|s| s.trim()).filter(|s| !s.is_empty()) {
        if !contains_ci(&custom, s) {
            custom.push(s.to_string());
        }
    }
    let mut synonyms: Vec<String> = stored
        .iter()
        .filter(|s| !contains_ci(old_custom, s) || contains_ci(&custom, s))
        .cloned()
        .collect();
    for s in &custom {
        if !contains_ci(&synonyms, s) {
            synonyms.push(s.clone());
        }
    }
    (custom, synonyms)
}

/// One-time split for rows stored before custom aliases were tracked separately: every stored synonym
/// AniList doesn't know is the user's own.
fn backfill_custom_synonyms(stored: &[String], remote: &[String]) -> Vec<String> {
    stored.iter().filter(|s| !contains_ci(remote, s)).cloned().collect()
}

/// Max bound parameters per `IN (...)` chunk (well under SQLite's default variable limit).
const IN_CHUNK: usize = 500;

impl LocalSyncRow {
    fn differs_from_state(&self, state: &ResolvedState) -> bool {
        self.status != state.user_status
            || self.progress != state.user_progress
            || (self.score - state.user_score).abs() > 0.001
            || self.repeats != state.user_repeats
            || self.notes != state.user_notes
            || normalize_opt_text(self.started_at.as_deref())
                != normalize_opt_text(state.user_started_at.as_deref())
            || normalize_opt_text(self.completed_at.as_deref())
                != normalize_opt_text(state.user_completed_at.as_deref())
    }

    fn user_fields_differ(&self, remote: &AnimeEntry) -> bool {
        self.status != remote.user_status
            || self.progress != remote.user_progress
            || (self.score - remote.user_score).abs() > 0.001
            || self.repeats != remote.user_repeats
            || self.notes != remote.user_notes
            || normalize_opt_text(self.started_at.as_deref())
                != normalize_opt_text(remote.user_started_at.as_deref())
            || normalize_opt_text(self.completed_at.as_deref())
                != normalize_opt_text(remote.user_completed_at.as_deref())
    }
}

impl Database {
    pub fn open(db_path: &Path) -> Result<Self, String> {
        if let Some(parent) = db_path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        let conn = Connection::open(db_path).map_err(|e| e.to_string())?;
        let accounts_dir = db_path.parent().map(|p| p.join(storage::ACCOUNTS_DIR));
        let mut db = Self::from_connection(conn, accounts_dir)?;
        // Opened after the schema exists and WAL mode is persisted in the files.
        let reader = Self::open_read_connection(db_path)?;
        storage::attach_account(&reader, &db.account_target(db.list_owner()?.as_ref()), false)?;
        db.read_conn = Some(Mutex::new(reader));
        db.backup_dir = db_path.parent().map(|p| p.join("backups"));
        Ok(db)
    }

    /// Fresh in-memory database with the full schema (tests only). Reads share the write connection.
    #[cfg(test)]
    pub fn open_in_memory() -> Result<Self, String> {
        let conn = Connection::open_in_memory().map_err(|e| e.to_string())?;
        Self::from_connection(conn, None)
    }

    fn open_read_connection(db_path: &Path) -> Result<Connection, String> {
        let conn = Connection::open(db_path).map_err(|e| e.to_string())?;
        conn.busy_timeout(Duration::from_millis(5000))
            .map_err(|e| e.to_string())?;
        conn.execute_batch(
            "PRAGMA temp_store = MEMORY;
             PRAGMA cache_size = -4000;
             PRAGMA mmap_size = 0;
             PRAGMA query_only = ON;",
        )
        .map_err(|e| e.to_string())?;
        Ok(conn)
    }

    fn from_connection(conn: Connection, accounts_dir: Option<PathBuf>) -> Result<Self, String> {
        conn.busy_timeout(Duration::from_millis(5000))
            .map_err(|e| e.to_string())?;
        conn.execute_batch(
            "PRAGMA journal_mode = WAL;
             PRAGMA synchronous = NORMAL;
             PRAGMA temp_store = MEMORY;
             PRAGMA cache_size = -4000;
             PRAGMA mmap_size = 0;
             PRAGMA foreign_keys = ON;",
        )
        .map_err(|e| e.to_string())?;

        // Central matcher-cache invalidation: any INSERT / UPDATE / DELETE (incl. upserts and
        // `INSERT OR REPLACE`) on the tables the matcher index is built from bumps the generation.
        // Both are rowid tables, so the hook fires for every row change. An account switch (`storage`)
        // attaches another database, which the hook can't see: it bumps the generation itself.
        let matcher_generation = Arc::new(AtomicU64::new(0));
        let hook_generation = matcher_generation.clone();
        conn.update_hook(Some(
            move |_action: rusqlite::hooks::Action, _db: &str, table: &str, _rowid: i64| {
                if table == "anime_entries" || table == "title_aliases" {
                    hook_generation.fetch_add(1, Ordering::SeqCst);
                }
            },
        ));

        let db = Self {
            conn: Mutex::new(conn),
            read_conn: None,
            matcher_cache: RwLock::new(None),
            matcher_generation,
            backup_dir: None,
            accounts_dir,
            account_epoch: RwLock::new(0),
            offline_folders: RwLock::new(HashMap::new()),
            scan_lock: Mutex::new(()),
            scan_progress: Arc::default(),
        };
        db.init_schema()?;
        db.migrate_legacy_torrent_rules()?;
        Ok(db)
    }

    /// Connection for read-only queries: the dedicated read connection when available, else the writer.
    /// Never call a write method while holding this guard (it may be the writer itself).
    pub(crate) fn reader(&self) -> Result<MutexGuard<'_, Connection>, String> {
        self.read_conn
            .as_ref()
            .unwrap_or(&self.conn)
            .lock()
            .map_err(|e| e.to_string())
    }

    /// Converts the old `torrent_rules` rows into filters / priority tiers / fansub overrides and drops the table.
    fn migrate_legacy_torrent_rules(&self) -> Result<(), String> {
        use crate::torrents::config::{apply_legacy_conversion, convert_legacy_rules, LegacyRule};
        let rules = {
            let conn = self.conn.lock().map_err(|e| e.to_string())?;
            if !table_exists(&conn, LEGACY_TORRENT_RULES_TABLE)? {
                return Ok(());
            }
            let mut stmt = conn
                .prepare(
                    "SELECT name, enabled, anime_title_filter, anime_id, release_group, resolution,
                            exclude_keywords, action, only_unwatched
                     FROM torrent_rules ORDER BY id ASC",
                )
                .map_err(|e| e.to_string())?;
            let rows = stmt
                .query_map([], |r| {
                    Ok(LegacyRule {
                        name: r.get(0)?,
                        enabled: r.get::<_, i32>(1)? != 0,
                        anime_title_filter: r.get(2)?,
                        anime_id: r.get(3)?,
                        release_group: r.get(4)?,
                        resolution: r.get(5)?,
                        exclude_keywords: r.get(6)?,
                        action: r.get(7)?,
                        only_unwatched: r.get::<_, i32>(8)? != 0,
                    })
                })
                .map_err(|e| e.to_string())?;
            rows.flatten().collect::<Vec<_>>()
        };
        apply_legacy_conversion(self, convert_legacy_rules(&rules))?;
        let conn = self.conn.lock().map_err(|e| e.to_string())?;
        conn.execute_batch("DROP TABLE IF EXISTS torrent_rules;")
            .map_err(|e| e.to_string())
    }

    /// Current matcher-index generation (changes whenever `anime_entries` / `title_aliases` rows change).
    pub fn matcher_generation(&self) -> u64 {
        self.matcher_generation.load(Ordering::SeqCst)
    }

    fn bump_matcher_generation(&self) {
        self.matcher_generation.fetch_add(1, Ordering::SeqCst);
    }

    /// Library folders that can't be read right now (folder id → unix second they went offline).
    pub fn offline_folders(&self) -> HashMap<i64, i64> {
        self.offline_folders.read().map(|m| m.clone()).unwrap_or_default()
    }

    /// Marks a library folder offline or online (the watcher's call); true when that changed anything.
    pub(crate) fn set_folder_offline(&self, folder_id: i64, offline: bool) -> bool {
        let Ok(mut map) = self.offline_folders.write() else { return false };
        if offline {
            if map.contains_key(&folder_id) {
                return false;
            }
            map.insert(folder_id, chrono::Utc::now().timestamp());
            true
        } else {
            map.remove(&folder_id).is_some()
        }
    }

    /// Forgets offline folders that are no longer watched (removed or disabled); returns the ones dropped.
    pub(crate) fn retain_offline_folders(&self, folder_ids: &HashSet<i64>) -> Vec<i64> {
        let Ok(mut map) = self.offline_folders.write() else { return vec![] };
        let dropped: Vec<i64> = map.keys().filter(|id| !folder_ids.contains(id)).copied().collect();
        for id in &dropped {
            map.remove(id);
        }
        dropped
    }

    /// Anime with matched files in these library folders.
    pub fn anime_ids_in_folders(&self, folder_ids: &[i64]) -> Result<Vec<i64>, String> {
        if folder_ids.is_empty() {
            return Ok(vec![]);
        }
        let reader = self.reader()?;
        let mut out: Vec<i64> = Vec::new();
        for chunk in folder_ids.chunks(IN_CHUNK) {
            let mut stmt = reader
                .prepare(&format!(
                    "SELECT DISTINCT matched_anime_id FROM local_episodes
                     WHERE folder_id IN ({}) AND matched_anime_id IS NOT NULL",
                    placeholders(chunk.len())
                ))
                .map_err(|e| e.to_string())?;
            let rows = stmt
                .query_map(rusqlite::params_from_iter(chunk.iter()), |r| r.get::<_, i64>(0))
                .map_err(|e| e.to_string())?;
            out.extend(rows.flatten());
        }
        out.sort_unstable();
        out.dedup();
        Ok(out)
    }

    /// The library folder (id, path) an indexed file belongs to.
    pub fn folder_of_file(&self, file_path: &str) -> Option<(i64, String)> {
        let reader = self.reader().ok()?;
        reader
            .query_row(
                "SELECT f.id, f.path FROM local_episodes e JOIN library_folders f ON f.id = e.folder_id
                 WHERE e.file_path = ?1",
                params![file_path],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .ok()
    }

    /// Whether this file is indexed with this size.
    #[cfg(not(windows))]
    pub(crate) fn is_file_indexed(&self, file_path: &str, size: u64) -> bool {
        let query = "SELECT 1 FROM local_episodes WHERE file_path = ?1 AND file_size = ?2";
        self.reader().is_ok_and(|r| r.query_row(query, params![file_path, size], |_| Ok(())).is_ok())
    }

    /// Paths of the files indexed in a library folder.
    #[cfg(not(windows))]
    pub(crate) fn file_paths_in_folder(&self, folder_id: i64) -> Result<Vec<String>, String> {
        let reader = self.reader()?;
        let mut stmt = reader
            .prepare("SELECT file_path FROM local_episodes WHERE folder_id = ?1")
            .map_err(|e| e.to_string())?;
        let rows = stmt.query_map(params![folder_id], |r| r.get(0)).map_err(|e| e.to_string())?;
        Ok(rows.flatten().collect())
    }

    /// Shared, cached matcher index. Rebuilt lazily only when `matcher_generation` changed since the last build.
    pub fn matcher_index(&self) -> Result<Arc<AnimeMatcherIndex>, String> {
        let current = self.matcher_generation();
        {
            let cache = self.matcher_cache.read().map_err(|e| e.to_string())?;
            if let Some((generation, index)) = cache.as_ref() {
                if *generation == current {
                    return Ok(index.clone());
                }
            }
        }

        let mut cache = self.matcher_cache.write().map_err(|e| e.to_string())?;
        let current = self.matcher_generation();
        if let Some((generation, index)) = cache.as_ref() {
            if *generation == current {
                return Ok(index.clone());
            }
        }
        let (generation, index) = self.build_matcher_index_snapshot()?;
        let index = Arc::new(index);
        *cache = Some((generation, index.clone()));
        Ok(index)
    }

    /// Device tables in `main`, then the account database (`storage`): attached for the list owner, after
    /// moving a single-file database's account data into it. Idempotent.
    fn init_schema(&self) -> Result<(), String> {
        let mut conn = self.conn.lock().map_err(|e| e.to_string())?;
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS library_folders (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                path TEXT NOT NULL UNIQUE,
                label TEXT NOT NULL,
                drive_root TEXT NOT NULL,
                enabled INTEGER NOT NULL DEFAULT 1,
                file_count INTEGER NOT NULL DEFAULT 0,
                total_bytes INTEGER NOT NULL DEFAULT 0,
                last_scanned_at INTEGER
            );

            CREATE TABLE IF NOT EXISTS local_episodes (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                folder_id INTEGER NOT NULL,
                file_path TEXT NOT NULL UNIQUE,
                file_name TEXT NOT NULL,
                drive_root TEXT NOT NULL,
                file_size INTEGER NOT NULL DEFAULT 0,
                modified_unix INTEGER NOT NULL DEFAULT 0,
                parsed_title TEXT NOT NULL,
                normalized_title TEXT NOT NULL,
                episode_number INTEGER,
                anime_season INTEGER,
                release_group TEXT,
                resolution TEXT,
                video_terms_json TEXT NOT NULL DEFAULT '[]',
                audio_terms_json TEXT NOT NULL DEFAULT '[]',
                checksum TEXT,
                matched_anime_id INTEGER,
                watched INTEGER NOT NULL DEFAULT 0,
                parsed_episode INTEGER,
                match_kind TEXT,
                FOREIGN KEY(folder_id) REFERENCES library_folders(id) ON DELETE CASCADE
            );

            CREATE INDEX IF NOT EXISTS idx_local_episodes_norm ON local_episodes(normalized_title);
            CREATE INDEX IF NOT EXISTS idx_local_episodes_matched ON local_episodes(matched_anime_id);
            CREATE INDEX IF NOT EXISTS idx_local_episodes_folder ON local_episodes(folder_id);

            CREATE TABLE IF NOT EXISTS app_settings (
                key TEXT PRIMARY KEY,
                value_json TEXT NOT NULL
            );",
        )
        .map_err(|e| e.to_string())?;
        // Idempotent column migrations for existing databases
        add_column_if_missing(&conn, "main", "local_episodes", "parsed_episode", "INTEGER")?;
        add_column_if_missing(&conn, "main", "local_episodes", "match_kind", "TEXT")?;
        add_column_if_missing(&conn, "main", "local_episodes", "extra_kind", "TEXT")?;

        if !storage::account_attached(&conn)? {
            if table_exists_in(&conn, "main", "anime_entries")? {
                // From before account files: the list (and its owner) move into the owner's file
                migrate_legacy_owner(&conn)?;
                let owner = accounts::read_owner(&conn)?;
                storage::split_legacy(&mut conn, &self.account_target(owner.as_ref()))?;
            } else {
                let owner = accounts::read_owner(&conn)?;
                storage::attach_account(&conn, &self.account_target(owner.as_ref()), true)?;
            }
        }
        storage::create_account_schema(&conn)?;

        run_data_migrations(&mut conn)?;
        drop(conn);

        // Schema changes / migrations: never trust a previously cached index.
        self.bump_matcher_generation();
        Ok(())
    }

    pub fn build_normalized_titles(
        romaji: &str,
        english: Option<&str>,
        native: Option<&str>,
        synonyms: &[String],
    ) -> Vec<String> {
        let mut set = Vec::new();
        for t in std::iter::once(romaji)
            .chain(english.into_iter())
            .chain(native.into_iter())
            .chain(synonyms.iter().map(|s| s.as_str()))
        {
            let norm = normalize_anime_title(t);
            if !norm.is_empty() && !set.contains(&norm) {
                set.push(norm);
            }
        }
        set
    }

    pub fn upsert_anime_entry(&self, entry: &AnimeEntry) -> Result<(), String> {
        self.upsert_anime_entries_batch(std::slice::from_ref(entry))
    }

    /// Batch upsert anime entries inside a single fast transaction.
    /// Incoming user fields overwrite local ones; `custom_folder` and synonyms are preserved/merged.
    pub fn upsert_anime_entries_batch(&self, entries: &[AnimeEntry]) -> Result<(), String> {
        if entries.is_empty() {
            return Ok(());
        }
        let mut conn = self.conn.lock().map_err(|e| e.to_string())?;
        let tx = conn.transaction().map_err(|e| e.to_string())?;
        for entry in entries {
            write_entry_tx(&tx, entry, UserFieldsMode::Overwrite)?;
        }
        tx.commit().map_err(|e| e.to_string())?;
        Ok(())
    }

    /// Refresh only the metadata of an existing entry (user state, `updated_at` and `sync_pending` untouched).
    pub fn refresh_entry_metadata(&self, entry: &AnimeEntry) -> Result<(), String> {
        let conn = self.conn.lock().map_err(|e| e.to_string())?;
        write_entry_tx(&conn, entry, UserFieldsMode::KeepExisting)
    }

    /// Local row id of the entry with this AniList media id, if any.
    pub fn find_entry_id_by_anilist_id(&self, anilist_id: i64) -> Result<Option<i64>, String> {
        let conn = self.conn.lock().map_err(|e| e.to_string())?;
        conn.query_row(
            "SELECT id FROM anime_entries WHERE anilist_id = ?1 OR id = ?1 ORDER BY (anilist_id = ?1) DESC LIMIT 1",
            params![anilist_id],
            |r| r.get(0),
        )
        .optional()
        .map_err(|e| e.to_string())
    }

    /// Merge the tracker's list into the local DB in one transaction (newest-wins per entry), writing
    /// only what actually changed.
    ///
    /// - Media ids in `skip_media_ids` (pending remote deletions) are ignored.
    /// - New remote entries are inserted (full row).
    /// - Existing entries: if the local entry is `sync_pending` or newer (`updated_at`) than the remote, local
    ///   user fields are kept (`kept_local` counts only entries whose user fields differ). Otherwise differing
    ///   remote user fields replace local ones (`updated_from_remote`); `local_episodes.watched` follows a
    ///   progress change in the same transaction. With the same user fields, a non-pending entry newer than
    ///   the remote adopts the remote `updated_at` (repairs import-time stamps); a newer remote time alone is
    ///   never written.
    /// - Light metadata (titles, synonyms, format, status, episodes, season, score, cover, next airing,
    ///   list-entry id) is compared and written with a targeted UPDATE only when it differs. Heavy metadata
    ///   (synopsis, genres, studios, banner, trailer, …) is never touched for existing entries, so a light
    ///   list fetch cannot blank it. `normalized_titles_json` is rebuilt only when titles / synonyms change.
    /// - An entry with nothing to change gets no write at all.
    /// - `custom_folder` is always preserved; synonyms are a case-insensitive union with the stored ones.
    /// - With `delete_missing`, local entries absent from the remote list (and not `sync_pending`) are deleted,
    ///   unless the remote list is empty while local entries exist (guard against partial/broken fetches).
    pub fn merge_remote_list(
        &self,
        snapshot_entries: &[AnimeEntry],
        skip_media_ids: &HashSet<i64>,
        delete_missing: bool,
    ) -> Result<MergeStats, String> {
        let mut stats = MergeStats::default();
        let mut conn = self.conn.lock().map_err(|e| e.to_string())?;
        let tx = conn.transaction().map_err(|e| e.to_string())?;

        let mut local_by_media: HashMap<i64, LocalMergeRow> = HashMap::new();
        {
            let mut stmt = tx
                .prepare_cached(MERGE_LOCAL_SELECT_SQL)
                .map_err(|e| e.to_string())?;
            let rows = stmt
                .query_map([], |r| {
                    Ok((
                        r.get::<_, i64>(0)?,
                        LocalMergeRow {
                            user: LocalSyncRow {
                                id: r.get(0)?,
                                updated_at: r.get(2)?,
                                sync_pending: r.get::<_, i64>(3)? != 0,
                                status: r.get(4)?,
                                progress: r.get(5)?,
                                score: r.get(6)?,
                                repeats: r.get(7)?,
                                notes: r.get(8)?,
                                started_at: r.get(9)?,
                                completed_at: r.get(10)?,
                            },
                            title_romaji: r.get(11)?,
                            title_english: r.get(12)?,
                            title_native: r.get(13)?,
                            synonyms_json: r.get(14)?,
                            normalized_titles_json: r.get(15)?,
                            format: r.get(16)?,
                            airing_status: r.get(17)?,
                            episodes: r.get(18)?,
                            season: r.get(19)?,
                            season_year: r.get(20)?,
                            average_score: r.get(21)?,
                            cover_image: r.get(22)?,
                            cover_color: r.get(23)?,
                            next_airing_episode: r.get(24)?,
                            next_airing_at: r.get(25)?,
                            remote_entry_id: r.get(26)?,
                            start_date: r.get(27)?,
                            end_date: r.get(28)?,
                            custom_synonyms_json: r.get(29)?,
                        },
                    ))
                })
                .map_err(|e| e.to_string())?;
            for row in rows {
                let (media_id, local) = row.map_err(|e| e.to_string())?;
                local_by_media.insert(media_id, local);
            }
        }

        let mut remote_media_ids: HashSet<i64> = HashSet::new();
        for remote in snapshot_entries {
            // Entries are keyed by the tracker's own id (`id`): AniList's has an `anilist_id`, MAL's doesn't
            let media_id = remote.id;
            // Duplicates in the snapshot: the first occurrence wins.
            if !remote_media_ids.insert(media_id) || skip_media_ids.contains(&media_id) {
                continue;
            }

            let Some(local) = local_by_media.get(&media_id) else {
                let mut fresh = remote.clone();
                fresh.sync_pending = false;
                write_entry_tx(&tx, &fresh, UserFieldsMode::Overwrite)?;
                stats.added += 1;
                stats.new_ids.push(fresh.id);
                stats.changed_ids.push(fresh.id);
                stats.rematch_ids.push(fresh.id);
                continue;
            };
            let id = local.user.id;
            let mut wrote = false;

            // ---- user fields
            let user_differs = local.user.user_fields_differ(remote);
            let keep_local =
                local.user.sync_pending || local.user.updated_at > remote.updated_at;
            if user_differs {
                if keep_local {
                    stats.kept_local += 1;
                } else {
                    stats.updated_from_remote += 1;
                    tx.prepare_cached(MERGE_UPDATE_USER_SQL)
                        .and_then(|mut s| {
                            s.execute(params![
                                remote.user_status,
                                remote.user_progress,
                                remote.user_score,
                                remote.user_repeats,
                                remote.user_notes,
                                normalize_opt_text(remote.user_started_at.as_deref()),
                                normalize_opt_text(remote.user_completed_at.as_deref()),
                                remote.updated_at,
                                id
                            ])
                        })
                        .map_err(|e| e.to_string())?;
                    if local.user.progress != remote.user_progress {
                        tx.prepare_cached(MERGE_UPDATE_WATCHED_SQL)
                            .and_then(|mut s| s.execute(params![remote.user_progress, id]))
                            .map_err(|e| e.to_string())?;
                    }
                    wrote = true;
                }
            } else if !local.user.sync_pending && local.user.updated_at > remote.updated_at {
                // Same user state, but the local stamp is newer than AniList's although nothing is unsent:
                // only an import-time stamp does that (entries with updatedAt = 0). Adopt AniList's time so it
                // can't win newest-wins or sort as recently edited. A newer remote time alone is never written.
                tx.prepare_cached("UPDATE anime_entries SET updated_at = ?1 WHERE id = ?2")
                    .and_then(|mut s| s.execute(params![remote.updated_at, id]))
                    .map_err(|e| e.to_string())?;
                wrote = true;
            }

            // ---- light metadata
            let stored_synonyms: Vec<String> =
                serde_json::from_str(&local.synonyms_json).unwrap_or_default();
            let (merged_synonyms, synonyms_changed) =
                merge_synonyms_keep_stored(&stored_synonyms, &remote.synonyms);
            let titles_changed = synonyms_changed
                || local.title_romaji != remote.title_romaji
                || local.title_english != remote.title_english
                || local.title_native != remote.title_native;
            let cover_image = if remote.cover_image.is_empty() {
                local.cover_image.as_str()
            } else {
                remote.cover_image.as_str()
            };
            let cover_color = remote.cover_color.as_ref().or(local.cover_color.as_ref());
            let list_entry_id = remote.remote_entry_id.or(local.remote_entry_id);
            let meta_changed = titles_changed
                || local.format != remote.format
                || local.airing_status != remote.airing_status
                || local.episodes != remote.episodes
                || local.season != remote.season
                || local.season_year != remote.season_year
                || local.average_score != remote.average_score
                || local.cover_image != cover_image
                || local.cover_color.as_ref() != cover_color
                || local.next_airing_episode != remote.next_airing_episode
                || local.next_airing_at != remote.next_airing_at
                || local.remote_entry_id != list_entry_id
                || local.start_date != remote.start_date
                || local.end_date != remote.end_date;

            if meta_changed {
                let (synonyms_json, norm_json) = if titles_changed {
                    let norm = Database::build_normalized_titles(
                        &remote.title_romaji,
                        remote.title_english.as_deref(),
                        remote.title_native.as_deref(),
                        &merged_synonyms,
                    );
                    let norm_json = serde_json::to_string(&norm).unwrap_or_else(|_| "[]".into());
                    if norm_json != local.normalized_titles_json {
                        stats.rematch_ids.push(id);
                    }
                    (
                        serde_json::to_string(&merged_synonyms).unwrap_or_else(|_| "[]".into()),
                        Some(norm_json),
                    )
                } else {
                    (local.synonyms_json.clone(), None)
                };
                tx.prepare_cached(MERGE_UPDATE_META_SQL)
                    .and_then(|mut s| {
                        s.execute(params![
                            remote.title_romaji,
                            remote.title_english,
                            remote.title_native,
                            remote.format,
                            remote.airing_status,
                            remote.episodes,
                            remote.season,
                            remote.season_year,
                            remote.average_score,
                            cover_image,
                            cover_color,
                            remote.next_airing_episode,
                            remote.next_airing_at,
                            list_entry_id,
                            synonyms_json,
                            norm_json,
                            id,
                            remote.start_date,
                            remote.end_date
                        ])
                    })
                    .map_err(|e| e.to_string())?;
                wrote = true;
            }

            // ---- one-time split of legacy rows into AniList synonyms + the user's own aliases
            if local.custom_synonyms_json.is_none() {
                let custom = backfill_custom_synonyms(&stored_synonyms, &remote.synonyms);
                tx.execute(
                    "UPDATE anime_entries SET custom_synonyms_json = ?1 WHERE id = ?2",
                    params![
                        serde_json::to_string(&custom).unwrap_or_else(|_| "[]".into()),
                        id
                    ],
                )
                .map_err(|e| e.to_string())?;
                wrote = wrote || !custom.is_empty();
            }

            if wrote {
                stats.changed_ids.push(id);
            }
        }

        if delete_missing {
            if remote_media_ids.is_empty() && !local_by_media.is_empty() {
                stats.deletion_skipped_reason = Some(format!(
                    "The tracker returned an empty list; skipped deleting {} local entries",
                    local_by_media.len()
                ));
            } else {
                for (media_id, local) in &local_by_media {
                    if remote_media_ids.contains(media_id) || local.user.sync_pending {
                        continue;
                    }
                    delete_entry_rows_tx(&tx, local.user.id)?;
                    stats.deleted += 1;
                    stats.removed_ids.push(local.user.id);
                }
                stats.removed_ids.sort_unstable();
            }
        }

        tx.commit().map_err(|e| e.to_string())?;
        Ok(stats)
    }

    /// Write full (heavy) metadata for entries that already exist locally, in one transaction.
    /// User state, `updated_at`, `sync_pending` and `custom_folder` are untouched (same rules as
    /// [`refresh_entry_metadata`](Self::refresh_entry_metadata)); ids without a local row are skipped
    /// (never inserted). Returns the number of rows written.
    pub fn refresh_existing_entries_metadata(&self, entries: &[AnimeEntry]) -> Result<usize, String> {
        if entries.is_empty() {
            return Ok(0);
        }
        let mut conn = self.conn.lock().map_err(|e| e.to_string())?;
        let tx = conn.transaction().map_err(|e| e.to_string())?;
        let mut written = 0;
        for entry in entries {
            let exists = tx
                .prepare_cached("SELECT 1 FROM anime_entries WHERE id = ?1")
                .and_then(|mut s| s.exists(params![entry.id]))
                .map_err(|e| e.to_string())?;
            if exists {
                write_entry_tx(&tx, entry, UserFieldsMode::KeepExisting)?;
                written += 1;
            }
        }
        tx.commit().map_err(|e| e.to_string())?;
        Ok(written)
    }

    /// Batched fetch of full entries (incl. `available_episodes` / `local_episode_count`) for `ids`, in the
    /// order given (duplicates and unknown ids dropped). One read snapshot; `IN (...)` queries are chunked.
    pub fn get_anime_entries_by_ids(&self, ids: &[i64]) -> Result<Vec<AnimeEntry>, String> {
        let mut unique: Vec<i64> = Vec::with_capacity(ids.len());
        let mut seen: HashSet<i64> = HashSet::with_capacity(ids.len());
        for &id in ids {
            if seen.insert(id) {
                unique.push(id);
            }
        }
        if unique.is_empty() {
            return Ok(vec![]);
        }

        let reader = self.reader()?;
        // One read transaction so all queries see the same committed snapshot.
        let conn = reader.unchecked_transaction().map_err(|e| e.to_string())?;

        let offline = self.offline_folders();
        let mut ep_map: HashMap<i64, Vec<(u32, i64)>> = HashMap::new();
        let mut by_id: HashMap<i64, AnimeEntry> = HashMap::with_capacity(unique.len());
        for chunk in unique.chunks(IN_CHUNK) {
            let marks = placeholders(chunk.len());
            {
                let mut stmt = conn
                    .prepare(&format!(
                        "SELECT matched_anime_id, episode_number, folder_id FROM local_episodes
                         WHERE matched_anime_id IN ({marks}) AND episode_number IS NOT NULL"
                    ))
                    .map_err(|e| e.to_string())?;
                let rows = stmt
                    .query_map(rusqlite::params_from_iter(chunk.iter()), |r| {
                        Ok((r.get::<_, i64>(0)?, r.get::<_, u32>(1)?, r.get::<_, i64>(2)?))
                    })
                    .map_err(|e| e.to_string())?;
                for row in rows {
                    let (aid, ep, folder) = row.map_err(|e| e.to_string())?;
                    ep_map.entry(aid).or_default().push((ep, folder));
                }
            }

            let mut stmt = conn
                .prepare(&format!(
                    "SELECT {ENTRY_SELECT_COLUMNS} FROM anime_entries WHERE id IN ({marks})"
                ))
                .map_err(|e| e.to_string())?;
            let rows = stmt
                .query_map(rusqlite::params_from_iter(chunk.iter()), |row| {
                    let id: i64 = row.get(0)?;
                    let (avail, away) =
                        episode_availability(ep_map.get(&id).cloned().unwrap_or_default(), &offline);
                    row_to_entry(row, avail, away)
                })
                .map_err(|e| e.to_string())?;
            for row in rows {
                let entry = row.map_err(|e| e.to_string())?;
                by_id.insert(entry.id, entry);
            }
        }

        Ok(unique.iter().filter_map(|id| by_id.remove(id)).collect())
    }

    /// Fetch a single AnimeEntry by ID in O(1) without loading the entire anime_entries table.
    pub fn get_anime_entry_by_id(&self, anime_id: i64) -> Result<AnimeEntry, String> {
        let reader = self.reader()?;
        // One read transaction so both queries see the same committed snapshot.
        let conn = reader.unchecked_transaction().map_err(|e| e.to_string())?;

        let mut eps: Vec<(u32, i64)> = Vec::new();
        {
            let mut ep_stmt = conn
                .prepare(
                    "SELECT episode_number, folder_id FROM local_episodes
                     WHERE matched_anime_id = ?1 AND episode_number IS NOT NULL",
                )
                .map_err(|e| e.to_string())?;
            let rows = ep_stmt
                .query_map(params![anime_id], |r| Ok((r.get::<_, u32>(0)?, r.get::<_, i64>(1)?)))
                .map_err(|e| e.to_string())?;
            eps.extend(rows.flatten());
        }
        let (avail, away) = episode_availability(eps, &self.offline_folders());

        conn.query_row(
            &format!("SELECT {ENTRY_SELECT_COLUMNS} FROM anime_entries WHERE id = ?1"),
            params![anime_id],
            |row| row_to_entry(row, avail, away),
        )
        .map_err(|e| format!("Anime entry not found: {}", e))
    }

    pub fn list_anime_entries(&self) -> Result<Vec<AnimeEntry>, String> {
        let reader = self.reader()?;
        // One read transaction so both queries see the same committed snapshot.
        let conn = reader.unchecked_transaction().map_err(|e| e.to_string())?;

        // Build map of matched local episodes per anime_id
        let offline = self.offline_folders();
        let mut ep_map: HashMap<i64, Vec<(u32, i64)>> = HashMap::new();
        {
            let mut stmt = conn
                .prepare(
                    "SELECT matched_anime_id, episode_number, folder_id FROM local_episodes
                     WHERE matched_anime_id IS NOT NULL AND episode_number IS NOT NULL",
                )
                .map_err(|e| e.to_string())?;
            let rows = stmt
                .query_map([], |row| {
                    Ok((row.get::<_, i64>(0)?, row.get::<_, u32>(1)?, row.get::<_, i64>(2)?))
                })
                .map_err(|e| e.to_string())?;
            for (aid, ep, folder) in rows.flatten() {
                ep_map.entry(aid).or_default().push((ep, folder));
            }
        }

        let mut stmt = conn
            .prepare(&format!(
                "SELECT {ENTRY_SELECT_COLUMNS} FROM anime_entries ORDER BY updated_at DESC, title_romaji ASC"
            ))
            .map_err(|e| e.to_string())?;

        let rows = stmt
            .query_map([], |row| {
                let id: i64 = row.get(0)?;
                let (avail, away) = episode_availability(ep_map.remove(&id).unwrap_or_default(), &offline);
                row_to_entry(row, avail, away)
            })
            .map_err(|e| e.to_string())?;

        let mut list = Vec::new();
        for item in rows {
            list.push(item.map_err(|e| e.to_string())?);
        }
        Ok(list)
    }

    /// Write a single entry's user state. Dates: `Some("")` clears, `None` keeps the stored value.
    /// `custom_folder` is a full replace. `sync_pending = true` marks the entry for a tracker push
    /// (`false` never clears an existing pending flag; use `set_sync_result` / `finish_push` for that).
    /// Returns the updated entry and whether a full local-episode rematch is needed.
    #[allow(clippy::too_many_arguments)]
    pub fn update_anime_user_state(
        &self,
        anime_id: i64,
        user_status: &str,
        user_progress: u32,
        user_score: f64,
        user_repeats: u32,
        user_notes: &str,
        custom_folder: Option<String>,
        synonyms: Option<Vec<String>>,
        user_started_at: Option<String>,
        user_completed_at: Option<String>,
        sync_pending: bool,
    ) -> Result<(AnimeEntry, bool), String> {
        let now = chrono::Utc::now().timestamp();
        let needs_full_rematch = {
            let mut conn = self.conn.lock().map_err(|e| e.to_string())?;
            let tx = conn.transaction().map_err(|e| e.to_string())?;

            let (old_started, old_completed): (Option<String>, Option<String>) = tx
                .query_row(
                    "SELECT user_started_at, user_completed_at FROM anime_entries WHERE id = ?1",
                    params![anime_id],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()
                .map_err(|e| e.to_string())?
                .ok_or_else(|| format!("Anime entry {} not found", anime_id))?;

            let state = ResolvedState {
                user_status: user_status.to_string(),
                user_progress,
                user_score,
                user_repeats,
                user_notes: user_notes.to_string(),
                user_started_at: user_started_at.or(old_started),
                user_completed_at: user_completed_at.or(old_completed),
                custom_folder,
                synonyms,
            };
            let needs = write_resolved_state_tx(&tx, anime_id, &state, sync_pending, now)?;
            tx.commit().map_err(|e| e.to_string())?;
            needs
        };

        let entry = self.get_anime_entry_by_id(anime_id)?;
        Ok((entry, needs_full_rematch))
    }

    /// Write several already-resolved user states in one transaction (see `sync::normalize_change`).
    /// Also refreshes `local_episodes.watched`. Returns `true` if any `custom_folder` / `synonyms` changed.
    pub fn write_resolved_states(
        &self,
        states: &[(i64, ResolvedState)],
        sync_pending: bool,
    ) -> Result<bool, String> {
        if states.is_empty() {
            return Ok(false);
        }
        let now = chrono::Utc::now().timestamp();
        let mut conn = self.conn.lock().map_err(|e| e.to_string())?;
        let tx = conn.transaction().map_err(|e| e.to_string())?;
        let mut needs_rematch = false;
        for (anime_id, state) in states {
            needs_rematch |= write_resolved_state_tx(&tx, *anime_id, state, sync_pending, now)?;
        }
        tx.commit().map_err(|e| e.to_string())?;
        Ok(needs_rematch)
    }

    pub fn delete_anime_entry(&self, anime_id: i64) -> Result<(), String> {
        self.batch_delete_anime_entries(&[anime_id])
    }

    /// Delete entries locally only (no tracker tombstones). Unmatches episodes and drops aliases.
    pub fn batch_delete_anime_entries(&self, anime_ids: &[i64]) -> Result<(), String> {
        if anime_ids.is_empty() {
            return Ok(());
        }
        let mut conn = self.conn.lock().map_err(|e| e.to_string())?;
        let tx = conn.transaction().map_err(|e| e.to_string())?;
        for &aid in anime_ids {
            delete_entry_rows_tx(&tx, aid)?;
        }
        tx.commit().map_err(|e| e.to_string())?;
        Ok(())
    }

    /// Delete entries locally and queue a tracker deletion (tombstone) for each one that has an AniList id,
    /// all in one transaction. Returns the queued tombstones.
    pub fn delete_entries_with_tombstones(
        &self,
        anime_ids: &[i64],
    ) -> Result<Vec<PendingDeletion>, String> {
        let now = chrono::Utc::now().timestamp();
        let mut conn = self.conn.lock().map_err(|e| e.to_string())?;
        let tx = conn.transaction().map_err(|e| e.to_string())?;
        let mut tombstones = Vec::new();
        for &aid in anime_ids {
            let row: Option<(Option<i64>, String)> = tx
                .query_row(
                    "SELECT anilist_list_entry_id, title_romaji FROM anime_entries WHERE id = ?1",
                    params![aid],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()
                .map_err(|e| e.to_string())?;
            let Some((list_entry_id, title)) = row else {
                continue;
            };
            delete_entry_rows_tx(&tx, aid)?;
            // The local id is the tracker's own media id
            {
                let media_id = aid;
                tx.execute(
                    "INSERT OR REPLACE INTO tracker_pending_deletions (media_id, list_entry_id, title, created_at)
                     VALUES (?1, ?2, ?3, ?4)",
                    params![media_id, list_entry_id, title, now],
                )
                .map_err(|e| e.to_string())?;
                tombstones.push(PendingDeletion {
                    media_id,
                    list_entry_id,
                    title,
                });
            }
        }
        tx.commit().map_err(|e| e.to_string())?;
        Ok(tombstones)
    }

    pub fn list_pending_deletions(&self) -> Result<Vec<PendingDeletion>, String> {
        let conn = self.conn.lock().map_err(|e| e.to_string())?;
        let mut stmt = conn
            .prepare(
                "SELECT media_id, list_entry_id, title FROM tracker_pending_deletions ORDER BY created_at ASC",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], |r| {
                Ok(PendingDeletion {
                    media_id: r.get(0)?,
                    list_entry_id: r.get(1)?,
                    title: r.get(2)?,
                })
            })
            .map_err(|e| e.to_string())?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r.map_err(|e| e.to_string())?);
        }
        Ok(out)
    }

    pub fn remove_pending_deletion(&self, media_id: i64) -> Result<(), String> {
        let conn = self.conn.lock().map_err(|e| e.to_string())?;
        conn.execute(
            "DELETE FROM tracker_pending_deletions WHERE media_id = ?1",
            params![media_id],
        )
        .map_err(|e| e.to_string())?;
        Ok(())
    }

    pub fn count_pending_deletions(&self) -> Result<usize, String> {
        let conn = self.conn.lock().map_err(|e| e.to_string())?;
        conn.query_row("SELECT COUNT(*) FROM tracker_pending_deletions", [], |r| {
            r.get::<_, i64>(0)
        })
        .map(|n| n as usize)
        .map_err(|e| e.to_string())
    }

    /// Cached snapshot of one season: `(fetched_at, items)`. The season row stores only media ids; the
    /// items come from `media_metadata` in listing order. A corrupt payload or a missing media row counts as a miss.
    pub fn get_season_cache(
        &self,
        season: &str,
        year: u32,
    ) -> Result<Option<(i64, Vec<SeasonalAnime>)>, String> {
        let conn = self.reader()?;
        let row: Option<(i64, String)> = conn
            .query_row(
                "SELECT fetched_at, payload_json FROM seasonal_cache WHERE season = ?1 AND year = ?2",
                params![season, year],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
            .map_err(|e| e.to_string())?;
        let Some((fetched_at, ids_json)) = row else {
            return Ok(None);
        };
        let Ok(ids) = serde_json::from_str::<Vec<i64>>(&ids_json) else {
            return Ok(None);
        };
        let mut stmt = conn
            .prepare_cached(
                "SELECT m.payload_json FROM json_each(?1) j
                 JOIN media_metadata m ON m.anilist_id = j.value
                 ORDER BY j.key",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map(params![ids_json], |r| r.get::<_, String>(0))
            .map_err(|e| e.to_string())?;
        let mut items = Vec::with_capacity(ids.len());
        for r in rows {
            let json = r.map_err(|e| e.to_string())?;
            match serde_json::from_str::<SeasonalAnime>(&json) {
                Ok(item) => items.push(item),
                Err(_) => return Ok(None),
            }
        }
        if items.len() != ids.len() {
            return Ok(None);
        }
        Ok(Some((fetched_at, items)))
    }

    /// Store a season: every media goes to `media_metadata` (upsert), the season row keeps their ids.
    pub fn put_season_cache(
        &self,
        season: &str,
        year: u32,
        fetched_at: i64,
        items: &[SeasonalAnime],
    ) -> Result<(), String> {
        let ids: Vec<i64> = items.iter().map(|it| it.entry.id).collect();
        let ids_json = serde_json::to_string(&ids).map_err(|e| e.to_string())?;
        let mut conn = self.conn.lock().map_err(|e| e.to_string())?;
        let tx = conn.transaction().map_err(|e| e.to_string())?;
        for item in items {
            put_media_metadata_tx(&tx, fetched_at, item)?;
        }
        tx.execute(
            "INSERT INTO seasonal_cache (season, year, fetched_at, payload_json) VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(season, year) DO UPDATE SET fetched_at = excluded.fetched_at, payload_json = excluded.payload_json",
            params![season, year, fetched_at, ids_json],
        )
        .map_err(|e| e.to_string())?;
        tx.commit().map_err(|e| e.to_string())
    }

    /// Stored metadata of one media (`fetched_at`, item), written by season fetches or a one-off fetch.
    pub fn get_media_metadata(&self, anilist_id: i64) -> Result<Option<(i64, SeasonalAnime)>, String> {
        let conn = self.reader()?;
        let row: Option<(i64, String)> = conn
            .query_row(
                "SELECT fetched_at, payload_json FROM media_metadata WHERE anilist_id = ?1",
                params![anilist_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
            .map_err(|e| e.to_string())?;
        Ok(row.and_then(|(fetched_at, json)| {
            serde_json::from_str::<SeasonalAnime>(&json)
                .ok()
                .map(|item| (fetched_at, item))
        }))
    }

    pub fn put_media_metadata(&self, fetched_at: i64, item: &SeasonalAnime) -> Result<(), String> {
        let conn = self.conn.lock().map_err(|e| e.to_string())?;
        put_media_metadata_tx(&conn, fetched_at, item)
    }

    /// Stored metadata of several media, by id (`fetched_at`, item); ids with no (readable) row are missing.
    pub fn get_media_metadata_many(&self, ids: &[i64]) -> Result<HashMap<i64, (i64, SeasonalAnime)>, String> {
        let mut out = HashMap::with_capacity(ids.len());
        if ids.is_empty() {
            return Ok(out);
        }
        let ids_json = serde_json::to_string(ids).map_err(|e| e.to_string())?;
        let conn = self.reader()?;
        let mut stmt = conn
            .prepare_cached(
                "SELECT m.anilist_id, m.fetched_at, m.payload_json FROM json_each(?1) j
                 JOIN media_metadata m ON m.anilist_id = j.value",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map(params![ids_json], |r| {
                Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?, r.get::<_, String>(2)?))
            })
            .map_err(|e| e.to_string())?;
        for r in rows {
            let (id, fetched_at, json) = r.map_err(|e| e.to_string())?;
            if let Ok(item) = serde_json::from_str::<SeasonalAnime>(&json) {
                out.insert(id, (fetched_at, item));
            }
        }
        Ok(out)
    }

    /// Stores several media in one transaction (details stored next to them are kept).
    pub fn put_media_metadata_many(&self, fetched_at: i64, items: &[SeasonalAnime]) -> Result<(), String> {
        let mut conn = self.conn.lock().map_err(|e| e.to_string())?;
        let tx = conn.transaction().map_err(|e| e.to_string())?;
        for item in items {
            put_media_metadata_tx(&tx, fetched_at, item)?;
        }
        tx.commit().map_err(|e| e.to_string())
    }

    /// Cached airing schedule of the range starting at `from`: `(fetched_at, items)`. A range with a
    /// different end or a corrupt payload counts as a miss.
    pub fn get_airing_schedule_cache(
        &self,
        from: i64,
        to: i64,
    ) -> Result<Option<(i64, Vec<AiringScheduleItem>)>, String> {
        let conn = self.reader()?;
        let row: Option<(i64, i64, String)> = conn
            .query_row(
                "SELECT week_to, fetched_at, payload_json FROM airing_schedule_cache WHERE week_from = ?1",
                params![from],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()
            .map_err(|e| e.to_string())?;
        Ok(row.and_then(|(week_to, fetched_at, json)| {
            if week_to != to {
                return None;
            }
            serde_json::from_str::<Vec<AiringScheduleItem>>(&json)
                .ok()
                .map(|items| (fetched_at, items))
        }))
    }

    pub fn put_airing_schedule_cache(
        &self,
        from: i64,
        to: i64,
        fetched_at: i64,
        items: &[AiringScheduleItem],
    ) -> Result<(), String> {
        let json = serde_json::to_string(items).map_err(|e| e.to_string())?;
        let conn = self.conn.lock().map_err(|e| e.to_string())?;
        conn.execute(
            "INSERT INTO airing_schedule_cache (week_from, week_to, fetched_at, payload_json) VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(week_from) DO UPDATE SET week_to = excluded.week_to, fetched_at = excluded.fetched_at,
                 payload_json = excluded.payload_json",
            params![from, to, fetched_at, json],
        )
        .map_err(|e| e.to_string())?;
        Ok(())
    }

    /// The anime page's stored details and when they were fetched (unreadable JSON reads as none).
    pub fn get_media_details(&self, anilist_id: i64) -> Result<Option<(i64, MediaDetails)>, String> {
        let conn = self.reader()?;
        let row: Option<(Option<i64>, Option<String>)> = conn
            .query_row(
                "SELECT details_fetched_at, details_json FROM media_metadata WHERE anilist_id = ?1",
                params![anilist_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
            .map_err(|e| e.to_string())?;
        Ok(match row {
            Some((Some(at), Some(json))) => serde_json::from_str(&json).ok().map(|d| (at, d)),
            _ => None,
        })
    }

    /// Stores the anime page's details on the media's metadata row (which must exist). Returns false
    /// when there is no such row.
    pub fn put_media_details(&self, anilist_id: i64, fetched_at: i64, details: &MediaDetails) -> Result<bool, String> {
        let json = serde_json::to_string(details).map_err(|e| e.to_string())?;
        let conn = self.conn.lock().map_err(|e| e.to_string())?;
        let n = conn
            .execute(
                "UPDATE media_metadata SET details_json = ?1, details_fetched_at = ?2 WHERE anilist_id = ?3",
                params![json, fetched_at, anilist_id],
            )
            .map_err(|e| e.to_string())?;
        Ok(n > 0)
    }

    pub fn list_cached_seasons(&self) -> Result<Vec<CachedSeason>, String> {
        let conn = self.reader()?;
        let mut stmt = conn
            .prepare("SELECT season, year, fetched_at FROM seasonal_cache ORDER BY year DESC, season")
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], |r| {
                Ok(CachedSeason {
                    season: r.get(0)?,
                    year: r.get(1)?,
                    fetched_at: r.get(2)?,
                })
            })
            .map_err(|e| e.to_string())?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r.map_err(|e| e.to_string())?);
        }
        Ok(out)
    }

    /// Set the sync bookkeeping of an entry. `updated_at` / `list_entry_id` are only written when `Some`.
    pub fn set_sync_result(
        &self,
        anime_id: i64,
        pending: bool,
        updated_at: Option<i64>,
        list_entry_id: Option<i64>,
    ) -> Result<(), String> {
        let conn = self.conn.lock().map_err(|e| e.to_string())?;
        conn.execute(
            "UPDATE anime_entries SET
                sync_pending = ?1,
                updated_at = COALESCE(?2, updated_at),
                anilist_list_entry_id = COALESCE(?3, anilist_list_entry_id)
             WHERE id = ?4",
            params![pending, updated_at, list_entry_id, anime_id],
        )
        .map_err(|e| e.to_string())?;
        Ok(())
    }

    /// Record a successful push of `pushed` (the entry snapshot that was sent). Clears `sync_pending` and
    /// adopts the tracker's `updated_at` only if the user fields are still exactly what was pushed; if the
    /// entry was edited meanwhile it stays pending (only the list entry id is stored). Returns whether it cleared.
    /// `pushed_lists` is the custom-list membership that was sent with it: its dirty flag is cleared the same
    /// way, and the entry stays pending while a membership change is still unsent.
    pub fn finish_push(
        &self,
        pushed: &AnimeEntry,
        remote_updated_at: i64,
        list_entry_id: i64,
        pushed_lists: Option<&RemoteListMembership>,
    ) -> Result<bool, String> {
        let conn = self.conn.lock().map_err(|e| e.to_string())?;
        if let Some(lists) = pushed_lists {
            let lists_json = serde_json::to_string(&lists.lists).map_err(|e| e.to_string())?;
            conn.execute(
                "UPDATE anime_custom_lists SET dirty = 0
                 WHERE anime_id = ?1 AND lists_json = ?2 AND hidden_from_status_lists = ?3",
                params![pushed.id, lists_json, lists.hidden_from_status_lists],
            )
            .map_err(|e| e.to_string())?;
        }
        let changed = conn
            .execute(
                "UPDATE anime_entries SET sync_pending = 0, updated_at = ?1, anilist_list_entry_id = ?2
                 WHERE id = ?3 AND user_status = ?4 AND user_progress = ?5 AND user_score = ?6
                   AND user_repeats = ?7 AND user_notes = ?8
                   AND user_started_at IS ?9 AND user_completed_at IS ?10
                   AND NOT EXISTS (SELECT 1 FROM anime_custom_lists WHERE anime_id = ?3 AND dirty = 1)",
                params![
                    remote_updated_at,
                    list_entry_id,
                    pushed.id,
                    pushed.user_status,
                    pushed.user_progress,
                    pushed.user_score,
                    pushed.user_repeats,
                    pushed.user_notes,
                    pushed.user_started_at,
                    pushed.user_completed_at
                ],
            )
            .map_err(|e| e.to_string())?;
        if changed == 0 {
            conn.execute(
                "UPDATE anime_entries SET anilist_list_entry_id = ?1 WHERE id = ?2",
                params![list_entry_id, pushed.id],
            )
            .map_err(|e| e.to_string())?;
        }
        Ok(changed > 0)
    }

    pub fn list_pending_sync_ids(&self) -> Result<Vec<i64>, String> {
        let conn = self.conn.lock().map_err(|e| e.to_string())?;
        let mut stmt = conn
            .prepare("SELECT id FROM anime_entries WHERE sync_pending = 1 ORDER BY updated_at ASC")
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], |r| r.get::<_, i64>(0))
            .map_err(|e| e.to_string())?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r.map_err(|e| e.to_string())?);
        }
        Ok(out)
    }

    /// Number of entries with an unpushed local change.
    pub fn count_pending(&self) -> Result<usize, String> {
        let conn = self.conn.lock().map_err(|e| e.to_string())?;
        conn.query_row(
            "SELECT COUNT(*) FROM anime_entries WHERE sync_pending = 1",
            [],
            |r| r.get::<_, i64>(0),
        )
        .map(|n| n as usize)
        .map_err(|e| e.to_string())
    }

    // ----------------------------------------------------------------- custom lists

    /// Custom list names and memberships (frontend read path).
    pub fn get_custom_lists(&self) -> Result<CustomListsState, String> {
        let conn = self.reader()?;
        let names = read_custom_list_names(&conn)?;
        let mut stmt = conn
            .prepare(
                "SELECT anime_id, lists_json, hidden_from_status_lists FROM anime_custom_lists
                 WHERE lists_json != '[]' OR hidden_from_status_lists != 0
                 ORDER BY anime_id",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], |r| {
                Ok(CustomListMember {
                    anime_id: r.get(0)?,
                    lists: parse_list_names_json(&r.get::<_, String>(1)?),
                    hidden_from_status_lists: r.get(2)?,
                })
            })
            .map_err(|e| e.to_string())?;
        let mut members = Vec::new();
        for r in rows {
            members.push(r.map_err(|e| e.to_string())?);
        }
        Ok(CustomListsState { names, members })
    }

    /// Unsent custom-list membership of an entry, to send with its next push (`None` when not dirty).
    pub fn dirty_custom_lists(&self, anime_id: i64) -> Result<Option<RemoteListMembership>, String> {
        let conn = self.conn.lock().map_err(|e| e.to_string())?;
        conn.query_row(
            "SELECT lists_json, hidden_from_status_lists FROM anime_custom_lists
             WHERE anime_id = ?1 AND dirty = 1",
            params![anime_id],
            |r| {
                Ok(RemoteListMembership {
                    lists: parse_list_names_json(&r.get::<_, String>(0)?),
                    hidden_from_status_lists: r.get(1)?,
                })
            },
        )
        .optional()
        .map_err(|e| e.to_string())
    }

    /// Apply a membership edit locally. Every entry whose membership changes gets a dirty row and is marked
    /// `sync_pending` with `updated_at = now`, so the regular push queue sends it. Toggled names must be
    /// existing lists; an entry removed from every list is no longer hidden from status lists.
    /// Entries without an AniList id are skipped. Returns the ids that changed.
    pub fn apply_custom_list_change(
        &self,
        change: &CustomListChange,
        now: i64,
    ) -> Result<Vec<i64>, String> {
        let mut conn = self.conn.lock().map_err(|e| e.to_string())?;
        let tx = conn.transaction().map_err(|e| e.to_string())?;
        let names = read_custom_list_names(&tx)?;
        if let Some(unknown) = change.toggles.iter().find(|t| !names.contains(&t.name)) {
            return Err(format!("Unknown custom list \"{}\"", unknown.name));
        }
        let mut changed = Vec::new();
        for &id in &change.anime_ids {
            let media: Option<Option<i64>> = tx
                .query_row(
                    "SELECT anilist_id FROM anime_entries WHERE id = ?1",
                    params![id],
                    |r| r.get(0),
                )
                .optional()
                .map_err(|e| e.to_string())?;
            if !matches!(media, Some(Some(_))) {
                continue;
            }
            let (current_lists, current_hidden) = tx
                .query_row(
                    "SELECT lists_json, hidden_from_status_lists FROM anime_custom_lists WHERE anime_id = ?1",
                    params![id],
                    |r| Ok((parse_list_names_json(&r.get::<_, String>(0)?), r.get::<_, bool>(1)?)),
                )
                .optional()
                .map_err(|e| e.to_string())?
                .unwrap_or_default();
            let mut lists = current_lists.clone();
            for t in &change.toggles {
                if t.enabled {
                    if !lists.contains(&t.name) {
                        lists.push(t.name.clone());
                    }
                } else {
                    lists.retain(|n| n != &t.name);
                }
            }
            sort_by_list_order(&mut lists, &names);
            let hidden = !lists.is_empty()
                && change.hidden_from_status_lists.unwrap_or(current_hidden);
            if lists == current_lists && hidden == current_hidden {
                continue;
            }
            let lists_json = serde_json::to_string(&lists).map_err(|e| e.to_string())?;
            tx.execute(
                "INSERT INTO anime_custom_lists (anime_id, lists_json, hidden_from_status_lists, dirty)
                 VALUES (?1, ?2, ?3, 1)
                 ON CONFLICT(anime_id) DO UPDATE SET lists_json = excluded.lists_json,
                     hidden_from_status_lists = excluded.hidden_from_status_lists, dirty = 1",
                params![id, lists_json, hidden],
            )
            .map_err(|e| e.to_string())?;
            tx.execute(
                "UPDATE anime_entries SET sync_pending = 1, updated_at = ?1 WHERE id = ?2",
                params![now, id],
            )
            .map_err(|e| e.to_string())?;
            changed.push(id);
        }
        tx.commit().map_err(|e| e.to_string())?;
        Ok(changed)
    }

    /// Replace the custom list names (tracker order) after a list was created or deleted on the
    /// tracker. Memberships of lists that no longer exist are dropped, unsent edits included (an
    /// entry left in no list is no longer hidden from status lists). Nothing is queued: the tracker
    /// already applied the change.
    pub fn set_custom_list_names(&self, names: &[String]) -> Result<(), String> {
        self.store_custom_list_names(names, None)
    }

    /// [`set_custom_list_names`](Self::set_custom_list_names) after the tracker renamed list `old` to `new`:
    /// memberships of `old`, unsent edits included, follow the new name (never queues a push).
    pub fn rename_custom_list(&self, old: &str, new: &str, names: &[String]) -> Result<(), String> {
        self.store_custom_list_names(names, Some((old, new)))
    }

    fn store_custom_list_names(&self, names: &[String], renamed: Option<(&str, &str)>) -> Result<(), String> {
        let mut conn = self.conn.lock().map_err(|e| e.to_string())?;
        let tx = conn.transaction().map_err(|e| e.to_string())?;
        if read_custom_list_names(&tx)? != names {
            write_custom_list_names(&tx, names)?;
            let rows: Vec<(i64, String)> = {
                let mut stmt = tx
                    .prepare("SELECT anime_id, lists_json FROM anime_custom_lists")
                    .map_err(|e| e.to_string())?;
                let rows = stmt
                    .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
                    .map_err(|e| e.to_string())?;
                rows.collect::<Result<_, _>>().map_err(|e| e.to_string())?
            };
            for (id, lists_json) in rows {
                let lists = parse_list_names_json(&lists_json);
                let kept: Vec<String> = lists
                    .iter()
                    .map(|n| match renamed {
                        Some((old, new)) if n == old => new.to_string(),
                        _ => n.clone(),
                    })
                    .filter(|n| names.contains(n))
                    .collect();
                if kept != lists {
                    let kept_json = serde_json::to_string(&kept).map_err(|e| e.to_string())?;
                    tx.execute(
                        "UPDATE anime_custom_lists SET lists_json = ?1,
                             hidden_from_status_lists = hidden_from_status_lists AND ?2
                         WHERE anime_id = ?3",
                        params![kept_json, !kept.is_empty(), id],
                    )
                    .map_err(|e| e.to_string())?;
                }
            }
        }
        tx.commit().map_err(|e| e.to_string())
    }

    /// Diff-only merge of the tracker's custom lists after a pull. The names are rewritten only when they
    /// changed (removed names are also dropped from unsent local edits). Each entry's membership is replaced
    /// by the remote one unless it has an unsent local edit (`dirty`). Never writes `anime_entries`, so it
    /// never invalidates the matcher. `memberships` is keyed by AniList media id. Returns whether anything changed.
    pub fn merge_remote_custom_lists(
        &self,
        names: &[String],
        memberships: &HashMap<i64, RemoteListMembership>,
    ) -> Result<bool, String> {
        let mut conn = self.conn.lock().map_err(|e| e.to_string())?;
        let tx = conn.transaction().map_err(|e| e.to_string())?;
        let mut changed = false;

        let names_changed = read_custom_list_names(&tx)? != names;
        if names_changed {
            write_custom_list_names(&tx, names)?;
            changed = true;
        }

        // anime_id -> (lists_json, hidden, dirty)
        let mut local: HashMap<i64, (String, bool, bool)> = HashMap::new();
        let mut entries: Vec<(i64, i64)> = Vec::new();
        {
            let mut stmt = tx
                .prepare("SELECT anime_id, lists_json, hidden_from_status_lists, dirty FROM anime_custom_lists")
                .map_err(|e| e.to_string())?;
            let rows = stmt
                .query_map([], |r| {
                    Ok((r.get::<_, i64>(0)?, (r.get(1)?, r.get(2)?, r.get(3)?)))
                })
                .map_err(|e| e.to_string())?;
            for r in rows {
                let (id, row) = r.map_err(|e| e.to_string())?;
                local.insert(id, row);
            }
            let mut stmt = tx
                .prepare("SELECT id, id FROM anime_entries")
                .map_err(|e| e.to_string())?;
            let rows = stmt
                .query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)))
                .map_err(|e| e.to_string())?;
            for r in rows {
                entries.push(r.map_err(|e| e.to_string())?);
            }
        }

        for (id, media_id) in entries {
            let row = local.get(&id);
            if let Some((lists_json, _, true)) = row {
                if names_changed {
                    let lists = parse_list_names_json(lists_json);
                    let kept: Vec<String> =
                        lists.iter().filter(|n| names.contains(n)).cloned().collect();
                    if kept != lists {
                        let kept_json = serde_json::to_string(&kept).map_err(|e| e.to_string())?;
                        tx.execute(
                            "UPDATE anime_custom_lists SET lists_json = ?1,
                                 hidden_from_status_lists = hidden_from_status_lists AND ?2
                             WHERE anime_id = ?3",
                            params![kept_json, !kept.is_empty(), id],
                        )
                        .map_err(|e| e.to_string())?;
                        changed = true;
                    }
                }
                continue;
            }
            match (memberships.get(&media_id), row) {
                (Some(remote), _) => {
                    let mut lists = remote.lists.clone();
                    sort_by_list_order(&mut lists, names);
                    let lists_json = serde_json::to_string(&lists).map_err(|e| e.to_string())?;
                    let same = row.map_or(false, |(json, hidden, _)| {
                        *json == lists_json && *hidden == remote.hidden_from_status_lists
                    });
                    if !same {
                        tx.execute(
                            "INSERT INTO anime_custom_lists (anime_id, lists_json, hidden_from_status_lists, dirty)
                             VALUES (?1, ?2, ?3, 0)
                             ON CONFLICT(anime_id) DO UPDATE SET lists_json = excluded.lists_json,
                                 hidden_from_status_lists = excluded.hidden_from_status_lists, dirty = 0",
                            params![id, lists_json, remote.hidden_from_status_lists],
                        )
                        .map_err(|e| e.to_string())?;
                        changed = true;
                    }
                }
                (None, Some(_)) => {
                    tx.execute(
                        "DELETE FROM anime_custom_lists WHERE anime_id = ?1",
                        params![id],
                    )
                    .map_err(|e| e.to_string())?;
                    changed = true;
                }
                (None, None) => {}
            }
        }
        tx.commit().map_err(|e| e.to_string())?;
        Ok(changed)
    }

    /// Sets a local-only `custom_folder` (e.g. a new torrent download folder) unless the entry already has one.
    /// Written directly like the scanner's auto-binding: it's not a tracker field, so nothing is pushed.
    pub fn set_custom_folder_if_empty(&self, anime_id: i64, folder: &str) -> Result<bool, String> {
        let conn = self.conn.lock().map_err(|e| e.to_string())?;
        let changed = conn
            .execute(
                "UPDATE anime_entries SET custom_folder = ?1
                 WHERE id = ?2 AND (custom_folder IS NULL OR TRIM(custom_folder) = '')",
                params![folder, anime_id],
            )
            .map_err(|e| e.to_string())?;
        Ok(changed > 0)
    }

    /// The list owner's score format (`POINT_100` until a pull stored one).
    pub fn score_format(&self) -> Result<String, String> {
        let conn = self.reader()?;
        let raw = storage::read_setting(&conn, SCORE_FORMAT_KEY)?;
        Ok(raw
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty())
            .unwrap_or_else(|| DEFAULT_SCORE_FORMAT.to_string()))
    }

    /// Store the owner's score format; true when it changed.
    pub fn set_score_format(&self, format: &str) -> Result<bool, String> {
        if self.score_format()? == format {
            return Ok(false);
        }
        let conn = self.conn.lock().map_err(|e| e.to_string())?;
        storage::write_setting(&conn, SCORE_FORMAT_KEY, format)?;
        Ok(true)
    }

    /// AniList ids the user hid from the Seasons view (unreadable JSON reads as none).
    pub fn not_interested_ids(&self) -> Result<Vec<i64>, String> {
        let conn = self.reader()?;
        read_not_interested(&conn)
    }

    /// Hides these ids from the Seasons view, or brings them back. Local only, never pushed.
    pub fn set_not_interested(&self, ids: &[i64], hidden: bool) -> Result<(), String> {
        let mut conn = self.conn.lock().map_err(|e| e.to_string())?;
        let tx = conn.transaction().map_err(|e| e.to_string())?;
        let mut stored = read_not_interested(&tx)?;
        stored.retain(|id| !ids.contains(id));
        if hidden {
            stored.extend_from_slice(ids);
            stored.sort_unstable();
            stored.dedup();
        }
        let json = serde_json::to_string(&stored).map_err(|e| e.to_string())?;
        storage::write_setting(&tx, settings::SEASONS_NOT_INTERESTED_KEY, &json)?;
        tx.commit().map_err(|e| e.to_string())
    }

    /// Preferred release per anime (`anime id → release key`); unreadable JSON reads as none.
    pub fn release_preferences(&self) -> Result<HashMap<i64, String>, String> {
        let conn = self.reader()?;
        read_release_preferences(&conn)
    }

    /// Sets the anime's preferred release, or clears it (`None`). Local only, never pushed.
    pub fn set_release_preference(&self, anime_id: i64, release: Option<&str>) -> Result<(), String> {
        let mut conn = self.conn.lock().map_err(|e| e.to_string())?;
        let tx = conn.transaction().map_err(|e| e.to_string())?;
        let mut stored = read_release_preferences(&tx)?;
        match release {
            Some(key) => {
                stored.insert(anime_id, key.to_string());
            }
            None => {
                stored.remove(&anime_id);
            }
        }
        let json = serde_json::to_string(&stored).map_err(|e| e.to_string())?;
        storage::write_setting(&tx, settings::RELEASE_PREFERENCES_KEY, &json)?;
        tx.commit().map_err(|e| e.to_string())
    }

    /// Recompute `normalized_titles_json` of every entry and the keys of the user's title links with the
    /// current `normalize_anime_title` (after a change to the normalization). Returns the rows changed.
    pub fn rebuild_normalized_titles(&self) -> Result<usize, String> {
        let mut conn = self.conn.lock().map_err(|e| e.to_string())?;
        let tx = conn.transaction().map_err(|e| e.to_string())?;
        let mut changed = 0usize;
        {
            let rows: Vec<(i64, String, Option<String>, Option<String>, String, String)> = {
                let mut stmt = tx
                    .prepare(
                        "SELECT id, title_romaji, title_english, title_native, synonyms_json, normalized_titles_json
                         FROM anime_entries",
                    )
                    .map_err(|e| e.to_string())?;
                let rows = stmt
                    .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?)))
                    .map_err(|e| e.to_string())?;
                rows.flatten().collect()
            };
            for (id, romaji, english, native, syns_json, stored) in rows {
                let syns: Vec<String> = serde_json::from_str(&syns_json).unwrap_or_default();
                let norms = Self::build_normalized_titles(&romaji, english.as_deref(), native.as_deref(), &syns);
                let json = serde_json::to_string(&norms).unwrap_or_else(|_| "[]".into());
                if json != stored {
                    tx.execute(
                        "UPDATE anime_entries SET normalized_titles_json = ?1 WHERE id = ?2",
                        params![json, id],
                    )
                    .map_err(|e| e.to_string())?;
                    changed += 1;
                }
            }

            let aliases: Vec<(String, i64)> = {
                let mut stmt = tx
                    .prepare("SELECT normalized_alias, anime_id FROM title_aliases")
                    .map_err(|e| e.to_string())?;
                let rows = stmt
                    .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
                    .map_err(|e| e.to_string())?;
                rows.flatten().collect()
            };
            for (alias, anime_id) in aliases {
                let norm = normalize_anime_title(&alias);
                if norm != alias && !norm.is_empty() {
                    tx.execute("DELETE FROM title_aliases WHERE normalized_alias = ?1", params![alias])
                        .map_err(|e| e.to_string())?;
                    tx.execute(
                        "INSERT OR REPLACE INTO title_aliases (normalized_alias, anime_id) VALUES (?1, ?2)",
                        params![norm, anime_id],
                    )
                    .map_err(|e| e.to_string())?;
                    changed += 1;
                }
            }
        }
        tx.commit().map_err(|e| e.to_string())?;
        Ok(changed)
    }

    /// Build a fresh (uncached) in-memory AnimeMatcherIndex in a single SQL pass.
    /// Prefer [`Database::matcher_index`], which reuses the cached index while nothing changed.
    pub fn build_matcher_index(&self) -> Result<AnimeMatcherIndex, String> {
        self.build_matcher_index_snapshot().map(|(_, index)| index)
    }

    /// Build the index from a consistent snapshot and return it with the generation that snapshot reflects.
    fn build_matcher_index_snapshot(&self) -> Result<(u64, AnimeMatcherIndex), String> {
        let start = std::time::Instant::now();
        let (generation, index) = match &self.read_conn {
            None => {
                let conn = self.conn.lock().map_err(|e| e.to_string())?;
                let generation = self.matcher_generation();
                (generation, build_matcher_index_from(&conn)?)
            }
            Some(read_conn) => {
                let reader = read_conn.lock().map_err(|e| e.to_string())?;
                let tx = reader.unchecked_transaction().map_err(|e| e.to_string())?;
                let generation = {
                    // Pin the read snapshot while no write transaction is in flight. The update hook bumps the
                    // generation *before* commit, so a snapshot taken mid-transaction could otherwise be cached
                    // under the post-write generation while still missing the write.
                    let _writer = self.conn.lock().map_err(|e| e.to_string())?;
                    let generation = self.matcher_generation();
                    tx.query_row("SELECT COUNT(*) FROM title_aliases", [], |r| r.get::<_, i64>(0))
                        .map_err(|e| e.to_string())?;
                    generation
                };
                let index = build_matcher_index_from(&tx)?;
                drop(tx); // read-only transaction: rollback is a no-op
                (generation, index)
            }
        };
        log::info!(
            target: "matcher",
            "built index: {} titles, {} norms in {}ms",
            index.by_id.len(),
            index.norms_by_season.values().map(Vec::len).sum::<usize>(),
            start.elapsed().as_millis()
        );
        Ok((generation, index))
    }

    /// Save a title relation / alias for an anime entry so that subsequent episodes with this title
    /// automatically match this entry. Updates `title_aliases`, the anime's `synonyms` and its custom aliases.
    pub fn link_alias_to_anime(
        &self,
        anime_id: i64,
        alias_title: &str,
    ) -> Result<AnimeEntry, String> {
        let trimmed = alias_title.trim();
        if trimmed.is_empty() {
            return Err("Alias title cannot be empty".into());
        }
        let norm_alias = normalize_anime_title(trimmed);

        {
            let conn = self.conn.lock().map_err(|e| e.to_string())?;
            if !norm_alias.is_empty() {
                conn.execute(
                    "INSERT OR REPLACE INTO title_aliases (normalized_alias, anime_id) VALUES (?1, ?2)",
                    params![norm_alias, anime_id],
                )
                .map_err(|e| e.to_string())?;
            }

            let (romaji, english, native, syns_json, custom_json): (
                String,
                Option<String>,
                Option<String>,
                String,
                Option<String>,
            ) = conn
                .query_row(
                    "SELECT title_romaji, title_english, title_native, synonyms_json, custom_synonyms_json
                     FROM anime_entries WHERE id = ?1",
                    params![anime_id],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
                )
                .map_err(|e| format!("Anime entry not found: {}", e))?;

            let mut syns: Vec<String> = serde_json::from_str(&syns_json).unwrap_or_default();
            let already_exists = romaji.eq_ignore_ascii_case(trimmed)
                || english
                    .as_deref()
                    .map_or(false, |e| e.eq_ignore_ascii_case(trimmed))
                || syns.iter().any(|s| s.eq_ignore_ascii_case(trimmed));

            if !already_exists {
                syns.push(trimmed.to_string());
                let new_syns_json =
                    serde_json::to_string(&syns).unwrap_or_else(|_| "[]".into());
                let norms = Self::build_normalized_titles(
                    &romaji,
                    english.as_deref(),
                    native.as_deref(),
                    &syns,
                );
                let new_norms_json =
                    serde_json::to_string(&norms).unwrap_or_else(|_| "[]".into());
                conn.execute(
                    "UPDATE anime_entries SET synonyms_json = ?1, normalized_titles_json = ?2 WHERE id = ?3",
                    params![new_syns_json, new_norms_json, anime_id],
                )
                .map_err(|e| e.to_string())?;
                // A legacy row (NULL) keeps NULL: the next pull's backfill picks the alias up with the rest.
                if let Some(custom_json) = custom_json {
                    let mut custom: Vec<String> = serde_json::from_str(&custom_json).unwrap_or_default();
                    custom.push(trimmed.to_string());
                    conn.execute(
                        "UPDATE anime_entries SET custom_synonyms_json = ?1 WHERE id = ?2",
                        params![
                            serde_json::to_string(&custom).unwrap_or_else(|_| "[]".into()),
                            anime_id
                        ],
                    )
                    .map_err(|e| e.to_string())?;
                }
            }
        }

        let _ = self.rematch_all_local_episodes();
        self.get_anime_entry_by_id(anime_id)
    }

    /// Match a single normalized title or file path to an AnimeEntry in the database.
    pub fn match_title_to_anime(
        &self,
        normalized_title: &str,
        file_path: Option<&str>,
    ) -> Option<(i64, String, String, u32, Option<u32>)> {
        let index = self.matcher_index().ok()?;
        let parsed = AnitomyElements {
            anime_title: normalized_title.to_string(),
            normalized_title: normalized_title.to_string(),
            ..Default::default()
        };
        index.match_episode(&parsed, file_path).map(EpisodeMatch::into_title_match)
    }

    /// Match a parsed `AnitomyElements` to an AnimeEntry in the database, applying episode bounds validation
    /// and `erengy/anime-relations` redirections when needed.
    pub fn match_episode_to_anime(
        &self,
        parsed: &mut AnitomyElements,
        file_path: Option<&str>,
    ) -> Option<(i64, String, String, u32, Option<u32>)> {
        let index = self.matcher_index().ok()?;
        let matched = index.match_episode(parsed, file_path)?;
        // `parsed` now carries the episode of the matched entry (a relation may have moved it)
        parsed.episode_number = matched.episode;
        parsed.episode_number_alt = matched.episode_alt;
        Some(matched.into_title_match())
    }

    /// Match what a media player is playing. A file the library already indexed is taken from its row, so
    /// Now Playing and the Library never disagree; anything else is matched like a scanned file.
    pub fn match_playback(
        &self,
        parsed: &mut AnitomyElements,
        media_path: Option<&str>,
    ) -> Option<TitleMatch> {
        if let Some(path) = media_path {
            let indexed = self.reader().ok().and_then(|conn| {
                conn.query_row(
                    "SELECT matched_anime_id, episode_number FROM local_episodes
                     WHERE file_path = ?1 COLLATE NOCASE AND matched_anime_id IS NOT NULL",
                    params![path],
                    |r| Ok((r.get::<_, i64>(0)?, r.get::<_, Option<u32>>(1)?)),
                )
                .optional()
                .ok()
                .flatten()
            });
            if let Some((anime_id, episode)) = indexed {
                if let Some(found) = self.matcher_index().ok()?.title_match_for(anime_id) {
                    parsed.episode_number = episode;
                    return Some(found);
                }
            }
        }
        self.match_episode_to_anime(parsed, media_path)
    }

    /// Whether `path` is an indexed file or inside an enabled library folder.
    fn path_in_library(conn: &Connection, path: &str) -> bool {
        let indexed = conn
            .query_row(
                "SELECT 1 FROM local_episodes WHERE file_path = ?1 COLLATE NOCASE LIMIT 1",
                params![path],
                |_| Ok(()),
            )
            .optional()
            .ok()
            .flatten()
            .is_some();
        if indexed {
            return true;
        }
        let file_key = normalize_dir_key(path);
        conn.prepare("SELECT path FROM library_folders WHERE enabled = 1")
            .and_then(|mut stmt| stmt.query_map([], |r| r.get::<_, String>(0))?.collect::<Result<Vec<_>, _>>())
            .unwrap_or_default()
            .iter()
            .any(|folder| key_within(&file_key, &normalize_dir_key(folder)))
    }

    /// A played file's path as the library knows it. Windows reports a player's open file on a share by its
    /// network address (`\\server\share\…`), while the library has it under the drive letter mapped to that
    /// share (`Z:\…`): the first drive form that is indexed or inside a library folder, else `path`.
    pub fn library_path_form(&self, path: &str) -> String {
        self.pick_library_form(path, crate::library::scanner::mapped_drive_forms(path))
    }

    fn pick_library_form(&self, path: &str, forms: Vec<String>) -> String {
        if forms.is_empty() {
            return path.to_string();
        }
        let Ok(conn) = self.reader() else {
            return path.to_string();
        };
        if Self::path_in_library(&conn, path) {
            return path.to_string();
        }
        forms
            .into_iter()
            .find(|form| Self::path_in_library(&conn, form))
            .unwrap_or_else(|| path.to_string())
    }

    /// Whether what a player is playing belongs to the library (`recognition_library_only`). With a path
    /// (in its [`Self::library_path_form`]): an indexed file, or a file under an enabled library folder (not
    /// indexed yet). With only a title: an indexed file's name, with or without its extension.
    pub fn is_library_media(&self, media_path: Option<&str>, file_name: &str) -> bool {
        let Ok(conn) = self.reader() else {
            return false;
        };
        match media_path {
            Some(path) => Self::path_in_library(&conn, path),
            None => {
                let name = file_name.trim();
                !name.is_empty()
                    && conn
                        .query_row(
                            "SELECT 1 FROM local_episodes
                             WHERE file_name = ?1 COLLATE NOCASE
                                OR substr(file_name, 1, length(?1) + 1) = ?1 || '.' COLLATE NOCASE
                             LIMIT 1",
                            params![name],
                            |_| Ok(()),
                        )
                        .optional()
                        .ok()
                        .flatten()
                        .is_some()
            }
        }
    }

    pub fn record_watch_history(
        &self,
        anime_id: Option<i64>,
        anime_title: &str,
        episode_number: u32,
        player_name: &str,
        file_name: &str,
        scrobbled: bool,
    ) -> Result<i64, String> {
        let conn = self.conn.lock().map_err(|e| e.to_string())?;
        let now = chrono::Utc::now().timestamp();
        conn.execute(
            "INSERT INTO watch_history (anime_id, anime_title, episode_number, player_name, file_name, scrobbled_to_tracker, timestamp_unix)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                anime_id,
                anime_title,
                episode_number,
                player_name,
                file_name,
                scrobbled as i32,
                now
            ],
        )
        .map_err(|e| e.to_string())?;
        Ok(conn.last_insert_rowid())
    }

    pub fn mark_watch_history_scrobbled(&self, history_id: i64) -> Result<(), String> {
        let conn = self.conn.lock().map_err(|e| e.to_string())?;
        conn.execute(
            "UPDATE watch_history SET scrobbled_to_tracker = 1 WHERE id = ?1",
            params![history_id],
        )
        .map_err(|e| e.to_string())?;
        Ok(())
    }

    /// Log manual progress changes for each `(anime_id, title, from, to)`, in one transaction:
    /// an increase logs one row per newly watched episode (`from + 1 ..= to`); a decrease logs one
    /// correction row (`episode_number = to`, `progress_from = from`). Rows use [`MANUAL_HISTORY_PLAYER`].
    pub fn record_manual_progress(&self, changes: &[(i64, String, u32, u32)]) -> Result<(), String> {
        if changes.iter().all(|(_, _, from, to)| to == from) {
            return Ok(());
        }
        let mut conn = self.conn.lock().map_err(|e| e.to_string())?;
        let tx = conn.transaction().map_err(|e| e.to_string())?;
        let now = chrono::Utc::now().timestamp();
        {
            let mut stmt = tx
                .prepare_cached(
                    "INSERT INTO watch_history (anime_id, anime_title, episode_number, player_name, file_name, scrobbled_to_tracker, timestamp_unix, progress_from)
                     VALUES (?1, ?2, ?3, ?4, '', 0, ?5, ?6)",
                )
                .map_err(|e| e.to_string())?;
            for (anime_id, title, from, to) in changes {
                if to < from {
                    stmt.execute(params![anime_id, title, to, MANUAL_HISTORY_PLAYER, now, from])
                        .map_err(|e| e.to_string())?;
                    continue;
                }
                for ep in (*from + 1)..=*to {
                    stmt.execute(params![anime_id, title, ep, MANUAL_HISTORY_PLAYER, now, None::<u32>])
                        .map_err(|e| e.to_string())?;
                }
            }
        }
        tx.commit().map_err(|e| e.to_string())
    }

    /// Episodes logged in `[since, until)` and the minutes they add up to (episode `duration`, 24 if unknown).
    /// Correction rows are not episodes and are skipped.
    pub fn watch_history_totals(&self, since: i64, until: i64) -> Result<(u32, u32), String> {
        let conn = self.reader()?;
        conn.query_row(
            "SELECT COUNT(*), COALESCE(SUM(COALESCE(a.duration, 24)), 0)
             FROM watch_history h LEFT JOIN anime_entries a ON a.id = h.anime_id
             WHERE h.timestamp_unix >= ?1 AND h.timestamp_unix < ?2 AND h.progress_from IS NULL",
            params![since, until],
            |r| Ok((r.get::<_, i64>(0)? as u32, r.get::<_, i64>(1)? as u32)),
        )
        .map_err(|e| e.to_string())
    }

    /// Everything the Stats tab shows except drive usage (`list_drive_summaries`). One reader snapshot;
    /// `watch_events` are the watched-episode rows logged at or after `events_since` (corrections excluded).
    /// `include_anilist` adds imported AniList episodes that have no local row (player "AniList").
    /// `skip_op_ed` (`AppSettings.skip_op_ed`) shortens the planning / remaining minutes only.
    pub fn list_stats(&self, events_since: i64, include_anilist: bool, skip_op_ed: bool) -> Result<ListStats, String> {
        let conn = self.reader()?;
        let mut stats = ListStats::default();

        let mut stmt = conn
            .prepare(
                "SELECT user_status, user_progress, user_repeats, user_score, episodes, duration
                 FROM anime_entries",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, u32>(1)?,
                    r.get::<_, u32>(2)?,
                    r.get::<_, f64>(3)?,
                    r.get::<_, Option<u32>>(4)?,
                    r.get::<_, Option<u32>>(5)?,
                ))
            })
            .map_err(|e| e.to_string())?;
        let mut score_sum = 0.0;
        for row in rows {
            let (status, progress, repeats, score, episodes, duration) = row.map_err(|e| e.to_string())?;
            let minutes_per_ep = duration.filter(|&d| d > 0).unwrap_or(24) as u64;
            let remaining_per_ep = remaining_minutes_per_episode(duration, skip_op_ed);
            let total = episodes.filter(|&e| e > 0);
            let watched = progress as u64 + repeats as u64 * total.unwrap_or(progress) as u64;
            stats.total_entries += 1;
            *stats.status_counts.entry(status.clone()).or_default() += 1;
            stats.episodes_watched += watched;
            stats.minutes_watched += watched * minutes_per_ep;
            if score > 0.0 {
                stats.scored_count += 1;
                score_sum += score;
            }
            match status.as_str() {
                "PLANNING" => {
                    let eps = total.unwrap_or(0).saturating_sub(progress) as u64;
                    stats.planning_episodes += eps;
                    stats.planning_minutes += eps * remaining_per_ep;
                }
                "CURRENT" | "REPEATING" => {
                    if let Some(t) = total {
                        let eps = t.saturating_sub(progress) as u64;
                        stats.watching_remaining_episodes += eps;
                        stats.watching_remaining_minutes += eps * remaining_per_ep;
                    }
                }
                _ => {}
            }
        }
        if stats.scored_count > 0 {
            stats.mean_score = Some(score_sum / stats.scored_count as f64);
        }

        let mut stmt = conn
            .prepare(
                "SELECT a.id, COUNT(DISTINCT l.episode_number), MIN(l.episode_number), a.user_progress
                 FROM local_episodes l JOIN anime_entries a ON a.id = l.matched_anime_id
                 WHERE l.episode_number IS NOT NULL AND l.episode_number > a.user_progress
                   AND a.user_status != 'DROPPED'
                 GROUP BY a.id
                 ORDER BY (MIN(l.episode_number) = a.user_progress + 1) DESC, a.updated_at DESC",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], |r| {
                let progress: u32 = r.get(3)?;
                let first: u32 = r.get(2)?;
                Ok(ReadyToWatch {
                    anime_id: r.get(0)?,
                    unwatched_on_disk: r.get(1)?,
                    next_episode_on_disk: first == progress + 1,
                })
            })
            .map_err(|e| e.to_string())?;
        stats.ready_to_watch = rows.flatten().collect();

        let (count, first): (u32, Option<i64>) = conn
            .query_row(
                "SELECT COUNT(*), MIN(timestamp_unix) FROM watch_history WHERE progress_from IS NULL",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .map_err(|e| e.to_string())?;
        stats.logged_episodes = count;
        stats.first_logged_at = first;
        if include_anilist {
            let (remote_count, remote_first) = activity::anilist_only_totals(&conn)?;
            stats.logged_episodes += remote_count;
            stats.first_logged_at = match (first, remote_first) {
                (Some(a), Some(b)) => Some(a.min(b)),
                (a, b) => a.or(b),
            };
        }

        let mut stmt = conn
            .prepare(
                "SELECT h.timestamp_unix, COALESCE(a.duration, 24), h.player_name
                 FROM watch_history h LEFT JOIN anime_entries a ON a.id = h.anime_id
                 WHERE h.progress_from IS NULL AND h.timestamp_unix >= ?1
                 ORDER BY h.timestamp_unix",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map(params![events_since], |r| {
                Ok(WatchEvent {
                    t: r.get(0)?,
                    minutes: r.get(1)?,
                    player: r.get(2)?,
                })
            })
            .map_err(|e| e.to_string())?;
        stats.watch_events = rows.flatten().collect();
        if include_anilist {
            stats
                .watch_events
                .extend(activity::anilist_only_watch_events(&conn, events_since)?);
            stats.watch_events.sort_by_key(|e| e.t);
        }
        Ok(stats)
    }

    pub fn list_watch_history(&self, limit: u32, offset: u32) -> Result<Vec<WatchHistoryEntry>, String> {
        let conn = self.reader()?;
        let mut stmt = conn
            .prepare(
                "SELECT id, anime_id, anime_title, episode_number, player_name, file_name, scrobbled_to_tracker, timestamp_unix,
                        progress_from
                 FROM watch_history ORDER BY timestamp_unix DESC, id DESC LIMIT ?1 OFFSET ?2",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map(params![limit, offset], |r| {
                Ok(WatchHistoryEntry {
                    id: r.get(0)?,
                    anime_id: r.get(1)?,
                    anime_title: r.get(2)?,
                    episode_number: r.get(3)?,
                    player_name: r.get(4)?,
                    file_name: r.get(5)?,
                    scrobbled_to_tracker: r.get::<_, i32>(6)? != 0,
                    timestamp_unix: r.get(7)?,
                    progress_from: r.get(8)?,
                })
            })
            .map_err(|e| e.to_string())?;
        Ok(rows.flatten().collect())
    }
}

/// Minimal entry for tests (status PLANNING, no progress, 12 episodes).
#[cfg(test)]
pub(crate) fn test_entry(id: i64, title: &str) -> AnimeEntry {
    AnimeEntry {
        id,
        anilist_id: Some(id),
        mal_id: None,
        title_romaji: title.to_string(),
        title_english: None,
        title_native: None,
        synonyms: vec![],
        format: "TV".into(),
        airing_status: "FINISHED".into(),
        episodes: Some(12),
        duration: Some(24),
        season: None,
        season_year: None,
        average_score: None,
        cover_image: String::new(),
        banner_image: None,
        cover_color: None,
        synopsis: String::new(),
        genres: vec![],
        studios: vec![],
        next_airing_episode: None,
        next_airing_at: None,
        trailer_url: None,
        site_url: None,
        source_material: None,
        user_status: "PLANNING".into(),
        user_progress: 0,
        user_score: 0.0,
        user_repeats: 0,
        user_notes: String::new(),
        user_started_at: None,
        user_completed_at: None,
        custom_folder: None,
        updated_at: 0,
        local_episode_count: 0,
        available_episodes: vec![],
        offline_episodes: vec![],
        sync_pending: false,
        remote_entry_id: None,
        custom_synonyms: vec![],
        start_date: None,
        end_date: None,
    }
}

/// Realistic library used by matcher / scanner / relations tests (formerly the demo seed).
#[cfg(test)]
pub(crate) fn test_fixture_entries() -> Vec<AnimeEntry> {
    let now = chrono::Utc::now().timestamp();
    let kusuriya_s3 = AnimeEntry {
        id: 195516,
        anilist_id: Some(195516),
        mal_id: Some(61987),
        title_romaji: "Kusuriya no Hitorigoto 3rd Season".into(),
        title_english: Some("The Apothecary Diaries Season 3".into()),
        title_native: Some("薬屋のひとりごと 第3期".into()),
        synonyms: vec!["Apothecary Diaries S3".into(), "Kusuriya S3".into()],
        format: "TV".into(),
        airing_status: "RELEASING".into(),
        episodes: Some(12),
        duration: Some(24),
        season: Some("FALL".into()),
        season_year: Some(2026),
        average_score: Some(90),
        cover_image: "https://s4.anilist.co/file/anilistcdn/media/anime/cover/large/bx161645-7I8C2721A1sV.jpg".into(),
        banner_image: Some("https://s4.anilist.co/file/anilistcdn/media/anime/banner/161645-5A2V3gA8G4zZ.jpg".into()),
        cover_color: Some("#059669".into()),
        synopsis: "Third season of Kusuriya no Hitorigoto.".into(),
        genres: vec!["Drama".into(), "Mystery".into()],
        studios: vec!["OLM".into(), "TOHO animation STUDIO".into()],
        next_airing_episode: Some(4),
        next_airing_at: Some(now + 86400 * 3),
        trailer_url: None,
        site_url: Some("https://anilist.co/anime/195516".into()),
        source_material: Some("LIGHT_NOVEL".into()),
        user_status: "CURRENT".into(),
        user_progress: 2,
        user_score: 0.0,
        user_repeats: 0,
        user_notes: "".into(),
        user_started_at: Some("2026-10-04".into()),
        user_completed_at: None,
        custom_folder: None,
        updated_at: now - 100000,
        local_episode_count: 0,
        available_episodes: vec![],
        offline_episodes: vec![],
        sync_pending: false,
        remote_entry_id: None,
        custom_synonyms: vec![],
        start_date: None,
        end_date: None,
    };
    let starter_entries = vec![
        AnimeEntry {
            id: 154587,
            anilist_id: Some(154587),
            mal_id: Some(52991),
            title_romaji: "Sousou no Frieren".into(),
            title_english: Some("Frieren: Beyond Journey's End".into()),
            title_native: Some("葬送のフリーレン".into()),
            synonyms: vec!["Frieren".into(), "Sousou no Frieren".into()],
            format: "TV".into(),
            airing_status: "FINISHED".into(),
            episodes: Some(28),
            duration: Some(24),
            season: Some("FALL".into()),
            season_year: Some(2023),
            average_score: Some(93),
            cover_image: "https://s4.anilist.co/file/anilistcdn/media/anime/cover/large/bx154587-gHSraOSa0nBG.jpg".into(),
            banner_image: Some("https://s4.anilist.co/file/anilistcdn/media/anime/banner/154587-ivXNJ23SM1xB.jpg".into()),
            cover_color: Some("#a3e635".into()),
            synopsis: "The adventure is over but life goes on for an elf mage just beginning to learn what living is all about. Elf mage Frieren and her courageous fellow adventurers have defeated the Demon King and brought peace to the land.".into(),
            genres: vec!["Adventure".into(), "Drama".into(), "Fantasy".into()],
            studios: vec!["Madhouse".into()],
            next_airing_episode: None,
            next_airing_at: None,
            trailer_url: Some("https://www.youtube.com/watch?v=ZEkwCGJ3o7M".into()),
            site_url: Some("https://anilist.co/anime/154587".into()),
            source_material: Some("MANGA".into()),
            user_status: "CURRENT".into(),
            user_progress: 24,
            user_score: 95.0,
            user_repeats: 0,
            user_notes: "Masterpiece adaptation by Madhouse. Watching in 1080p FLAC.".into(),
            user_started_at: Some("2023-09-29".into()),
            user_completed_at: None,
            custom_folder: None,
            updated_at: now - 3600,
            local_episode_count: 0,
            available_episodes: vec![],
            offline_episodes: vec![],
        sync_pending: false,
        remote_entry_id: None,
        custom_synonyms: vec![],
        start_date: None,
        end_date: None,
        },
        AnimeEntry {
            id: 171018,
            anilist_id: Some(171018),
            mal_id: Some(57334),
            title_romaji: "Dandadan".into(),
            title_english: Some("DAN DA DAN".into()),
            title_native: Some("ダンダダン".into()),
            synonyms: vec!["Dandadan".into()],
            format: "TV".into(),
            airing_status: "RELEASING".into(),
            episodes: Some(12),
            duration: Some(24),
            season: Some("FALL".into()),
            season_year: Some(2024),
            average_score: Some(87),
            cover_image: "https://s4.anilist.co/file/anilistcdn/media/anime/cover/large/bx171018-2ldCj6QywuOa.jpg".into(),
            banner_image: Some("https://s4.anilist.co/file/anilistcdn/media/anime/banner/171018-s0c272c2aI8v.jpg".into()),
            cover_color: Some("#ef4444".into()),
            synopsis: "Momo Ayase strikes up an unusual friendship with her school's UFO fanatic, whom she nicknames 'Okarun' because he has a name that is not to be said aloud.".into(),
            genres: vec!["Action".into(), "Comedy".into(), "Sci-Fi".into(), "Supernatural".into()],
            studios: vec!["Science SARU".into()],
            next_airing_episode: Some(9),
            next_airing_at: Some(now + 86400 * 2 + 14400),
            trailer_url: Some("https://www.youtube.com/watch?v=0XJxfbN36Uw".into()),
            site_url: Some("https://anilist.co/anime/171018".into()),
            source_material: Some("MANGA".into()),
            user_status: "CURRENT".into(),
            user_progress: 8,
            user_score: 90.0,
            user_repeats: 0,
            user_notes: "Science SARU storyboarding and colors are incredible.".into(),
            user_started_at: Some("2024-10-03".into()),
            user_completed_at: None,
            custom_folder: None,
            updated_at: now - 7200,
            local_episode_count: 0,
            available_episodes: vec![],
            offline_episodes: vec![],
        sync_pending: false,
        remote_entry_id: None,
        custom_synonyms: vec![],
        start_date: None,
        end_date: None,
        },
        AnimeEntry {
            id: 153518,
            anilist_id: Some(153518),
            mal_id: Some(52701),
            title_romaji: "Dungeon Meshi".into(),
            title_english: Some("Delicious in Dungeon".into()),
            title_native: Some("ダンジョン飯".into()),
            synonyms: vec!["Dungeon Meshi".into()],
            format: "TV".into(),
            airing_status: "FINISHED".into(),
            episodes: Some(24),
            duration: Some(24),
            season: Some("WINTER".into()),
            season_year: Some(2024),
            average_score: Some(86),
            cover_image: "https://s4.anilist.co/file/anilistcdn/media/anime/cover/large/bx153518-7FNR7zCx22X5.jpg".into(),
            banner_image: Some("https://s4.anilist.co/file/anilistcdn/media/anime/banner/153518-c362G717B2P7.jpg".into()),
            cover_color: Some("#f59e0b".into()),
            synopsis: "After the Golden Kingdom is sunk underground by an insane magician, its king emerges, promising all of his treasure to any who defeat the magician, before crumbling to dust.".into(),
            genres: vec!["Adventure".into(), "Comedy".into(), "Fantasy".into()],
            studios: vec!["Trigger".into()],
            next_airing_episode: None,
            next_airing_at: None,
            trailer_url: None,
            site_url: Some("https://anilist.co/anime/153518".into()),
            source_material: Some("MANGA".into()),
            user_status: "CURRENT".into(),
            user_progress: 18,
            user_score: 88.0,
            user_repeats: 0,
            user_notes: "Studio Trigger worldbuilding at its finest.".into(),
            user_started_at: Some("2024-01-04".into()),
            user_completed_at: None,
            custom_folder: None,
            updated_at: now - 18000,
            local_episode_count: 0,
            available_episodes: vec![],
            offline_episodes: vec![],
        sync_pending: false,
        remote_entry_id: None,
        custom_synonyms: vec![],
        start_date: None,
        end_date: None,
        },
        AnimeEntry {
            id: 161645,
            anilist_id: Some(161645),
            mal_id: Some(54492),
            title_romaji: "Kusuriya no Hitorigoto".into(),
            title_english: Some("The Apothecary Diaries".into()),
            title_native: Some("薬屋のひとりごと".into()),
            synonyms: vec!["Kusuriya".into(), "Apothecary Diaries".into()],
            format: "TV".into(),
            airing_status: "FINISHED".into(),
            episodes: Some(24),
            duration: Some(24),
            season: Some("FALL".into()),
            season_year: Some(2023),
            average_score: Some(88),
            cover_image: "https://s4.anilist.co/file/anilistcdn/media/anime/cover/large/bx161645-7I8C2721A1sV.jpg".into(),
            banner_image: Some("https://s4.anilist.co/file/anilistcdn/media/anime/banner/161645-5A2V3gA8G4zZ.jpg".into()),
            cover_color: Some("#10b981".into()),
            synopsis: "Maomao lived a peaceful life with her apothecary father. Until one day, she's sold as a lowly servant to the emperor's palace.".into(),
            genres: vec!["Drama".into(), "Mystery".into()],
            studios: vec!["OLM".into(), "TOHO animation STUDIO".into()],
            next_airing_episode: None,
            next_airing_at: None,
            trailer_url: None,
            site_url: Some("https://anilist.co/anime/161645".into()),
            source_material: Some("LIGHT_NOVEL".into()),
            user_status: "COMPLETED".into(),
            user_progress: 24,
            user_score: 92.0,
            user_repeats: 1,
            user_notes: "Maomao is one of the best protagonists in recent memory.".into(),
            user_started_at: Some("2023-10-22".into()),
            user_completed_at: Some("2024-03-24".into()),
            custom_folder: None,
            updated_at: now - 86400,
            local_episode_count: 0,
            available_episodes: vec![],
            offline_episodes: vec![],
        sync_pending: false,
        remote_entry_id: None,
        custom_synonyms: vec![],
        start_date: None,
        end_date: None,
        },
        AnimeEntry {
            id: 130003,
            anilist_id: Some(130003),
            mal_id: Some(47917),
            title_romaji: "Bocchi the Rock!".into(),
            title_english: Some("BOCCHI THE ROCK!".into()),
            title_native: Some("ぼっち・ざ・ろっく！".into()),
            synonyms: vec!["Bocchi the Rock".into(), "BTR".into()],
            format: "TV".into(),
            airing_status: "FINISHED".into(),
            episodes: Some(12),
            duration: Some(24),
            season: Some("FALL".into()),
            season_year: Some(2022),
            average_score: Some(88),
            cover_image: "https://s4.anilist.co/file/anilistcdn/media/anime/cover/large/bx130003-5Y5a3R8nF9vP.jpg".into(),
            banner_image: Some("https://s4.anilist.co/file/anilistcdn/media/anime/banner/130003-8B8f9k3wL2qR.jpg".into()),
            cover_color: Some("#ec4899".into()),
            synopsis: "Hitori Gotoh, a lonely high school girl whose heart lies in her guitar, makes no progress every day until she meets Nijika Ijichi, who is looking for a guitarist for her group 'Kessoku Band'.".into(),
            genres: vec!["Comedy".into(), "Music".into(), "Slice of Life".into()],
            studios: vec!["CloverWorks".into()],
            next_airing_episode: None,
            next_airing_at: None,
            trailer_url: None,
            site_url: Some("https://anilist.co/anime/130003".into()),
            source_material: Some("MANGA".into()),
            user_status: "COMPLETED".into(),
            user_progress: 12,
            user_score: 94.0,
            user_repeats: 2,
            user_notes: "Kessoku Band forever!".into(),
            user_started_at: Some("2022-10-09".into()),
            user_completed_at: Some("2022-12-25".into()),
            custom_folder: None,
            updated_at: now - 172800,
            local_episode_count: 0,
            available_episodes: vec![],
            offline_episodes: vec![],
        sync_pending: false,
        remote_entry_id: None,
        custom_synonyms: vec![],
        start_date: None,
        end_date: None,
        },
        AnimeEntry {
            id: 4224,
            anilist_id: Some(4224),
            mal_id: Some(4224),
            title_romaji: "Toradora!".into(),
            title_english: Some("Toradora!".into()),
            title_native: Some("とらドラ！".into()),
            synonyms: vec!["Toradora".into(), "Tiger x Dragon".into()],
            format: "TV".into(),
            airing_status: "FINISHED".into(),
            episodes: Some(25),
            duration: Some(24),
            season: Some("FALL".into()),
            season_year: Some(2008),
            average_score: Some(80),
            cover_image: "https://s4.anilist.co/file/anilistcdn/media/anime/cover/large/bx4224-3k2b8R7x9L1q.jpg".into(),
            banner_image: None,
            cover_color: Some("#f97316".into()),
            synopsis: "Ryuuji Takasu is a gentle high school student with a love for housework; but in contrast to his kind nature, he has an intimidating face that often gets him labeled as a delinquent. He meets Taiga Aisaka, the 'Palmtop Tiger'.".into(),
            genres: vec!["Comedy".into(), "Drama".into(), "Romance".into(), "Slice of Life".into()],
            studios: vec!["J.C.Staff".into()],
            next_airing_episode: None,
            next_airing_at: None,
            trailer_url: None,
            site_url: Some("https://anilist.co/anime/4224".into()),
            source_material: Some("LIGHT_NOVEL".into()),
            user_status: "COMPLETED".into(),
            user_progress: 25,
            user_score: 90.0,
            user_repeats: 3,
            user_notes: "The namesake of Taiga & Tora!".into(),
            user_started_at: Some("2008-10-02".into()),
            user_completed_at: Some("2009-03-26".into()),
            custom_folder: None,
            updated_at: now - 250000,
            local_episode_count: 0,
            available_episodes: vec![],
            offline_episodes: vec![],
        sync_pending: false,
        remote_entry_id: None,
        custom_synonyms: vec![],
        start_date: None,
        end_date: None,
        },
        AnimeEntry {
            id: 176301,
            anilist_id: Some(176301),
            mal_id: Some(58514),
            title_romaji: "Kusuriya no Hitorigoto 2nd Season".into(),
            title_english: Some("The Apothecary Diaries Season 2".into()),
            title_native: Some("薬屋のひとりごと 第2期".into()),
            synonyms: vec!["Apothecary Diaries S2".into()],
            format: "TV".into(),
            airing_status: "RELEASING".into(),
            episodes: Some(24),
            duration: Some(24),
            season: Some("WINTER".into()),
            season_year: Some(2025),
            average_score: Some(89),
            cover_image: "https://s4.anilist.co/file/anilistcdn/media/anime/cover/large/bx176301-mO8z6P2k1W9q.jpg".into(),
            banner_image: None,
            cover_color: Some("#14b8a6".into()),
            synopsis: "Second season of Kusuriya no Hitorigoto as Maomao and Jinshi uncover deeper conspiracies within the Imperial Court.".into(),
            genres: vec!["Drama".into(), "Mystery".into()],
            studios: vec!["OLM".into(), "TOHO animation STUDIO".into()],
            next_airing_episode: Some(12),
            next_airing_at: Some(now + 86400 * 4 + 7200),
            trailer_url: None,
            site_url: Some("https://anilist.co/anime/176301".into()),
            source_material: Some("LIGHT_NOVEL".into()),
            user_status: "PLANNING".into(),
            user_progress: 0,
            user_score: 0.0,
            user_repeats: 0,
            user_notes: "Queued for seasonal watch.".into(),
            user_started_at: None,
            user_completed_at: None,
            custom_folder: None,
            updated_at: now - 300000,
            local_episode_count: 0,
            available_episodes: vec![],
            offline_episodes: vec![],
        sync_pending: false,
        remote_entry_id: None,
        custom_synonyms: vec![],
        start_date: None,
        end_date: None,
        },
        kusuriya_s3,
    ];
    starter_entries
}

#[cfg(test)]
mod tests {

    #[test]
    fn a_share_path_takes_the_drive_letter_the_library_uses() {
        let tmp_dir = std::env::temp_dir().join("tora_test_library_path_form");
        let _ = std::fs::remove_dir_all(&tmp_dir);
        let media_dir = tmp_dir.join("media");
        std::fs::create_dir_all(&media_dir).unwrap();
        let db = Database::open(&tmp_dir.join("test.db")).unwrap();
        db.add_library_folder(&media_dir.to_string_lossy(), None).unwrap();

        let share = r"\\server\share\Show\Show - 01.mkv";
        let inside = media_dir.join("Show").join("Show - 01.mkv").to_string_lossy().to_string();
        let elsewhere = r"Q:\Show\Show - 01.mkv".to_string();
        assert!(!db.is_library_media(Some(share), "Show - 01.mkv"));
        // The form inside a library folder wins, whatever its order
        let form = db.pick_library_form(share, vec![elsewhere.clone(), inside.clone()]);
        assert_eq!(form, inside);
        assert!(db.is_library_media(Some(&form), "Show - 01.mkv"));
        // No form in the library: the path as it came
        assert_eq!(db.pick_library_form(share, vec![elsewhere]), share);
        assert_eq!(db.pick_library_form(share, vec![]), share);
    }

    use super::*;

    #[test]
    fn an_episode_is_offline_only_when_every_copy_is() {
        let offline: HashMap<i64, i64> = HashMap::from([(1, 0)]);
        // Episode 1 only in folder 1 (offline), episode 2 in folders 1 and 2, episode 3 only in folder 2
        let rows = vec![(2, 1), (1, 1), (2, 2), (3, 2), (1, 1)];
        assert_eq!(episode_availability(rows.clone(), &offline), (vec![1, 2, 3], vec![1]));
        assert_eq!(episode_availability(rows, &HashMap::new()), (vec![1, 2, 3], vec![]));
    }
    use crate::detection::anitomy::{normalize_anime_title, parse_filename};

    fn fixture_db(name: &str) -> (Database, std::path::PathBuf) {
        let tmp_dir = std::env::temp_dir().join(name);
        let _ = std::fs::remove_dir_all(&tmp_dir);
        let db = Database::open(&tmp_dir.join("test.db")).expect("open test db");
        db.upsert_anime_entries_batch(&test_fixture_entries())
            .expect("load fixtures");
        (db, tmp_dir)
    }

    #[test]
    fn test_fuzzy_matching_and_alias_linking() {
        let (db, tmp_dir) = fixture_db("tora_test_db_fuzzy");

        // 1. "[Judas] Kusuriya - S03E03.mkv" matches "Kusuriya no Hitorigoto 3rd Season"
        let mut parsed_s3 = parse_filename("[Judas] Kusuriya - S03E03.mkv");
        let m_s3 = db
            .match_episode_to_anime(&mut parsed_s3, None)
            .expect("should match Kusuriya S3");
        assert_eq!(m_s3.0, 195516);
        assert_eq!(m_s3.1, "Kusuriya no Hitorigoto 3rd Season");
        assert_eq!(parsed_s3.episode_number, Some(3));

        // 2. Direct fuzzy match on abbreviated title with season ("kusuriya 2" -> "Kusuriya no Hitorigoto 2nd Season")
        let m_s2 = db
            .match_title_to_anime("kusuriya 2", None)
            .expect("fuzzy match kusuriya 2");
        assert_eq!(m_s2.0, 176301);
        assert_eq!(m_s2.1, "Kusuriya no Hitorigoto 2nd Season");

        // 3. Season 2 of Bocchi the Rock! does not falsely match Season 1
        let mut bocchi_s2 = parse_filename(
            "[EMBER] Bocchi the Rock! - S02E12 [1080p] [HEVC WEBRip 10bit] [Dual-Audio].mkv",
        );
        assert!(db.match_episode_to_anime(&mut bocchi_s2, None).is_none());

        // 4. Linking an unmatched alias saves the relation for subsequent episodes
        let mut custom_ep1 = parse_filename("[SomeGroup] MyCustomFrierenAlias - 05 [1080p].mkv");
        assert!(db.match_episode_to_anime(&mut custom_ep1, None).is_none());

        let updated_entry = db
            .link_alias_to_anime(154587, &custom_ep1.anime_title)
            .expect("link alias");
        assert!(updated_entry
            .synonyms
            .iter()
            .any(|s| s == "MyCustomFrierenAlias"));

        let mut custom_ep2 = parse_filename("[SomeGroup] MyCustomFrierenAlias - 06 [1080p].mkv");
        let matched_ep2 = db
            .match_episode_to_anime(&mut custom_ep2, None)
            .expect("subsequent episode should match after linking");
        assert_eq!(matched_ep2.0, 154587);
        assert_eq!(matched_ep2.1, "Sousou no Frieren");

        drop(db);
        let _ = std::fs::remove_dir_all(&tmp_dir);
    }

    #[test]
    fn test_write_resolved_states_and_delete() {
        let db = Database::open_in_memory().expect("db");
        db.upsert_anime_entries_batch(&[test_entry(1, "Alpha"), test_entry(2, "Beta")])
            .unwrap();

        let state = ResolvedState {
            user_status: "CURRENT".into(),
            user_progress: 2,
            user_score: 88.0,
            user_repeats: 0,
            user_notes: "notes".into(),
            user_started_at: Some("2026-01-15".into()),
            user_completed_at: None,
            custom_folder: None,
            synonyms: None,
        };
        let needs = db
            .write_resolved_states(&[(1, state.clone()), (2, state.clone())], true)
            .unwrap();
        assert!(!needs);
        let a = db.get_anime_entry_by_id(1).unwrap();
        assert_eq!(a.user_status, "CURRENT");
        assert_eq!(a.user_progress, 2);
        assert_eq!(a.user_started_at.as_deref(), Some("2026-01-15"));
        assert!(a.sync_pending);

        // A non-pending write never clears an existing pending flag
        let mut cleared = state.clone();
        cleared.user_started_at = Some(String::new());
        cleared.custom_folder = Some("D:/Anime/Alpha".into());
        assert!(db.write_resolved_states(&[(1, cleared)], false).unwrap());
        let a = db.get_anime_entry_by_id(1).unwrap();
        assert!(a.sync_pending);
        assert_eq!(a.user_started_at, None);
        assert_eq!(a.custom_folder.as_deref(), Some("D:/Anime/Alpha"));

        assert_eq!(db.count_pending().unwrap(), 2);
        assert_eq!(db.list_pending_sync_ids().unwrap().len(), 2);

        db.batch_delete_anime_entries(&[1, 2]).expect("batch delete");
        assert!(db.get_anime_entry_by_id(1).is_err());
        assert!(db.get_anime_entry_by_id(2).is_err());
        assert_eq!(db.count_pending_deletions().unwrap(), 0);
    }

    fn insert_matched_episode(db: &Database, anime_id: i64, file: &str) {
        let conn = db.conn.lock().unwrap();
        conn.execute(
            "INSERT OR IGNORE INTO library_folders (id, path, label, drive_root) VALUES (1, 'C:/lib', 'lib', 'C:')",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO local_episodes (folder_id, file_path, file_name, drive_root, parsed_title, normalized_title, episode_number, matched_anime_id)
             VALUES (1, ?1, ?1, 'C:', 'x', 'x', 1, ?2)",
            params![file, anime_id],
        )
        .unwrap();
    }

    fn matched_id_of(db: &Database, file: &str) -> Option<i64> {
        let conn = db.conn.lock().unwrap();
        conn.query_row(
            "SELECT matched_anime_id FROM local_episodes WHERE file_path = ?1",
            params![file],
            |r| r.get(0),
        )
        .unwrap()
    }

    fn alias_count(db: &Database, anime_id: i64) -> i64 {
        let conn = db.conn.lock().unwrap();
        conn.query_row(
            "SELECT COUNT(*) FROM title_aliases WHERE anime_id = ?1",
            params![anime_id],
            |r| r.get(0),
        )
        .unwrap()
    }

    #[test]
    fn test_set_custom_folder_if_empty() {
        let db = Database::open_in_memory().expect("db");
        db.upsert_anime_entry(&test_entry(7, "Show")).unwrap();
        assert!(db.set_custom_folder_if_empty(7, "D:/Anime/Show").unwrap());
        assert!(!db.set_custom_folder_if_empty(7, "D:/Other").unwrap());
        assert_eq!(db.get_anime_entry_by_id(7).unwrap().custom_folder.as_deref(), Some("D:/Anime/Show"));
    }

    #[test]
    fn library_media_by_path_folder_or_file_name() {
        let db = Database::open_in_memory().expect("db");
        {
            let conn = db.conn.lock().unwrap();
            conn.execute_batch(
                "INSERT INTO library_folders (id, path, label, drive_root, enabled) VALUES
                    (1, 'D:\\Anime', 'Anime', 'D:\\', 1),
                    (2, 'E:\\Off', 'Off', 'E:\\', 0);
                 INSERT INTO local_episodes (folder_id, file_path, file_name, drive_root, parsed_title, normalized_title)
                    VALUES (1, 'F:\\Moved\\Show - 01.mkv', 'Show - 01.mkv', 'F:\\', 'Show', 'show');",
            )
            .unwrap();
        }
        // Indexed path, any case
        assert!(db.is_library_media(Some("f:\\moved\\show - 01.MKV"), "show - 01.MKV"));
        // Under an enabled library folder, not indexed yet (by whole segments)
        assert!(db.is_library_media(Some("D:/Anime/New/Show - 02.mkv"), "Show - 02.mkv"));
        assert!(!db.is_library_media(Some("D:\\AnimeOther\\x.mkv"), "x.mkv"));
        // A disabled folder or anywhere else
        assert!(!db.is_library_media(Some("E:\\Off\\Show - 03.mkv"), "Show - 03.mkv"));
        assert!(!db.is_library_media(Some("C:\\Videos\\clip.mp4"), "clip.mp4"));
        // Title only: an indexed file's name, with or without its extension
        assert!(db.is_library_media(None, "Show - 01.mkv"));
        assert!(db.is_library_media(None, "show - 01"));
        assert!(!db.is_library_media(None, "Show - 0"));
        assert!(!db.is_library_media(None, "Some YouTube video"));
        assert!(!db.is_library_media(None, "  "));
    }

    #[test]
    fn test_legacy_torrent_rules_migrate_and_drop() {
        let db = Database::open_in_memory().expect("db");
        {
            let conn = db.conn.lock().unwrap();
            conn.execute_batch(
                "CREATE TABLE torrent_rules (
                    id INTEGER PRIMARY KEY AUTOINCREMENT, name TEXT NOT NULL, enabled INTEGER NOT NULL DEFAULT 1,
                    anime_title_filter TEXT NOT NULL DEFAULT '', anime_id INTEGER,
                    release_group TEXT NOT NULL DEFAULT '', resolution TEXT NOT NULL DEFAULT '1080p',
                    exclude_keywords TEXT NOT NULL DEFAULT '', action TEXT NOT NULL DEFAULT 'highlight',
                    only_unwatched INTEGER NOT NULL DEFAULT 1);
                 INSERT INTO torrent_rules (name, release_group, action) VALUES
                    ('SubsPlease 1080p (Watching)', 'SubsPlease', 'highlight'),
                    ('No dubs', '', 'discard');
                 INSERT INTO torrent_rules (name, release_group, action, anime_id) VALUES
                    ('Kusuriya', 'Judas', 'auto_download', 195516);
                 INSERT INTO app_settings (key, value_json) VALUES ('seeded_kusuriya_s3', 'true');",
            )
            .unwrap();
        }
        db.init_schema().unwrap();
        db.migrate_legacy_torrent_rules().unwrap();
        let filters = crate::torrents::config::load_filters(&db).unwrap();
        // The seeded rule was purged before conversion; the others became filters / overrides.
        assert_eq!(filters.len(), 2);
        assert_eq!(filters[0].name, "No dubs");
        assert_eq!(filters[1].anime_ids, vec![195516]);
        let fansubs = crate::torrents::config::load_fansubs(&db).unwrap();
        assert_eq!(fansubs[0].groups, vec!["Judas"]);
        let conn = db.conn.lock().unwrap();
        assert!(!table_exists(&conn, LEGACY_TORRENT_RULES_TABLE).unwrap());
    }

    #[test]
    fn test_migrations_purge_the_seed_only() {
        let db = Database::open_in_memory().expect("db");
        db.upsert_anime_entries_batch(&[
            test_entry(154587, "Sousou no Frieren"),
            test_entry(5114, "Fullmetal Alchemist: Brotherhood"),
        ])
        .unwrap();
        {
            let conn = db.conn.lock().unwrap();
            conn.execute(
                "INSERT INTO anime_entries (id, anilist_id, title_romaji) VALUES (900001, NULL, 'Local Only')",
                [],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO title_aliases (normalized_alias, anime_id) VALUES ('local only', 900001)",
                [],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO title_aliases (normalized_alias, anime_id) VALUES ('frieren alias', 154587)",
                [],
            )
            .unwrap();
        }
        insert_matched_episode(&db, 900001, "C:/lib/local.mkv");
        insert_matched_episode(&db, 154587, "C:/lib/frieren.mkv");

        // No seed marker: nothing is purged (an entry without an AniList id is another tracker's anime)
        db.init_schema().unwrap();
        assert!(db.get_anime_entry_by_id(900001).is_ok());
        assert_eq!(alias_count(&db, 900001), 1);
        assert_eq!(matched_id_of(&db, "C:/lib/local.mkv"), Some(900001));
        assert!(db.get_anime_entry_by_id(154587).is_ok());
        assert_eq!(matched_id_of(&db, "C:/lib/frieren.mkv"), Some(154587));

        // With the marker: seeded anime are purged, the marker is removed
        {
            let conn = db.conn.lock().unwrap();
            conn.execute(
                "INSERT INTO app_settings (key, value_json) VALUES ('seeded_kusuriya_s3', 'true')",
                [],
            )
            .unwrap();
        }
        db.init_schema().unwrap();
        assert!(db.get_anime_entry_by_id(154587).is_err());
        assert_eq!(alias_count(&db, 154587), 0);
        assert_eq!(matched_id_of(&db, "C:/lib/frieren.mkv"), None);
        assert!(db.get_anime_entry_by_id(5114).is_ok());
        {
            let conn = db.conn.lock().unwrap();
            let marker: Option<String> = conn
                .query_row(
                    "SELECT value_json FROM app_settings WHERE key = 'seeded_kusuriya_s3'",
                    [],
                    |r| r.get(0),
                )
                .optional()
                .unwrap();
            assert!(marker.is_none());
        }

        // Re-running is a no-op; a re-added entry with the same id survives
        db.upsert_anime_entry(&test_entry(154587, "Sousou no Frieren"))
            .unwrap();
        db.init_schema().unwrap();
        assert!(db.get_anime_entry_by_id(154587).is_ok());
        assert!(db.get_anime_entry_by_id(5114).is_ok());
    }

    #[test]
    fn test_merge_remote_list_rules() {
        let db = Database::open_in_memory().expect("db");

        let mut a = test_entry(1, "Alpha");
        a.user_status = "CURRENT".into();
        a.user_progress = 3;
        a.updated_at = 100;
        a.custom_folder = Some("D:/Anime/Alpha".into());
        a.synonyms = vec!["Local Alpha".into()];
        let mut b = test_entry(2, "Beta");
        b.user_status = "CURRENT".into();
        b.user_progress = 5;
        b.updated_at = 500;
        let mut c = test_entry(3, "Gamma");
        c.user_progress = 2;
        c.user_status = "CURRENT".into();
        c.updated_at = 100;
        c.sync_pending = true;
        let mut d = test_entry(4, "Delta");
        d.updated_at = 100;
        let mut e = test_entry(5, "Epsilon");
        e.updated_at = 100;
        e.sync_pending = true;
        let mut same = test_entry(9, "Same");
        same.updated_at = 100;
        db.upsert_anime_entries_batch(&[a, b, c, d, e, same.clone()])
            .unwrap();
        insert_matched_episode(&db, 4, "C:/lib/delta.mkv");

        let mut ra = test_entry(1, "Alpha");
        ra.user_status = "CURRENT".into();
        ra.user_progress = 7;
        ra.updated_at = 200;
        ra.remote_entry_id = Some(9001);
        ra.synonyms = vec!["Remote Alpha".into()];
        let mut rb = test_entry(2, "Beta");
        rb.user_status = "CURRENT".into();
        rb.user_progress = 4;
        rb.updated_at = 400;
        let mut rc = test_entry(3, "Gamma (renamed)");
        rc.user_status = "CURRENT".into();
        rc.user_progress = 9;
        rc.updated_at = 900;
        let rg = test_entry(7, "Tombstoned");
        let mut rh = test_entry(8, "New One");
        rh.user_status = "CURRENT".into();
        rh.user_progress = 1;
        rh.updated_at = 300;
        let mut rsame = same.clone();
        rsame.updated_at = 150;

        let skip: HashSet<i64> = [7].into_iter().collect();
        let stats = db
            .merge_remote_list(&[ra, rb, rc, rg, rh, rsame], &skip, true)
            .unwrap();
        assert_eq!(stats.added, 1);
        assert_eq!(stats.updated_from_remote, 1);
        assert_eq!(stats.kept_local, 2);
        assert_eq!(stats.deleted, 1);
        assert_eq!(stats.deletion_skipped_reason, None);
        // Delta ids: 1 (remote won + synonyms), 3 (renamed, pending), 8 (new). 2 / 9 had nothing to write.
        let mut changed = stats.changed_ids.clone();
        changed.sort_unstable();
        assert_eq!(changed, vec![1, 3, 8]);
        assert_eq!(stats.new_ids, vec![8]);
        assert_eq!(stats.removed_ids, vec![4]);
        let mut rematch = stats.rematch_ids.clone();
        rematch.sort_unstable();
        assert_eq!(rematch, vec![1, 3, 8]);

        // Remote newer -> remote wins; custom_folder preserved; synonyms merged; list entry id stored
        let a = db.get_anime_entry_by_id(1).unwrap();
        assert_eq!(a.user_progress, 7);
        assert_eq!(a.updated_at, 200);
        assert_eq!(a.custom_folder.as_deref(), Some("D:/Anime/Alpha"));
        assert!(a.synonyms.iter().any(|s| s == "Local Alpha"));
        assert!(a.synonyms.iter().any(|s| s == "Remote Alpha"));
        assert_eq!(a.remote_entry_id, Some(9001));
        // Local newer -> local kept
        let b = db.get_anime_entry_by_id(2).unwrap();
        assert_eq!(b.user_progress, 5);
        assert_eq!(b.updated_at, 500);
        // Pending -> local user fields kept, metadata refreshed, still pending
        let c = db.get_anime_entry_by_id(3).unwrap();
        assert_eq!(c.user_progress, 2);
        assert_eq!(c.title_romaji, "Gamma (renamed)");
        assert!(c.sync_pending);
        // Missing remotely -> deleted (episode unmatched); pending one survives
        assert!(db.get_anime_entry_by_id(4).is_err());
        assert_eq!(matched_id_of(&db, "C:/lib/delta.mkv"), None);
        assert!(db.get_anime_entry_by_id(5).is_ok());
        // Tombstoned -> not inserted; new -> inserted
        assert!(db.get_anime_entry_by_id(7).is_err());
        let h = db.get_anime_entry_by_id(8).unwrap();
        assert_eq!(h.user_progress, 1);
        assert!(!h.sync_pending);

        // Empty remote list never wipes the local library
        let stats = db.merge_remote_list(&[], &HashSet::new(), true).unwrap();
        assert_eq!(stats.deleted, 0);
        assert!(stats.deletion_skipped_reason.is_some());
        assert!(db.get_anime_entry_by_id(1).is_ok());

        // delete_missing = false never deletes
        let stats = db
            .merge_remote_list(&[test_entry(1, "Alpha")], &HashSet::new(), false)
            .unwrap();
        assert_eq!(stats.deleted, 0);
        assert!(db.get_anime_entry_by_id(2).is_ok());
    }

    #[test]
    fn custom_synonyms_replace_only_the_users_own_aliases() {
        let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        let stored = s(&["AniList Syn", "My Alias", "Old Alias"]);
        let (custom, syns) =
            replace_custom_synonyms(&stored, &s(&["My Alias", "Old Alias"]), &s(&[" my alias ", "New", "new", ""]));
        assert_eq!(custom, s(&["my alias", "New"]));
        assert_eq!(syns, s(&["AniList Syn", "My Alias", "New"]));
        assert_eq!(backfill_custom_synonyms(&stored, &s(&["anilist syn"])), s(&["My Alias", "Old Alias"]));
    }

    #[test]
    fn drawer_aliases_edit_custom_synonyms_and_keep_anilist_ones() {
        let db = Database::open_in_memory().unwrap();
        let mut a = test_entry(1, "Alpha");
        a.synonyms = vec!["AniList Alpha".into()];
        db.upsert_anime_entry(&a).unwrap();
        assert!(db.get_anime_entry_by_id(1).unwrap().custom_synonyms.is_empty());

        let save = |custom: &[&str]| {
            let cur = db.get_anime_entry_by_id(1).unwrap();
            db.update_anime_user_state(
                1,
                &cur.user_status,
                cur.user_progress,
                cur.user_score,
                cur.user_repeats,
                &cur.user_notes,
                None,
                Some(custom.iter().map(|s| s.to_string()).collect()),
                None,
                None,
                false,
            )
            .unwrap()
            .0
        };
        let e = save(&["My Alpha"]);
        assert_eq!(e.custom_synonyms, vec!["My Alpha".to_string()]);
        assert_eq!(e.synonyms, vec!["AniList Alpha".to_string(), "My Alpha".to_string()]);
        let e = save(&[]);
        assert!(e.custom_synonyms.is_empty());
        assert_eq!(e.synonyms, vec!["AniList Alpha".to_string()]);

        // Linking a detected title adds a custom alias
        let e = db.link_alias_to_anime(1, "Alpha BD").unwrap();
        assert_eq!(e.custom_synonyms, vec!["Alpha BD".to_string()]);
    }

    #[test]
    fn pull_backfills_custom_synonyms_of_legacy_rows_once() {
        let db = Database::open_in_memory().unwrap();
        let mut a = test_entry(1, "Alpha");
        a.synonyms = vec!["AniList Alpha".into(), "Typed By User".into()];
        db.upsert_anime_entry(&a).unwrap();
        db.conn
            .lock()
            .unwrap()
            .execute("UPDATE anime_entries SET custom_synonyms_json = NULL", [])
            .unwrap();

        let mut remote = a.clone();
        remote.synonyms = vec!["AniList Alpha".into()];
        let stats = db.merge_remote_list(&[remote.clone()], &HashSet::new(), false).unwrap();
        assert_eq!(stats.changed_ids, vec![1]);
        let e = db.get_anime_entry_by_id(1).unwrap();
        assert_eq!(e.custom_synonyms, vec!["Typed By User".to_string()]);
        assert_eq!(e.synonyms.len(), 2);

        // Split rows are never touched again
        let stats = db.merge_remote_list(&[remote], &HashSet::new(), false).unwrap();
        assert!(stats.changed_ids.is_empty());
    }

    #[test]
    fn list_stats_counts_list_backlog_and_watched_rows_only() {
        let db = Database::open_in_memory().unwrap();
        let mut a = test_entry(1, "Alpha");
        a.user_status = "CURRENT".into();
        a.user_progress = 2;
        a.user_score = 80.0;
        a.episodes = Some(12);
        a.duration = Some(20);
        let mut b = test_entry(2, "Beta");
        b.user_status = "PLANNING".into();
        b.episodes = Some(10);
        b.duration = None;
        db.upsert_anime_entries_batch(&[a, b]).unwrap();
        insert_episode(&db, Some(1), "C:/lib/alpha-03.mkv", 3, false);
        insert_episode(&db, Some(1), "C:/lib/alpha-05.mkv", 5, false);
        db.record_manual_progress(&[(1, "Alpha".into(), 0, 2), (1, "Alpha".into(), 2, 1)]).unwrap();

        let s = db.list_stats(0, false, false).unwrap();
        assert_eq!(s.total_entries, 2);
        assert_eq!(s.status_counts.get("PLANNING"), Some(&1));
        assert_eq!((s.episodes_watched, s.minutes_watched), (2, 40));
        assert_eq!(s.mean_score, Some(80.0));
        assert_eq!((s.planning_episodes, s.planning_minutes), (10, 240));
        assert_eq!((s.watching_remaining_episodes, s.watching_remaining_minutes), (10, 200));
        assert_eq!(s.ready_to_watch.len(), 1);
        assert_eq!(s.ready_to_watch[0].unwatched_on_disk, 2);
        assert!(s.ready_to_watch[0].next_episode_on_disk);
        assert_eq!(s.logged_episodes, 2);
        assert_eq!(s.watch_events.len(), 2);

        // Skipping openings and endings shortens time left (20 → 17, unknown 24 → 21), never time watched
        let s = db.list_stats(0, false, true).unwrap();
        assert_eq!(s.minutes_watched, 40);
        assert_eq!(s.planning_minutes, 210);
        assert_eq!(s.watching_remaining_minutes, 170);
    }

    #[test]
    fn remaining_minutes_skip_op_ed_only_on_full_length_episodes() {
        assert_eq!(remaining_minutes_per_episode(Some(24), false), 24);
        assert_eq!(remaining_minutes_per_episode(Some(24), true), 21);
        assert_eq!(remaining_minutes_per_episode(None, true), 21);
        assert_eq!(remaining_minutes_per_episode(Some(0), false), 24);
        assert_eq!(remaining_minutes_per_episode(Some(20), true), 17);
        assert_eq!(remaining_minutes_per_episode(Some(13), true), 13);
        assert_eq!(remaining_minutes_per_episode(Some(5), true), 5);
    }

    #[test]
    fn settings_saved_before_title_language_still_load() {
        let mut json = serde_json::to_value(AppSettings::default()).unwrap();
        json.as_object_mut().unwrap().remove("title_language");
        json["theme"] = "sakura".into();
        let s: AppSettings = serde_json::from_value(json).unwrap();
        assert_eq!(s.title_language, "romaji");
        assert_eq!(s.theme, "sakura");
    }

    #[test]
    fn settings_saved_before_date_format_still_load() {
        let mut json = serde_json::to_value(AppSettings::default()).unwrap();
        let map = json.as_object_mut().unwrap();
        map.remove("date_locale");
        map.remove("time_format");
        let s: AppSettings = serde_json::from_value(json).unwrap();
        assert_eq!(s.date_locale, "");
        assert_eq!(s.time_format, "auto");
    }

    fn insert_episode(db: &Database, anime_id: Option<i64>, file: &str, ep: u32, watched: bool) {
        let conn = db.conn.lock().unwrap();
        conn.execute(
            "INSERT OR IGNORE INTO library_folders (id, path, label, drive_root) VALUES (1, 'C:/lib', 'lib', 'C:')",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO local_episodes (folder_id, file_path, file_name, drive_root, parsed_title, normalized_title, episode_number, matched_anime_id, watched)
             VALUES (1, ?1, ?1, 'C:', 'x', 'x', ?2, ?3, ?4)",
            params![file, ep, anime_id, watched as i64],
        )
        .unwrap();
    }

    fn watched_of(db: &Database, file: &str) -> bool {
        let conn = db.conn.lock().unwrap();
        conn.query_row(
            "SELECT watched FROM local_episodes WHERE file_path = ?1",
            params![file],
            |r| r.get::<_, i64>(0),
        )
        .unwrap()
            != 0
    }

    fn total_changes(db: &Database) -> u64 {
        db.conn.lock().unwrap().total_changes()
    }

    fn remote_of(local: &AnimeEntry) -> AnimeEntry {
        let mut r = local.clone();
        r.custom_folder = None;
        r.sync_pending = false;
        r
    }

    #[test]
    fn test_merge_unchanged_remote_writes_nothing() {
        let db = Database::open_in_memory().expect("db");
        let mut a = test_entry(1, "Alpha");
        a.user_status = "CURRENT".into();
        a.user_progress = 4;
        a.updated_at = 100;
        a.synonyms = vec!["Alpha Syn".into()];
        a.cover_image = "https://img/a.jpg".into();
        a.cover_color = Some("#fff".into());
        a.remote_entry_id = Some(11);
        a.custom_folder = Some("D:/Anime/Alpha".into());
        let mut b = test_entry(2, "Beta");
        b.next_airing_episode = Some(5);
        b.next_airing_at = Some(1_900_000_000);
        b.updated_at = 100;
        db.upsert_anime_entries_batch(&[a.clone(), b.clone()]).unwrap();

        // Remote: same user state (a bit newer updatedAt), no synonyms, empty cover / color -> nothing to write
        let mut ra = remote_of(&a);
        ra.updated_at = 150;
        ra.synonyms = vec![];
        ra.cover_image = String::new();
        ra.cover_color = None;
        let rb = remote_of(&b);
        let remote = vec![ra, rb];

        let changes_before = total_changes(&db);
        let gen_before = db.matcher_generation();
        let stats = db.merge_remote_list(&remote, &HashSet::new(), true).unwrap();
        assert_eq!(total_changes(&db), changes_before, "no row may be written");
        assert_eq!(db.matcher_generation(), gen_before, "matcher index stays valid");
        assert_eq!(
            stats,
            MergeStats::default(),
            "nothing added / changed / removed"
        );
        let a_now = db.get_anime_entry_by_id(1).unwrap();
        assert_eq!(a_now.updated_at, 100);
        assert_eq!(a_now.cover_image, "https://img/a.jpg");
        assert_eq!(a_now.custom_folder.as_deref(), Some("D:/Anime/Alpha"));

        // Changing one field writes exactly that entry; a repeat merge is a no-op again
        let mut remote2 = remote.clone();
        remote2[1].next_airing_episode = Some(6);
        let stats = db.merge_remote_list(&remote2, &HashSet::new(), true).unwrap();
        assert_eq!(stats.changed_ids, vec![2]);
        assert!(stats.rematch_ids.is_empty(), "airing change needs no rematch");
        assert_eq!(stats.updated_from_remote, 0);
        assert_eq!(db.get_anime_entry_by_id(2).unwrap().next_airing_episode, Some(6));
        let changes_before = total_changes(&db);
        let stats = db.merge_remote_list(&remote2, &HashSet::new(), true).unwrap();
        assert!(stats.changed_ids.is_empty());
        assert_eq!(total_changes(&db), changes_before);
    }

    #[test]
    fn test_merge_repairs_import_time_stamps_but_keeps_pending_ones() {
        let db = Database::open_in_memory().expect("db");
        // Imported with the old "updatedAt = 0 -> now" fallback: newer than AniList, nothing unsent
        let mut stamped = test_entry(1, "Alpha");
        stamped.updated_at = 5_000;
        // A local edit waiting to be pushed keeps its own time
        let mut pending = test_entry(2, "Beta");
        pending.updated_at = 5_000;
        pending.sync_pending = true;
        // Already in step with AniList
        let mut in_step = test_entry(3, "Gamma");
        in_step.updated_at = 100;
        db.upsert_anime_entries_batch(&[stamped.clone(), pending.clone(), in_step.clone()])
            .unwrap();

        let mut r1 = remote_of(&stamped);
        r1.updated_at = 0;
        let mut r2 = remote_of(&pending);
        r2.updated_at = 0;
        let r3 = remote_of(&in_step);
        let remote = vec![r1, r2, r3];

        let stats = db.merge_remote_list(&remote, &HashSet::new(), true).unwrap();
        assert_eq!(stats.changed_ids, vec![1]);
        assert_eq!(stats.updated_from_remote, 0);
        assert!(stats.rematch_ids.is_empty());
        assert_eq!(db.get_anime_entry_by_id(1).unwrap().updated_at, 0);
        assert_eq!(db.get_anime_entry_by_id(2).unwrap().updated_at, 5_000);
        assert_eq!(db.get_anime_entry_by_id(3).unwrap().updated_at, 100);

        // Repaired once: the next identical pull writes nothing
        let changes_before = total_changes(&db);
        let stats = db.merge_remote_list(&remote, &HashSet::new(), true).unwrap();
        assert!(stats.changed_ids.is_empty());
        assert_eq!(total_changes(&db), changes_before);
    }

    #[test]
    fn test_merge_progress_change_updates_watched_flags_and_delta_rows() {
        let db = Database::open_in_memory().expect("db");
        let mut a = test_entry(1, "Alpha");
        a.user_status = "CURRENT".into();
        a.user_progress = 1;
        a.updated_at = 100;
        let mut b = test_entry(2, "Beta");
        b.user_status = "CURRENT".into();
        b.user_progress = 0;
        b.updated_at = 100;
        db.upsert_anime_entries_batch(&[a.clone(), b.clone()]).unwrap();
        insert_episode(&db, Some(1), "C:/lib/a1.mkv", 1, true);
        insert_episode(&db, Some(1), "C:/lib/a2.mkv", 2, false);
        insert_episode(&db, Some(1), "C:/lib/a3.mkv", 3, false);
        // Deliberately inconsistent flag on another anime: must not be touched
        insert_episode(&db, Some(2), "C:/lib/b1.mkv", 1, true);

        let mut ra = remote_of(&a);
        ra.user_progress = 2;
        ra.updated_at = 200;
        let rb = remote_of(&b);
        let stats = db.merge_remote_list(&[ra, rb], &HashSet::new(), true).unwrap();
        assert_eq!(stats.updated_from_remote, 1);
        assert_eq!(stats.changed_ids, vec![1]);
        assert!(stats.rematch_ids.is_empty());

        assert!(watched_of(&db, "C:/lib/a1.mkv"));
        assert!(watched_of(&db, "C:/lib/a2.mkv"));
        assert!(!watched_of(&db, "C:/lib/a3.mkv"));
        assert!(watched_of(&db, "C:/lib/b1.mkv"));

        let rows = db.get_anime_entries_by_ids(&[2, 1, 999, 2]).unwrap();
        assert_eq!(rows.iter().map(|e| e.id).collect::<Vec<_>>(), vec![2, 1]);
        assert_eq!(rows[1].user_progress, 2);
        assert_eq!(rows[1].updated_at, 200);
        assert_eq!(rows[1].available_episodes, vec![1, 2, 3]);
        assert_eq!(rows[1].local_episode_count, 3);
        assert_eq!(rows[0].available_episodes, vec![1]);
        assert!(db.get_anime_entries_by_ids(&[]).unwrap().is_empty());
    }

    #[test]
    fn test_merge_title_change_rebuilds_normalized_titles_and_rematches() {
        let db = Database::open_in_memory().expect("db");
        let mut a = test_entry(1, "Old Show Name");
        a.updated_at = 100;
        let mut b = test_entry(2, "Second Show");
        b.updated_at = 100;
        db.upsert_anime_entries_batch(&[a.clone(), b.clone()]).unwrap();
        assert_eq!(
            db.match_title_to_anime(&normalize_anime_title("Old Show Name"), None)
                .map(|m| m.0),
            Some(1)
        );

        let mut ra = remote_of(&a);
        ra.title_romaji = "Brand New Show Name".into();
        let mut rb = remote_of(&b);
        rb.synonyms = vec!["Another Alias Title".into()];
        let stats = db.merge_remote_list(&[ra, rb], &HashSet::new(), true).unwrap();
        let mut rematch = stats.rematch_ids.clone();
        rematch.sort_unstable();
        assert_eq!(rematch, vec![1, 2]);
        assert_eq!(stats.updated_from_remote, 0);

        let norm_json = |id: i64| -> String {
            let conn = db.conn.lock().unwrap();
            conn.query_row(
                "SELECT normalized_titles_json FROM anime_entries WHERE id = ?1",
                params![id],
                |r| r.get(0),
            )
            .unwrap()
        };
        let n1: Vec<String> = serde_json::from_str(&norm_json(1)).unwrap();
        assert!(n1.contains(&normalize_anime_title("Brand New Show Name")));
        assert!(!n1.contains(&normalize_anime_title("Old Show Name")));
        let n2: Vec<String> = serde_json::from_str(&norm_json(2)).unwrap();
        assert!(n2.contains(&normalize_anime_title("Another Alias Title")));

        assert_eq!(
            db.match_title_to_anime(&normalize_anime_title("Brand New Show Name"), None)
                .map(|m| m.0),
            Some(1)
        );
        assert_eq!(
            db.match_title_to_anime(&normalize_anime_title("Another Alias Title"), None)
                .map(|m| m.0),
            Some(2)
        );
        let syns = db.get_anime_entry_by_id(2).unwrap().synonyms;
        assert_eq!(syns, vec!["Another Alias Title".to_string()]);
    }

    #[test]
    fn test_light_merge_keeps_heavy_metadata() {
        let db = Database::open_in_memory().expect("db");
        let mut full = test_entry(1, "Heavy");
        full.updated_at = 100;
        full.mal_id = Some(77);
        full.synopsis = "A long synopsis.".into();
        full.genres = vec!["Action".into(), "Drama".into()];
        full.studios = vec!["Madhouse".into()];
        full.banner_image = Some("https://img/banner.jpg".into());
        full.trailer_url = Some("https://www.youtube.com/watch?v=x".into());
        full.source_material = Some("MANGA".into());
        full.duration = Some(24);
        full.site_url = Some("https://anilist.co/anime/1".into());
        db.upsert_anime_entry(&full).unwrap();

        // What a light list fetch yields: heavy fields at their parse defaults
        let mut light = remote_of(&full);
        light.mal_id = None;
        light.synopsis = String::new();
        light.genres = vec![];
        light.studios = vec![];
        light.banner_image = None;
        light.trailer_url = None;
        light.source_material = None;
        light.duration = None;
        light.site_url = Some("https://anilist.co/anime/1".into());
        light.episodes = Some(13);
        light.user_progress = 3;
        light.user_status = "CURRENT".into();
        light.updated_at = 200;
        let stats = db.merge_remote_list(&[light], &HashSet::new(), true).unwrap();
        assert_eq!(stats.changed_ids, vec![1]);

        let e = db.get_anime_entry_by_id(1).unwrap();
        assert_eq!(e.episodes, Some(13));
        assert_eq!(e.user_progress, 3);
        assert_eq!(e.mal_id, Some(77));
        assert_eq!(e.synopsis, "A long synopsis.");
        assert_eq!(e.genres, vec!["Action".to_string(), "Drama".to_string()]);
        assert_eq!(e.studios, vec!["Madhouse".to_string()]);
        assert_eq!(e.banner_image.as_deref(), Some("https://img/banner.jpg"));
        assert_eq!(e.trailer_url.as_deref(), Some("https://www.youtube.com/watch?v=x"));
        assert_eq!(e.source_material.as_deref(), Some("MANGA"));
        assert_eq!(e.duration, Some(24));

        // Details for existing rows are written without touching user state; unknown ids are never inserted
        let mut details = full.clone();
        details.synopsis = "Updated synopsis.".into();
        details.user_progress = 0;
        details.user_status = "PLANNING".into();
        let ghost = test_entry(55, "Ghost");
        assert_eq!(db.refresh_existing_entries_metadata(&[details, ghost]).unwrap(), 1);
        let e = db.get_anime_entry_by_id(1).unwrap();
        assert_eq!(e.synopsis, "Updated synopsis.");
        assert_eq!(e.user_progress, 3);
        assert_eq!(e.updated_at, 200);
        assert!(db.get_anime_entry_by_id(55).is_err());
    }

    #[test]
    fn test_custom_lists_finish_push_cascade_and_account_switch() {
        let db = Database::open_in_memory().expect("db");
        db.upsert_anime_entries_batch(&[test_entry(1, "Alpha"), test_entry(2, "Beta")])
            .unwrap();
        let names = vec!["Favs".to_string(), "Later".to_string()];
        let mut remote = HashMap::new();
        remote.insert(
            2,
            RemoteListMembership {
                // Stored in the user's list order whatever order AniList sent
                lists: vec!["Later".into(), "Favs".into()],
                hidden_from_status_lists: true,
            },
        );
        assert!(db.merge_remote_custom_lists(&names, &remote).unwrap());
        assert!(!db.merge_remote_custom_lists(&names, &remote).unwrap());
        let state = db.get_custom_lists().unwrap();
        assert_eq!(state.members[0].lists, vec!["Favs", "Later"]);

        // Merges never touch anime_entries, so the matcher stays valid
        let generation = db.matcher_generation();
        remote.remove(&2);
        assert!(db.merge_remote_custom_lists(&names, &remote).unwrap());
        assert!(db.get_custom_lists().unwrap().members.is_empty());
        assert_eq!(db.matcher_generation(), generation);

        // A membership edit made during a push keeps the entry pending
        let change = |name: &str, enabled| CustomListChange {
            anime_ids: vec![1],
            toggles: vec![CustomListToggle {
                name: name.into(),
                enabled,
            }],
            hidden_from_status_lists: None,
        };
        assert_eq!(db.apply_custom_list_change(&change("Favs", true), 50).unwrap(), vec![1]);
        let pushed_entry = db.get_anime_entry_by_id(1).unwrap();
        assert!(pushed_entry.sync_pending);
        let pushed_lists = db.dirty_custom_lists(1).unwrap().unwrap();
        // No-op edits change nothing
        assert!(db.apply_custom_list_change(&change("Favs", true), 60).unwrap().is_empty());
        db.apply_custom_list_change(&change("Later", true), 70).unwrap();
        assert!(!db.finish_push(&pushed_entry, 99, 9, Some(&pushed_lists)).unwrap());
        assert!(db.get_anime_entry_by_id(1).unwrap().sync_pending);
        let now_lists = db.dirty_custom_lists(1).unwrap().unwrap();
        assert_eq!(now_lists.lists, vec!["Favs", "Later"]);
        let entry = db.get_anime_entry_by_id(1).unwrap();
        assert!(db.finish_push(&entry, 99, 9, Some(&now_lists)).unwrap());
        assert_eq!(db.dirty_custom_lists(1).unwrap(), None);

        // Deleting an entry drops its membership; another account has its own lists
        db.delete_entries_with_tombstones(&[1]).unwrap();
        assert!(db.get_custom_lists().unwrap().members.is_empty());
        remote.insert(
            2,
            RemoteListMembership {
                lists: vec!["Favs".into()],
                hidden_from_status_lists: false,
            },
        );
        db.merge_remote_custom_lists(&names, &remote).unwrap();
        assert_eq!(db.get_custom_lists().unwrap().members.len(), 1);
        db.switch_account(&crate::db::ListOwner::new("anilist", 7)).unwrap();
        assert_eq!(db.get_custom_lists().unwrap(), CustomListsState::default());
    }

    #[test]
    fn media_details_survive_metadata_upserts() {
        let db = Database::open_in_memory().unwrap();
        let item = SeasonalAnime {
            entry: test_entry(9_000_001, "Show"),
            popularity: None,
            metadata: Default::default(),
        };
        let details = MediaDetails {
            characters_page: 1,
            staff: vec![crate::trackers::StaffRole {
                id: 1,
                name: "Director".into(),
                ..Default::default()
            }],
            ..Default::default()
        };
        // No metadata row yet: nothing to attach the details to
        assert!(!db.put_media_details(9_000_001, 10, &details).unwrap());
        db.put_media_metadata(5, &item).unwrap();
        assert!(db.put_media_details(9_000_001, 10, &details).unwrap());
        // A season fetch rewrites the payload; the details stay
        db.put_media_metadata(20, &item).unwrap();
        assert_eq!(db.get_media_details(9_000_001).unwrap(), Some((10, details)));
        assert_eq!(db.get_media_metadata(9_000_001).unwrap().unwrap().0, 20);
    }

    #[test]
    fn release_preferences_set_clear_and_belong_to_the_account() {
        let db = Database::open_in_memory().unwrap();
        assert!(db.release_preferences().unwrap().is_empty());
        db.set_release_preference(5, Some("d:/anime/show|*")).unwrap();
        db.set_release_preference(9, Some("e:/x|Group")).unwrap();
        db.set_release_preference(9, None).unwrap();
        let prefs = db.release_preferences().unwrap();
        assert_eq!(prefs.len(), 1);
        assert_eq!(prefs[&5], "d:/anime/show|*");
        // They hold this account's anime ids: another account starts without them
        db.switch_account(&crate::db::ListOwner::new("mal", 7)).unwrap();
        assert!(db.release_preferences().unwrap().is_empty());
    }

    #[test]
    fn not_interested_set_unset_and_account_switch() {
        let db = Database::open_in_memory().expect("db");
        assert!(db.not_interested_ids().unwrap().is_empty());
        db.set_not_interested(&[5, 3], true).unwrap();
        db.set_not_interested(&[3, 9], true).unwrap();
        assert_eq!(db.not_interested_ids().unwrap(), vec![3, 5, 9]);
        db.set_not_interested(&[5, 42], false).unwrap();
        assert_eq!(db.not_interested_ids().unwrap(), vec![3, 9]);

        db.switch_account(&crate::db::ListOwner::new("anilist", 7)).unwrap();
        assert!(db.not_interested_ids().unwrap().is_empty());
    }

    #[test]
    fn test_tombstones_and_finish_push_guard() {
        let db = Database::open_in_memory().expect("db");
        let mut a = test_entry(1, "Alpha");
        a.remote_entry_id = Some(77);
        db.upsert_anime_entries_batch(&[a, test_entry(2, "Beta")])
            .unwrap();
        {
            let conn = db.conn.lock().unwrap();
            conn.execute(
                "INSERT INTO title_aliases (normalized_alias, anime_id) VALUES ('alpha alias', 1)",
                [],
            )
            .unwrap();
        }

        // finish_push only clears pending if the entry is unchanged since the push snapshot
        let (pushed, _) = db
            .update_anime_user_state(2, "CURRENT", 1, 0.0, 0, "", None, None, None, None, true)
            .unwrap();
        assert!(pushed.sync_pending);
        db.update_anime_user_state(2, "CURRENT", 2, 0.0, 0, "", None, None, None, None, true)
            .unwrap();
        assert!(!db.finish_push(&pushed, 12345, 555, None).unwrap());
        let b = db.get_anime_entry_by_id(2).unwrap();
        assert!(b.sync_pending);
        assert_eq!(b.remote_entry_id, Some(555));
        assert!(db.finish_push(&b, 12345, 555, None).unwrap());
        let b = db.get_anime_entry_by_id(2).unwrap();
        assert!(!b.sync_pending);
        assert_eq!(b.updated_at, 12345);

        db.set_sync_result(2, true, None, None).unwrap();
        assert_eq!(db.list_pending_sync_ids().unwrap(), vec![2]);

        let tombs = db.delete_entries_with_tombstones(&[1, 999]).unwrap();
        assert_eq!(
            tombs,
            vec![PendingDeletion {
                media_id: 1,
                list_entry_id: Some(77),
                title: "Alpha".into()
            }]
        );
        assert!(db.get_anime_entry_by_id(1).is_err());
        assert_eq!(alias_count(&db, 1), 0);
        assert_eq!(db.list_pending_deletions().unwrap(), tombs);
        assert_eq!(db.count_pending_deletions().unwrap(), 1);
        db.remove_pending_deletion(1).unwrap();
        assert!(db.list_pending_deletions().unwrap().is_empty());

        let hid = db
            .record_watch_history(Some(2), "Beta", 1, "mpv", "beta.mkv", false)
            .unwrap();
        db.mark_watch_history_scrobbled(hid).unwrap();
        let hist = db.list_watch_history(10, 0).unwrap();
        assert_eq!(hist[0].id, hid);
        assert!(hist[0].scrobbled_to_tracker);
    }

    #[test]
    fn test_matcher_cache_reuse_and_invalidation() {
        let (db, tmp_dir) = fixture_db("tora_test_db_matcher_cache");
        assert!(db.read_conn.is_some(), "file databases use a dedicated read connection");

        // Repeated lookups reuse the same cached index while nothing changes
        let first = db.matcher_index().unwrap();
        let mut ep = parse_filename("[SubsPlease] Sousou no Frieren - 25 (1080p).mkv");
        let m = db.match_episode_to_anime(&mut ep, None).expect("frieren match");
        assert_eq!(m.0, 154587);
        assert_eq!(m.3, 24);
        let mut ep = parse_filename("[SubsPlease] Sousou no Frieren - 26 (1080p).mkv");
        assert!(db.match_episode_to_anime(&mut ep, None).is_some());
        assert!(db.match_title_to_anime("dandadan", None).is_some());
        assert!(Arc::ptr_eq(&first, &db.matcher_index().unwrap()));

        // A user-state write bumps the generation; the next lookup sees the new progress
        let g0 = db.matcher_generation();
        db.update_anime_user_state(
            154587, "CURRENT", 26, 0.0, 0, "", None, None, None, None, false,
        )
        .unwrap();
        assert_ne!(db.matcher_generation(), g0);
        let m = db
            .match_title_to_anime("sousou no frieren", None)
            .expect("frieren match");
        assert_eq!(m.3, 26, "cached match reflects the just-changed progress");
        let second = db.matcher_index().unwrap();
        assert!(!Arc::ptr_eq(&first, &second));
        assert!(Arc::ptr_eq(&second, &db.matcher_index().unwrap()));

        // Linking an alias invalidates it
        let g1 = db.matcher_generation();
        db.link_alias_to_anime(171018, "Dan Da Dan Custom Alias").unwrap();
        assert_ne!(db.matcher_generation(), g1);
        let third = db.matcher_index().unwrap();
        assert!(!Arc::ptr_eq(&second, &third));
        assert_eq!(
            third.user_aliases.get("dan da dan custom alias").copied(),
            Some(171018)
        );

        // Binding a title alias (scanner path) invalidates it
        let g2 = db.matcher_generation();
        db.bind_title_alias("Some Other Dungeon Alias", 153518).unwrap();
        assert_ne!(db.matcher_generation(), g2);
        let fourth = db.matcher_index().unwrap();
        assert!(!Arc::ptr_eq(&third, &fourth));
        assert_eq!(
            fourth.user_aliases.get("some other dungeon alias").copied(),
            Some(153518)
        );

        // Deleting entries invalidates it and drops them from the index
        let g3 = db.matcher_generation();
        db.batch_delete_anime_entries(&[171018]).unwrap();
        assert_ne!(db.matcher_generation(), g3);
        let fifth = db.matcher_index().unwrap();
        assert!(!Arc::ptr_eq(&fourth, &fifth));
        assert!(!fifth.by_id.contains_key(&171018));
        assert!(db.match_title_to_anime("dandadan", None).is_none());

        drop(db);
        let _ = std::fs::remove_dir_all(&tmp_dir);
    }

    #[test]
    fn test_update_hook_covers_every_write_kind() {
        let db = Database::open_in_memory().expect("db");
        let bumped = |f: &dyn Fn()| {
            let before = db.matcher_generation();
            f();
            db.matcher_generation() != before
        };
        // INSERT ... ON CONFLICT DO UPDATE (insert and update paths)
        assert!(bumped(&|| db.upsert_anime_entry(&test_entry(1, "Alpha")).unwrap()));
        assert!(bumped(&|| db.upsert_anime_entry(&test_entry(1, "Alpha 2")).unwrap()));
        // INSERT OR REPLACE / DELETE ... WHERE on title_aliases, inside an explicit transaction
        assert!(bumped(&|| {
            let mut conn = db.conn.lock().unwrap();
            let tx = conn.transaction().unwrap();
            tx.execute(
                "INSERT OR REPLACE INTO title_aliases (normalized_alias, anime_id) VALUES ('a', 1)",
                [],
            )
            .unwrap();
            tx.commit().unwrap();
        }));
        assert!(bumped(&|| {
            let conn = db.conn.lock().unwrap();
            conn.execute(
                "INSERT OR REPLACE INTO title_aliases (normalized_alias, anime_id) VALUES ('a', 1)",
                [],
            )
            .unwrap();
        }));
        assert!(bumped(&|| {
            let conn = db.conn.lock().unwrap();
            conn.execute("DELETE FROM title_aliases WHERE anime_id = 1", [])
                .unwrap();
        }));
        // Unrelated tables never invalidate the matcher
        assert!(!bumped(&|| {
            db.record_watch_history(Some(1), "Alpha", 1, "mpv", "a.mkv", false)
                .unwrap();
        }));
        // Plain UPDATE and DELETE on anime_entries
        assert!(bumped(&|| db.set_sync_result(1, true, None, None).unwrap()));
        assert!(bumped(&|| db.delete_anime_entry(1).unwrap()));
    }

    #[test]
    fn test_matcher_snapshot_waits_for_open_write_transaction() {
        let (db, tmp_dir) = fixture_db("tora_test_db_matcher_snapshot");
        let before = db.matcher_index().unwrap();
        assert_eq!(before.by_id.get(&171018).map(|e| e.2), Some(8));

        std::thread::scope(|scope| {
            let mut conn = db.conn.lock().unwrap();
            let tx = conn.transaction().unwrap();
            tx.execute(
                "UPDATE anime_entries SET user_progress = 11 WHERE id = 171018",
                [],
            )
            .unwrap();
            // The hook already bumped the generation, but the write is not committed yet.
            let builder = scope.spawn(|| db.matcher_index().unwrap());
            std::thread::sleep(std::time::Duration::from_millis(150));
            tx.commit().unwrap();
            drop(conn);
            let built = builder.join().unwrap();
            assert_eq!(
                built.by_id.get(&171018).map(|e| e.2),
                Some(11),
                "an index built during a write transaction must not miss that write"
            );
        });
        let after = db.matcher_index().unwrap();
        assert_eq!(after.by_id.get(&171018).map(|e| e.2), Some(11));

        drop(db);
        let _ = std::fs::remove_dir_all(&tmp_dir);
    }

    #[test]
    fn test_list_owner_migration_adopts_the_signed_in_account() {
        let db = Database::open_in_memory().unwrap();
        assert_eq!(db.list_owner().unwrap(), None);
        // Settings as stored before the account left them (each run moves the old fields out, so they are
        // stored again before every run)
        let migrate = |db: &Database| {
            let conn = db.conn.lock().unwrap();
            conn.execute(
                "INSERT OR REPLACE INTO app_settings (key, value_json) VALUES ('main', ?1)",
                params![r#"{"anilist_user_id":42}"#],
            )
            .unwrap();
            migrate_legacy_owner(&conn).unwrap();
        };

        // An empty list has no owner yet
        migrate(&db);
        assert_eq!(db.list_owner().unwrap(), None);

        db.upsert_anime_entry(&test_entry(1, "Alpha")).unwrap();
        migrate(&db);
        assert_eq!(db.list_owner().unwrap(), Some(crate::db::ListOwner::new("anilist", 42)));

        // An existing owner is never overwritten
        db.set_list_owner(&crate::db::ListOwner::new("anilist", 7)).unwrap();
        migrate(&db);
        assert_eq!(db.list_owner().unwrap(), Some(crate::db::ListOwner::new("anilist", 7)));
    }

    #[test]
    fn test_read_connection_is_query_only_and_sees_commits() {
        let tmp_dir = std::env::temp_dir().join("tora_test_db_read_conn");
        let _ = std::fs::remove_dir_all(&tmp_dir);
        let db = Database::open(&tmp_dir.join("test.db")).expect("open test db");

        // First call inserts defaults through the writer; later calls read them through the reader
        let defaults = db.get_settings().unwrap();
        assert_eq!(defaults.theme, AppSettings::default().theme);
        let mut changed = defaults.clone();
        changed.theme = "custom-theme".into();
        db.save_settings(&changed).unwrap();
        assert_eq!(db.get_settings().unwrap().theme, "custom-theme");

        db.upsert_anime_entry(&test_entry(42, "Visible")).unwrap();
        assert_eq!(db.get_anime_entry_by_id(42).unwrap().title_romaji, "Visible");
        assert_eq!(db.list_anime_entries().unwrap().len(), 1);

        {
            let reader = db.reader().unwrap();
            assert!(reader
                .execute("DELETE FROM anime_entries WHERE id = 42", [])
                .is_err());
        }

        drop(db);
        let _ = std::fs::remove_dir_all(&tmp_dir);
    }

    /// The previous allocating O(n*m) dice, kept as the reference the merge version must equal.
    fn reference_dice(a: &str, b: &str) -> f64 {
        if a == b {
            return 1.0;
        }
        let (a, b) = (a.as_bytes(), b.as_bytes());
        if a.len() < 2 || b.len() < 2 {
            return 0.0;
        }
        let a_grams: Vec<[u8; 2]> = a.windows(2).map(|w| [w[0], w[1]]).collect();
        let b_grams: Vec<[u8; 2]> = b.windows(2).map(|w| [w[0], w[1]]).collect();
        let total = a_grams.len() + b_grams.len();
        let mut matches = 0usize;
        let mut b_used = vec![false; b_grams.len()];
        for ag in &a_grams {
            if let Some(pos) = b_grams.iter().enumerate().position(|(i, bg)| !b_used[i] && bg == ag) {
                b_used[pos] = true;
                matches += 1;
            }
        }
        (2.0 * matches as f64) / (total as f64)
    }

    /// The previous `compute_core_title_similarity` (string splitting + reference dice), kept as a reference.
    fn reference_similarity(query_core: &str, cand_core: &str) -> f64 {
        if query_core.is_empty() || cand_core.is_empty() {
            return 0.0;
        }
        if query_core == cand_core {
            return 1.0;
        }
        let (shorter, longer) =
            if query_core.len() <= cand_core.len() { (query_core, cand_core) } else { (cand_core, query_core) };
        if shorter.len() < 4 {
            return 0.0;
        }
        let len_ratio = shorter.len() as f64 / longer.len() as f64;
        if longer.starts_with(shorter) && longer.as_bytes().get(shorter.len()) == Some(&b' ') {
            return 0.92 + 0.07 * len_ratio;
        }
        let short_words: Vec<&str> = shorter.split_whitespace().collect();
        let long_words: Vec<&str> = longer.split_whitespace().collect();
        if !short_words.is_empty()
            && short_words.iter().all(|sw| {
                long_words.iter().any(|lw| {
                    *lw == *sw
                        || (sw.len() >= 5 && lw.starts_with(*sw))
                        || (sw.len() >= 5 && lw.len() >= 5 && reference_dice(sw, lw) >= 0.84)
                })
            })
        {
            return 0.86 + 0.10 * len_ratio;
        }
        if shorter.len() >= 5 && len_ratio >= 0.55 && longer.contains(shorter) {
            return 0.78 + 0.10 * len_ratio;
        }
        let d = reference_dice(query_core, cand_core);
        if d >= 0.74 {
            d
        } else {
            0.0
        }
    }

    #[test]
    fn merge_dice_equals_reference() {
        let mut titles: Vec<String> = test_fixture_entries()
            .iter()
            .flat_map(|e| {
                let mut t = vec![e.title_romaji.clone()];
                t.extend(e.title_english.clone());
                t.extend(e.synonyms.clone());
                t
            })
            .map(|t| normalize_anime_title(&t))
            .collect();
        titles.extend(
            [
                "aaaa", "aaa", "a", "", "ab", "abab", "baba", "kyojin", "kyoujin", "shingeki no kyojin",
                "shingeki no kyoujin", "kusuriya", "kusuriya no hitorigoto", "frieren", "sousou no frieren",
                "sousou no furiiren", "ore dake level up na ken", "solo leveling", "dandadan", "dan da dan",
                "boku no hero academia", "hero academia", "a b c", "no no no",
            ]
                .iter()
                .map(|s| s.to_string()),
        );
        for a in &titles {
            for b in &titles {
                let (ga, gb) = (sorted_bigrams(a), sorted_bigrams(b));
                let expected = reference_dice(a, b);
                assert_eq!(dice(a, &ga, b, &gb, 0.0).to_bits(), expected.to_bits(), "{:?} vs {:?}", a, b);
                // The length bound only ever drops scores below the threshold.
                let bounded = dice(a, &ga, b, &gb, 0.74);
                if expected >= 0.74 {
                    assert_eq!(bounded.to_bits(), expected.to_bits(), "{:?} vs {:?}", a, b);
                }
                // The whole similarity (with the bigram-mask bounds) scores exactly like before.
                let (pa, pb) = (PreparedTitle::new(a), PreparedTitle::new(b));
                assert_eq!(
                    core_title_similarity(&pa, &pb).to_bits(),
                    reference_similarity(a, b).to_bits(),
                    "similarity {:?} vs {:?}",
                    a,
                    b
                );
            }
        }
    }

    /// Fuzzy matcher timing over a large synthetic list. Prints a checksum of the results so a
    /// matcher change can be compared with the previous implementation. Run with
    /// `cargo test fuzzy_bench -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn fuzzy_bench() {
        const SYLLABLES: [&str; 24] = [
            "ka", "shi", "no", "to", "ri", "mi", "sa", "ku", "ra", "ya", "hi", "ko", "ne", "ma", "tsu", "yo",
            "ga", "ren", "sou", "kyo", "jin", "hou", "ten", "sei",
        ];
        let mut seed: u64 = 0x5eed;
        let mut next = move |n: usize| {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            ((seed >> 33) as usize) % n
        };
        let word = |next: &mut dyn FnMut(usize) -> usize| {
            (0..2 + next(3)).map(|_| SYLLABLES[next(SYLLABLES.len())]).collect::<String>()
        };
        let title = |next: &mut dyn FnMut(usize) -> usize| {
            (0..2 + next(4)).map(|_| word(next)).collect::<Vec<_>>().join(" ")
        };

        let tmp_dir = std::env::temp_dir().join("tora_test_fuzzy_bench");
        let _ = std::fs::remove_dir_all(&tmp_dir);
        let db = Database::open(&tmp_dir.join("test.db")).expect("open test db");
        let mut entries = Vec::new();
        for i in 0..1500i64 {
            let mut e = test_entry(10_000 + i, &title(&mut next));
            e.title_english = Some(title(&mut next));
            e.synonyms = vec![title(&mut next)];
            entries.push(e);
        }
        db.upsert_anime_entries_batch(&entries).unwrap();
        let matcher = db.matcher_index().unwrap();

        // Mostly unknown shows (the common case in a general feed), plus near-misses of list titles.
        let mut queries: Vec<String> = (0..240).map(|_| title(&mut next)).collect();
        for e in entries.iter().step_by(25) {
            let t = normalize_anime_title(&e.title_romaji);
            queries.push(t.split(' ').take(2).collect::<Vec<_>>().join(" "));
            queries.push(format!("{}u", t));
        }
        let queries: Vec<String> = queries.iter().map(|q| normalize_anime_title(q)).collect();

        let start = std::time::Instant::now();
        let mut checksum: i64 = 0;
        let mut hits = 0;
        for q in &queries {
            if let Some(aid) = matcher.match_title_only(q) {
                checksum = checksum.wrapping_mul(31).wrapping_add(aid);
                hits += 1;
            } else {
                checksum = checksum.wrapping_mul(31);
            }
        }
        eprintln!(
            "[fuzzy_bench] {} queries x {} titles: {} hits, checksum {}, {} ms",
            queries.len(),
            matcher.by_id.len(),
            hits,
            checksum,
            start.elapsed().as_millis()
        );
        drop(db);
        let _ = std::fs::remove_dir_all(&tmp_dir);
    }
}
