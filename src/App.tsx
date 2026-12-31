import React, { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { AccountInfo, AnimeEntry, AppSettings, DetectedMediaSession, ScanSummary, TrackerFeature, TrackerState } from "@/lib/types";
import { toraApi } from "@/lib/api";
import { applyThemeToDocument } from "@/lib/theme";
import { plural } from "@/lib/format";
import { SEASONS, SeasonName } from "@/lib/seasons";
import { WATCHLIST_TABS } from "@/lib/status";
import { animeTitle, setCurrentTitleLanguage, TitleLanguageContext } from "@/contexts/titles";
import { setDateSettings } from "@/lib/dates";
import { CustomListsContext } from "@/contexts/customLists";
import { ToastContext } from "@/contexts/toast";
import { ScoreFormatContext } from "@/contexts/scoreFormat";
import { OfflineFoldersContext, offlineFolderMap } from "@/contexts/library";
import { TrackerContext, TrackerContextValue, trackerSupports } from "@/contexts/tracker";
import { trackerLink } from "@/lib/trackers";
import { DEFAULT_SCORE_FORMAT, parseScoreFormat, ScoreFormat } from "@/lib/scores";
import { AnimeActions, AnimeActionsContext } from "@/contexts/animeActions";
import { NAV_ITEMS, NavTab, tabAvailable } from "@/app/nav";
import { captureView, NavCapture, NavLocation, sameLocation } from "@/app/navigation";
import { useNavHistory } from "@/app/useNavHistory";
import { Navigation, NavigationContext } from "@/contexts/navigation";
import { Sidebar } from "@/app/Sidebar";
import { NowPlayingBanner } from "@/app/NowPlayingBanner";
import { SignOutModal } from "@/app/SignOutModal";
import { ShortcutsModal } from "@/app/ShortcutsModal";
import { ChangelogModal } from "@/app/ChangelogModal";
import { UpdatePromptModal } from "@/app/UpdatePromptModal";
import { useAppUpdater } from "@/app/useAppUpdater";
import { Toast, useToastState } from "@/app/Toast";
import { ActivityToast, scanResultText } from "@/app/ActivityToast";
import { onScanProgress, onSyncProgress, revealScan, seedScan } from "@/app/activityStore";
import { playRewatchStart } from "@/lib/anime";
import { useAnimeList } from "@/app/useAnimeList";
import { useEpisodeStepper } from "@/app/useEpisodeStepper";
import { useCustomListsState } from "@/app/useCustomListsState";
import { useAniListHistoryState } from "@/app/useAniListHistory";
import { AniListHistoryContext } from "@/contexts/anilistHistory";
import { AniListImportModal } from "@/features/history/AniListImportModal";
import { useTrackerSync } from "@/app/useTrackerSync";
import { usePlaybackSession } from "@/app/usePlaybackSession";
import { useAppEvents } from "@/app/useAppEvents";
import { useGlobalShortcuts } from "@/app/useGlobalShortcuts";
import { useModifierHint } from "@/app/useModifierHint";
import { useBrowserGuards } from "@/app/useBrowserGuards";
import { buildPaletteCommands } from "@/app/paletteCommands";
import { useWatchlist } from "@/features/watchlist/useWatchlist";
import { ViewMode, WatchlistView } from "@/features/watchlist/WatchlistView";
import type { WatchlistNav } from "@/features/watchlist/VirtualWatchlist";
import { AnimeDetailModal } from "@/features/detail/AnimeDetailModal";
import type { EntryCallbacks } from "@/features/anime/AnimePage";
import { AnimePageView } from "@/features/anime/AnimePageView";
import { SagaView } from "@/features/saga/SagaView";
import { forgetSaga } from "@/features/saga/useSagaData";
import { reloadReleasePreferences } from "@/lib/releases";
import { CommandPalette, forgetRecentAnime } from "@/features/palette/CommandPalette";
import { CLOSE_MENUS_EVENT } from "@/components/FloatingQuickMenu";
import { TorrentsRequest, TorrentsView } from "@/features/torrents/TorrentsView";
import { NowPlayingView } from "@/features/nowplaying/NowPlayingView";
import { followRenamedNowPlayingList } from "@/features/nowplaying/NowPlayingDashboard";
import { HistoryView } from "@/features/history/HistoryView";
import { StatsView } from "@/features/stats/StatsView";
import { SeasonRequest, SeasonsView } from "@/features/seasons/SeasonsView";
import type { HistoryRequest } from "@/features/history/period";
import { ScheduleRequest, ScheduleView } from "@/features/schedule/ScheduleView";
import { SearchRequest, SearchView } from "@/features/search/SearchView";
import type { SettingsSection } from "@/features/settings/SettingsView";
import { SettingsModal } from "@/features/settings/SettingsModal";
import { log } from "@/lib/log";
import { ErrorBoundary } from "@/app/ErrorBoundary";

export const App: React.FC = () => {
  const mainScrollRef = useRef<HTMLElement | null>(null);
  const watchlistSearchRef = useRef<HTMLInputElement | null>(null);
  const watchlistNavRef = useRef<WatchlistNav | null>(null);
  const [activeTab, setActiveTabState] = useState<NavTab>("watchlist");
  // The full anime page, shown in place of the tab content; any tab change closes it
  const [animePage, setAnimePage] = useState<AnimeEntry | null>(null);
  // The saga view (its root anime), a sheet like the anime page; one of the two at a time
  const [saga, setSaga] = useState<AnimeEntry | null>(null);
  const sheetOpen = animePage !== null || saga !== null;
  // A tab the active tracker can't back (Schedule without an airing schedule) shows the list instead
  const setActiveTab = (tab: NavTab) => {
    setAnimePage(null);
    setSaga(null);
    setActiveTabState(tabAvailable(tab, supports) ? tab : "watchlist");
  };
  const [settings, setSettings] = useState<AppSettings | null>(null);
  // The active tracker and the signed-in account (never a token)
  const [trackerState, setTrackerState] = useState<TrackerState | null>(null);
  const trackerContext = useMemo<TrackerContextValue>(
    () => ({ tracker: trackerState?.tracker ?? null, account: trackerState?.account ?? null }),
    [trackerState]
  );
  const trackerName = trackerState?.tracker.name ?? "your tracker";
  const supports = (feature: TrackerFeature) => trackerSupports(trackerState?.tracker ?? null, feature);
  // Switched to a tracker that can't back the open tab: the list instead
  useEffect(() => {
    if (!tabAvailable(activeTab, supports)) setActiveTabState("watchlist");
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [trackerState, activeTab]);
  const setAccount = (account: AccountInfo | null) =>
    setTrackerState((prev) => (prev ? { ...prev, account } : prev));
  const reloadTrackerState = () =>
    toraApi
      .getTrackerState()
      .then(setTrackerState)
      .catch(() => { });
  const titleLanguage = settings?.title_language ?? "romaji";
  setCurrentTitleLanguage(titleLanguage);
  const [systemLocale, setSystemLocale] = useState("");
  setDateSettings(settings?.date_locale, systemLocale, settings?.time_format);
  const titleOf = useCallback((a: AnimeEntry) => animeTitle(a, titleLanguage), [titleLanguage]);

  /* useBrowserGuards(); */ // Disabled for now since it has to be checked
  const [toast, showToast] = useToastState();
  const updater = useAppUpdater(showToast, settings ? settings.check_updates_on_startup !== false : null);
  const list = useAnimeList(showToast, titleOf);
  const { animeList, selectedAnime, setSelectedAnime } = list;
  const stepper = useEpisodeStepper(list.replaceEntries, showToast, titleOf);
  const customLists = useCustomListsState(animeList);
  const anilistHistory = useAniListHistoryState(
    settings,
    supports("activity_history"),
    (next) => handleUpdateSettings(next),
    showToast
  );
  const watchlist = useWatchlist({
    animeList,
    stepSnapshots: stepper.snapshots,
    customListMembers: customLists.members,
    customListNames: customLists.names,
    hiddenFromStatusIds: customLists.hiddenFromStatusIds,
    titleOf,
    skipOpEd: settings?.skip_op_ed ?? false,
  });

  // Hand-over requests to other tabs; `nonce` makes the same request apply again
  const [torrentSearch, setTorrentSearch] = useState<TorrentsRequest | null>(null);
  // Settings modal: open, at the requested section (null = Appearance)
  const [settingsOpen, setSettingsOpen] = useState(false);
  const [settingsRequest, setSettingsRequest] = useState<{ section: SettingsSection; nonce: number } | null>(null);
  const [seasonRequest, setSeasonRequest] = useState<SeasonRequest | null>(null);
  const [historyRequest, setHistoryRequest] = useState<HistoryRequest | null>(null);
  const [scheduleRequest, setScheduleRequest] = useState<ScheduleRequest | null>(null);
  const [scoreFormat, setScoreFormat] = useState<ScoreFormat>(DEFAULT_SCORE_FORMAT);
  const [offlineFolders, setOfflineFolders] = useState<ReadonlyMap<number, number>>(() => new Map());
  // Kept after it is handled: the Search tab searches it again when it mounts
  const [globalSearch, setGlobalSearch] = useState<SearchRequest | null>(null);

  // Back / forward: every jump between pages (tab, drawer, a view's own page) pushes where it left
  const nav = useNavHistory();
  const [scrollRestore, setScrollRestore] = useState<{ top: number; nonce: number } | null>(null);

  // Where the user is now: the tab's own state (registered by its view), the drawer and the scroll
  const currentLocation = (): NavLocation => {
    const captured: NavCapture =
      activeTab === "watchlist"
        ? {
          view: {
            tab: "watchlist",
            status: watchlist.statusFilter,
            customList: watchlist.customListFilter,
            search: watchlist.searchQuery,
          },
        }
        : captureView(activeTab) ?? { view: { tab: activeTab } as NavLocation["view"] };
    return {
      ...captured,
      drawer: selectedAnime,
      drawerInList: selectedAnime !== null && animeList.some((a) => a.id === selectedAnime.id),
      page: animePage,
      pageInList: animePage !== null && animeList.some((a) => a.id === animePage.id),
      saga,
      scrollTop: mainScrollRef.current?.scrollTop ?? 0,
    };
  };
  const currentLocationRef = useRef(currentLocation);
  currentLocationRef.current = currentLocation;
  // Before every jump; stable, so views can call it from the navigation context
  const remember = useCallback(() => nav.push(currentLocationRef.current()), [nav.push]);
  const navigation = useMemo<Navigation>(() => ({ remember }), [remember]);
  const listById = useMemo(() => new Map(animeList.map((a) => [a.id, a])), [animeList]);
  useEffect(() => {
    if (mainScrollRef.current) mainScrollRef.current.inert = sheetOpen;
  }, [sheetOpen]);

  // Back / forward: each view takes its state back through its own request
  const applyLocation = (loc: NavLocation) => {
    closeTransientLayers();
    const { view, cache } = loc;
    const nonce = Date.now();
    // A view that registered nothing (it failed to render) only gets its tab back
    if (Object.keys(view).length > 1) {
      switch (view.tab) {
        case "watchlist":
          watchlist.restoreView(view.status, view.customList, view.search);
          break;
        case "history":
          setHistoryRequest({
            period: view.period,
            source: view.source,
            search: view.search,
            anime: view.anime,
            cache: cache?.tab === "history" ? { rows: cache.rows, hasMore: cache.hasMore } : undefined,
            nonce,
          });
          break;
        case "seasons":
          setSeasonRequest({ season: view.season, year: view.year, filter: view.filter, nonce });
          break;
        case "search":
          setGlobalSearch({
            query: view.query,
            cache: cache?.tab === "search" ? { results: cache.results, searched: cache.searched } : undefined,
            nonce,
          });
          break;
        case "torrents":
          setTorrentSearch({ search: view.search, subTab: view.subTab, nonce });
          break;
        case "schedule":
          setScheduleRequest({ weekStart: view.weekStart, nonce });
          break;
      }
    }
    setActiveTab(view.tab);
    // The entry's current copy; a list entry removed since then stays closed, a remote anime opens as it was
    const fresh = loc.drawer && animeList.find((a) => a.id === loc.drawer!.id);
    setSelectedAnime(fresh || (loc.drawer && !loc.drawerInList ? loc.drawer : null));
    const freshPage = loc.page && animeList.find((a) => a.id === loc.page!.id);
    setAnimePage(freshPage || (loc.page && !loc.pageInList ? loc.page : null));
    setSaga(loc.saga ?? null);
    setScrollRestore({ top: loc.scrollTop, nonce });
  };

  const stepNav = (dir: "back" | "forward") => {
    const target = nav.step(dir, currentLocation());
    if (target) applyLocation(target);
  };

  // Scroll back once the restored view is tall enough (it may still be loading or measuring);
  // any scroll input from the user stops it
  useEffect(() => {
    const el = mainScrollRef.current;
    if (!scrollRestore || !el) return;
    const { top } = scrollRestore;
    let frames = 0;
    let settled = 0;
    let raf = 0;
    const stop = () => {
      cancelAnimationFrame(raf);
      for (const type of ["wheel", "mousedown", "keydown", "touchstart"]) el.removeEventListener(type, stop);
    };
    const tick = () => {
      el.scrollTop = top;
      settled = Math.abs(el.scrollTop - top) < 1 ? settled + 1 : 0;
      if (settled >= 3 || ++frames > 90) return stop();
      raf = requestAnimationFrame(tick);
    };
    for (const type of ["wheel", "mousedown", "keydown", "touchstart"]) el.addEventListener(type, stop, { passive: true });
    raf = requestAnimationFrame(tick);
    return stop;
  }, [scrollRestore]);

  // Tooltip of the Back / Forward buttons
  const locationLabel = (loc: NavLocation | undefined) => {
    if (!loc) return null;
    const tab = NAV_ITEMS.find((t) => t.id === loc.view.tab)?.label ?? loc.view.tab;
    const anime = loc.view.tab === "history" && loc.view.anime ? loc.view.anime.title : null;
    const drawer = loc.drawer ? titleOf(loc.drawer) : null;
    const sheet = loc.page ? titleOf(loc.page) : loc.saga ? `${titleOf(loc.saga)} saga` : null;
    return [tab, anime, sheet, drawer].filter(Boolean).join(" · ");
  };
  const backLabel = locationLabel(nav.back[nav.back.length - 1]);
  const forwardLabel = locationLabel(nav.forward[nav.forward.length - 1]);

  const [cmdOpen, setCmdOpen] = useState(false);
  // Command palette text; kept across opens
  const [cmdQuery, setCmdQuery] = useState("");
  const [signOutModalOpen, setSignOutModalOpen] = useState(false);
  const [shortcutsOpen, setShortcutsOpen] = useState(false);
  const showShortcutHints = useModifierHint("Control");
  const showAltKeyHints = useModifierHint("Alt");
  const [isAuthorizing, setIsAuthorizing] = useState(false);
  // When the last account switch was announced: the sign-in event right after it adds no toast of its own
  const accountSwitchedAt = useRef(0);
  const [libraryRefreshTick, setLibraryRefreshTick] = useState(0);
  const isSignedIn = Boolean(trackerState?.account);
  // Stats / History reload only when what they show can change (not on sync flags or metadata)
  const statsKey = useMemo(
    () =>
      animeList
        .map((a) => `${a.id}:${a.user_status}:${a.user_progress}:${a.user_score}:${a.local_episode_count}`)
        .join("|"),
    [animeList]
  );

  // Opening the palette closes any right-click menu (they render above it)
  useEffect(() => {
    if (!cmdOpen) return;
    list.setQuickMenuAnimeId(null);
    window.dispatchEvent(new Event(CLOSE_MENUS_EVENT));
  }, [cmdOpen]);

  // A scan or watcher batch: refetch only the entries it touched; the Library table reloads
  const applyScan = async (summary: ScanSummary) => {
    await list.refreshEntries(summary.changed_anime_ids);
    setLibraryRefreshTick((t) => t + 1);
  };

  // A pull's delta; entries with an in-flight +1 / -1 are left alone (their debounced save pushes again)
  const sync = useTrackerSync(
    (summary) => {
      stepper.cancel(summary.removed_ids);
      list.applyDelta(
        summary.changed.filter((e) => !stepper.isPending(e.id)),
        summary.removed_ids
      );
      if (summary.custom_lists_changed) customLists.refresh();
      if (summary.score_format) setScoreFormat(parseScoreFormat(summary.score_format));
    },
    showToast,
    animeList.length,
    trackerName
  );

  // The list was updated from playback (countdown, Update button, or once the player closed)
  const handleScrobbled = (session: DetectedMediaSession) => {
    void list.refreshEntries([session.matched_anime_id!]);
    showToast(
      `Updated: ${session.matched_anime_title || session.parsed.anime_title} Episode ${session.parsed.episode_number ?? ""}`,
      "success"
    );
  };

  const [activeSession, setActiveSession] = usePlaybackSession(settings !== null, {
    // Focus Now Playing when a new playback session is detected, if the settings ask for it for a matched /
    // unmatched file (Back returns to what was open)
    onNewSession: (session) => {
      const focus = session.matched_anime_id
        ? settings?.now_playing_focus_matched ?? true
        : settings?.now_playing_focus_unmatched ?? true;
      if (!focus) return;
      if (activeTab !== "nowplaying") remember();
      setActiveTab("nowplaying");
    },
    onScrobbled: handleScrobbled,
  });

  const loadInitialData = async () => {
    try {
      const [s, entries, locale, tracking] = await Promise.all([
        toraApi.getAppSettings(),
        toraApi.getAnimeList(),
        toraApi.getSystemLocale().catch(() => ""),
        toraApi.getTrackerState(),
      ]);
      setSystemLocale(locale);
      setSettings(s);
      setTrackerState(tracking);
      applyThemeToDocument(s.theme, s.accent_color);
      list.setList(entries);
      if (s.settings_recovered) {
        showToast("Your settings couldn't be read, so defaults are in use. Restore a backup in Settings → About.", "error");
      }
      customLists.refresh();
      anilistHistory.load();
      toraApi
        .getScoreFormat()
        .then((f) => setScoreFormat(parseScoreFormat(f)))
        .catch(() => { });
      sync.loadStatus();
      toraApi.getScanProgress().then(seedScan).catch(() => { });
      toraApi
        .getLibraryStatus()
        .then((status) => setOfflineFolders(offlineFolderMap(status)))
        .catch(() => { });

      // Fill in the account's avatar / name (or user id, after the move out of the settings) in the background
      const account = tracking.account;
      if (account && (!account.avatar_url || !account.username || account.user_id === 0)) {
        toraApi
          .refreshTrackerProfile()
          // Only onto the same account (null: it changed meanwhile, nothing was written)
          .then((fresh) => {
            if (!fresh) return;
            setTrackerState((prev) =>
              prev?.account &&
              prev.account.tracker === fresh.tracker &&
              (prev.account.user_id === fresh.user_id || prev.account.user_id === 0)
                ? { ...prev, account: fresh }
                : prev
            );
          })
          .catch(() => { });
      }

      // Fast delta startup scan in the background, without blocking the first render
      toraApi
        .quickScanLibrary()
        .then(async (summary) => {
          if (summary.newly_parsed > 0 || (summary.removed_files ?? 0) > 0) await applyScan(summary);
        })
        .catch(() => { });
    } catch (e) {
      log.error("app", "Failed to initialize Tora", e);
    }
  };

  useAppEvents({
    ready: loadInitialData,
    // Folder watcher: episodes downloaded or removed
    libraryChanged: async (summary) => {
      await applyScan(summary);
      if (summary.newly_parsed > 0) {
        showToast(`Detected ${plural(summary.newly_parsed, "new episode")} in library folders`, "success");
      }
    },
    scanProgress: (progress) => {
      const end = onScanProgress(progress);
      if (!progress.result || end === "held") return;
      // A rescan always says how it went; the startup scan only when it was seen running, or failed
      const { error } = progress.result;
      if (error) showToast(`Library scan failed: ${error}`, "error");
      else if (end === "shown") showToast(scanResultText(progress), "success");
    },
    // A library folder went offline or came back: its anime's `offline_episodes` changed
    libraryStatusChanged: async (status) => {
      setOfflineFolders(offlineFolderMap(status));
      if (status.changed_anime_ids.length) await list.refreshEntries(status.changed_anime_ids);
    },
    torrentAutoDownloaded: async ({ count, failed, bound_anime_ids }) => {
      if (count > 0) showToast(`Auto-downloaded ${plural(count, "new episode")}`, "success");
      if (failed.length) showToast(`Auto-download failed: ${failed.join(" · ")}`, "error");
      if (bound_anime_ids?.length) await list.refreshEntries(bound_anime_ids);
    },
    authUpdated: (account) => {
      setIsAuthorizing(false);
      // The active tracker follows the account
      reloadTrackerState();
      const switched = Date.now() - accountSwitchedAt.current < 5000;
      if (account.username && !switched) showToast(`Signed in as @${account.username}!`, "success");
    },
    settingsChanged: setSettings,
    syncStarted: sync.onStarted,
    syncProgress: onSyncProgress,
    listSynced: sync.onSynced,
    syncFailed: sync.onFailed,
    // A background push/delete failed; the entry stays queued and retries on next sync
    syncError: ({ operation, title, message }) =>
      showToast(`${trackerName} ${operation} failed for "${title}": ${message} — will retry on next sync`, "error"),
    authInvalid: () => {
      showToast(`${trackerName} session expired — sign in again`, "error");
      reloadTrackerState();
    },
    // Another account's data is now the active one (the previous account's stays on this device, as it
    // was): load all of it, then the sync that follows sends its delta
    accountSwitched: ({ username, new_account }) => {
      accountSwitchedAt.current = Date.now();
      stepper.cancel();
      nav.clear();
      list.clear();
      sync.clearLastSynced();
      customLists.clear();
      setScoreFormat(DEFAULT_SCORE_FORMAT);
      forgetSaga();
      forgetRecentAnime();
      void reloadReleasePreferences();
      toraApi.getAnimeList().then(list.setList).catch(() => { });
      customLists.refresh();
      anilistHistory.load();
      toraApi
        .getScoreFormat()
        .then((f) => setScoreFormat(parseScoreFormat(f)))
        .catch(() => { });
      sync.loadStatus();
      showToast(
        new_account ? `Switched to @${username}. Importing their list…` : `Switched back to @${username}`,
        "info"
      );
    },
    // A background push succeeded: replace the entry (clears sync_pending), unless a +1 / -1 is in flight
    entrySynced: ({ entry }) => {
      if (!stepper.isPending(entry.id)) list.replaceEntries([entry]);
    },
    relationsUpdated: ({ last_modified }) => showToast(`Anime relations updated (${last_modified})`, "success"),
    playbackScrobbled: handleScrobbled,
    historyProgress: anilistHistory.onProgress,
    historyUpdated: anilistHistory.onUpdated,
  });

  const handleUpdateSettings = async (next: AppSettings) => {
    setSettings(next);
    setSettings(await toraApi.saveAppSettings(next));
  };

  const openSettings = (section?: SettingsSection) => {
    setSettingsRequest(section ? { section, nonce: Date.now() } : null);
    setSettingsOpen(true);
  };

  const openGlobalSearch = (q: string) => {
    remember();
    setGlobalSearch({ query: q, nonce: Date.now() });
    setActiveTab("search");
  };

  // Show one season in the Seasons tab (from the drawer / Now Playing); closes the drawer
  const openSeason = (season: string, year: number) => {
    if (!(SEASONS as readonly string[]).includes(season)) return;
    remember();
    setSelectedAnime(null);
    setSeasonRequest({ season: season as SeasonName, year, nonce: Date.now() });
    setActiveTab("seasons");
  };

  // Ctrl+1–8 / Ctrl+9 close the palette and any open menu first (the drawer isn't tab-bound)
  const closeTransientLayers = () => {
    setCmdOpen(false);
    setShortcutsOpen(false);
    list.setQuickMenuAnimeId(null);
    window.dispatchEvent(new Event(CLOSE_MENUS_EVENT));
  };

  const navigateTo = (tab: NavTab) => {
    if (!tabAvailable(tab, supports)) return;
    closeTransientLayers();
    setSettingsOpen(false);
    if (tab !== activeTab || sheetOpen) remember();
    setActiveTab(tab);
  };

  const showInWatchlist = (show: () => void) => {
    remember();
    setActiveTab("watchlist");
    show();
  };

  const setViewMode = (mode: ViewMode) => {
    if (activeTab !== "watchlist") remember();
    setActiveTab("watchlist");
    if (settings && settings.view_mode !== mode) void handleUpdateSettings({ ...settings, view_mode: mode });
  };

  const rescanInFlightRef = useRef(false);
  const handleRescanLibrary = async () => {
    if (rescanInFlightRef.current) return;
    rescanInFlightRef.current = true;
    // The startup scan may still be running (the rescan waits for it): show that one meanwhile
    revealScan();
    try {
      await applyScan(await toraApi.scanLibrary());
    } catch {
      // The scan's last progress event reports how it ended
    } finally {
      rescanInFlightRef.current = false;
    }
  };

  const handleSyncFromTracker = () => {
    if (!isSignedIn) showToast(`Sign in to ${trackerName} in Settings to sync`, "info");
    else void sync.syncNow();
  };

  const handleStartSignIn = async () => {
    if (!trackerState) return;
    try {
      setIsAuthorizing(true);
      await toraApi.startTrackerSignIn(trackerState.tracker.id);
      showToast(`Finish signing in to ${trackerName} in your browser`, "info");
    } catch (err) {
      setIsAuthorizing(false);
      showToast(String(err), "error");
    }
  };

  const handleConfirmSignOut = async () => {
    try {
      const { unsent } = await toraApi.signOutTracker();
      setAccount(null);
      setSignOutModalOpen(false);
      setIsAuthorizing(false);
      showToast(
        unsent > 0
          ? `Signed out of ${trackerName} (${plural(unsent, "unsent change")} saved for next sign-in)`
          : `Signed out of ${trackerName}`,
        unsent > 0 ? "error" : "info"
      );
    } catch (err) {
      showToast(String(err), "error");
    }
  };

  const handleOpenProfile = () => {
    const username = trackerState?.account?.username.trim();
    const url = username ? trackerLink(trackerState?.tracker.links, "user", username) : null;
    if (url) toraApi.openExternalUrl(url).catch((err) => showToast(String(err), "error"));
  };

  const dismissSession = async () => {
    await toraApi.dismissPlaybackSession();
    setActiveSession(null);
  };

  const confirmPlaybackUpdate = async () => {
    try {
      const session = await toraApi.confirmPlaybackUpdate();
      setActiveSession(session);
      if (session?.auto_synced) handleScrobbled(session);
    } catch (err) {
      showToast(String(err), "error");
    }
  };

  // How the anime page (full page, Now Playing) hands its edits back to the list
  const entryCallbacks: EntryCallbacks = {
    onUpdated: (updated) => list.replaceEntries([updated]),
    onSavedInBackground: (updated) => list.setAnimeList((prev) => prev.map((a) => (a.id === updated.id ? updated : a))),
    onDeleted: (deletedId) => {
      list.applyDelta([], [deletedId]);
      showToast("Removed from list", "info");
    },
  };

  const openAnimePage = (anime: AnimeEntry) => {
    remember();
    setSelectedAnime(null);
    setSaga(null);
    setAnimePage(anime);
  };

  const openSaga = (anime: AnimeEntry) => {
    remember();
    setSelectedAnime(null);
    setAnimePage(null);
    setSaga(anime);
  };

  // Closing (Esc, X) drops the history entry its opening added and returns to where it was opened:
  // the anime page it came from, else the tab
  const closeSaga = () => {
    const top = nav.back[nav.back.length - 1];
    if (top && sameLocation(top, { ...currentLocation(), saga: null, page: top.page ?? null })) {
      nav.dropTop();
      if (top.page) return applyLocation(top);
    }
    setSaga(null);
  };

  const openAnimeHistory = (anime: AnimeEntry) => {
    remember();
    setSelectedAnime(null);
    setHistoryRequest({
      period: null,
      source: "all",
      anime: { id: anime.id, title: titleOf(anime) },
      nonce: Date.now(),
    });
    setActiveTab("history");
  };

  const resolveAnime = async (id: number): Promise<AnimeEntry | null> => {
    const entry = listById.get(id);
    if (entry) return entry;
    try {
      const media = await toraApi.getMediaMetadata(id);
      if (!media) showToast(`${trackerName} has no data for this anime`, "error");
      return media;
    } catch (e) {
      showToast(String(e), "error");
      return null;
    }
  };

  const openQuickEdit = (anime: AnimeEntry) => {
    if (selectedAnime?.id !== anime.id) remember();
    setSelectedAnime(animeList.find((a) => a.id === anime.id) ?? anime);
  };

  // Double-click / Enter open what the user chose; Space and Ctrl+click the other one
  const pageByDefault = (settings?.open_anime_with ?? "page") !== "quick_edit";
  const openAnime = (anime: AnimeEntry) => (pageByDefault ? openAnimePage(anime) : openQuickEdit(anime));
  const openAnimeAlternate = (anime: AnimeEntry) => (pageByDefault ? openQuickEdit(anime) : openAnimePage(anime));

  // Closing the anime page drops the history entry its opening added, like the drawer
  const closeAnimePage = () => {
    const top = nav.back[nav.back.length - 1];
    if (top && sameLocation(top, { ...currentLocation(), page: null })) nav.dropTop();
    setAnimePage(null);
  };

  // Closing the drawer drops the history entry its opening added (closing isn't a page of its own)
  const closeDrawer = () => {
    const top = nav.back[nav.back.length - 1];
    if (top && sameLocation(top, { ...currentLocation(), drawer: null })) nav.dropTop();
    setSelectedAnime(null);
  };

  const openRandomAnime = () => {
    const items = watchlist.filteredAnime;
    if (items.length === 0) return showToast("The current list is empty", "info");
    remember();
    setActiveTab("watchlist");
    setSelectedAnime(items[Math.floor(Math.random() * items.length)]);
  };

  // Palette pick: show the anime in the watchlist (palette text in its search box, or its own
  // list when there is no text), scroll to and select it, and open its details
  const handleOpenAnimeFromPalette = (anime: AnimeEntry) => {
    const entry = animeList.find((a) => a.id === anime.id) ?? anime;
    remember();
    setActiveTab("watchlist");
    watchlist.focusAnime(entry, cmdQuery.trim());
    // Like a double-click: the page over the watchlist, or quick edit (after `setActiveTab`, which closes the page)
    if (pageByDefault) {
      setSelectedAnime(null);
      setAnimePage(entry);
    } else {
      setSelectedAnime(entry);
    }
  };

  // The watchlist and Now Playing keep a renamed list selected
  const renameCustomList = async (old: string, name: string) => {
    await customLists.rename(old, name);
    watchlist.followRenamedList(old, name);
    followRenamedNowPlayingList(old, name);
  };

  // Progress resets first, so the scrobbler counts episode 1 as new
  const startRewatch = async (anime: AnimeEntry) => {
    await list.batchUpdate({ anime_ids: [anime.id], user_status: "REPEATING" }, `Started rewatching "${titleOf(anime)}"`);
    await playRewatchStart(anime, showToast);
  };

  // One stable context object whose functions call this render's handlers
  const latestActions = useRef<AnimeActions | null>(null);
  latestActions.current = {
    openAnime,
    openAnimeAlternate,
    openQuickEdit,
    openAnimePage,
    openSaga,
    openAnimeHistory,
    resolveAnime,
    stepEpisode: stepper.stepEpisode,
    batchUpdate: list.batchUpdate,
    changeStatus: (anime, status, label) =>
      status === "REPEATING" && anime.user_status !== "REPEATING"
        ? startRewatch(anime)
        : list.batchUpdate({ anime_ids: [anime.id], user_status: status }, `Moved "${titleOf(anime)}" to ${label}`),
    startRewatch,
    batchDelete: list.batchDelete,
    deleteAnime: list.deleteAnime,
    addAnime: list.addAnime,
    addAnimeBatch: list.addAnimeBatch,
    searchTorrents: (req) => {
      remember();
      setSelectedAnime(null);
      setTorrentSearch({ search: req, nonce: Date.now() });
      setActiveTab("torrents");
    },
    openSeason,
  };
  const animeActions = useMemo<AnimeActions>(() => {
    const latest = () => latestActions.current!;
    return {
      openAnime: (a) => latest().openAnime(a),
      openAnimeAlternate: (a) => latest().openAnimeAlternate(a),
      openQuickEdit: (a) => latest().openQuickEdit(a),
      openAnimePage: (a) => latest().openAnimePage(a),
      openSaga: (a) => latest().openSaga(a),
      openAnimeHistory: (a) => latest().openAnimeHistory(a),
      resolveAnime: (id) => latest().resolveAnime(id),
      stepEpisode: (a, delta) => latest().stepEpisode(a, delta),
      batchUpdate: (patch, msg) => latest().batchUpdate(patch, msg),
      changeStatus: (a, status, label) => latest().changeStatus(a, status, label),
      startRewatch: (a) => latest().startRewatch(a),
      batchDelete: (targets) => latest().batchDelete(targets),
      deleteAnime: (a) => latest().deleteAnime(a),
      addAnime: (entry, status) => latest().addAnime(entry, status),
      addAnimeBatch: (entries, status) => latest().addAnimeBatch(entries, status),
      searchTorrents: (req) => latest().searchTorrents(req),
      openSeason: (season, year) => latest().openSeason(season, year),
    };
  }, []);

  useGlobalShortcuts({
    onWatchlist: activeTab === "watchlist" && !sheetOpen,
    drawerOpen: selectedAnime !== null,
    pageOpen: sheetOpen,
    closePage: () => (saga ? closeSaga() : closeAnimePage()),
    openAnimeAlternate,
    paletteOpen: cmdOpen,
    signOutOpen: signOutModalOpen,
    shortcutsOpen,
    settingsOpen,
    updateModalOpen: updater.promptOpen || updater.changelogOpen,
    quickMenuOpen: list.quickMenuAnimeId !== null,
    selectedAnimeIds: list.selectedAnimeIds,
    visibleAnime: watchlist.filteredAnime,
    animeList,
    getSearchInput: () => watchlistSearchRef.current,
    searchQuery: watchlist.searchQuery,
    searchSettled: watchlist.deferredSearchQuery === watchlist.searchQuery,
    setSearchQuery: watchlist.setSearchQuery,
    togglePalette: () => setCmdOpen((prev) => !prev),
    closePalette: () => setCmdOpen(false),
    closeSignOut: () => setSignOutModalOpen(false),
    closeUpdateModal: () => (updater.promptOpen ? updater.closePrompt() : updater.closeChangelog()),
    openShortcuts: () => setShortcutsOpen(true),
    closeShortcuts: () => setShortcutsOpen(false),
    closeSettings: () => setSettingsOpen(false),
    closeQuickMenu: () => list.setQuickMenuAnimeId(null),
    closeDrawer,
    openAnime,
    goBack: () => stepNav("back"),
    goForward: () => stepNav("forward"),
    setSelectedAnimeIds: list.setSelectedAnimeIds,
    moveSelection: (dir) => watchlistNavRef.current?.move(dir) ?? false,
    enterList: () => watchlistNavRef.current?.enter() ?? false,
    navigate: navigateTo,
    setViewMode: (mode) => {
      if (settings) setViewMode(mode);
    },
    showStatusTab: (index) => {
      const tab = WATCHLIST_TABS[index];
      if (tab) watchlist.showStatus(tab.id);
    },
    openSettings: () => {
      closeTransientLayers();
      openSettings();
    },
    rescanLibrary: () => void handleRescanLibrary(),
  });

  const paletteCommands = buildPaletteCommands({
    navigate: navigateTo,
    goBack: backLabel ? () => stepNav("back") : null,
    goForward: forwardLabel ? () => stepNav("forward") : null,
    openSettings: () => openSettings(),
    openTorrentSettings: () => openSettings("torrents"),
    rescanLibrary: () => void handleRescanLibrary(),
    syncFromTracker: handleSyncFromTracker,
    trackerName,
    openRandomAnime,
    openShortcuts: () => setShortcutsOpen(true),
    checkForUpdates: () => void updater.checkForUpdates(true),
    openChangelog: updater.openChangelog,
    customListNames: customLists.names,
    tabAvailable: (tab) => tabAvailable(tab, supports),
    openCustomList: (name) => showInWatchlist(() => watchlist.showCustomList(name)),
    setViewMode,
    setTheme: (theme, accent) => {
      if (!settings) return;
      applyThemeToDocument(theme, accent);
      void handleUpdateSettings({ ...settings, theme, accent_color: accent });
    },
  });

  return (
    <TitleLanguageContext.Provider value={titleLanguage}>
      <ToastContext.Provider value={showToast}>
        <CustomListsContext.Provider value={customLists.api}>
          <AniListHistoryContext.Provider value={anilistHistory.api}>
            <AnimeActionsContext.Provider value={animeActions}>
              <NavigationContext.Provider value={navigation}>
                <ScoreFormatContext.Provider value={scoreFormat}>
                <OfflineFoldersContext.Provider value={offlineFolders}>
                <TrackerContext.Provider value={trackerContext}>
                  <div
                    className="flex h-screen w-screen overflow-hidden bg-bg-primary text-text-primary select-none"
                    onClick={() => list.setQuickMenuAnimeId(null)}
                    onContextMenu={() => list.setQuickMenuAnimeId(null)}
                  >
                    <Sidebar
                      activeTab={activeTab}
                      onNavigate={navigateTo}
                      backLabel={backLabel}
                      forwardLabel={forwardLabel}
                      onBack={() => stepNav("back")}
                      onForward={() => stepNav("forward")}
                      onOpenSettings={() => openSettings()}
                      settingsOpen={settingsOpen}
                      onOpenPalette={() => setCmdOpen(true)}
                      onOpenShortcuts={() => setShortcutsOpen(true)}
                      showShortcutHints={showShortcutHints}
                      listCount={animeList.length}
                      isAuthorizing={isAuthorizing}
                      onSignIn={handleStartSignIn}
                      onSignOut={() => setSignOutModalOpen(true)}
                      onOpenProfile={handleOpenProfile}
                      onManageAccounts={() => openSettings("tracker")}
                      version={updater.version}
                      updateDot={updater.showDot}
                      updateChecking={updater.checking}
                      onVersionClick={updater.onVersionClick}
                    />

                    <div className="flex-1 flex flex-col min-w-0 h-full overflow-hidden">
                      {activeSession && activeTab !== "nowplaying" && (
                        <NowPlayingBanner
                          session={activeSession}
                          recognitionDelaySeconds={settings?.recognition_delay_seconds || 120}
                          onOpenNowPlaying={() => navigateTo("nowplaying")}
                          onConfirmUpdate={() => void confirmPlaybackUpdate()}
                          onDismiss={dismissSession}
                        />
                      )}

                      {/* The anime page is a sheet over the main area; the tab underneath stays mounted */}
                      <div className="relative flex-1 min-h-0">
                        <main
                          ref={mainScrollRef}
                          // Reserve the scrollbar's space so content doesn't shift sideways when it appears/disappears
                          className="h-full overflow-y-auto [scrollbar-gutter:stable]"
                          onClick={() => {
                            if (list.selectedAnimeIds.length > 0) list.setSelectedAnimeIds([]);
                          }}
                        >
                          {/* One crashing tab shows its error; the sidebar and other tabs keep working */}
                          {/* Keyed on the date settings too: a change redraws every date label behind the Settings modal */}
                          <ErrorBoundary
                            key={`${activeTab}|${settings?.date_locale ?? ""}|${settings?.time_format ?? "auto"}`}
                            scope={`tab:${activeTab}`}
                          >
                            {activeTab === "watchlist" && (
                              <WatchlistView
                                watchlist={watchlist}
                                animeList={animeList}
                                customListNames={customLists.names}
                                customListCounts={customLists.counts}
                                onCreateCustomList={customLists.create}
                                onDeleteCustomList={customLists.remove}
                                onRenameCustomList={renameCustomList}
                                viewMode={settings?.view_mode || "grid"}
                                onViewModeChange={settings ? setViewMode : undefined}
                                isSignedIn={isSignedIn}
                                isSyncing={sync.isSyncing}
                                lastSyncedAt={sync.lastSyncedAt}
                                onSync={handleSyncFromTracker}
                                scrollContainerRef={mainScrollRef}
                                selectedAnimeIds={list.selectedAnimeIds}
                                onSetSelectedAnimeIds={list.setSelectedAnimeIds}
                                quickMenuAnimeId={list.quickMenuAnimeId}
                                onSetQuickMenuAnimeId={list.setQuickMenuAnimeId}
                                searchInputRef={watchlistSearchRef}
                                navRef={watchlistNavRef}
                                showKeyHints={showAltKeyHints}
                              />
                            )}

                            {activeTab === "torrents" && (
                              <TorrentsView
                                animeList={animeList}
                                searchRequest={torrentSearch}
                                onRefreshAnimeList={list.refresh}
                                onOpenSettings={() => openSettings("torrents")}
                              />
                            )}

                            {activeTab === "seasons" && (
                              <SeasonsView
                                animeList={animeList}
                                scrollContainerRef={mainScrollRef}
                                keyboardEnabled={
                                  !selectedAnime &&
                                  !sheetOpen &&
                                  !cmdOpen &&
                                  !signOutModalOpen &&
                                  !shortcutsOpen &&
                                  !settingsOpen &&
                                  !updater.promptOpen &&
                                  !updater.changelogOpen
                                }
                                onGlobalSearch={openGlobalSearch}
                                seasonRequest={seasonRequest}
                                onSeasonRequestHandled={() => setSeasonRequest(null)}
                                showKeyHints={showAltKeyHints}
                              />
                            )}

                            {activeTab === "schedule" && (
                              <ScheduleView
                                animeList={animeList}
                                request={scheduleRequest}
                                onRequestHandled={() => setScheduleRequest(null)}
                              />
                            )}

                            {activeTab === "search" && <SearchView animeList={animeList} request={globalSearch} />}

                            {activeTab === "nowplaying" && settings && (
                              <NowPlayingView
                                activeSession={activeSession}
                                animeList={animeList}
                                listById={listById}
                                callbacks={entryCallbacks}
                                settings={settings}
                                onUpdateSettings={handleUpdateSettings}
                                onLinkDetectedEpisode={async (animeId, aliasTitle) => {
                                  const updated = await toraApi.linkDetectedEpisodeToAnime(animeId, aliasTitle);
                                  if (updated) setActiveSession(updated);
                                  await list.refresh();
                                }}
                                onConfirmUpdate={() => void confirmPlaybackUpdate()}
                                onOpenSeason={openSeason}
                              />
                            )}

                            {activeTab === "history" && (
                              <HistoryView
                                animeList={animeList}
                                refreshKey={statsKey}
                                request={historyRequest}
                                onRequestHandled={() => setHistoryRequest(null)}
                              />
                            )}

                            {activeTab === "stats" && (
                              <StatsView
                                animeList={animeList}
                                refreshKey={`${statsKey}|${settings?.skip_op_ed}`}
                                onOpenStatus={(status) => showInWatchlist(() => watchlist.showStatus(status))}
                                onOpenHistory={(period, source) => {
                                  remember();
                                  setHistoryRequest({ period, source, nonce: Date.now() });
                                  setActiveTab("history");
                                }}
                              />
                            )}
                          </ErrorBoundary>
                        </main>
                        {/* One sheet layer for the anime page and the saga: switching between them doesn't slide in again */}
                        {sheetOpen && (
                          <div className="absolute inset-0 z-30 shadow-[0_-8px_32px_rgba(0,0,0,0.35)] animate-sheet-in">
                            {animePage && (
                              <ErrorBoundary key="anime-page" scope="anime-page">
                                <AnimePageView
                                  anime={listById.get(animePage.id) ?? animePage}
                                  inList={listById.has(animePage.id)}
                                  listById={listById}
                                  callbacks={entryCallbacks}
                                  fromLabel={NAV_ITEMS.find((n) => n.id === activeTab)?.label ?? "Back"}
                                  onOpenSeason={openSeason}
                                  onClose={closeAnimePage}
                                />
                              </ErrorBoundary>
                            )}
                            {saga && (
                              <ErrorBoundary key="saga" scope="saga">
                                <SagaView
                                  root={saga}
                                  listById={listById}
                                  backLabel={backLabel}
                                  onBack={() => stepNav("back")}
                                  onClose={closeSaga}
                                />
                              </ErrorBoundary>
                            )}
                          </div>
                        )}
                      </div>
                    </div>

                    {selectedAnime && (
                      <AnimeDetailModal
                        anime={selectedAnime}
                        onOpenSeason={openSeason}
                        inList={listById.has(selectedAnime.id)}
                        listById={listById}
                        onAddToList={(status) => list.addAnime(selectedAnime, status)}
                        onClose={closeDrawer}
                        onUpdated={(updated) => {
                          list.replaceEntries([updated]);
                          setSelectedAnime(updated);
                        }}
                        onSavedInBackground={(updated) => list.setAnimeList((prev) => prev.map((a) => (a.id === updated.id ? updated : a)))}
                        onDeleted={(deletedId) => {
                          list.applyDelta([], [deletedId]);
                          showToast("Removed from list", "info");
                        }}
                      />
                    )}

                    {settingsOpen && settings && (
                      <SettingsModal
                        onClose={() => setSettingsOpen(false)}
                        settings={settings}
                        onUpdateSettings={handleUpdateSettings}
                        animeList={animeList}
                        libraryRefreshTick={libraryRefreshTick}
                        onRefreshAnimeList={list.refresh}
                        sectionRequest={settingsRequest}
                        onCheckForUpdates={() => void updater.checkForUpdates(true)}
                        updateChecking={updater.checking}
                        onOpenChangelog={updater.openChangelog}
                        onSignOut={() => setSignOutModalOpen(true)}
                        onOpenProfile={handleOpenProfile}
                      />
                    )}

                    <CommandPalette
                      open={cmdOpen}
                      onClose={() => setCmdOpen(false)}
                      query={cmdQuery}
                      onQueryChange={setCmdQuery}
                      animeList={animeList}
                      searchIndex={watchlist.searchIndex}
                      commands={paletteCommands}
                      onOpenAnime={handleOpenAnimeFromPalette}
                      onSearchAniList={openGlobalSearch}
                    />

                    {signOutModalOpen && (
                      <SignOutModal
                        onCancel={() => setSignOutModalOpen(false)}
                        onConfirm={handleConfirmSignOut}
                      />
                    )}

                    {shortcutsOpen && <ShortcutsModal onClose={() => setShortcutsOpen(false)} />}

                    {anilistHistory.modalOpen && <AniListImportModal onClose={anilistHistory.closeModal} />}

                    {updater.promptOpen && updater.available && (
                      <UpdatePromptModal
                        currentVersion={updater.version}
                        newVersion={updater.available.version}
                        manifestNotes={updater.available.body}
                        progress={updater.progress}
                        onInstall={() => void updater.installUpdate()}
                        onViewChangelog={updater.openChangelog}
                        onLater={updater.closePrompt}
                      />
                    )}

                    {updater.changelogOpen && (
                      <ChangelogModal
                        version={updater.version}
                        availableVersion={updater.available?.version ?? null}
                        progress={updater.progress}
                        onInstall={() => void updater.installUpdate()}
                        onClose={updater.closeChangelog}
                      />
                    )}

                    <div className="fixed bottom-5 right-5 z-50 flex flex-col items-end gap-2 pointer-events-none">
                      {toast && <Toast toast={toast} />}
                      <ActivityToast />
                    </div>
                  </div>
                </TrackerContext.Provider>
                </OfflineFoldersContext.Provider>
                </ScoreFormatContext.Provider>
              </NavigationContext.Provider>
            </AnimeActionsContext.Provider>
          </AniListHistoryContext.Provider>
        </CustomListsContext.Provider>
      </ToastContext.Provider>
    </TitleLanguageContext.Provider>
  );
};
