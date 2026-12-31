import { invoke as tauriInvoke, InvokeArgs } from "@tauri-apps/api/core";
import {
  AccountInfo,
  AiringScheduleResult,
  AnimeEntry,
  AnimePageData,
  AnimePageRequest,
  AppInfo,
  AppSettings,
  BatchAnimeUpdatePatch,
  CachedSeason,
  CustomListChange,
  CustomListsState,
  DetectedMediaSession,
  DriveStorageSummary,
  FilenameTestResult,
  LibraryFolder,
  LibraryStatus,
  ScanProgress,
  ListStats,
  LocalEpisodeFile,
  RelationsInfo,
  ReleaseNote,
  ScanSummary,
  SeasonalAnime,
  SeasonResult,
  SignOutOutcome,
  SyncStatus,
  SyncSummary,
  BoardOptions,
  BoardSource,
  DetectedTorrentApp,
  RemoteClientInfo,
  RemoteClientInput,
  DownloadRequest,
  DownloadSummary,
  FansubOverride,
  ParsedQuery,
  PriorityConfig,
  ProcessMemory,
  SearchFeed,
  SettingsBackupInfo,
  TorrentBoard,
  TorrentFeed,
  TorrentFilter,
  TrackerDescriptor,
  StoredAccount,
  TrackerState,
  WatchHistoryEntry,
  WatchStats,
  AniListHistoryStatus,
  HistoryQuery,
  HistoryTitleFilter,
  HistoryTitles,
  HistoryRow,
  HistorySource,
  MonthCount,
  TimelineEpisode,
  MediaDetails,
  SagaGraph,
  SagaRequest,
} from "./types";
import { errorText, log } from "./log";

/** The last failure logged per command, so a repeating failure is logged once a minute */
const lastFailure = new Map<string, { text: string; at: number }>();

/**
 * Every command goes through here. Failures are logged with the command name only (never the
 * arguments: tokens, notes) and rethrown unchanged.
 */
function invoke<T>(cmd: string, args?: InvokeArgs): Promise<T> {
  return tauriInvoke<T>(cmd, args).catch((e: unknown) => {
    const text = errorText(e);
    const now = Date.now();
    const last = lastFailure.get(cmd);
    if (!last || last.text !== text || now - last.at > 60_000) {
      lastFailure.set(cmd, { text, at: now });
      log.warn("api", `${cmd} failed`, e);
    }
    throw e;
  });
}

export const toraApi = {
  getAnimeList: () => invoke<AnimeEntry[]>("get_anime_list"),

  /** Only these entries (missing ids are skipped) */
  getAnimeEntries: (ids: number[]) => invoke<AnimeEntry[]>("get_anime_entries", { ids }),

  updateAnimeEntry: (params: {
    animeId: number;
    userStatus: string;
    userProgress: number;
    userScore: number;
    userRepeats: number;
    userNotes: string;
    customFolder?: string | null;
    /** Replaces the user's custom aliases (AniList synonyms are kept) */
    synonyms?: string[] | null;
    userStartedAt?: string | null;
    userCompletedAt?: string | null;
  }) => invoke<AnimeEntry>("update_anime_entry", params),

  batchUpdateAnimeEntries: (patch: BatchAnimeUpdatePatch) =>
    invoke<AnimeEntry[]>("batch_update_anime_entries", { patch }),

  getCustomLists: () => invoke<CustomListsState>("get_custom_lists"),

  // The list owner's AniList score format ("POINT_10_DECIMAL", …); pulls keep it current
  getScoreFormat: () => invoke<string>("get_score_format"),

  // The anime page: characters, staff, recommendations (stored, refreshed by age) and followed users
  getAnimePage: (anilistId: number, request: AnimePageRequest) =>
    invoke<AnimePageData>("get_anime_page", { anilistId, request }),
  loadMoreCharacters: (anilistId: number) => invoke<MediaDetails>("load_more_characters", { anilistId }),
  // An anime's franchise graph: stored rows, one batched request per ring for missing / old ones
  getSaga: (anilistId: number, request: SagaRequest) => invoke<SagaGraph>("get_saga", { anilistId, request }),

  // Preferred release per anime (`src/lib/releases.ts` keys): local only, never sent to AniList
  getReleasePreferences: () => invoke<Record<string, string>>("get_release_preferences"),
  setReleasePreference: (animeId: number, release: string | null) =>
    invoke<void>("set_release_preference", { animeId, release }),

  // Seasons "Not interested": local only, never sent to AniList
  getNotInterested: () => invoke<number[]>("get_not_interested"),
  setNotInterested: (animeIds: number[], hidden: boolean) =>
    invoke<void>("set_not_interested", { animeIds, hidden }),

  // Add to / remove from custom lists or toggle "hidden from status lists"; queued and pushed like any edit
  setAnimeCustomLists: (change: CustomListChange) =>
    invoke<CustomListsState>("set_anime_custom_lists", { change }),

  // Create a custom list on AniList right away (signed in only, not queued)
  createCustomList: (name: string) => invoke<CustomListsState>("create_custom_list", { name }),

  // Delete a custom list on AniList right away; its anime stay on the list (signed in only, not queued)
  deleteCustomList: (name: string) => invoke<CustomListsState>("delete_custom_list", { name }),

  // Rename a custom list on AniList right away; its anime stay in it (signed in only, not queued)
  renameCustomList: (old: string, name: string) =>
    invoke<CustomListsState>("rename_custom_list", { old, new: name }),

  batchDeleteAnimeEntries: (animeIds: number[]) =>
    invoke<void>("batch_delete_anime_entries", { animeIds }),

  addOrUpsertAnime: (entry: AnimeEntry) =>
    invoke<AnimeEntry>("add_or_upsert_anime", { entry }),

  deleteAnimeEntry: (animeId: number) =>
    invoke<void>("delete_anime_entry", { animeId }),

  getTrackers: () => invoke<TrackerDescriptor[]>("get_trackers"),

  /** The active tracker and the signed-in account (never a token) */
  getTrackerState: () => invoke<TrackerState>("get_tracker_state"),

  /** Fetches the signed-in account's name and avatar again */
  refreshTrackerProfile: () => invoke<AccountInfo | null>("refresh_tracker_profile"),

  /** Starts signing in to `tracker`; browser flows finish with `tracker-auth-updated` */
  startTrackerSignIn: (tracker: string) => invoke<void>("start_tracker_sign_in", { tracker }),
  /** Accounts with a list on this computer (never a token) */
  getStoredAccounts: () => invoke<StoredAccount[]>("get_stored_accounts"),
  /** Switch to an account with its saved sign-in (`tracker-account-switched` follows) */
  switchTrackerAccount: (tracker: string, userId: number) =>
    invoke<AccountInfo>("switch_tracker_account", { tracker, userId }),
  /** Delete another account's database from this computer (never the account in use) */
  removeStoredAccount: (tracker: string, userId: number) =>
    invoke<void>("remove_stored_account", { tracker, userId }),

  // Flushes queued pushes/deletes, then pulls the signed-in user's list from the tracker
  syncTrackerList: () => invoke<SyncSummary>("sync_tracker_list"),

  getSyncStatus: () => invoke<SyncStatus>("get_sync_status"),

  searchRemoteAnime: (params: {
    query: string;
    season?: string | null;
    year?: number | null;
  }) => invoke<AnimeEntry[]>("search_remote_anime", params),

  // Every anime of a season; cached in SQLite, refetched only when forced (or stale, by the caller)
  getSeason: (params: { season: string; year: number; forceRefresh?: boolean }) =>
    invoke<SeasonResult>("get_season", {
      season: params.season,
      year: params.year,
      forceRefresh: params.forceRefresh ?? false,
    }),

  listCachedSeasons: () => invoke<CachedSeason[]>("list_cached_seasons"),

  // Every episode airing in [from, to) (unix seconds); cached per range, refetched when forced (or stale, by the caller)
  getAiringSchedule: (params: { from: number; to: number; forceRefresh?: boolean }) =>
    invoke<AiringScheduleResult>("get_airing_schedule", {
      from: params.from,
      to: params.to,
      forceRefresh: params.forceRefresh ?? false,
    }),

  getLibraryFolders: () => invoke<LibraryFolder[]>("get_library_folders"),

  addLibraryFolder: (path: string, label?: string) =>
    invoke<LibraryFolder[]>("add_library_folder", { path, label }),

  removeLibraryFolder: (folderId: number) =>
    invoke<LibraryFolder[]>("remove_library_folder", { folderId }),

  getDriveSummaries: () => invoke<DriveStorageSummary[]>("get_drive_summaries"),

  scanLibrary: () => invoke<ScanSummary>("scan_library"),

  quickScanLibrary: () => invoke<ScanSummary>("quick_scan_library"),

  /** The library scan running right now, if any (`library-scan-progress` sends the rest) */
  getScanProgress: () => invoke<ScanProgress | null>("get_scan_progress"),

  getLibraryStatus: () => invoke<LibraryStatus>("get_library_status"),

  /** Checks the offline library folders now; one that is back arrives as `library-status-changed` */
  retryOfflineFolders: () => invoke<void>("retry_offline_folders"),

  getLocalEpisodes: (animeId?: number | null) =>
    invoke<LocalEpisodeFile[]>("get_local_episodes", {
      animeId: animeId ?? null,
    }),

  bindTitleAlias: (normalizedAlias: string, animeId: number) =>
    invoke<number>("bind_title_alias", { normalizedAlias, animeId }),

  playEpisodeFile: (filePath: string) =>
    invoke<string>("play_episode_file", { filePath }),

  revealInExplorer: (filePath: string) =>
    invoke<void>("reveal_in_explorer", { filePath }),

  createDemoLibraryFiles: () =>
    invoke<ScanSummary>("create_demo_library_files"),

  testParseFilename: (input: string) =>
    invoke<FilenameTestResult>("test_parse_filename", { input }),

  dismissPlaybackSession: () => invoke<void>("dismiss_playback_session"),

  /** Manual update mode: update the list to the detected episode */
  confirmPlaybackUpdate: () => invoke<DetectedMediaSession | null>("confirm_playback_update"),

  /** What is playing right now; changes arrive as `playback-changed` */
  getPlaybackSession: () => invoke<DetectedMediaSession | null>("get_playback_session"),

  linkDetectedEpisodeToAnime: (animeId: number, aliasTitle: string) =>
    invoke<DetectedMediaSession | null>("link_detected_episode_to_anime", {
      animeId,
      aliasTitle,
    }),

  getWatchHistory: (limit = 100, offset = 0) =>
    invoke<WatchHistoryEntry[]>("get_watch_history", { limit, offset }),

  getWatchStats: () => invoke<WatchStats>("get_watch_stats"),

  /** `includeAnilist`: imported AniList episodes Tora didn't log count too */
  getStats: (includeAnilist = false) => invoke<ListStats>("get_stats", { includeAnilist }),

  /** One page of History (newest first; pass the last row's `cursor` as `before` for the next) */
  listHistory: (query: HistoryQuery) => invoke<HistoryRow[]>("list_history", { query }),

  /** Watched episodes per local month (History period picker), same source and title filter as the list */
  getHistoryMonthCounts: (source: HistorySource, titleFilter: HistoryTitleFilter | null) =>
    invoke<MonthCount[]>("get_history_month_counts", { source, titleFilter }),

  /** The titles of every anime in the History, for the fuzzy title search */
  getHistoryTitles: () => invoke<HistoryTitles[]>("get_history_titles"),

  getHistoryTimeline: (mediaId: number) => invoke<TimelineEpisode[]>("get_history_timeline", { mediaId }),

  getAniListHistoryStatus: () => invoke<AniListHistoryStatus>("get_anilist_history_status"),

  /** Start or resume the AniList activity import (progress arrives as `anilist-history-progress`) */
  startAniListHistoryImport: () => invoke<AniListHistoryStatus>("start_anilist_history_import"),

  pauseAniListHistoryImport: () => invoke<void>("pause_anilist_history_import"),

  /** Fetch activity newer than the stored history; how many activities were new or changed */
  refreshAniListHistory: () => invoke<number>("refresh_anilist_history"),

  clearAniListHistory: () => invoke<void>("clear_anilist_history"),

  /** The Windows regional locale ("es-ES"); empty if unknown */
  getSystemLocale: () => invoke<string>("get_system_locale"),

  getAppInfo: () => invoke<AppInfo>("get_app_info"),

  /** The last `lines` lines of tora.log */
  getRecentLogs: (lines: number) => invoke<string>("get_recent_logs", { lines }),

  /** Memory of tora.exe and each WebView2 process (core first) */
  getProcessMemory: () => invoke<ProcessMemory[]>("get_process_memory"),

  /** Download anime-relations from GitHub; the new `last_modified` when it was newer (also emits `relations-updated`). */
  checkRelationsUpdate: () => invoke<string | null>("check_relations_update"),

  getRelationsInfo: () => invoke<RelationsInfo>("get_relations_info"),

  /** Published Tora releases from GitHub, newest first. */
  getChangelog: () => invoke<ReleaseNote[]>("get_changelog"),

  /** Stored metadata (tags, studios, rankings…); fetched from AniList only if none is stored yet. */
  getMediaMetadata: (anilistId: number) =>
    invoke<SeasonalAnime | null>("get_media_metadata", { anilistId }),

  /** Torrents board from the RAM cache; feeds are fetched only when uncached or with `force`. */
  getTorrentBoard: (source: BoardSource, force = false) =>
    invoke<TorrentBoard>("get_torrent_board", { source, force }),

  downloadReleases: (releases: DownloadRequest[]) =>
    invoke<DownloadSummary>("download_releases", { releases }),

  getTorrentFeeds: () => invoke<TorrentFeed[]>("get_torrent_feeds"),

  saveTorrentFeeds: (feeds: TorrentFeed[]) =>
    invoke<TorrentFeed[]>("save_torrent_feeds", { feeds }),

  getTorrentSearchFeeds: () => invoke<SearchFeed[]>("get_torrent_search_feeds"),

  saveTorrentSearchFeeds: (feeds: SearchFeed[]) =>
    invoke<SearchFeed[]>("save_torrent_search_feeds", { feeds }),

  getTorrentFilters: () => invoke<TorrentFilter[]>("get_torrent_filters"),

  saveTorrentFilters: (filters: TorrentFilter[]) =>
    invoke<TorrentFilter[]>("save_torrent_filters", { filters }),

  getTorrentPriority: () => invoke<PriorityConfig>("get_torrent_priority"),

  saveTorrentPriority: (priority: PriorityConfig) =>
    invoke<PriorityConfig>("save_torrent_priority", { priority }),

  getTorrentFansubs: () => invoke<FansubOverride[]>("get_torrent_fansubs"),

  /** Replaces one anime's fansub list; an empty list removes the override. */
  setAnimeFansubs: (animeId: number, groups: string[]) =>
    invoke<FansubOverride[]>("set_anime_fansubs", { animeId, groups }),

  getTorrentBoardOptions: () => invoke<BoardOptions>("get_torrent_board_options"),

  saveTorrentBoardOptions: (options: BoardOptions) =>
    invoke<BoardOptions>("save_torrent_board_options", { options }),

  parseTorrentQuery: (query: string) =>
    invoke<ParsedQuery>("parse_torrent_query", { query }),

  detectTorrentApp: (customPath?: string) =>
    invoke<DetectedTorrentApp>("detect_torrent_app", { customPath: customPath ?? null }),

  getTorrentRemote: () => invoke<RemoteClientInfo>("get_torrent_remote"),

  saveTorrentRemote: (input: RemoteClientInput) => invoke<RemoteClientInfo>("save_torrent_remote", { input }),

  /** qBittorrent's version, or the reason it can't be reached */
  testTorrentRemote: () => invoke<string>("test_torrent_remote"),

  listSettingsBackups: () => invoke<SettingsBackupInfo[]>("list_settings_backups"),

  backupSettingsNow: () => invoke<SettingsBackupInfo[]>("backup_settings_now"),

  restoreSettingsBackup: (fileName: string) =>
    invoke<AppSettings>("restore_settings_backup", { fileName }),

  getAppSettings: () => invoke<AppSettings>("get_app_settings"),

  saveAppSettings: (settings: AppSettings) =>
    invoke<AppSettings>("save_app_settings", { settings }),


  signOutTracker: () => invoke<SignOutOutcome>("sign_out_tracker"),

  openExternalUrl: (url: string) => invoke<void>("open_external_url", { url }),
};
