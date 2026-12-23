import React, { useDeferredValue, useEffect, useMemo, useState } from "react";
import {
  HardDrive,
  FolderPlus,
  RefreshCw,
  Trash2,
  Play,
  FolderOpen,
  Link2,
  CheckCircle2,
  AlertCircle,
  Search,
  Sparkles,
  Database,
  Film,
  CloudOff,
} from "lucide-react";
import { open } from "@tauri-apps/plugin-dialog";
import {
  AnimeEntry,
  DriveStorageSummary,
  LibraryFolder,
  LocalEpisodeFile,
} from "@/lib/types";
import { formatBytes } from "@/lib/format";
import { toraApi } from "@/lib/api";
import { formatDateTime, formatTime } from "@/lib/dates";
import { useOfflineFolders } from "@/contexts/library";
import { useActivity } from "@/app/activityStore";
import { FolderScanBadge } from "@/app/ActivityToast";
import { useAnimeTitle } from "@/contexts/titles";
import { useToast } from "@/contexts/toast";
import { useAnimeActions } from "@/contexts/animeActions";

/** Tooltip saying what decided a file's match. */
function matchKindHint(kind: LocalEpisodeFile["match_kind"]): string | undefined {
  switch (kind) {
    case "alias":
      return "Matched by alias";
    case "title":
      return "Matched by title";
    case "folder":
      return "Matched by linked folder";
    case "directory":
      return "Matched by folder name";
    case "fuzzy":
      return "Fuzzy title match";
    case "relation":
      return "Matched by title (episode remapped)";
    default:
      return undefined;
  }
}

interface LibraryManagerViewProps {
  animeList: AnimeEntry[];
  refreshTick?: number;
  onRefreshAnimeList: () => Promise<void>;
}

export const LibraryManagerView: React.FC<LibraryManagerViewProps> = ({
  animeList,
  refreshTick = 0,
  onRefreshAnimeList,
}) => {
  // A reference inside another task: quick edit, never the page
  const { openQuickEdit: openAnime } = useAnimeActions();
  const showToast = useToast();
  const titleOf = useAnimeTitle();
  const offlineFolders = useOfflineFolders();
  const [folders, setFolders] = useState<LibraryFolder[]>([]);
  const [drives, setDrives] = useState<DriveStorageSummary[]>([]);
  const [episodes, setEpisodes] = useState<LocalEpisodeFile[]>([]);
  const [newPath, setNewPath] = useState("");
  const [newLabel, setNewLabel] = useState("");
  const [busy, setScanning] = useState(false);
  // Also a scan started elsewhere (F5, startup); the watcher's own rescans don't block the button
  const scanRunning = useActivity(
    ({ scan }) => scan !== null && !scan.progress.result && scan.progress.kind !== "folders"
  );
  const scanning = busy || scanRunning;

  // Filters for local episode browser
  const [searchQuery, setSearchQuery] = useState("");
  const [driveFilter, setDriveFilter] = useState("ALL");
  const [matchFilter, setMatchFilter] = useState<"ALL" | "MATCHED" | "UNMATCHED">("ALL");
  const [bindingFileId, setBindingFileId] = useState<number | null>(null);
  const [selectedBindAnimeId, setSelectedBindAnimeId] = useState<number>(
    animeList[0]?.id || 0
  );
  const [tableScrollTop, setTableScrollTop] = useState(0);

  const animeByIdMap = useMemo(() => {
    const map = new Map<number, AnimeEntry>();
    for (const a of animeList) {
      map.set(a.id, a);
    }
    return map;
  }, [animeList]);

  const loadLibraryState = async () => {
    try {
      const [f, d, eps] = await Promise.all([
        toraApi.getLibraryFolders(),
        toraApi.getDriveSummaries(),
        toraApi.getLocalEpisodes(null),
      ]);
      setFolders(f);
      setDrives(d);
      setEpisodes(eps);
    } catch (e: any) {
      showToast(`Error loading library: ${e}`, "error");
    }
  };

  // A folder going offline or coming back changes its drive's space too
  useEffect(() => {
    loadLibraryState();
  }, [animeList.length, refreshTick, offlineFolders]);

  /** "since 14:02", or with the date when it wasn't today */
  const offlineSince = (since: number) => {
    const date = new Date(since * 1000);
    return date.toDateString() === new Date().toDateString()
      ? formatTime(date, { hour: "2-digit", minute: "2-digit" })
      : formatDateTime(date, { day: "numeric", month: "short", hour: "2-digit", minute: "2-digit" });
  };

  const retryOffline = async () => {
    try {
      await toraApi.retryOfflineFolders();
      showToast("Checking offline folders…", "info");
    } catch (e) {
      showToast(String(e), "error");
    }
  };

  const handleBrowseFolder = async () => {
    try {
      const selected = await open({
        directory: true,
        multiple: false,
        title: "Select library folder",
      });
      if (selected && typeof selected === "string") {
        setNewPath(selected);
      }
    } catch {
      // Fallback if dialog cancelled
    }
  };

  const handleAddFolder = async (e: React.FormEvent) => {
    e.preventDefault();
    if (!newPath.trim()) return;
    setScanning(true);
    try {
      await toraApi.addLibraryFolder(
        newPath.trim(),
        newLabel.trim() || undefined
      );
      setNewPath("");
      setNewLabel("");
      await Promise.all([loadLibraryState(), onRefreshAnimeList()]);
      showToast("Library folder added", "success");
    } catch (err: any) {
      showToast(String(err), "error");
    } finally {
      setScanning(false);
    }
  };

  const handleRemoveFolder = async (folderId: number) => {
    try {
      await toraApi.removeLibraryFolder(folderId);
      await Promise.all([loadLibraryState(), onRefreshAnimeList()]);
      showToast("Removed library folder", "info");
    } catch (err: any) {
      showToast(String(err), "error");
    }
  };

  const handleScanAll = async () => {
    setScanning(true);
    try {
      await toraApi.scanLibrary();
      await Promise.all([loadLibraryState(), onRefreshAnimeList()]);
    } catch {
      // The scan's last progress event reports how it ended
    } finally {
      setScanning(false);
    }
  };


  const handleBindAlias = async (normalizedTitle: string, animeId: number) => {
    try {
      const matchedCount = await toraApi.bindTitleAlias(
        normalizedTitle,
        animeId
      );
      setBindingFileId(null);
      await Promise.all([loadLibraryState(), onRefreshAnimeList()]);
      showToast(
        `Linked "${normalizedTitle}" (${matchedCount} files)`,
        "success"
      );
    } catch (err: any) {
      showToast(String(err), "error");
    }
  };

  // Lowercased once per load, so typing never re-lowercases every file; fields are joined with a
  // newline (an input can't contain one) so a query never matches across two fields
  const searchHaystacks = useMemo(
    () =>
      episodes.map((ep) =>
        [ep.file_name, ep.parsed_title, ep.release_group ?? "", ep.matched_anime_title ?? ""]
          .join("\n")
          .toLowerCase()
      ),
    [episodes]
  );
  // Typing stays responsive with large libraries: filtering re-runs at lower priority
  const deferredQuery = useDeferredValue(searchQuery);

  const filteredEpisodes = useMemo(() => {
    const q = deferredQuery.trim().toLowerCase();
    return episodes.filter((ep, i) => {
      if (driveFilter !== "ALL" && ep.drive_root !== driveFilter) return false;
      if (matchFilter === "MATCHED" && !ep.matched_anime_id) return false;
      if (matchFilter === "UNMATCHED" && ep.matched_anime_id) return false;
      return !q || searchHaystacks[i].includes(q);
    });
  }, [episodes, searchHaystacks, deferredQuery, driveFilter, matchFilter]);

  return (
    <div className="space-y-6">
      {/* Multi-Drive Storage Cards */}
      {drives.length > 0 && (
        <div className="grid grid-cols-1 sm:grid-cols-2 lg:grid-cols-3 gap-4">
          {drives.map((d) => {
            const usedBytes = Math.max(
              0,
              d.drive_total_bytes - d.drive_free_bytes
            );
            const usedPct =
              d.drive_total_bytes > 0
                ? Math.min(100, Math.round((usedBytes / d.drive_total_bytes) * 100))
                : 0;
            const onDrive = folders.filter((f) => f.drive_root === d.drive_root);
            const driveOffline = onDrive.length > 0 && onDrive.every((f) => offlineFolders.has(f.id));
            return (
              <div
                key={d.drive_root}
                className="p-4 rounded-xl bg-bg-secondary border border-border-subtle space-y-3"
              >
                <div className="flex items-center justify-between">
                  <div className="flex items-center gap-2.5">
                    <div className="p-2 rounded-lg bg-accent/15 text-accent">
                      <HardDrive className="w-5 h-5" />
                    </div>
                    <div>
                      <h3 className="text-sm font-bold text-text-primary font-mono">
                        Drive {d.drive_root}
                      </h3>
                      <p className="text-[11px] text-text-muted">
                        {d.folder_count} library{" "}
                        {d.folder_count === 1 ? "folder" : "folders"} •{" "}
                        {d.anime_file_count} episodes
                      </p>
                    </div>
                  </div>
                  <span className="px-2 py-1 rounded bg-bg-tertiary text-xs font-mono text-accent font-semibold">
                    {formatBytes(d.anime_bytes)} anime
                  </span>
                </div>

                {driveOffline && (
                  <div className="flex items-center gap-1.5 text-[11px] font-semibold text-amber-400">
                    <CloudOff className="w-3.5 h-3.5 shrink-0" />
                    Offline: can't be read right now
                  </div>
                )}
                {!driveOffline && d.drive_total_bytes > 0 && (
                  <div className="space-y-1">
                    <div className="w-full h-2 rounded-full bg-bg-tertiary overflow-hidden">
                      <div
                        className="h-full bg-accent rounded-full transition-all"
                        style={{ width: `${usedPct}%` }}
                      />
                    </div>
                    <div className="flex justify-between text-[11px] text-text-muted font-mono">
                      <span>{formatBytes(d.drive_free_bytes)} free</span>
                      <span>
                        {usedPct}% of {formatBytes(d.drive_total_bytes)}
                      </span>
                    </div>
                  </div>
                )}
              </div>
            );
          })}
        </div>
      )}

      {/* Add Folder Form + Root Folders List */}
      <div className="bg-bg-secondary border border-border-subtle rounded-2xl p-5 space-y-4">
        <div className="flex flex-wrap items-center justify-between gap-3">
          <h2 className="text-sm font-bold text-text-primary flex items-center gap-2">
            <FolderPlus className="w-4 h-4 text-accent" />
            Library Folders
          </h2>

          <button
            onClick={handleScanAll}
            disabled={scanning}
            className="flex items-center gap-2 px-3.5 py-1.5 rounded-xl bg-accent hover:bg-accent-hover disabled:opacity-60 text-white text-xs font-semibold shadow-sm transition"
          >
            <RefreshCw
              className={`w-3.5 h-3.5 ${scanning ? "animate-spin" : ""}`}
            />
            {scanning ? "Scanning…" : "Rescan"}
          </button>
        </div>

        <form
          onSubmit={handleAddFolder}
          className="grid grid-cols-1 md:grid-cols-12 gap-2.5"
        >
          <div className="md:col-span-6 flex gap-2">
            <input
              type="text"
              value={newPath}
              onChange={(e) => setNewPath(e.target.value)}
              placeholder="D:\Anime"
              className="flex-1 px-3.5 py-2 rounded-xl bg-bg-primary border border-border-subtle text-xs font-mono text-text-primary focus:outline-none focus:border-accent"
            />
            <button
              type="button"
              onClick={handleBrowseFolder}
              className="px-3 py-2 rounded-xl bg-bg-tertiary hover:bg-bg-elevated border border-border-subtle text-xs text-text-secondary hover:text-text-primary transition shrink-0"
            >
              Browse...
            </button>
          </div>
          <div className="md:col-span-4">
            <input
              type="text"
              value={newLabel}
              onChange={(e) => setNewLabel(e.target.value)}
              placeholder="Optional label"
              className="w-full px-3.5 py-2 rounded-xl bg-bg-primary border border-border-subtle text-xs text-text-primary focus:outline-none focus:border-accent"
            />
          </div>
          <div className="md:col-span-2">
            <button
              type="submit"
              disabled={scanning || !newPath.trim()}
              className="w-full py-2 px-4 rounded-xl bg-accent hover:bg-accent-hover disabled:opacity-40 text-white text-xs font-semibold transition"
            >
              Add Folder
            </button>
          </div>
        </form>

        {folders.length === 0 ? (
          <div className="text-center py-8 border border-dashed border-border-subtle rounded-xl text-xs text-text-muted space-y-2">
            <p>
              No library folders added.
            </p>
          </div>
        ) : (
          <div className="divide-y divide-border-subtle border border-border-subtle rounded-xl overflow-hidden">
            {folders.map((folder) => (
              <div
                key={folder.id}
                className="flex flex-wrap items-center justify-between gap-3 px-4 py-3 bg-bg-primary/60 hover:bg-bg-tertiary/40 transition text-xs"
              >
                <div className="flex items-center gap-3 min-w-0">
                  <span className="px-2 py-1 rounded bg-accent/15 text-accent font-mono font-bold text-[11px]">
                    {folder.drive_root}
                  </span>
                  <div className="min-w-0">
                    <div className="font-semibold text-text-primary flex items-center gap-2">
                      <span>{folder.label}</span>
                      <span className="text-[11px] font-mono text-text-muted">
                        ({folder.file_count} files • {formatBytes(folder.total_bytes)})
                      </span>
                      {offlineFolders.has(folder.id) && (
                        <span
                          className="flex items-center gap-1 px-1.5 py-0.5 rounded bg-amber-500/15 text-amber-400 text-[10px] font-semibold"
                          title="This folder can't be read right now. Its files stay in the library; Tora checks it again every 30 seconds."
                        >
                          <CloudOff className="w-3 h-3 shrink-0" />
                          Offline since {offlineSince(offlineFolders.get(folder.id)!)}
                        </span>
                      )}
                      <FolderScanBadge folderId={folder.id} />
                    </div>
                    <div className="font-mono text-[11px] text-text-muted truncate">
                      {folder.path}
                    </div>
                  </div>
                </div>

                <div className="flex items-center gap-2">
                  {offlineFolders.has(folder.id) && (
                    <button
                      onClick={retryOffline}
                      className="flex items-center gap-1.5 px-2.5 py-1.5 rounded-lg bg-bg-tertiary hover:bg-bg-elevated text-text-secondary hover:text-text-primary transition text-[11px] font-semibold"
                      title="Check the offline folders now"
                    >
                      <RefreshCw className="w-3.5 h-3.5" />
                      Retry now
                    </button>
                  )}
                  <button
                    onClick={() => toraApi.revealInExplorer(folder.path)}
                    className="p-1.5 rounded-lg bg-bg-tertiary hover:bg-bg-elevated text-text-secondary hover:text-text-primary transition"
                    title="Open folder in Explorer"
                  >
                    <FolderOpen className="w-4 h-4" />
                  </button>
                  <button
                    onClick={() => handleRemoveFolder(folder.id)}
                    className="p-1.5 rounded-lg bg-red-500/10 hover:bg-red-500/20 text-red-400 transition"
                    title="Remove folder from library"
                  >
                    <Trash2 className="w-4 h-4" />
                  </button>
                </div>
              </div>
            ))}
          </div>
        )}
      </div>

      {/* Indexed Local Episodes Browser */}
      <div className="bg-bg-secondary border border-border-subtle rounded-2xl p-5 space-y-4">
        <div className="flex flex-wrap items-center justify-between gap-3">
          <h2 className="text-sm font-bold text-text-primary flex items-center gap-2">
            <Database className="w-4 h-4 text-accent" />
            Indexed Video Files ({filteredEpisodes.length} of {episodes.length})
          </h2>

          <div className="flex flex-wrap items-center gap-2">
            <div className="relative">
              <Search className="w-3.5 h-3.5 text-text-muted absolute left-3 top-1/2 -translate-y-1/2" />
              <input
                type="text"
                value={searchQuery}
                onChange={(e) => setSearchQuery(e.target.value)}
                placeholder="Filter files…"
                className="pl-8 pr-3 py-1.5 rounded-lg bg-bg-primary border border-border-subtle text-xs text-text-primary focus:outline-none focus:border-accent w-56"
              />
            </div>

            <select
              value={driveFilter}
              onChange={(e) => setDriveFilter(e.target.value)}
              className="px-2.5 py-1.5 rounded-lg bg-bg-primary border border-border-subtle text-xs text-text-primary"
            >
              <option value="ALL">All Drives</option>
              {drives.map((d) => (
                <option key={d.drive_root} value={d.drive_root}>
                  Drive {d.drive_root}
                </option>
              ))}
            </select>

            <select
              value={matchFilter}
              onChange={(e) => setMatchFilter(e.target.value as any)}
              className="px-2.5 py-1.5 rounded-lg bg-bg-primary border border-border-subtle text-xs text-text-primary"
            >
              <option value="ALL">All files</option>
              <option value="MATCHED">Matched</option>
              <option value="UNMATCHED">Unmatched</option>
            </select>
          </div>
        </div>

        {filteredEpisodes.length === 0 ? (
          <div className="text-center py-10 text-xs text-text-muted">
            No matching files.
          </div>
        ) : (
          <div
            onScroll={(e) => setTableScrollTop(e.currentTarget.scrollTop)}
            className="overflow-x-auto border border-border-subtle rounded-xl max-h-[420px] overflow-y-auto"
          >
            {(() => {
              const rowHeight = 46;
              const viewportHeight = 420;
              const overscan = 5;
              const totalRows = filteredEpisodes.length;
              const startRow = Math.max(
                0,
                Math.floor(tableScrollTop / rowHeight) - overscan
              );
              const endRow = Math.min(
                totalRows,
                Math.ceil((tableScrollTop + viewportHeight) / rowHeight) +
                overscan
              );
              const visibleEpisodes = filteredEpisodes.slice(startRow, endRow);
              const topSpacer = startRow * rowHeight;
              const bottomSpacer = Math.max(0, (totalRows - endRow) * rowHeight);

              return (
                <table className="w-full text-left border-collapse text-xs">
                  <thead className="bg-bg-tertiary text-text-muted uppercase text-[10px] sticky top-0 z-10">
                    <tr>
                      <th className="py-2.5 px-3">Drive</th>
                      <th className="py-2.5 px-3">Parsed Title</th>
                      <th className="py-2.5 px-3">Ep</th>
                      <th className="py-2.5 px-3">Metadata</th>
                      <th className="py-2.5 px-3">Linked Anime</th>
                      <th className="py-2.5 px-3 text-right">Size</th>
                      <th className="py-2.5 px-3 text-right">Actions</th>
                    </tr>
                  </thead>
                  <tbody className="divide-y divide-border-subtle bg-bg-primary/40">
                    {topSpacer > 0 && (
                      <tr style={{ height: topSpacer }} aria-hidden="true">
                        <td colSpan={7} className="p-0 border-0" />
                      </tr>
                    )}
                    {visibleEpisodes.map((ep) => {
                      const linkedAnime = ep.matched_anime_id
                        ? animeByIdMap.get(ep.matched_anime_id)
                        : undefined;
                      return (
                        <tr
                          key={ep.id}
                          style={{ height: rowHeight }}
                          className="hover:bg-bg-tertiary/50 transition-colors"
                        >
                          <td className="py-2 px-3 font-mono text-[11px] text-text-secondary">
                            {ep.drive_root}
                          </td>
                          <td className="py-2 px-3">
                            <div className="font-medium text-text-primary truncate max-w-xs">
                              {ep.parsed_title}
                            </div>
                            <div
                              className="text-[11px] text-text-muted truncate max-w-xs font-mono"
                              title={ep.file_path}
                            >
                              {ep.file_name}
                            </div>
                          </td>
                          <td
                            className="py-2 px-3 font-mono font-bold text-accent"
                            title={
                              ep.parsed_episode != null &&
                              ep.parsed_episode !== ep.episode_number
                                ? `Filename episode: ${ep.parsed_episode}`
                                : undefined
                            }
                          >
                            {ep.episode_number ?? "-"}
                          </td>
                          <td className="py-2 px-3">
                            <div className="flex flex-wrap gap-1">
                              {ep.release_group && (
                                <span className="px-1.5 py-0.5 rounded bg-bg-tertiary text-text-secondary text-[10px]">
                                  {ep.release_group}
                                </span>
                              )}
                              {ep.resolution && (
                                <span className="px-1.5 py-0.5 rounded bg-emerald-500/15 text-emerald-400 font-mono text-[10px]">
                                  {ep.resolution}
                                </span>
                              )}
                              {ep.video_terms.map((vt) => (
                                <span
                                  key={vt}
                                  className="px-1.5 py-0.5 rounded bg-blue-500/15 text-blue-400 font-mono text-[10px]"
                                >
                                  {vt}
                                </span>
                              ))}
                            </div>
                          </td>
                          <td className="py-2 px-3">
                            {linkedAnime || ep.matched_anime_title ? (
                              <button
                                onClick={() =>
                                  linkedAnime && openAnime(linkedAnime)
                                }
                                title={matchKindHint(ep.match_kind)}
                                className="flex items-center gap-1.5 text-emerald-400 hover:underline font-medium"
                              >
                                <CheckCircle2 className="w-3.5 h-3.5 shrink-0" />
                                <span className="truncate max-w-[180px]">
                                  {linkedAnime
                                    ? titleOf(linkedAnime)
                                    : ep.matched_anime_title}
                                </span>
                              </button>
                            ) : bindingFileId === ep.id ? (
                              <div className="flex items-center gap-1">
                                <select
                                  value={selectedBindAnimeId}
                                  onChange={(e) =>
                                    setSelectedBindAnimeId(
                                      Number(e.target.value)
                                    )
                                  }
                                  className="px-2 py-1 rounded bg-bg-primary border border-border-subtle text-[11px] text-text-primary max-w-[160px]"
                                >
                                  {animeList.map((a) => (
                                    <option key={a.id} value={a.id}>
                                      {titleOf(a)}
                                    </option>
                                  ))}
                                </select>
                                <button
                                  onClick={() =>
                                    handleBindAlias(
                                      ep.parsed_title || ep.normalized_title,
                                      selectedBindAnimeId
                                    )
                                  }
                                  className="px-2 py-1 rounded bg-accent text-white text-[10px] font-semibold"
                                >
                                  Link
                                </button>
                              </div>
                            ) : (
                              <button
                                onClick={() => {
                                  setBindingFileId(ep.id);
                                  setSelectedBindAnimeId(animeList[0]?.id || 0);
                                }}
                                className="flex items-center gap-1 text-amber-400 hover:underline text-[11px]"
                              >
                                <Link2 className="w-3.5 h-3.5" />
                                Link to anime
                              </button>
                            )}
                          </td>
                          <td className="py-2 px-3 text-right font-mono text-[11px] text-text-muted">
                            {formatBytes(ep.file_size)}
                          </td>
                          <td className="py-2 px-3 text-right">
                            <div className="flex items-center justify-end gap-1">
                              <button
                                onClick={() =>
                                  toraApi
                                    .playEpisodeFile(ep.file_path)
                                    .catch((e) => showToast(String(e), "error"))
                                }
                                className="p-1.5 rounded bg-accent/15 hover:bg-accent text-accent hover:text-white transition"
                                title="Play Episode"
                              >
                                <Play className="w-3.5 h-3.5 fill-current" />
                              </button>
                              <button
                                onClick={() =>
                                  toraApi.revealInExplorer(ep.file_path)
                                }
                                className="p-1.5 rounded bg-bg-tertiary hover:bg-bg-elevated text-text-secondary hover:text-text-primary transition"
                                title="Reveal in Explorer"
                              >
                                <FolderOpen className="w-3.5 h-3.5" />
                              </button>
                            </div>
                          </td>
                        </tr>
                      );
                    })}
                    {bottomSpacer > 0 && (
                      <tr style={{ height: bottomSpacer }} aria-hidden="true">
                        <td colSpan={7} className="p-0 border-0" />
                      </tr>
                    )}
                  </tbody>
                </table>
              );
            })()}
          </div>
        )}
      </div>
    </div>
  );
};
