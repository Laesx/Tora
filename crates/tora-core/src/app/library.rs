//! Library folders and scans as the apps use them, and playing a file from the library.

use super::AppCore;
use crate::db::{Database, LibraryFolder};
use crate::library::scanner::{check_readable, LibraryMonitorHandle, ScanSummary};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

/// A file must open and give a byte within this long before a player gets it.
const READ_TIMEOUT: Duration = Duration::from_secs(5);

impl AppCore {
    /// Adds and scans a folder, then watches it. Returns every library folder.
    pub async fn add_library_folder(&self, path: String, label: Option<String>) -> Result<Vec<LibraryFolder>, String> {
        let monitor = self.monitor.clone();
        self.blocking(move |db| {
            db.add_library_folder(&path, label)?;
            let _ = db.scan_all_library_folders();
            monitor.reload();
            db.list_library_folders()
        })
        .await
    }

    pub async fn remove_library_folder(&self, folder_id: i64) -> Result<Vec<LibraryFolder>, String> {
        let monitor = self.monitor.clone();
        self.blocking(move |db| {
            let folders = db.remove_library_folder(folder_id)?;
            monitor.reload();
            Ok(folders)
        })
        .await
    }

    /// The user's "Rescan": every folder, then every file is matched again.
    pub async fn scan_library(&self) -> Result<ScanSummary, String> {
        // It also checks now which library folders can be read (offline ones, watched network ones)
        self.monitor.retry_now();
        let summary = self.blocking(|db| db.scan_all_library_folders()).await?;
        log_scan("full scan", &summary);
        Ok(summary)
    }

    /// Only what changed on disk (startup).
    pub async fn quick_scan_library(&self) -> Result<ScanSummary, String> {
        let summary = self.blocking(|db| db.quick_scan_library_folders()).await?;
        log_scan("quick scan", &summary);
        Ok(summary)
    }

    /// Plays a file with the player from the settings, or the default app. A file in an offline library
    /// folder, or one that can't be read (a network drive answering from a cached listing), is refused with
    /// the reason instead of handed to a player that can't open it.
    pub async fn play_file(&self, file: String) -> Result<(), String> {
        self.blocking(move |db| {
            if let Some((folder_id, folder_path)) = db.folder_of_file(&file) {
                if db.offline_folders().contains_key(&folder_id) {
                    return Err(format!("{} can't be reached right now", folder_path));
                }
            }
            check_readable(Path::new(&file), READ_TIMEOUT)?;
            crate::system::play_file(&file, &db.get_settings()?.custom_media_player_path)
        })
        .await
    }

    /// Two folders of made-up episodes, to try the library without having one.
    pub async fn create_demo_library(&self) -> Result<ScanSummary, String> {
        let app_dir: PathBuf = self.data_dir.clone();
        let monitor = self.monitor.clone();
        self.blocking(move |db| {
            let demo_drive_a = app_dir.join("DemoLibrary_DriveA_Seasonal");
            let demo_drive_b = app_dir.join("DemoLibrary_DriveB_Archive");

            std::fs::create_dir_all(&demo_drive_a).map_err(|e| e.to_string())?;
            std::fs::create_dir_all(&demo_drive_b).map_err(|e| e.to_string())?;

            let sample_files_a = [
                "[SubsPlease] Sousou no Frieren - 24 (1080p) [F02B9C1A].mkv",
                "[SubsPlease] Sousou no Frieren - 25 (1080p) [A12B3C4D].mkv",
                "[SubsPlease] Sousou no Frieren - 26 (1080p) [B23C4D5E].mkv",
                "[SubsPlease] Sousou no Frieren - 27 (1080p) [C34D5E6F].mkv",
                "[SubsPlease] Sousou no Frieren - 28 (1080p) [D45E6F70].mkv",
                "[Erai-raws] Dandadan - 07 [1080p][HEVC 10bit][Multiple Subtitle][11223344].mkv",
                "[Erai-raws] Dandadan - 08 [1080p][HEVC 10bit][Multiple Subtitle][55667788].mkv",
                "[Erai-raws] Dandadan - 09 [1080p][HEVC 10bit][Multiple Subtitle][99AABBCC].mkv",
                "[SubsPlease] Dungeon Meshi - 18 (1080p) [AABBCCDD].mkv",
                "[SubsPlease] Dungeon Meshi - 19 (1080p) [BBCCDDEE].mkv",
                "[SubsPlease] Dungeon Meshi - 20 (1080p) [CCDDEEFF].mkv",
            ];

            let sample_files_b = [
                "[EMBER] Bocchi the Rock! - S01E11 [1080p] [HEVC WEBRip 10bit] [Dual-Audio].mkv",
                "[EMBER] Bocchi the Rock! - S01E12 [1080p] [HEVC WEBRip 10bit] [Dual-Audio].mkv",
                "[Judas] Kusuriya no Hitorigoto - 23 [1080p][HEVC x265 10bit].mkv",
                "[Judas] Kusuriya no Hitorigoto - 24 [1080p][HEVC x265 10bit].mkv",
                "[Coalgirls] Toradora! - 01 (1920x1080 Blu-ray FLAC) [1234ABCD].mkv",
                "[Coalgirls] Toradora! - 25 (1920x1080 Blu-ray FLAC) [ABCD1234].mkv",
            ];

            for name in &sample_files_a {
                let p = demo_drive_a.join(name);
                if !p.exists() {
                    std::fs::write(&p, b"TORA_DEMO_MEDIA_STREAM").map_err(|e| e.to_string())?;
                }
            }
            for name in &sample_files_b {
                let p = demo_drive_b.join(name);
                if !p.exists() {
                    std::fs::write(&p, b"TORA_DEMO_MEDIA_STREAM").map_err(|e| e.to_string())?;
                }
            }

            db.add_library_folder(
                &demo_drive_a.to_string_lossy(),
                Some("Seasonal Anime (Demo Folder A)".into()),
            )?;
            db.add_library_folder(
                &demo_drive_b.to_string_lossy(),
                Some("BD Archive (Demo Folder B)".into()),
            )?;

            let summary = db.scan_all_library_folders()?;
            monitor.reload();
            Ok(summary)
        })
        .await
    }
}

fn log_scan(kind: &str, s: &ScanSummary) {
    log::info!(
        target: "library",
        "{}: {} folders, {} files ({} parsed, {} removed, {} matched) in {}ms",
        kind,
        s.folders_scanned,
        s.total_files_indexed,
        s.newly_parsed,
        s.removed_files,
        s.matched_files,
        s.elapsed_ms
    );
}

/// Adds `folder` as a library folder (and starts watching it) unless an enabled library folder already
/// contains it, so files downloaded there are indexed and matched.
pub(super) fn ensure_library_folder(db: &Database, monitor: &LibraryMonitorHandle, folder: &str) {
    let norm = |p: &str| p.trim().trim_end_matches(['\\', '/']).replace('/', "\\").to_lowercase();
    let target = norm(folder);
    let covered = db.library_folder_rows().unwrap_or_default().iter().any(|f| {
        let root = norm(&f.path);
        f.enabled && (target == root || target.starts_with(&format!("{}\\", root)))
    });
    if covered {
        return;
    }
    match db.add_library_folder(folder, None) {
        Ok(_) => {
            let _ = db.quick_scan_library_folders();
            monitor.reload();
        }
        Err(e) => log::warn!(target: "torrents", "couldn't add the download folder to the library: {}", e),
    }
}

/// Every minute: once `library_network_rescan_minutes` have passed since the last rescan (the startup scan
/// counts as one), quick-scans the library folders on network drives that can be read, through the
/// watcher's worker. A mount such as rclone reports no change made on its server.
pub(super) fn spawn_network_rescan_loop(db: Arc<Database>, monitor: LibraryMonitorHandle) {
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(std::time::Duration::from_secs(60));
        tick.tick().await;
        let mut last = std::time::Instant::now();
        loop {
            tick.tick().await;
            let db_c = db.clone();
            let Ok(Ok(minutes)) =
                tokio::task::spawn_blocking(move || db_c.get_settings().map(|s| s.library_network_rescan_minutes))
                    .await
            else {
                continue;
            };
            if minutes == 0 || last.elapsed() < std::time::Duration::from_secs(minutes as u64 * 60) {
                continue;
            }
            last = std::time::Instant::now();
            let db_c = db.clone();
            let Ok(Ok(ids)) = tokio::task::spawn_blocking(move || db_c.network_folder_ids()).await else {
                continue;
            };
            if !ids.is_empty() {
                log::debug!(target: "library", "periodic rescan of {} network folders", ids.len());
                monitor.rescan_folders(&ids);
            }
        }
    });
}
