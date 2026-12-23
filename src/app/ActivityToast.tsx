import React from "react";
import { AlertCircle, Check, ChevronDown, CloudOff, FolderSearch, Loader2, RefreshCw, X } from "lucide-react";
import { useTracker } from "@/contexts/tracker";
import { useNow } from "@/hooks/useNow";
import { formatDuration, plural } from "@/lib/format";
import type { ScanFolderProgress, ScanFolderState, ScanProgress, SyncProgress } from "@/lib/types";
import { ActivityState, closeScan, closeSync, isVisible, toggleDetails, useActivity } from "./activityStore";

const count = (n: number) => n.toLocaleString();
const files = (n: number) => `${count(n)} file${n === 1 ? "" : "s"}`;

/** Unix seconds since `startedAtMs`, as "0:07" */
function clock(startedAtMs: number, now: number): string {
  const sec = Math.max(0, now - Math.floor(startedAtMs / 1000));
  return `${Math.floor(sec / 60)}:${String(sec % 60).padStart(2, "0")}`;
}

const isFinished = (state: ScanFolderState) => state === "done" || state === "offline" || state === "lost";
/** Checked for longer than this, a folder is said to be not answering */
const SLOW_CHECK_MS = 3000;
const isSlow = (f: ScanFolderProgress, now: number) =>
  f.state === "checking" && f.started_at_ms !== null && now * 1000 - f.started_at_ms > SLOW_CHECK_MS;

interface Drive {
  root: string;
  folders: ScanFolderProgress[];
}

/** The scan's folders by drive, in the scan's order */
function drivesOf(progress: ScanProgress): Drive[] {
  const drives = new Map<string, Drive>();
  for (const folder of progress.folders) {
    const key = folder.drive_root.toLowerCase();
    const drive = drives.get(key);
    if (drive) drive.folders.push(folder);
    else drives.set(key, { root: folder.drive_root, folders: [folder] });
  }
  return [...drives.values()];
}

/** A drive as a whole: done once its folders are, offline when none of them could be read */
function driveState(folders: ScanFolderProgress[]): ScanFolderState {
  const has = (state: ScanFolderState) => folders.some((f) => f.state === state);
  if (folders.every((f) => isFinished(f.state))) return has("done") ? "done" : "offline";
  if (has("checking") && !has("reading")) return "checking";
  return folders.every((f) => f.state === "waiting") ? "waiting" : "reading";
}

const sum = (folders: ScanFolderProgress[], pick: (f: ScanFolderProgress) => number) =>
  folders.reduce((total, f) => total + pick(f), 0);

/** "Scanned 11,595 files in 3.4 s · 12 new · 1 folder offline" */
export function scanResultText(progress: ScanProgress): string {
  const r = progress.result;
  if (!r) return "";
  const away = progress.folders.filter((f) => f.state === "offline" || f.state === "lost").length;
  return [
    `Scanned ${files(r.files)} in ${formatDuration(r.elapsed_ms)}`,
    r.new_files > 0 && `${count(r.new_files)} new or changed`,
    r.removed_files > 0 && `${count(r.removed_files)} removed`,
    away > 0 && `${plural(away, "folder")} offline`,
  ]
    .filter(Boolean)
    .join(" · ");
}

/** The one line under the steps: what the scan is doing right now */
function scanLine(progress: ScanProgress, now: number): string {
  const { step, done, total, folders } = progress;
  if (progress.result) return scanResultText(progress);
  if (step === "parsing") {
    return total === null ? "Comparing with the library…" : `${count(done)} of ${files(total)}, new or changed`;
  }
  if (step === "saving") return "Saving to the library…";
  if (step === "matching") {
    return total === null ? "Matching files to your list…" : `${count(done)} of ${files(total)}`;
  }
  const open = folders.filter((f) => !isFinished(f.state) && f.state !== "waiting");
  if (open.length > 0 && open.every((f) => isSlow(f, now))) return `Waiting for ${open[0].path} to answer…`;
  const drives = drivesOf(progress);
  const found = files(sum(folders, (f) => f.files));
  if (drives.length < 2) return drives.length ? `${drives[0].root} · ${found}` : "Starting…";
  const states = drives.map((d) => driveState(d.folders));
  const ready = states.filter((s) => s === "done").length;
  const offline = states.filter((s) => s === "offline").length;
  return `${ready} of ${drives.length} drives ready${offline ? ` · ${offline} offline` : ""} · ${found}`;
}

function syncLine(progress: SyncProgress, trackerName: string, now: number): string {
  const { step, done, total, waiting_until_ms } = progress;
  if (waiting_until_ms !== null) {
    return `${trackerName} asked to wait · next try in ${Math.max(0, Math.ceil(waiting_until_ms / 1000) - now)} s`;
  }
  switch (step) {
    case "connecting":
      return `Connecting to ${trackerName}…`;
    case "sending":
      return `${count(done)} of ${plural(total ?? 0, "change")} sent`;
    case "fetching":
      return done > 0 ? `${count(done)} anime so far` : "Downloading your list…";
    case "merging":
      return `Comparing ${count(total ?? 0)} anime with your list…`;
    case "details":
      return `${count(done)} of ${count(total ?? 0)} new anime`;
  }
}

/** Done ✓, current (pulsing), still to come. Only ever moves forward */
const Steps: React.FC<{ labels: string[]; current: number; failed?: boolean }> = ({ labels, current, failed }) => (
  <div className="flex items-center gap-3 text-[11px]">
    {labels.map((label, i) => (
      <span
        key={label}
        className={`flex items-center gap-1.5 ${i === current ? "font-semibold text-text-primary" : "text-text-muted"}`}
      >
        {i < current ? (
          <Check className="w-3 h-3 text-emerald-400" strokeWidth={3} />
        ) : i > current ? (
          <span className="w-2 h-2 rounded-full border border-text-muted/60" />
        ) : failed ? (
          <span className="w-2 h-2 rounded-full bg-red-500" />
        ) : (
          <span className="w-2 h-2 rounded-full bg-accent animate-pulse motion-reduce:animate-none" />
        )}
        {label}
      </span>
    ))}
  </div>
);

const FolderIcon: React.FC<{ state: ScanFolderState; unreadable: number }> = ({ state, unreadable }) => {
  const cls = "w-3.5 h-3.5 shrink-0";
  if (state === "offline" || state === "lost") return <CloudOff className={`${cls} text-amber-400`} />;
  if (state === "done") {
    return unreadable > 0 ? (
      <AlertCircle className={`${cls} text-amber-400`} />
    ) : (
      <Check className={`${cls} text-emerald-400`} strokeWidth={3} />
    );
  }
  if (state === "reading") return <Loader2 className={`${cls} text-accent animate-spin motion-reduce:animate-none`} />;
  return (
    <span className={`${cls} flex items-center justify-center`}>
      <span
        className={`w-2.5 h-2.5 rounded-full border ${
          state === "checking"
            ? "border-dashed border-accent animate-pulse motion-reduce:animate-none"
            : "border-text-muted/60"
        }`}
      />
    </span>
  );
};

function folderStatus(f: ScanFolderProgress, now: number): string {
  switch (f.state) {
    case "waiting":
      return "waiting";
    case "checking":
      return isSlow(f, now) ? "not answering yet" : "checking";
    case "reading":
      return f.last_files > 0 ? `last scan: ${count(f.last_files)}` : "reading";
    case "offline":
      return "offline, files kept";
    case "lost":
      return "connection lost, files kept";
    case "done":
      return f.unreadable > 0 ? `${count(f.unreadable)} unreadable` : "";
  }
}

const FolderRow: React.FC<{ folder: ScanFolderProgress; name: string; nested?: boolean; now: number }> = ({
  folder: f,
  name,
  nested,
  now,
}) => (
  <div className={`flex items-center gap-2 h-6 ${nested ? "pl-5" : ""}`} title={f.path}>
    <FolderIcon state={f.state} unreadable={f.unreadable} />
    <span className={`truncate min-w-0 flex-1 ${nested ? "" : "font-mono"} text-text-primary`}>{name}</span>
    <span className="shrink-0 text-text-muted">{folderStatus(f, now)}</span>
    {(f.state === "reading" || f.state === "done") && (
      <span className="shrink-0 tabular-nums text-text-secondary">{files(f.files)}</span>
    )}
    <span className="shrink-0 w-12 text-right tabular-nums text-text-muted">
      {f.elapsed_ms !== null
        ? formatDuration(f.elapsed_ms)
        : f.started_at_ms !== null && clock(f.started_at_ms, now)}
    </span>
  </div>
);

/** One row per drive; a drive with several folders lists them under it */
const ScanDetails: React.FC<{ progress: ScanProgress; now: number }> = ({ progress, now }) => (
  <div className="max-h-64 overflow-y-auto border-t border-border-subtle pt-2 space-y-1 text-[11px]">
    {drivesOf(progress).map((drive) =>
      drive.folders.length === 1 ? (
        <FolderRow key={drive.root} folder={drive.folders[0]} name={drive.folders[0].path} now={now} />
      ) : (
        <div key={drive.root}>
          <div className="flex items-center gap-2 h-6">
            <FolderIcon state={driveState(drive.folders)} unreadable={0} />
            <span className="flex-1 font-mono text-text-primary">{drive.root}</span>
            <span className="text-text-muted">
              {drive.folders.filter((f) => isFinished(f.state)).length} of {drive.folders.length} folders ·{" "}
              {files(sum(drive.folders, (f) => f.files))}
            </span>
          </div>
          {drive.folders.map((f) => (
            <FolderRow key={f.folder_id} folder={f} name={f.label || f.path} nested now={now} />
          ))}
        </div>
      )
    )}
  </div>
);

const SCAN_TITLES: Record<ScanProgress["kind"], string> = {
  full: "Rescanning library",
  quick: "Checking library folders",
  repair: "Updating library matches",
  folders: "Checking library folders",
};

const Row: React.FC<{
  icon: React.ReactNode;
  title: string;
  time?: string;
  steps: React.ReactNode;
  line: string;
  error: string | null;
  onClose: () => void;
  closeTitle: string;
  children?: React.ReactNode;
  action?: React.ReactNode;
}> = ({ icon, title, time, steps, line, error, onClose, closeTitle, children, action }) => (
  <div className="px-4 py-3 space-y-2">
    <div className="flex items-center gap-2">
      {icon}
      <span className="flex-1 truncate text-xs font-semibold text-text-primary">{title}</span>
      {time && <span className="text-[11px] tabular-nums text-text-muted">{time}</span>}
      {action}
      <button
        type="button"
        onClick={onClose}
        title={closeTitle}
        aria-label={closeTitle}
        className="p-0.5 rounded text-text-muted hover:text-text-primary hover:bg-bg-tertiary transition"
      >
        <X className="w-3.5 h-3.5" />
      </button>
    </div>
    {steps}
    {error ? (
      <p className="text-[11px] text-red-300 break-words">{error}</p>
    ) : (
      <p className="text-[11px] tabular-nums text-text-secondary truncate" title={line}>
        {line}
      </p>
    )}
    {children}
  </div>
);

const ScanRow: React.FC<{ scan: NonNullable<ActivityState["scan"]>; detailsOpen: boolean; now: number }> = ({
  scan: { progress, error },
  detailsOpen,
  now,
}) => {
  // A quick scan only matches again when it linked a folder
  const matches = progress.kind === "full" || progress.kind === "repair" || progress.step === "matching";
  const steps: ScanProgress["step"][] = ["reading", "parsing", "saving", ...(matches ? (["matching"] as const) : [])];
  const ended = progress.result !== null;
  return (
    <Row
      icon={
        error ? (
          <AlertCircle className="w-4 h-4 text-red-400 shrink-0" />
        ) : (
          <FolderSearch className="w-4 h-4 text-accent shrink-0" />
        )
      }
      title={error ? "Library scan failed" : ended ? "Library scanned" : SCAN_TITLES[progress.kind]}
      time={ended ? undefined : clock(progress.started_at_ms, now)}
      steps={
        <Steps
          labels={["Reading", "Parsing", "Saving", "Matching"].slice(0, steps.length)}
          current={ended && !error ? steps.length : steps.indexOf(progress.step)}
          failed={!!error}
        />
      }
      line={scanLine(progress, now)}
      error={error}
      onClose={closeScan}
      closeTitle={ended ? "Close" : "Hide (the scan goes on)"}
      action={
        <button
          type="button"
          onClick={toggleDetails}
          aria-expanded={detailsOpen}
          className="flex items-center gap-0.5 px-1.5 py-0.5 rounded text-[11px] font-semibold text-text-secondary hover:text-text-primary hover:bg-bg-tertiary transition"
        >
          Details
          <ChevronDown className={`w-3 h-3 transition-transform ${detailsOpen ? "rotate-180" : ""}`} />
        </button>
      }
    >
      {detailsOpen && progress.folders.length > 0 && <ScanDetails progress={progress} now={now} />}
    </Row>
  );
};

const SyncRow: React.FC<{ sync: NonNullable<ActivityState["sync"]>; now: number }> = ({ sync, now }) => {
  const tracker = useTracker();
  const { progress, error } = sync;
  // Sending and details only happen when there is something to send, or something new
  const steps: [SyncProgress["step"], string][] = [
    ...(sync.sentChanges ? ([["sending", "Sending"]] as [SyncProgress["step"], string][]) : []),
    ["fetching", "Fetching"],
    ["merging", "Merging"],
    ...(sync.fetchedDetails ? ([["details", "Details"]] as [SyncProgress["step"], string][]) : []),
  ];
  return (
    <Row
      icon={
        error ? (
          <AlertCircle className="w-4 h-4 text-red-400 shrink-0" />
        ) : (
          <RefreshCw className="w-4 h-4 text-accent shrink-0" />
        )
      }
      title={error ? `${tracker.name} sync failed` : `Syncing with ${tracker.name}`}
      time={error ? undefined : clock(progress.started_at_ms, now)}
      steps={
        // Connecting counts as the start of the first step
        <Steps labels={steps.map(([, l]) => l)} current={Math.max(0, steps.findIndex(([s]) => s === progress.step))} failed={!!error} />
      }
      line={syncLine(progress, tracker.name, now)}
      error={error}
      onClose={closeSync}
      closeTitle={error ? "Close" : "Hide (the sync goes on)"}
    />
  );
};

const Card: React.FC<{ scan: ActivityState["scan"]; sync: ActivityState["sync"]; detailsOpen: boolean }> = ({
  scan,
  sync,
  detailsOpen,
}) => {
  const now = useNow(1000);
  return (
    <div
      className={`pointer-events-auto max-w-[calc(100vw-2.5rem)] rounded-xl shadow-2xl border border-border-subtle bg-bg-elevated divide-y divide-border-subtle ${
        scan && detailsOpen ? "w-[30rem]" : "w-[22rem]"
      }`}
    >
      {scan && <ScanRow scan={scan} detailsOpen={detailsOpen} now={now} />}
      {sync && <SyncRow sync={sync} now={now} />}
    </div>
  );
};

/** Library scans and tracker syncs while they run (`activityStore` decides which ones show) */
export const ActivityToast: React.FC = () => {
  const { scan, sync, detailsOpen } = useActivity((s) => s);
  const shownScan = isVisible(scan) ? scan : null;
  const shownSync = isVisible(sync) ? sync : null;
  if (!shownScan && !shownSync) return null;
  return <Card scan={shownScan} sync={shownSync} detailsOpen={detailsOpen} />;
};

/** Settings → Library: what the running scan is doing with one folder */
export const FolderScanBadge: React.FC<{ folderId: number }> = ({ folderId }) => {
  const folder = useActivity(({ scan }) =>
    scan && !scan.progress.result ? scan.progress.folders.find((f) => f.folder_id === folderId) ?? null : null
  );
  // Offline folders have their own badge
  if (!folder || folder.state === "offline" || folder.state === "lost") return null;
  const text =
    folder.state === "waiting"
      ? "Waiting"
      : folder.state === "checking"
        ? "Checking…"
        : folder.state === "reading"
          ? `Reading · ${files(folder.files)}`
          : `Read · ${files(folder.files)}`;
  return (
    <span className="flex items-center gap-1 px-1.5 py-0.5 rounded bg-bg-tertiary text-text-secondary text-[10px] font-semibold tabular-nums">
      <FolderIcon state={folder.state} unreadable={folder.unreadable} />
      {text}
    </span>
  );
};
