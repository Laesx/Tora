import React, { useEffect, useRef, useState } from "react";
import { open } from "@tauri-apps/plugin-dialog";
import {
  AlertCircle,
  ArrowRight,
  CheckCircle2,
  Clock,
  Download,
  FolderOpen,
  Loader2,
  Plug,
  Plus,
  RotateCcw,
  Route,
  Trash2,
  Zap,
} from "lucide-react";
import { AppSettings, DetectedTorrentApp, PathMapping, RemoteAuth, RemoteClientInfo, RemoteClientInput } from "@/lib/types";
import { toraApi } from "@/lib/api";
import { useToast } from "@/contexts/toast";
import { Segmented, ToggleRow } from "@/features/settings/SettingRow";

interface TorrentSettingsProps {
  settings: AppSettings;
  onUpdateSettings: (next: AppSettings) => Promise<void>;
}

const REFRESH_OPTIONS = [
  { value: 0, label: "Manual only" },
  { value: 15, label: "Every 15 minutes" },
  { value: 30, label: "Every 30 minutes" },
  { value: 60, label: "Every hour" },
  { value: 180, label: "Every 3 hours" },
  { value: 360, label: "Every 6 hours" },
];

const SOURCE_LABEL: Record<DetectedTorrentApp["source"], string> = {
  custom: "chosen by you",
  association: "default app for .torrent files",
  registry: "qBittorrent install",
  program_files: "found in Program Files",
  none: "no torrent app found",
  remote: "qBittorrent Web UI",
};

const cardClass = "bg-bg-secondary border border-border-subtle rounded-2xl p-5 space-y-4";
const inputClass =
  "w-full px-3 py-2 rounded-xl bg-bg-primary border border-border-subtle text-xs text-text-primary focus:outline-none focus:border-accent";

const buttonClass =
  "px-3 py-2 rounded-xl bg-bg-tertiary hover:bg-bg-elevated border border-border-subtle text-text-primary text-xs font-semibold flex items-center gap-1.5 shrink-0 disabled:opacity-50";

const SEND_TO_OPTIONS = [
  { id: "app", label: "This PC" },
  { id: "remote", label: "qBittorrent Web UI" },
] as const;

const AUTH_OPTIONS: readonly { id: RemoteAuth; label: string }[] = [
  { id: "none", label: "None (qui proxy URL)" },
  { id: "api_key", label: "API key" },
  { id: "login", label: "Username & password" },
];

type TestState = { state: "running" } | { state: "ok" | "error"; text: string };

/** The remote qBittorrent's address and sign-in. The URL and the secret are write-only: the backend never sends
 * them back, so their fields stay empty and only replace what is saved when something is typed. */
const RemoteConnection: React.FC = () => {
  const [info, setInfo] = useState<RemoteClientInfo | null>(null);
  const [url, setUrl] = useState("");
  const [username, setUsername] = useState("");
  const [secret, setSecret] = useState("");
  const [test, setTest] = useState<TestState | null>(null);
  // Saves run one after another, so a test waits for the one a blur started
  const saving = useRef<Promise<unknown>>(Promise.resolve());

  useEffect(() => {
    toraApi
      .getTorrentRemote()
      .then((i) => {
        setInfo(i);
        setUsername(i.username);
      })
      .catch(() => setInfo(null));
  }, []);

  const save = (patch: Partial<RemoteClientInput>) => {
    if (!info) return Promise.resolve();
    const input: RemoteClientInput = { auth: info.auth, username: info.username, ...patch };
    const run = saving.current.then(() =>
      toraApi.saveTorrentRemote(input).then((next) => {
        setInfo(next);
        setTest(null);
      })
    );
    saving.current = run.catch(() => undefined);
    return run;
  };

  /** Saves what was typed and not saved yet. */
  const commit = async () => {
    const patch: Partial<RemoteClientInput> = {};
    if (url.trim()) patch.url = url.trim();
    if (secret.trim()) patch.secret = secret.trim();
    if (info && username.trim() !== info.username) patch.username = username.trim();
    if (Object.keys(patch).length === 0) return saving.current;
    await save(patch);
    setUrl("");
    setSecret("");
  };

  const runTest = async () => {
    setTest({ state: "running" });
    try {
      await commit();
      const version = await toraApi.testTorrentRemote();
      setTest({ state: "ok", text: `Connected to qBittorrent ${version}` });
    } catch (err) {
      setTest({ state: "error", text: String(err) });
    }
  };

  if (!info) return null;
  const onEnter = (e: React.KeyboardEvent) => e.key === "Enter" && void commit();
  return (
    <div className="space-y-3">
      <div>
        <label className="block text-[11px] text-text-muted mb-1">Web UI address</label>
        <input
          value={url}
          onChange={(e) => setUrl(e.target.value)}
          onBlur={() => void commit()}
          onKeyDown={onEnter}
          placeholder={info.has_url ? `${info.url}  (saved: type to replace)` : "http://server:8080 or a qui proxy URL"}
          className={`${inputClass} font-mono`}
          spellCheck={false}
          autoComplete="off"
        />
      </div>
      <div>
        <label className="block text-[11px] text-text-muted mb-1">Sign-in</label>
        <div className="flex">
          <Segmented value={info.auth} options={AUTH_OPTIONS} onChange={(auth) => void save({ auth })} />
        </div>
      </div>
      {info.auth === "login" && (
        <div className="max-w-xs">
          <label className="block text-[11px] text-text-muted mb-1">Username</label>
          <input
            value={username}
            onChange={(e) => setUsername(e.target.value)}
            onBlur={() => void commit()}
            onKeyDown={onEnter}
            className={inputClass}
            autoComplete="off"
          />
        </div>
      )}
      {info.auth !== "none" && (
        <div className="max-w-xs">
          <label className="block text-[11px] text-text-muted mb-1">{info.auth === "login" ? "Password" : "API key"}</label>
          <input
            type="password"
            value={secret}
            onChange={(e) => setSecret(e.target.value)}
            onBlur={() => void commit()}
            onKeyDown={onEnter}
            placeholder={info.has_secret ? "Saved: type to replace" : info.auth === "api_key" ? "qbt_…" : ""}
            className={`${inputClass} font-mono`}
            autoComplete="new-password"
          />
        </div>
      )}
      <p className="text-[11px] text-text-muted">
        {info.auth === "none"
          ? "In qui, create a client proxy key (Settings → Client proxy keys) and paste its URL: the key is part of it."
          : info.auth === "api_key"
            ? "qBittorrent 5.2 or newer: Preferences → WebUI → API key."
            : "The qBittorrent Web UI's own username and password."}
      </p>
      <div className="flex items-center gap-3">
        <button onClick={() => void runTest()} disabled={test?.state === "running"} className={buttonClass}>
          {test?.state === "running" ? <Loader2 className="w-3.5 h-3.5 animate-spin" /> : <Plug className="w-3.5 h-3.5" />}
          Test connection
        </button>
        {test && test.state !== "running" && (
          <span
            className={`text-[11px] flex items-center gap-1.5 min-w-0 ${
              test.state === "ok" ? "text-emerald-400" : "text-red-400"
            }`}
          >
            {test.state === "ok" ? (
              <CheckCircle2 className="w-3.5 h-3.5 shrink-0" />
            ) : (
              <AlertCircle className="w-3.5 h-3.5 shrink-0" />
            )}
            <span className="truncate" title={test.text}>
              {test.text}
            </span>
          </span>
        )}
      </div>
    </div>
  );
};

/** Folders on this PC → the same folders as the remote qBittorrent sees them. Committed on blur, like the
 * download folder. */
const PathMappings: React.FC<{ mappings: PathMapping[]; onSave: (next: PathMapping[]) => Promise<void> }> = ({
  mappings,
  onSave,
}) => {
  const [rows, setRows] = useState<PathMapping[]>(mappings);
  useEffect(() => setRows(mappings), [mappings]);

  const commit = (next: PathMapping[]) => {
    const cleaned = next
      .map((m) => ({ local: m.local.trim(), remote: m.remote.trim() }))
      .filter((m) => m.local || m.remote);
    if (JSON.stringify(cleaned) !== JSON.stringify(mappings)) void onSave(cleaned);
  };
  const setRow = (i: number, patch: Partial<PathMapping>) =>
    setRows((rs) => rs.map((r, j) => (j === i ? { ...r, ...patch } : r)));

  const browse = async (i: number) => {
    const picked = await open({ directory: true, multiple: false, title: "Select a folder on this PC" });
    if (picked && typeof picked === "string") {
      const next = rows.map((r, j) => (j === i ? { ...r, local: picked } : r));
      setRows(next);
      commit(next);
    }
  };

  return (
    <div className={cardClass}>
      <h2 className="text-sm font-bold text-text-primary flex items-center gap-2">
        <Route className="w-4 h-4 text-accent" />
        Path mappings
      </h2>
      <p className="text-[11px] text-text-muted">
        The same folder as this PC and the qBittorrent server see it, for example{" "}
        <span className="font-mono">Y:\Anime</span> → <span className="font-mono">/mnt/pool/Anime</span>. Folders no mapping
        covers are skipped: map the download folder so every anime has a folder to go to.
      </p>
      {rows.map((row, i) => (
        <div key={i} className="flex items-center gap-2">
          <input
            value={row.local}
            onChange={(e) => setRow(i, { local: e.target.value })}
            onBlur={() => commit(rows)}
            placeholder="Y:\Anime"
            className={`${inputClass} font-mono`}
            spellCheck={false}
          />
          <button onClick={() => void browse(i)} className={buttonClass} title="Browse…">
            <FolderOpen className="w-3.5 h-3.5" />
          </button>
          <ArrowRight className="w-3.5 h-3.5 text-text-muted shrink-0" />
          <input
            value={row.remote}
            onChange={(e) => setRow(i, { remote: e.target.value })}
            onBlur={() => commit(rows)}
            placeholder="/mnt/pool/Anime"
            className={`${inputClass} font-mono`}
            spellCheck={false}
          />
          <button
            onClick={() => {
              const next = rows.filter((_, j) => j !== i);
              setRows(next);
              commit(next);
            }}
            className="p-2 rounded-xl text-text-muted hover:text-red-400 shrink-0"
            title="Remove"
          >
            <Trash2 className="w-3.5 h-3.5" />
          </button>
        </div>
      ))}
      <button onClick={() => setRows((rs) => [...rs, { local: "", remote: "" }])} className={buttonClass}>
        <Plus className="w-3.5 h-3.5" /> Add mapping
      </button>
    </div>
  );
};

export const TorrentSettingsSection: React.FC<TorrentSettingsProps> = ({ settings, onUpdateSettings }) => {
  const showToast = useToast();
  const [app, setApp] = useState<DetectedTorrentApp | null>(null);
  // The folder is committed on blur / Enter / Browse: saving adds it to the library, so never per keystroke
  const [folder, setFolder] = useState(settings.torrent_download_folder);
  useEffect(() => setFolder(settings.torrent_download_folder), [settings.torrent_download_folder]);

  const remote = settings.torrent_send_to === "remote";

  useEffect(() => {
    if (remote) return;
    toraApi.detectTorrentApp(settings.torrent_app_path).then(setApp).catch(() => setApp(null));
  }, [settings.torrent_app_path, remote]);

  const update = (patch: Partial<AppSettings>) => onUpdateSettings({ ...settings, ...patch });

  const commitFolder = async (value: string) => {
    const v = value.trim();
    if (v === settings.torrent_download_folder.trim()) return;
    await update({ torrent_download_folder: v });
    if (v) showToast("Download folder saved and added to library", "success");
  };

  const browseApp = async () => {
    const picked = await open({
      multiple: false,
      directory: false,
      title: "Select your torrent application",
      filters: [{ name: "Applications", extensions: ["exe"] }],
    });
    if (picked && typeof picked === "string") await update({ torrent_app_path: picked });
  };

  const browseFolder = async () => {
    const picked = await open({ directory: true, multiple: false, title: "Select the default download folder" });
    if (picked && typeof picked === "string") {
      setFolder(picked);
      await commitFolder(picked);
    }
  };

  return (
    <>
      <div className={cardClass}>
        <div className="flex items-center justify-between gap-3">
          <h2 className="text-sm font-bold text-text-primary flex items-center gap-2">
            <Download className="w-4 h-4 text-accent" />
            Send torrents to
          </h2>
          <Segmented
            value={settings.torrent_send_to}
            options={SEND_TO_OPTIONS}
            onChange={(torrent_send_to) => void update({ torrent_send_to })}
          />
        </div>
        {remote ? (
          <RemoteConnection />
        ) : (
          <>
            <p className="text-[11px] text-text-muted">
              Supported clients (qBittorrent, µTorrent, Deluge, PicoTorrent, aria2, Transmission) receive the save folder
              automatically.
            </p>
            <div className="flex items-center gap-3 rounded-xl bg-bg-primary border border-border-subtle px-3.5 py-3">
              <div className="min-w-0 flex-1">
                <div className="text-xs font-semibold text-text-primary">{app?.label ?? "Detecting…"}</div>
                <div className="text-[11px] text-text-muted font-mono truncate" title={app?.path}>
                  {app?.path || "Torrents will open with the system's default handler"}
                </div>
                {app && <div className="text-[10px] text-text-muted mt-0.5">{SOURCE_LABEL[app.source]}</div>}
              </div>
              <button
                onClick={() => void browseApp()}
                className="px-3 py-2 rounded-xl bg-bg-tertiary hover:bg-bg-elevated border border-border-subtle text-text-primary text-xs font-semibold flex items-center gap-1.5 shrink-0"
              >
                <FolderOpen className="w-3.5 h-3.5" /> Choose…
              </button>
              {settings.torrent_app_path && (
                <button
                  onClick={() => void update({ torrent_app_path: "" })}
                  className="px-3 py-2 rounded-xl text-text-secondary hover:text-text-primary text-xs flex items-center gap-1.5 shrink-0"
                >
                  <RotateCcw className="w-3.5 h-3.5" /> Auto-detect
                </button>
              )}
            </div>
          </>
        )}
        <div className="max-w-xs">
          <label className="block text-[11px] text-text-muted mb-1">qBittorrent category (optional)</label>
          <input
            value={settings.torrent_category}
            onChange={(e) => void update({ torrent_category: e.target.value })}
            placeholder="anime"
            className={inputClass}
          />
        </div>
      </div>

      <div className={cardClass}>
        <h2 className="text-sm font-bold text-text-primary flex items-center gap-2">
          <FolderOpen className="w-4 h-4 text-accent" />
          Download folder
        </h2>
        <p className="text-[11px] text-text-muted">
          Default folder for anime without a linked folder. Automatically watched as a library folder.
        </p>
        <div className="flex items-center gap-2">
          <input
            value={folder}
            onChange={(e) => setFolder(e.target.value)}
            onBlur={() => void commitFolder(folder)}
            onKeyDown={(e) => e.key === "Enter" && void commitFolder(folder)}
            placeholder="D:\Anime"
            className={`${inputClass} font-mono`}
          />
          <button
            onClick={() => void browseFolder()}
            className="px-3 py-2 rounded-xl bg-bg-tertiary hover:bg-bg-elevated border border-border-subtle text-text-primary text-xs font-semibold flex items-center gap-1.5 shrink-0"
          >
            <FolderOpen className="w-3.5 h-3.5" /> Browse…
          </button>
        </div>
        <ToggleRow
          flush
          label="Create a subfolder per anime"
          checked={settings.torrent_create_subfolder}
          onChange={(checked) => void update({ torrent_create_subfolder: checked })}
        />
      </div>

      {remote && (
        <PathMappings
          mappings={settings.torrent_path_mappings}
          onSave={(torrent_path_mappings) => update({ torrent_path_mappings })}
        />
      )}

      <div className={cardClass}>
        <h2 className="text-sm font-bold text-text-primary flex items-center gap-2">
          <Clock className="w-4 h-4 text-accent" />
          Feed refresh
        </h2>
        <div className="max-w-xs">
          <select
            value={settings.torrent_refresh_minutes}
            onChange={(e) => void update({ torrent_refresh_minutes: Number(e.target.value) })}
            className={inputClass}
          >
            {REFRESH_OPTIONS.map((o) => (
              <option key={o.value} value={o.value}>
                {o.label}
              </option>
            ))}
          </select>
        </div>
        <ToggleRow
          flush
          icon={Zap}
          label="Download auto-selected releases after each refresh"
          disabled={settings.torrent_refresh_minutes === 0}
          checked={settings.torrent_auto_download}
          onChange={(checked) => void update({ torrent_auto_download: checked })}
        />
      </div>
    </>
  );
};
