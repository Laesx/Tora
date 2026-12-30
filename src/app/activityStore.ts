import { useSyncExternalStore } from "react";
import type { ScanProgress, SyncProgress } from "@/lib/types";

/** Work shorter than this never shows (a quick startup scan or sync); a rescan shows at once */
const REVEAL_AFTER_MS = 1500;
/** How long finished work shows its result (`.animate-toast-linger` fades it out at the end of this) */
const LINGER_MS = 4000;

/** One running (or just ended) piece of background work, as the activity toast shows it */
export interface Activity<P> {
  progress: P;
  /** On screen, unless `hidden` */
  revealed: boolean;
  /** The user closed it; its result still arrives as a normal toast */
  hidden: boolean;
  /** Failed: stays until dismissed */
  error: string | null;
}

/** How a pull ended: `text` as in "3 added · 1 removed" */
export interface SyncResult {
  text: string;
  elapsedMs: number;
}

export interface SyncActivity extends Activity<SyncProgress> {
  /** Steps that only some pulls have */
  sentChanges: boolean;
  fetchedDetails: boolean;
  /** Size of the tracker's list, once it was downloaded */
  entries: number | null;
  result: SyncResult | null;
}

const listSize = (progress: SyncProgress) => (progress.step === "merging" ? progress.total : null);

export interface ActivityState {
  scan: Activity<ScanProgress> | null;
  sync: SyncActivity | null;
  /** The scan's drives are shown. While open, a finished scan stays until closed */
  detailsOpen: boolean;
}

/** `shown`: the user saw it running. `held`: the activity toast itself shows how it ended */
export type ActivityEnd = "unseen" | "shown" | "held";

// A store outside React: progress arrives ~10 times a second, and only the toast and the Settings rows
// read it (App state would re-render every tab each time)
let state: ActivityState = { scan: null, sync: null, detailsOpen: false };
const listeners = new Set<() => void>();
// Each shows running work after `REVEAL_AFTER_MS`, then takes finished work away after `LINGER_MS`
let scanTimer: number | undefined;
let syncTimer: number | undefined;

function update(patch: Partial<ActivityState>) {
  state = { ...state, ...patch };
  listeners.forEach((fn) => fn());
}

const subscribe = (fn: () => void) => {
  listeners.add(fn);
  return () => void listeners.delete(fn);
};

/** Re-renders only when what `select` returns changes: return a stored object or a primitive */
export function useActivity<T>(select: (s: ActivityState) => T): T {
  return useSyncExternalStore(subscribe, () => select(state));
}

export const isVisible = (a: Activity<unknown> | null) => a !== null && a.revealed && !a.hidden;

/** `library-scan-progress`. Returns how it ended for the user with a scan's last event, else null */
export function onScanProgress(progress: ScanProgress): ActivityEnd | null {
  // The watcher's rescans run now and then on their own: only Settings → Library shows them
  const quiet = progress.kind === "folders";
  const current = state.scan;
  const same = current?.progress.id === progress.id;

  if (progress.result) {
    window.clearTimeout(scanTimer);
    const shown = same && current.revealed;
    const visible = same && isVisible(current);
    const error = progress.result.error;
    if (visible) {
      update({ scan: { ...current, progress, error } });
      if (!error && !state.detailsOpen) scanTimer = window.setTimeout(closeScan, LINGER_MS);
      return "held";
    }
    // Another scan's last event never closes what is on screen
    if (!current || same) update({ scan: null });
    return shown ? "shown" : "unseen";
  }

  if (same) {
    update({ scan: { ...current, progress } });
    return null;
  }
  // A failed or finished scan still on screen gives way to the next one, but not to a quiet rescan
  if (quiet && isVisible(current)) return null;
  window.clearTimeout(scanTimer);
  const revealed = progress.kind === "full";
  update({ scan: { progress, revealed, hidden: false, error: null } });
  if (!revealed && !quiet) scanTimer = window.setTimeout(revealScan, REVEAL_AFTER_MS);
  return null;
}

/** Shows the running scan now (F5 while the startup scan runs: the rescan waits for it) */
export function revealScan() {
  if (state.scan && !state.scan.revealed) update({ scan: { ...state.scan, revealed: true } });
}

/** A scan that was already running when the page loaded */
export function seedScan(progress: ScanProgress | null) {
  if (progress && !state.scan) onScanProgress(progress);
}

/** A pull started, or was already running when the page loaded */
export function startSync(progress: SyncProgress) {
  window.clearTimeout(syncTimer);
  update({
    sync: {
      progress,
      revealed: false,
      hidden: false,
      error: null,
      result: null,
      entries: listSize(progress),
      sentChanges: progress.step === "sending",
      fetchedDetails: progress.step === "details",
    },
  });
  syncTimer = window.setTimeout(() => {
    if (state.sync) update({ sync: { ...state.sync, revealed: true } });
  }, REVEAL_AFTER_MS);
}

/** `tracker-sync-progress` */
export function onSyncProgress(progress: SyncProgress) {
  const current = state.sync;
  if (!current || current.error || current.result || current.progress.started_at_ms !== progress.started_at_ms) {
    startSync(progress);
    return;
  }
  update({
    sync: {
      ...current,
      progress,
      sentChanges: current.sentChanges || progress.step === "sending",
      fetchedDetails: current.fetchedDetails || progress.step === "details",
      entries: listSize(progress) ?? current.entries,
    },
  });
}

/** The pull ended: with a result to show, or an error, or neither (a normal toast tells it) */
export function endSync(end: { error: string } | { text: string } | null): ActivityEnd {
  window.clearTimeout(syncTimer);
  const current = state.sync;
  if (!current) return "unseen";
  if (end && isVisible(current)) {
    if ("error" in end) {
      update({ sync: { ...current, error: end.error } });
    } else {
      update({ sync: { ...current, result: { ...end, elapsedMs: Date.now() - current.progress.started_at_ms } } });
      syncTimer = window.setTimeout(closeSync, LINGER_MS);
    }
    return "held";
  }
  update({ sync: null });
  return current.revealed ? "shown" : "unseen";
}

/** Hides running work (it goes on), or dismisses work that ended */
export function closeScan() {
  const scan = state.scan;
  if (!scan) return;
  update({ scan: scan.progress.result ? null : { ...scan, hidden: true }, detailsOpen: false });
}

export function closeSync() {
  const sync = state.sync;
  if (sync) update({ sync: sync.error || sync.result ? null : { ...sync, hidden: true } });
}

export function toggleDetails() {
  const finished = state.scan?.progress.result && !state.scan.error;
  // Closing the details of a finished scan closes it: they were all that kept it
  if (state.detailsOpen && finished) return closeScan();
  if (finished) window.clearTimeout(scanTimer);
  update({ detailsOpen: !state.detailsOpen });
}
