export interface AnitomyElements {
  file_name: string;
  file_extension: string | null;
  anime_title: string;
  normalized_title: string;
  anime_season: number | null;
  episode_number: number | null;
  episode_number_alt: number | null;
  episode_version: number | null;
  episode_title: string | null;
  release_group: string | null;
  video_resolution: string | null;
  video_term: string[];
  audio_term: string[];
  source: string | null;
  file_checksum: string | null;
  anime_type: string | null;
  volume_number: number | null;
  is_batch: boolean;
  subtitles: string | null;
}

export interface AnimeEntry {
  id: number;
  anilist_id: number | null;
  mal_id: number | null;
  title_romaji: string;
  title_english: string | null;
  title_native: string | null;
  /** Every matchable alternative title (AniList synonyms + `custom_synonyms`) */
  synonyms: string[];
  /** The user's own aliases (subset of `synonyms`); the only ones edited in the drawer */
  custom_synonyms: string[];
  format: string;
  airing_status: string;
  episodes: number | null;
  duration: number | null;
  season: string | null;
  season_year: number | null;
  average_score: number | null;
  cover_image: string;
  banner_image: string | null;
  cover_color: string | null;
  synopsis: string;
  genres: string[];
  studios: string[];
  next_airing_episode: number | null;
  next_airing_at: number | null;
  trailer_url: string | null;
  site_url: string | null;
  source_material: string | null;
  /** Airing start / end: `YYYY`, `YYYY-MM` or `YYYY-MM-DD` */
  start_date: string | null;
  end_date: string | null;
  // User list state
  user_status: "CURRENT" | "PLANNING" | "COMPLETED" | "PAUSED" | "DROPPED" | "REPEATING" | string;
  user_progress: number;
  user_score: number;
  user_repeats: number;
  user_notes: string;
  user_started_at?: string | null;
  user_completed_at?: string | null;
  custom_folder: string | null;
  updated_at: number;
  // Tracker sync state (true while a local change is queued for push / retry)
  sync_pending: boolean;
  /** The tracker's id of this list entry (needed for deletes) */
  remote_entry_id: number | null;
  // Local library state
  local_episode_count: number;
  available_episodes: number[];
  /** Episodes whose every copy is in a library folder that can't be read right now */
  offline_episodes: number[];
}

export interface MediaTag {
  name: string;
  /** Relevance 0–100 */
  rank: number | null;
  is_spoiler: boolean;
}

export interface StudioRef {
  id: number;
  name: string;
  is_main: boolean;
  is_animation_studio: boolean;
}

export interface MediaRanking {
  rank: number;
  kind: "RATED" | "POPULAR" | string;
  all_time: boolean;
  season: string | null;
  year: number | null;
  context: string;
}

/** The anime a media directly continues (AniList `PREQUEL` relation). */
export interface MediaPrequel {
  id: number;
  title_romaji: string;
  title_english: string | null;
  title_native: string | null;
}

/** Non-essential metadata; written by season fetches, fetched once for media without any. */
export interface MediaMetadata {
  mean_score: number | null;
  favourites: number | null;
  tags: MediaTag[];
  studios: StudioRef[];
  rankings: MediaRanking[];
  /** `null` only on media stored before this field existed (the season refreshes itself once) */
  prequels: MediaPrequel[] | null;
  /** Every relation (anime and not); `null` only on media stored before this field existed */
  relations?: MediaRelation[] | null;
}

export interface VoiceActor {
  id: number;
  name: string;
  name_native: string | null;
  image: string | null;
  /** "Japanese", "English", "Spanish"… */
  language: string;
}

export interface CharacterRole {
  id: number;
  name: string;
  name_native: string | null;
  image: string | null;
  /** `MAIN`, `SUPPORTING` or `BACKGROUND` */
  role: string;
  voice_actors: VoiceActor[];
}

export interface StaffRole {
  id: number;
  name: string;
  name_native: string | null;
  image: string | null;
  role: string;
}

export interface MediaRecommendation {
  rating: number;
  media: MediaRelation;
}

/** The anime page's details (stored next to the media's metadata, refreshed by age). */
export interface MediaDetails {
  characters: CharacterRole[];
  characters_page: number;
  characters_has_more: boolean;
  staff: StaffRole[];
  staff_has_more: boolean;
  recommendations: MediaRecommendation[];
  /** Recommendations are only fetched once their section is open */
  recommendations_fetched?: boolean;
}

/** What the anime page shows (open sections) and wants fetched again (`get_anime_page`). */
export interface AnimePageRequest {
  refresh_details?: boolean;
  recommendations?: boolean;
  following?: boolean;
  refresh_following?: boolean;
  /** Users pinned on this device: their entries come even outside the first 50 followed ones */
  pinned_users?: number[];
}

/** The anime page's data: stored while fresh, else one AniList request for whatever was missing. */
export interface AnimePageData {
  media: SeasonalAnime | null;
  details: MediaDetails | null;
  /** Null while signed out or when the Following section isn't open */
  following: FollowingPage | null;
  signed_in: boolean;
  /** AniList couldn't be reached: the stored copy (if any) is shown */
  error: string | null;
}

/** A followed user's list entry (account-specific, kept in memory only). */
export interface FollowingEntry {
  user_id: number;
  user_name: string;
  avatar: string | null;
  status: string;
  progress: number;
  repeat: number;
  /** 0–100 */
  score: number;
  notes: string | null;
  updated_at: number | null;
}

export interface FollowingPage {
  entries: FollowingEntry[];
  has_more: boolean;
}

/** One AniList relation of a media, with the light fields a card needs. */
export interface MediaRelation {
  id: number;
  /** `PREQUEL`, `SEQUEL`, `PARENT`, `SIDE_STORY`, `SPIN_OFF`, `ALTERNATIVE`, `SOURCE`, `ADAPTATION`… */
  relation_type: string;
  /** `ANIME` or `MANGA` */
  media_type: string;
  title_romaji: string;
  title_english: string | null;
  title_native: string | null;
  format: string | null;
  status: string | null;
  episodes: number | null;
  year: number | null;
  cover_image: string | null;
}

/** How two anime of a saga are linked, strongest first (`sync/saga.rs`). */
export type SagaLinkKind = "chain" | "parent" | "summary" | "weak" | "alternative";

export interface SagaNode {
  /** Card fields (`relation_type` empty) */
  media: MediaRelation;
  /** `YYYY[-MM[-DD]]`; end boxes only know their year (`media.year`) */
  start_date: string | null;
  /** Its own relations were read; `false` for an end box */
  walked: boolean;
  popularity: number | null;
  /** Minutes per episode (walked anime only) */
  duration: number | null;
}

/** One link, both sides merged: `a < b`; `a_says` = what `b` is to `a` as `a`'s relations say ("SEQUEL"). */
export interface SagaEdge {
  a: number;
  b: number;
  a_says: string | null;
  b_says: string | null;
  kind: SagaLinkKind;
}

/** A chain anime and the anime hanging off it, oldest first. */
export interface SagaColumn {
  head: number;
  satellites: number[];
}

/** How a line hangs off an earlier one: `from` (in this line) is linked to `to` (earlier, the main line when it can). */
export interface SagaLineLink {
  from: number;
  to: number;
  kind: SagaLinkKind;
}

/** One prequel / sequel chain and the anime hanging off it; the main line first. */
export interface SagaLine {
  /** Story order: prequel → sequel */
  columns: SagaColumn[];
  /** Null for the main line */
  link: SagaLineLink | null;
}

export interface SagaGraph {
  root: number;
  /** The saga's name: its most popular anime */
  title_id: number;
  nodes: SagaNode[];
  edges: SagaEdge[];
  /** The main line first, the others oldest first */
  lines: SagaLine[];
  /** Manga / novels the anime are adapted from */
  sources: MediaRelation[];
  /** Story-linked anime left as end boxes past the walk's size cap */
  unwalked: number;
  /** The walk stopped at its request cap: calling again continues it */
  more: boolean;
  requests: number;
  error: string | null;
}

export interface SagaRequest {
  /** End boxes to walk */
  expand?: number[];
  /** Fetch every walked anime again */
  refresh?: boolean;
}

/** One anime of a seasonal listing / of the media metadata store (never a list entry by itself). */
export type SeasonalAnime = AnimeEntry & {
  popularity: number | null;
  metadata: MediaMetadata;
};

export interface WatchStats {
  episodes_last_week: number;
  minutes_last_week: number;
  episodes_prev_week: number;
}

export interface SeasonResult {
  season: string;
  year: number;
  fetched_at: number;
  items: SeasonalAnime[];
  from_cache: boolean;
  /** Served from cache but due for a background refresh */
  stale: boolean;
}

/** One episode airing; `media` carries only the light list fields (never a list entry by itself). */
export interface AiringScheduleItem {
  episode: number;
  /** Unix seconds */
  airing_at: number;
  media: AnimeEntry;
  /** ISO country of origin (`JP`, `CN`, `KR`, …) */
  country: string | null;
}

export interface AiringScheduleResult {
  from: number;
  to: number;
  fetched_at: number;
  /** Sorted by `airing_at` */
  items: AiringScheduleItem[];
  from_cache: boolean;
  /** Served from cache but due for a background refresh */
  stale: boolean;
}

export interface CachedSeason {
  season: string;
  year: number;
  fetched_at: number;
}

export interface BatchAnimeUpdatePatch {
  anime_ids: number[];
  user_status?: string | null;
  user_progress?: number | null;
  progress_delta?: number | null;
  mark_completed_progress?: boolean | null;
  user_score?: number | null;
  user_repeats?: number | null;
  user_notes?: string | null;
  notes_mode?: "replace" | "append" | null;
  user_started_at?: string | null;
  user_completed_at?: string | null;
}

export interface LibraryFolder {
  id: number;
  path: string;
  label: string;
  drive_root: string;
  enabled: boolean;
  file_count: number;
  total_bytes: number;
  last_scanned_at: number | null;
  drive_total_bytes: number;
  drive_free_bytes: number;
}

export interface DriveStorageSummary {
  drive_root: string;
  drive_total_bytes: number;
  drive_free_bytes: number;
  anime_bytes: number;
  anime_file_count: number;
  folder_count: number;
}

/** A library folder that can't be read right now (unplugged drive, network drive offline) */
export interface OfflineFolder {
  folder_id: number;
  /** Unix seconds it went offline */
  since: number;
}

/** `get_library_status`, `library-status-changed` */
export interface LibraryStatus {
  offline: OfflineFolder[];
  /** Entries with files in the folders that changed (event only): refetch these */
  changed_anime_ids: number[];
}

export interface ScanSummary {
  folders_scanned: number;
  total_files_indexed: number;
  newly_parsed: number;
  removed_files?: number;
  matched_files: number;
  elapsed_ms: number;
  /** Entries whose local files or folder changed (refetch only these) */
  changed_anime_ids: number[];
}

/** What a scan is doing with one library folder (`library/progress.rs`) */
export type ScanFolderState = "waiting" | "checking" | "reading" | "done" | "offline" | "lost";

export interface ScanFolderProgress {
  folder_id: number;
  label: string;
  path: string;
  drive_root: string;
  state: ScanFolderState;
  /** Video files found so far */
  files: number;
  /** Video files it had after its previous scan (0: never scanned) */
  last_files: number;
  /** Files and directories in it that couldn't be read */
  unreadable: number;
  /** Unix ms its check started */
  started_at_ms: number | null;
  /** How long it took, once done */
  elapsed_ms: number | null;
}

/** `library-scan-progress`, `get_scan_progress` */
export interface ScanProgress {
  id: number;
  /** `folders`: the watcher rescans some folders on its own */
  kind: "full" | "quick" | "repair" | "folders";
  step: "reading" | "parsing" | "saving" | "matching";
  started_at_ms: number;
  /** Files parsed / matched so far, of `total` (only while that is known) */
  done: number;
  total: number | null;
  folders: ScanFolderProgress[];
  /** Set on a scan's last event */
  result: {
    files: number;
    new_files: number;
    removed_files: number;
    elapsed_ms: number;
    error: string | null;
  } | null;
}

export interface LocalEpisodeFile {
  id: number;
  folder_id: number;
  file_path: string;
  file_name: string;
  drive_root: string;
  file_size: number;
  modified_unix: number;
  parsed_title: string;
  normalized_title: string;
  episode_number: number | null;
  anime_season: number | null;
  release_group: string | null;
  resolution: string | null;
  video_terms: string[];
  audio_terms: string[];
  checksum: string | null;
  matched_anime_id: number | null;
  matched_anime_title: string | null;
  watched: boolean;
  /** Episode number as written in the file name (`episode_number` is the matched anime's episode). */
  parsed_episode: number | null;
  /** What decided the match (`MatchKind` in `db/mod.rs`). */
  match_kind: "alias" | "title" | "folder" | "directory" | "fuzzy" | "relation" | null;
  /** Kind of extra the name says it is; only meaningful when `episode_number` is null. */
  extra_kind: "opening" | "ending" | "preview" | "special" | "recap" | null;
}

export interface PlayerDefinition {
  id: string;
  name: string;
  executables: string[];
  window_classes: string[];
  title_prefixes: string[];
  title_suffixes: string[];
  enabled: boolean;
}

export interface DetectedMediaSession {
  player_id: string;
  player_name: string;
  process_id: number;
  executable_path: string;
  raw_window_title: string;
  cleaned_media_title: string;
  parsed: AnitomyElements;
  matched_anime_id: number | null;
  matched_anime_title: string | null;
  matched_cover_image: string | null;
  matched_current_progress: number | null;
  matched_total_episodes: number | null;
  detected_at_unix: number;
  auto_synced: boolean;
  /** Auto mode: unix second the list update fires (only while the countdown runs) */
  update_due_at: number | null;
  /** Seconds left while the countdown is paused (player not focused); null = not started */
  update_remaining_seconds: number | null;
  /** Manual update mode: the episode can be updated with the "Update" button */
  awaiting_confirmation: boolean;
  /** Auto mode, waiting for the player to close: the countdown finished, the update is held */
  waiting_for_close: boolean;
}

export interface FilenameTestResult {
  parsed: AnitomyElements;
  matched_anime_id: number | null;
  matched_anime_title: string | null;
  matched_cover_image: string | null;
}

/** A general feed: any RSS 2.0 torrent feed (Nyaa, SubsPlease, …). */
export interface TorrentFeed {
  id: number;
  name: string;
  enabled: boolean;
  url: string;
}

/** A search feed: a URL template where `%title%` becomes the searched anime's title. */
export interface SearchFeed {
  id: number;
  name: string;
  url: string;
}

export type TorrentFilterAction = "discard" | "select";

export interface TorrentFilter {
  id: number;
  name: string;
  enabled: boolean;
  action: TorrentFilterAction;
  /** Text query (see QUERY_FIELDS); the form editor edits the same string */
  query: string;
  /** Empty = every release */
  anime_ids: number[];
}

export interface PriorityTier {
  id: number;
  query: string;
  enabled: boolean;
}

export interface PriorityConfig {
  tiers: PriorityTier[];
  /** When no tier matches: pick the best other release (true) or nothing */
  fallback_to_best: boolean;
}

export interface BoardOptions {
  /** List statuses (`PLANNING`, `DROPPED`, …) whose anime get no card; a searched-for anime is still shown */
  hidden_statuses: string[];
  /** Search feed chosen in the dropdown next to the search box; null / deleted = the first one */
  search_feed_id: number | null;
}

/** Ordered release groups for one anime; replaces the global tiers, no fallback */
export interface FansubOverride {
  anime_id: number;
  groups: string[];
}

export type QueryOp = "is" | "gt" | "ge" | "lt" | "le";

export interface QueryRow {
  /** Field name, or `text` / `regex` for bare terms */
  field: string;
  op: QueryOp;
  value: string;
  negate: boolean;
}

export interface ParsedQuery {
  text: string;
  any: boolean;
  rows: QueryRow[];
}

export interface ReleaseTraits {
  codec: "hevc" | "avc" | "av1" | null;
  bit_depth: number | null;
  audio: string[];
  dual_audio: boolean;
  source: "web" | "bd" | "dvd" | "tv" | null;
  resolution: number | null;
  batch: boolean;
  episode: number | null;
  episode_end: number | null;
}

export interface BoardRelease {
  key: string;
  title: string;
  torrent_url: string;
  view_url: string;
  magnet_url: string;
  size_label: string;
  size_bytes: number | null;
  seeders: number;
  leechers: number;
  /** The feed reports seeders / leechers (SubsPlease and most non-Nyaa feeds don't) */
  peers_known: boolean;
  downloads: number;
  pub_unix: number | null;
  trusted: boolean;
  remake: boolean;
  group: string | null;
  parsed_title: string;
  episode: number | null;
  episode_end: number | null;
  traits: ReleaseTraits;
  feeds: string[];
  on_disk: boolean;
  watched: boolean;
  /** Already sent to the torrent app this session */
  sent: boolean;
  discarded_by: string | null;
  selected_by: string | null;
  selected: boolean;
  tier: number | null;
  /** A better tier (or the fansub override) covers this episode */
  outside_tier: boolean;
}

export interface AnimeReleaseCard {
  key: string;
  anime_id: number | null;
  title: string;
  cover: string;
  status: string | null;
  progress: number;
  episodes: number | null;
  on_disk_count: number;
  fansub_override: string[] | null;
  releases: BoardRelease[];
}

export interface TorrentBoard {
  cards: AnimeReleaseCard[];
  tier_labels: string[];
  fetched_at: number | null;
  errors: string[];
  groups: string[];
  /** Selected feeds never fetched yet (the board waits for Refresh) */
  unfetched: string[];
}

export interface BoardSource {
  feed_ids?: number[] | null;
  search?: string | null;
  anime_id?: number | null;
}

export interface DownloadRequest {
  key: string;
  title: string;
  torrent_url: string;
  magnet_url: string;
  anime_id: number | null;
  parsed_title: string;
}

export type TorrentClientKind =
  | "qbittorrent"
  | "utorrent"
  | "deluge_console"
  | "picotorrent"
  | "aria2"
  | "transmission_remote"
  | "generic";

export interface DetectedTorrentApp {
  /** Empty: no app found, the system default handler is used */
  path: string;
  kind: TorrentClientKind;
  label: string;
  /** `remote`: a qBittorrent reached through its Web API */
  source: "custom" | "association" | "registry" | "program_files" | "none" | "remote";
}

/** How Tora signs in to a remote qBittorrent: none (a qui proxy URL), an API key (5.2+), or a username + password */
export type RemoteAuth = "none" | "api_key" | "login";

/** The remote qBittorrent's connection as the frontend sees it: no secrets, the URL's path hidden */
export interface RemoteClientInfo {
  url: string;
  auth: RemoteAuth;
  username: string;
  has_url: boolean;
  has_secret: boolean;
}

/** A connection change; `url` / `secret` left out keep the stored ones */
export interface RemoteClientInput {
  url?: string;
  auth: RemoteAuth;
  username: string;
  secret?: string;
}

/** A folder on this PC and the same folder as the remote qBittorrent sees it */
export interface PathMapping {
  local: string;
  remote: string;
}

export interface DownloadSummary {
  results: { key: string; ok: boolean; message: string; folder: string | null }[];
  app: DetectedTorrentApp;
  bound_anime_ids: number[];
}

export interface SettingsBackupInfo {
  file_name: string;
  created_at: number;
  size_bytes: number;
  summary: string;
}

/** `player_name` of history rows logged from manual progress changes */
export const MANUAL_HISTORY_PLAYER = "Manual";

export interface WatchHistoryEntry {
  id: number;
  anime_id: number | null;
  anime_title: string;
  episode_number: number;
  player_name: string;
  file_name: string;
  scrobbled_to_tracker: boolean;
  timestamp_unix: number;
  /** Correction rows only (a manual progress decrease): progress before; `episode_number` is the new one */
  progress_from: number | null;
}

/** `player_name` of imported AniList rows (History, Stats events) */
export const ANILIST_HISTORY_PLAYER = "AniList";

export type HistorySource = "all" | "local" | "anilist";

/** Keyset position of a History row (pass the last row's to load the next page) */
export interface HistoryCursor {
  ts: number;
  kind: number;
  id: number;
}

/** What a History title search matched (`features/history/titleSearch.ts`) */
export interface HistoryTitleFilter {
  ids: number[];
  /** Logged titles of local rows with no anime id */
  titles: string[];
}

/** One anime's titles in the History; `media_id` is null for a local row with no anime id */
export interface HistoryTitles {
  media_id: number | null;
  titles: string[];
}

export interface HistoryQuery {
  source: HistorySource;
  title_filter?: HistoryTitleFilter | null;
  media_id?: number | null;
  /** Only rows at or after this unix second (the History period) */
  from?: number | null;
  /** Only rows before this unix second */
  to?: number | null;
  before?: HistoryCursor | null;
  limit: number;
}

/** Watched episodes in one local calendar month ("YYYY-MM") */
export interface MonthCount {
  month: string;
  episodes: number;
}

/**
 * One History row: a local scrobble / manual change (`kind` "local", one episode) or an imported AniList
 * activity reduced to the episodes Tora didn't log itself (`episode_from`–`episode_to`, `episode_count`).
 */
export interface HistoryRow {
  kind: "local" | "anilist";
  id: number;
  anime_id: number | null;
  anime_title: string;
  episode_from: number;
  episode_to: number;
  episode_count: number;
  player_name: string;
  file_name: string;
  scrobbled_to_tracker: boolean;
  timestamp_unix: number;
  /** Correction rows only: progress before; `episode_to` is the new one */
  progress_from: number | null;
  rewatch: boolean;
  /** AniList rows: the activity's cover (anime no longer in the list) */
  cover: string | null;
  cursor: HistoryCursor;
}

/** One watched episode of one anime (History's per-anime view) */
export interface TimelineEpisode {
  episode: number;
  timestamp_unix: number;
  source: "player" | "manual" | "anilist";
  player_name: string;
  rewatch: boolean;
  /** AniList merged several episodes into one activity: the time is the activity's */
  batch: boolean;
}

export type HistoryImportStatus = "idle" | "running" | "paused" | "done";

/** The AniList activity import: resume point, progress and what is stored */
export interface AniListHistoryStatus {
  status: HistoryImportStatus;
  /** `createdAt` of the oldest activity read so far */
  cursor: number | null;
  /** Newest activity when the import started (top of the progress bar) */
  newest_at: number | null;
  /** The account's oldest activity (bottom of the progress bar) */
  earliest_at: number | null;
  /** Activities read, status-only ones included */
  fetched: number;
  last_error: string | null;
  started_at: number | null;
  finished_at: number | null;
  last_refreshed_at: number | null;
  /** An import or refresh is running right now */
  active: boolean;
  activity_count: number;
  episode_count: number;
}

/** One watched-episode history row (corrections excluded) */
export interface WatchEvent {
  t: number;
  minutes: number;
  player: string;
}

export interface ReadyToWatch {
  anime_id: number;
  unwatched_on_disk: number;
  /** Episode `progress + 1` is on disk */
  next_episode_on_disk: boolean;
}

/** `get_stats`: list totals, backlog and the last 366 days of watch events (rewatches included) */
export interface ListStats {
  total_entries: number;
  status_counts: Record<string, number>;
  episodes_watched: number;
  minutes_watched: number;
  mean_score: number | null;
  scored_count: number;
  planning_episodes: number;
  planning_minutes: number;
  watching_remaining_episodes: number;
  watching_remaining_minutes: number;
  ready_to_watch: ReadyToWatch[];
  logged_episodes: number;
  first_logged_at: number | null;
  watch_events: WatchEvent[];
}

/** One published Tora release from GitHub (`get_changelog`) */
export interface ReleaseNote {
  /** Version without the leading "v" */
  version: string;
  name: string;
  /** ISO 8601 */
  published_at: string;
  html_url: string;
  /** GitHub-rendered (sanitized) release notes */
  body_html: string;
}

/** The anime-relations data in use */
export interface RelationsInfo {
  /** `last_modified` from the file's meta section (YYYY-MM-DD) */
  last_modified: string;
  rule_count: number;
  source: "embedded" | "downloaded";
}

export interface RelationsUpdatedEvent {
  last_modified: string;
}

export interface AppInfo {
  data_dir: string;
  db_path: string;
  db_size_bytes: number;
  /** Folder of tora.log and its rotated copies */
  log_dir: string;
}

/** One of Tora's processes: the core (tora.exe) or a WebView2 process */
export interface ProcessMemory {
  kind: "core" | "browser" | "renderer" | "gpu" | "utility" | "other";
  pid: number;
  /** What Task Manager's "Memory" column shows */
  private_working_set: number;
  /** Committed private memory (includes pages swapped out) */
  private_bytes: number;
  /** Full working set (includes shared DLL pages) */
  working_set: number;
}

/** How a tracker signs a user in (`AuthMethod` in Rust). */
export type TrackerAuthMethod =
  | { kind: "browser_token"; authorize_url: string }
  /** Authorization code + PKCE, finished on the local listener at `redirect_path` (MyAnimeList) */
  | { kind: "browser_code"; authorize_url: string; redirect_path: string };

/**
 * URL templates of a tracker's public pages: `{id}` is replaced by the id, `{name}` by the URL-encoded name
 * (`trackerLink`). A page the tracker doesn't have is null: show plain text instead of a link.
 */
export interface TrackerLinks {
  anime: string;
  manga: string;
  character: string;
  staff: string;
  user: string;
  /** An anime's full staff list */
  anime_staff: string | null;
  studio: string | null;
  /** Anime of one genre */
  genre: string | null;
  /** Anime with one tag */
  tag: string | null;
}

/** A feature only some trackers have (`TrackerFeature`; labels in `TRACKER_FEATURES`). */
export type TrackerFeature =
  | "airing_schedule"
  | "next_episode"
  | "characters"
  | "staff"
  | "recommendations"
  | "source_material"
  | "custom_lists"
  | "following"
  | "activity_history";

/** A feature a tracker has; `note` says how it falls short when it does. */
export interface FeatureSupport {
  feature: TrackerFeature;
  note: string | null;
}

/** A tracker Tora can sync with (`get_trackers`). */
export interface TrackerDescriptor {
  id: string;
  name: string;
  website_url: string;
  auth: TrackerAuthMethod;
  links: TrackerLinks;
  /** What it has; anything missing is unsupported (never filled in from another tracker) */
  features: FeatureSupport[];
}

/** The signed-in account (never a token). */
export interface AccountInfo {
  tracker: string;
  user_id: number;
  username: string;
  avatar_url: string | null;
}

/** An account with a list on this computer (`get_stored_accounts`; never a token). */
export interface StoredAccount {
  tracker: string;
  user_id: number;
  /** null for an account signed out before names were kept */
  username: string | null;
  avatar_url: string | null;
  /** Its sign-in is saved: switching needs no new sign-in */
  signed_in: boolean;
  /** The account in use */
  active: boolean;
  /** Anime on its list */
  entries: number;
  /** Edits and deletions not sent to the tracker yet (lost if the account is removed) */
  unsent: number;
}

/** `get_tracker_state`: the active tracker (the account's, else the list owner's) and the signed-in account. */
export interface TrackerState {
  tracker: TrackerDescriptor;
  account: AccountInfo | null;
}

export interface AppSettings {
  theme: string;
  accent_color: string;
  view_mode: "grid" | "compact" | "table";
  recognition_enabled: boolean;
  /** Only files in the library start a playback session (anything else counts as nothing playing) */
  recognition_library_only: boolean;
  /** Library folders on network drives are scanned this often, in minutes (0 = never): a mount such as rclone doesn't announce files its server wrote */
  library_network_rescan_minutes: number;
  /** A new session matched to an anime switches to Now Playing */
  now_playing_focus_matched: boolean;
  /** A new session that matched nothing switches to Now Playing */
  now_playing_focus_unmatched: boolean;
  recognition_delay_seconds: number;
  /** "auto": count down, then update the list; "manual": Now Playing offers an Update button */
  update_mode: "auto" | "manual";
  /** Auto mode: hold the update until the media player closes */
  update_wait_for_close: boolean;
  /** Auto mode: the countdown only advances while the media player is focused */
  update_require_focus: boolean;
  /** Show the playing anime as Discord Rich Presence */
  discord_presence_enabled: boolean;
  /** Time-left estimates leave out ~3 min of opening + ending per full-length episode */
  skip_op_ed: boolean;
  custom_media_player_path: string;
  /** Torrent app exe; empty = auto-detect */
  torrent_app_path: string;
  /** qBittorrent --category */
  torrent_category: string;
  /** Default download location (per-anime subfolders are created inside) */
  torrent_download_folder: string;
  torrent_create_subfolder: boolean;
  /** Background feed refresh in minutes (0 = manual only) */
  torrent_refresh_minutes: number;
  /** Send auto-selected releases after a background refresh */
  torrent_auto_download: boolean;
  /** Where downloads go: the torrent app on this PC, or a qBittorrent's Web API */
  torrent_send_to: "app" | "remote";
  /** Folders on this PC → the same folders on the remote qBittorrent */
  torrent_path_mappings: PathMapping[];
  players: PlayerDefinition[];
  /** Which title the UI shows; missing English / Native titles fall back to Romaji */
  title_language: TitleLanguage;
  /** What double-click / Enter open in browsing views; Space and Ctrl+click open the other one */
  open_anime_with: "page" | "quick_edit";
  /** BCP 47 locale for dates and times; empty = the Windows regional locale */
  date_locale: string;
  time_format: TimeFormat;
  /** Check GitHub for a new Tora release and newer anime relations on startup */
  check_updates_on_startup: boolean;
  /** Imported AniList activity is shown and kept up to date after each sync */
  anilist_history_enabled: boolean;
  /** System tray icon; minimize / close to tray need it */
  tray_icon_enabled: boolean;
  minimize_to_tray: boolean;
  close_to_tray: boolean;
  /** Windows startup entry */
  start_with_windows: boolean;
  /** Launched with Windows: stay hidden in the tray */
  start_hidden: boolean;
  /** Stored settings were unreadable; defaults are in use until a backup is restored */
  settings_recovered?: boolean;
}

export type TitleLanguage = "romaji" | "english" | "native";

/** `auto` = the clock the date locale uses */
export type TimeFormat = "auto" | "24h" | "12h";

export interface SyncSummary {
  added: number;
  updated_from_remote: number;
  kept_local: number;
  deleted: number;
  pushed: number;
  push_failed: number;
  remote_deleted: number;
  deletion_skipped_reason: string | null;
  // Entries added or changed by this sync (full rows)
  changed: AnimeEntry[];
  // Local entry ids deleted by this sync (missing on AniList)
  removed_ids: number[];
  // Custom list names or memberships changed: refetch getCustomLists
  custom_lists_changed: boolean;
  // The AniList score format after this pull (`ScoreFormat` in lib/scores)
  score_format: string | null;
}

// AniList custom lists, kept apart from AnimeEntry so search and matching never see them
export interface CustomListMember {
  anime_id: number;
  // In the user's list order
  lists: string[];
  hidden_from_status_lists: boolean;
}

export interface CustomListsState {
  // List names in the user's AniList order
  names: string[];
  // Entries in at least one list or hidden from status lists
  members: CustomListMember[];
}

// One membership edit applied to every id
export interface CustomListChange {
  anime_ids: number[];
  toggles: { name: string; enabled: boolean }[];
  hidden_from_status_lists?: boolean | null;
}

export interface SyncStatus {
  in_progress: boolean;
  last_synced_at: number | null;
  pending_count: number;
  pending_deletions: number;
  /** What the running pull is doing */
  progress: SyncProgress | null;
}

/** `tracker-sync-progress`; ends with `tracker-list-synced` / `tracker-sync-failed` */
export interface SyncProgress {
  reason: string;
  step: "connecting" | "sending" | "fetching" | "merging" | "details";
  started_at_ms: number;
  /** Changes sent, list entries received or details fetched so far */
  done: number;
  total: number | null;
  /** The tracker asked to wait (rate limit): unix ms the next try goes out */
  waiting_until_ms: number | null;
}

export interface TrackerSyncStartedEvent {
  reason: "startup" | "manual" | "post_auth" | string;
}

export interface TrackerSyncFailedEvent {
  reason: string;
  message: string;
}

export interface TrackerSyncErrorEvent {
  anime_id: number | null;
  media_id: number | null;
  title: string;
  kind: "network" | "rate_limited" | "unauthorized" | "not_found" | "api" | string;
  message: string;
  operation: "save" | "delete" | string;
}

export interface TrackerEntrySyncedEvent {
  entry: AnimeEntry;
}

/** The background refresh sent new episodes to the torrent app */
export interface TorrentAutoDownloadedEvent {
  count: number;
  failed: string[];
  /** Anime whose `custom_folder` was set to their new download folder */
  bound_anime_ids?: number[];
}

/** Result of `sign_out_tracker`: queued changes are sent one last time before the account is forgotten. */
export interface SignOutOutcome {
  pushed: number;
  deleted: number;
  /** Changes still queued; they are sent when the same account signs in again. */
  unsent: number;
}

/** A different account (another user or another tracker) signed in: the previous account's list data was wiped. */
export interface TrackerAccountSwitchedEvent {
  previous_tracker: string | null;
  previous_user_id: number | null;
  tracker: string;
  user_id: number;
  username: string;
  /** The account had no data on this device yet (its list arrives with the next sync). */
  new_account: boolean;
}

export interface ThemePreset {
  id: string;
  name: string;
  isDark: boolean;
  previewBg: string;
  previewCard: string;
  defaultAccent: string;
}
