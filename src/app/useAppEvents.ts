import { useEffect, useRef } from "react";
import { listen } from "@tauri-apps/api/event";
import {
  AccountInfo,
  AniListHistoryStatus,
  AppSettings,
  DetectedMediaSession,
  LibraryStatus,
  RelationsUpdatedEvent,
  ScanProgress,
  ScanSummary,
  SyncProgress,
  SyncSummary,
  TorrentAutoDownloadedEvent,
  TrackerAccountSwitchedEvent,
  TrackerEntrySyncedEvent,
  TrackerSyncErrorEvent,
  TrackerSyncFailedEvent,
  TrackerSyncStartedEvent,
} from "@/lib/types";
import { log } from "@/lib/log";

/** Handlers for every backend event; always called with the latest render's closures */
export interface AppEventHandlers {
  libraryChanged: (summary: ScanSummary) => void;
  /** A library scan's step, counters and folders (~10 a second while one runs) */
  scanProgress: (progress: ScanProgress) => void;
  /** A library folder went offline or came back */
  libraryStatusChanged: (status: LibraryStatus) => void;
  torrentAutoDownloaded: (event: TorrentAutoDownloadedEvent) => void;
  /** A sign-in finished: the account now stored */
  authUpdated: (account: AccountInfo) => void;
  /** The backend changed settings (tray detection toggle) */
  settingsChanged: (settings: AppSettings) => void;
  syncStarted: (event: TrackerSyncStartedEvent) => void;
  /** The running pull's step */
  syncProgress: (progress: SyncProgress) => void;
  listSynced: (summary: SyncSummary) => void;
  syncFailed: (event: TrackerSyncFailedEvent) => void;
  syncError: (event: TrackerSyncErrorEvent) => void;
  authInvalid: () => void;
  accountSwitched: (event: TrackerAccountSwitchedEvent) => void;
  entrySynced: (event: TrackerEntrySyncedEvent) => void;
  relationsUpdated: (event: RelationsUpdatedEvent) => void;
  /** An update held until the player closed was applied (the session is already gone) */
  playbackScrobbled: (session: DetectedMediaSession) => void;
  /** AniList history import / refresh progress */
  historyProgress: (status: AniListHistoryStatus) => void;
  /** A refresh stored new AniList activity */
  historyUpdated: (event: { added: number }) => void;
  /** Runs once, after every listener is registered */
  ready: () => void;
}

const EVENTS: [string, Exclude<keyof AppEventHandlers, "ready">][] = [
  ["library-changed", "libraryChanged"],
  ["library-scan-progress", "scanProgress"],
  ["library-status-changed", "libraryStatusChanged"],
  ["torrent-auto-downloaded", "torrentAutoDownloaded"],
  ["tracker-auth-updated", "authUpdated"],
  ["settings-changed", "settingsChanged"],
  ["tracker-sync-started", "syncStarted"],
  ["tracker-sync-progress", "syncProgress"],
  ["tracker-list-synced", "listSynced"],
  ["tracker-sync-failed", "syncFailed"],
  ["tracker-sync-error", "syncError"],
  ["tracker-auth-invalid", "authInvalid"],
  ["tracker-account-switched", "accountSwitched"],
  ["tracker-entry-synced", "entrySynced"],
  ["relations-updated", "relationsUpdated"],
  ["playback-scrobbled", "playbackScrobbled"],
  ["anilist-history-progress", "historyProgress"],
  ["anilist-history-updated", "historyUpdated"],
];

/**
 * Registers every Tauri listener BEFORE `ready` (initial data load) so a backend startup sync that
 * finishes early is never missed. Handles unmount before the listen promises resolve.
 */
export function useAppEvents(handlers: AppEventHandlers) {
  const ref = useRef(handlers);
  ref.current = handlers;

  useEffect(() => {
    let disposed = false;
    const unlisteners: Array<() => void> = [];
    const registrations = EVENTS.map(([event, key]) =>
      listen<never>(event, (e) => (ref.current[key] as (payload: unknown) => void)(e.payload))
    );
    Promise.allSettled(registrations).then((results) => {
      for (const r of results) {
        if (r.status === "fulfilled") {
          if (disposed) r.value();
          else unlisteners.push(r.value);
        } else {
          log.error("events", "Failed to register Tauri listener", r.reason);
        }
      }
      if (!disposed) ref.current.ready();
    });
    return () => {
      disposed = true;
      unlisteners.forEach((fn) => fn());
    };
  }, []);
}
