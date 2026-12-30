import React from "react";
import { AlertCircle, Check, ChevronDown, CloudOff, Loader2, X } from "lucide-react";
import { useTracker } from "@/contexts/tracker";
import { useNow } from "@/hooks/useNow";
import { formatDuration } from "@/lib/format";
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

/** "12 new · 2 removed · 1 offline" */
function scanChanges(progress: ScanProgress): string {
  const r = progress.result;
  if (!r) return "";
  const away = progress.folders.filter((f) => f.state === "offline" || f.state === "lost").length;
  const parts = [
    r.new_files > 0 && `${count(r.new_files)} new`,
    r.removed_files > 0 && `${count(r.removed_files)} removed`,
    away > 0 && `${away} offline`,
  ].filter(Boolean);
  return parts.join(" · ") || "No changes";
}

/** The result as a normal toast, for a scan the user hid */
export function scanResultText(progress: ScanProgress): string {
  const r = progress.result;
  return r ? `Scanned ${files(r.files)} in ${formatDuration(r.elapsed_ms)} · ${scanChanges(progress)}` : "";
}

/** The line under the title: what is happening, and its number on the right */
interface Status {
  text: string;
  value?: string;
}

const ofTotal = (done: number, total: number | null) => (total === null ? undefined : `${count(done)} / ${count(total)}`);

function scanStatus(progress: ScanProgress, now: number): Status {
  const { step, done, total, folders } = progress;
  if (progress.result) return { text: scanChanges(progress), value: files(progress.result.files) };
  if (step === "parsing") return { text: "Parsing new files", value: ofTotal(done, total) };
  if (step === "saving") return { text: "Saving" };
  if (step === "matching") return { text: "Matching to your list", value: ofTotal(done, total) };
  const open = folders.filter((f) => !isFinished(f.state) && f.state !== "waiting");
  if (open.length > 0 && open.every((f) => isSlow(f, now))) return { text: `Waiting for ${open[0].path}` };
  const drives = drivesOf(progress);
  const value = files(sum(folders, (f) => f.files));
  if (drives.length === 0) return { text: "Reading" };
  if (drives.length === 1) return { text: `Reading · ${drives[0].root}`, value };
  const ready = drives.filter((d) => driveState(d.folders) === "done").length;
  return { text: `Reading · ${ready} of ${drives.length} drives`, value };
}

function syncStatus(progress: SyncProgress, trackerName: string, now: number): Status {
  const { step, done, total, waiting_until_ms } = progress;
  if (waiting_until_ms !== null) {
    const seconds = Math.max(0, Math.ceil(waiting_until_ms / 1000) - now);
    return { text: `${trackerName} asked to wait`, value: `${seconds} s` };
  }
  switch (step) {
    case "connecting":
      return { text: "Connecting" };
    case "sending":
      return { text: "Sending your changes", value: ofTotal(done, total) };
    case "fetching":
      return { text: "Downloading your list", value: done > 0 ? `${count(done)} anime` : undefined };
    case "merging":
      return { text: "Comparing with your list", value: total === null ? undefined : `${count(total)} anime` };
    case "details":
      return { text: "Getting new anime", value: ofTotal(done, total) };
  }
}

/** One segment per step, like a card's progress bar: done, current (dimmer), still to come. Never a percentage */
const StepStrip: React.FC<{ steps: string[]; current: number; failed: boolean }> = ({ steps, current, failed }) => {
  const label = current < steps.length ? `Step ${current + 1} of ${steps.length}: ${steps[current]}` : "Done";
  return (
    <div role="img" aria-label={label} title={label} className="flex gap-0.5 h-1.5">
      {steps.map((step, i) => (
        <span
          key={step}
          className={`flex-1 ${
            i < current ? "bg-accent" : i > current ? "bg-bg-tertiary" : failed ? "bg-red-500" : "bg-accent/40"
          }`}
        />
      ))}
    </div>
  );
};

// Only what needs a look has a color: running work, and files that couldn't be read
const FolderIcon: React.FC<{ state: ScanFolderState; unreadable: number }> = ({ state, unreadable }) => {
  const cls = "w-3.5 h-3.5 shrink-0";
  if (state === "offline" || state === "lost") return <CloudOff className={`${cls} text-text-muted`} />;
  if (state === "done") {
    return unreadable > 0 ? (
      <AlertCircle className={`${cls} text-amber-400`} />
    ) : (
      <Check className={`${cls} text-text-muted`} />
    );
  }
  if (state === "reading") return <Loader2 className={`${cls} text-accent animate-spin motion-reduce:animate-none`} />;
  return (
    <span className={`${cls} flex items-center justify-center`}>
      <span
        className={`w-2.5 h-2.5 rounded-full border border-text-muted ${state === "checking" ? "border-dashed" : "opacity-60"}`}
      />
    </span>
  );
};

/** What the row says next to, or in place of, its file count */
function folderNote(f: ScanFolderProgress, now: number): string | null {
  if (f.state === "offline") return "offline";
  if (f.state === "lost") return "connection lost";
  if (isSlow(f, now)) return "not answering";
  return f.state === "done" && f.unreadable > 0 ? `${count(f.unreadable)} unreadable` : null;
}

/** Path, time and the previous count: kept out of the row */
function folderTooltip(f: ScanFolderProgress): string {
  return [
    f.path,
    f.state === "done" && f.elapsed_ms !== null && `Read in ${formatDuration(f.elapsed_ms)}`,
    f.last_files > 0 && `Last scan: ${files(f.last_files)}`,
    (f.state === "offline" || f.state === "lost") && "Its files stay in the library",
  ]
    .filter(Boolean)
    .join("\n");
}

const DetailRow: React.FC<{
  state: ScanFolderState;
  name: string;
  files: number;
  title: string;
  unreadable?: number;
  note?: string | null;
  nested?: boolean;
}> = ({ state, name, files: n, title, unreadable = 0, note, nested }) => {
  const active = state === "reading" || state === "checking";
  return (
    <div className={`flex items-center gap-2 h-6 ${nested ? "pl-5" : ""}`} title={title}>
      <FolderIcon state={state} unreadable={unreadable} />
      <span
        className={`truncate min-w-0 flex-1 ${nested ? "" : "font-semibold"} ${
          active ? "text-text-primary" : state === "done" ? "text-text-secondary" : "text-text-muted"
        }`}
      >
        {name}
      </span>
      {note && <span className="shrink-0 text-text-muted">{note}</span>}
      {(state === "reading" || state === "done") && (
        <span className={`shrink-0 font-mono ${active ? "text-text-primary" : "text-text-muted"}`}>{count(n)}</span>
      )}
    </div>
  );
};

/** One row per drive; a drive with several folders lists them under it */
const ScanDetails: React.FC<{ progress: ScanProgress; now: number }> = ({ progress, now }) => {
  const row = (f: ScanFolderProgress, name: string, nested = false) => (
    <DetailRow
      key={f.folder_id}
      state={f.state}
      name={name}
      files={f.files}
      title={folderTooltip(f)}
      unreadable={f.unreadable}
      note={folderNote(f, now)}
      nested={nested}
    />
  );
  return (
    <div className="max-h-64 overflow-y-auto px-3.5 py-2 text-[11px]">
      {drivesOf(progress).map((drive) =>
        drive.folders.length === 1 ? (
          row(drive.folders[0], drive.folders[0].path)
        ) : (
          <React.Fragment key={drive.root}>
            <DetailRow
              state={driveState(drive.folders)}
              name={drive.root}
              files={sum(drive.folders, (f) => f.files)}
              title={`${drive.folders.filter((f) => isFinished(f.state)).length} of ${drive.folders.length} folders read`}
            />
            {drive.folders.map((f) => row(f, f.label || f.path, true))}
          </React.Fragment>
        )
      )}
    </div>
  );
};

const SCAN_TITLES: Record<ScanProgress["kind"], string> = {
  full: "Rescanning library",
  quick: "Checking library folders",
  repair: "Updating library matches",
  folders: "Checking library folders",
};

const ICON_BUTTON = "p-0.5 rounded-md text-text-muted hover:text-text-primary hover:bg-bg-tertiary transition";

/** Looks like an anime card: title, a line with its number in the accent color, the strip along the edge */
const ActivityCard: React.FC<{
  title: string;
  time?: string;
  status: Status;
  error: string | null;
  steps: string[];
  current: number;
  /** Ended well: fades out unless something keeps it */
  lingering: boolean;
  onClose: () => void;
  closeTitle: string;
  detailsOpen?: boolean;
  onToggleDetails?: () => void;
  children?: React.ReactNode;
}> = ({ title, time, status, error, steps, current, lingering, onClose, closeTitle, detailsOpen, onToggleDetails, children }) => (
  <div
    className={`pointer-events-auto max-w-[calc(100vw-2.5rem)] rounded-2xl overflow-hidden shadow-2xl border border-border-subtle bg-bg-secondary ${
      detailsOpen ? "w-96" : "w-80"
    } ${lingering ? "animate-toast-linger" : "animate-toast-in"}`}
  >
    <div className="px-3.5 pt-3 pb-2.5 space-y-1">
      <div className="flex items-center gap-1.5">
        {error && <AlertCircle className="w-3.5 h-3.5 text-red-400 shrink-0" />}
        <span className="flex-1 truncate text-xs font-bold text-text-primary">{title}</span>
        {time && <span className="text-[11px] font-mono text-text-muted">{time}</span>}
        {onToggleDetails && (
          <button
            type="button"
            onClick={onToggleDetails}
            title={detailsOpen ? "Hide drives" : "Show drives"}
            aria-label={detailsOpen ? "Hide drives" : "Show drives"}
            aria-expanded={detailsOpen}
            className={ICON_BUTTON}
          >
            <ChevronDown className={`w-3.5 h-3.5 transition-transform ${detailsOpen ? "rotate-180" : ""}`} />
          </button>
        )}
        <button type="button" onClick={onClose} title={closeTitle} aria-label={closeTitle} className={ICON_BUTTON}>
          <X className="w-3.5 h-3.5" />
        </button>
      </div>
      {error ? (
        <p className="text-[11px] text-red-400 break-words">{error}</p>
      ) : (
        <p className="flex items-center gap-2 text-[11px]">
          <span className="flex-1 truncate text-text-secondary" title={status.text}>
            {status.text}
          </span>
          {status.value && <span className="shrink-0 font-mono font-bold text-accent">{status.value}</span>}
        </p>
      )}
    </div>
    <StepStrip steps={steps} current={current} failed={!!error} />
    {children}
  </div>
);

const SCAN_STEP_LABELS: Record<ScanProgress["step"], string> = {
  reading: "Reading",
  parsing: "Parsing",
  saving: "Saving",
  matching: "Matching",
};

const ScanCard: React.FC<{ scan: NonNullable<ActivityState["scan"]>; detailsOpen: boolean }> = ({
  scan: { progress, error },
  detailsOpen,
}) => {
  const now = useNow(1000);
  // A quick scan only matches again when it linked a folder
  const matches = progress.kind === "full" || progress.kind === "repair" || progress.step === "matching";
  const steps: ScanProgress["step"][] = ["reading", "parsing", "saving", ...(matches ? (["matching"] as const) : [])];
  const { result } = progress;
  const done = result !== null && !error;
  const hasDetails = progress.folders.length > 0;
  return (
    <ActivityCard
      title={error ? "Library scan failed" : done ? "Library up to date" : SCAN_TITLES[progress.kind]}
      time={result ? formatDuration(result.elapsed_ms) : clock(progress.started_at_ms, now)}
      status={scanStatus(progress, now)}
      error={error}
      steps={steps.map((s) => SCAN_STEP_LABELS[s])}
      current={done ? steps.length : steps.indexOf(progress.step)}
      lingering={done && !detailsOpen}
      onClose={closeScan}
      closeTitle={result ? "Close" : "Hide (the scan goes on)"}
      detailsOpen={detailsOpen && hasDetails}
      onToggleDetails={hasDetails ? toggleDetails : undefined}
    >
      {detailsOpen && hasDetails && <ScanDetails progress={progress} now={now} />}
    </ActivityCard>
  );
};

const SyncCard: React.FC<{ sync: NonNullable<ActivityState["sync"]> }> = ({ sync }) => {
  const tracker = useTracker();
  const now = useNow(1000);
  const { progress, error, result, entries } = sync;
  // Sending and details only happen when there is something to send, or something new
  const steps: [SyncProgress["step"], string][] = [
    ...(sync.sentChanges ? ([["sending", "Sending"]] as [SyncProgress["step"], string][]) : []),
    ["fetching", "Downloading"],
    ["merging", "Comparing"],
    ...(sync.fetchedDetails ? ([["details", "New anime"]] as [SyncProgress["step"], string][]) : []),
  ];
  return (
    <ActivityCard
      title={error ? `${tracker.name} sync failed` : result ? `Synced with ${tracker.name}` : `Syncing with ${tracker.name}`}
      time={result ? formatDuration(result.elapsedMs) : error ? undefined : clock(progress.started_at_ms, now)}
      status={
        result
          ? { text: result.text, value: entries === null ? undefined : `${count(entries)} anime` }
          : syncStatus(progress, tracker.name, now)
      }
      error={error}
      steps={steps.map(([, label]) => label)}
      // Connecting counts as the start of the first step
      current={result ? steps.length : Math.max(0, steps.findIndex(([s]) => s === progress.step))}
      lingering={result !== null}
      onClose={closeSync}
      closeTitle={error || result ? "Close" : "Hide (the sync goes on)"}
    />
  );
};

/** Library scans and tracker syncs, one card each (`activityStore` decides which ones show, and for how long) */
export const ActivityToast: React.FC = () => {
  const { scan, sync, detailsOpen } = useActivity((s) => s);
  return (
    <>
      {scan && isVisible(scan) && <ScanCard key={`scan-${scan.progress.id}`} scan={scan} detailsOpen={detailsOpen} />}
      {sync && isVisible(sync) && <SyncCard key={`sync-${sync.progress.started_at_ms}`} sync={sync} />}
    </>
  );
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
