//! Live progress of a library scan: which step it is on and what each folder is doing, sent as
//! `library-scan-progress` while a scan runs. One scan runs at a time (`Database::run_scan`).
//!
//! There is no percentage: how many files a folder holds isn't known until it was read. Counts are only paired
//! with a total where the total is known (parsing, matching).

use crate::db::LibraryFolder;
use crate::library::scanner::ScanSummary;
use serde::Serialize;
use std::sync::atomic::{AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Instant;

/// Payload: [`ScanProgress`]. The last one of a scan has its `result`.
pub const EVENT_SCAN_PROGRESS: &str = "library-scan-progress";

/// Counters are sent at most this often; a new step or folder state goes out at once.
const EMIT_EVERY_MS: u64 = 100;

pub type ScanEmitter = Box<dyn Fn(&ScanProgress) + Send + Sync>;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ScanKind {
    /// Rescan: every folder, then every file is matched again
    Full,
    /// Startup, or a new download folder
    Quick,
    /// The matching rules changed (`LIBRARY_MATCH_VERSION`)
    Repair,
    /// Some folders, for the watcher (a folder that came back, network folders now and then)
    Folders,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ScanStep {
    Reading,
    Parsing,
    Saving,
    Matching,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum FolderState {
    /// Another folder of its drive is read first
    Waiting,
    /// Asked whether it can be read: an offline share takes ~20 s to answer
    Checking,
    Reading,
    Done,
    /// Can't be read: its files are kept
    Offline,
    /// Stopped being readable on the way: its files are kept
    Lost,
}

#[derive(Debug, Clone, Serialize)]
pub struct FolderProgress {
    pub folder_id: i64,
    pub label: String,
    pub path: String,
    pub drive_root: String,
    pub state: FolderState,
    /// Video files found so far
    pub files: u32,
    /// Video files it had after its previous scan (0: never scanned)
    pub last_files: u32,
    /// Files and directories in it that couldn't be read
    pub unreadable: u32,
    /// Unix ms its check started
    pub started_at_ms: Option<i64>,
    /// How long it took, once done
    pub elapsed_ms: Option<u64>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ScanResult {
    pub files: usize,
    pub new_files: usize,
    pub removed_files: usize,
    pub elapsed_ms: u64,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ScanProgress {
    pub id: u64,
    pub kind: ScanKind,
    pub step: ScanStep,
    pub started_at_ms: i64,
    /// Files parsed / matched so far, of `total` (only while that is known)
    pub done: usize,
    pub total: Option<usize>,
    pub folders: Vec<FolderProgress>,
    /// Set once the scan ended
    pub result: Option<ScanResult>,
}

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

/// Holds the running scan's progress and sends it to the frontend. Part of [`crate::db::Database`].
#[derive(Default)]
pub struct ScanProgressHub {
    emitter: OnceLock<ScanEmitter>,
    next_id: AtomicU64,
    running: Mutex<Option<ScanProgress>>,
}

impl ScanProgressHub {
    /// Where progress goes (set once, at startup). Without one, scans are silent (tests, match lab).
    pub fn set_emitter(&self, emitter: ScanEmitter) {
        let _ = self.emitter.set(emitter);
    }

    /// The running scan, for a frontend that starts (or reloads) in the middle of one.
    pub fn running(&self) -> Option<ScanProgress> {
        self.running.lock().ok().and_then(|p| p.clone())
    }

    pub(crate) fn start(self: &Arc<Self>, kind: ScanKind) -> ScanJob {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed) + 1;
        let job = ScanJob {
            hub: self.clone(),
            started: Instant::now(),
            folder_files: Vec::new(),
            done: AtomicUsize::new(0),
            last_emit_ms: AtomicU64::new(0),
            finished: false,
        };
        if let Ok(mut running) = self.running.lock() {
            *running = Some(ScanProgress {
                id,
                kind,
                step: ScanStep::Reading,
                started_at_ms: now_ms(),
                done: 0,
                total: None,
                folders: Vec::new(),
                result: None,
            });
        }
        job
    }
}

/// One running scan. Shared by its threads: the counters are atomics, everything else is behind the hub's lock.
pub(crate) struct ScanJob {
    hub: Arc<ScanProgressHub>,
    started: Instant,
    /// Files found per folder, in the order of `ScanProgress::folders`
    folder_files: Vec<AtomicU32>,
    done: AtomicUsize,
    last_emit_ms: AtomicU64,
    finished: bool,
}

impl ScanJob {
    /// The folders this scan reads, all waiting.
    pub(crate) fn set_folders(&mut self, folders: &[LibraryFolder]) {
        self.folder_files = folders.iter().map(|_| AtomicU32::new(0)).collect();
        self.change(|p| {
            p.folders = folders
                .iter()
                .map(|f| FolderProgress {
                    folder_id: f.id,
                    label: f.label.clone(),
                    path: f.path.clone(),
                    drive_root: f.drive_root.clone(),
                    state: FolderState::Waiting,
                    files: 0,
                    last_files: f.file_count,
                    unreadable: 0,
                    started_at_ms: None,
                    elapsed_ms: None,
                })
                .collect();
        });
    }

    /// Starts a step; `total`: how many files it goes through, when that is known.
    pub(crate) fn step(&self, step: ScanStep, total: Option<usize>) {
        self.done.store(0, Ordering::Relaxed);
        self.change(|p| {
            p.step = step;
            p.total = total;
        });
    }

    /// One more file of the current step is done.
    pub(crate) fn tick(&self) {
        self.done.fetch_add(1, Ordering::Relaxed);
        self.changed_counter();
    }

    /// Folder `index` changes state. The time it takes counts from its check.
    pub(crate) fn folder(&self, index: usize, state: FolderState, unreadable: usize) {
        self.change(|p| {
            let Some(folder) = p.folders.get_mut(index) else { return };
            folder.state = state;
            folder.unreadable = unreadable as u32;
            match state {
                FolderState::Checking => folder.started_at_ms = Some(now_ms()),
                FolderState::Done | FolderState::Offline | FolderState::Lost => {
                    folder.elapsed_ms = folder.started_at_ms.map(|at| (now_ms() - at).max(0) as u64);
                }
                FolderState::Waiting | FolderState::Reading => {}
            }
        });
    }

    /// Folder `index` has one more video file.
    pub(crate) fn file_found(&self, index: usize) {
        if let Some(files) = self.folder_files.get(index) {
            files.fetch_add(1, Ordering::Relaxed);
            self.changed_counter();
        }
    }

    pub(crate) fn finish(mut self, outcome: &Result<ScanSummary, String>) {
        let result = match outcome {
            Ok(s) => ScanResult {
                files: s.total_files_indexed,
                new_files: s.newly_parsed,
                removed_files: s.removed_files,
                elapsed_ms: self.elapsed_ms(),
                error: None,
            },
            Err(e) => self.failure(e.clone()),
        };
        self.end(result);
    }

    fn failure(&self, error: String) -> ScanResult {
        ScanResult {
            files: 0,
            new_files: 0,
            removed_files: 0,
            elapsed_ms: self.elapsed_ms(),
            error: Some(error),
        }
    }

    fn end(&mut self, result: ScanResult) {
        self.finished = true;
        self.change(|p| p.result = Some(result));
        if let Ok(mut running) = self.hub.running.lock() {
            *running = None;
        }
    }

    fn elapsed_ms(&self) -> u64 {
        self.started.elapsed().as_millis() as u64
    }

    /// A counter moved: send it unless something was sent just before.
    fn changed_counter(&self) {
        let now = self.elapsed_ms();
        let last = self.last_emit_ms.load(Ordering::Relaxed);
        if now >= last + EMIT_EVERY_MS
            && self
                .last_emit_ms
                .compare_exchange(last, now, Ordering::Relaxed, Ordering::Relaxed)
                .is_ok()
        {
            self.change(|_| {});
        }
    }

    /// Applies a change and sends the result. Sent while holding the lock, so an older state never arrives
    /// after a newer one.
    fn change(&self, apply: impl FnOnce(&mut ScanProgress)) {
        let Ok(mut running) = self.hub.running.lock() else { return };
        let Some(progress) = running.as_mut() else { return };
        apply(progress);
        progress.done = self.done.load(Ordering::Relaxed);
        for (folder, files) in progress.folders.iter_mut().zip(&self.folder_files) {
            folder.files = files.load(Ordering::Relaxed);
        }
        self.last_emit_ms.store(self.elapsed_ms(), Ordering::Relaxed);
        if let Some(emit) = self.hub.emitter.get() {
            emit(progress);
        }
    }
}

/// A scan that panicked still ends for the frontend.
impl Drop for ScanJob {
    fn drop(&mut self) {
        if !self.finished {
            let result = self.failure("The scan stopped unexpectedly".into());
            self.end(result);
        }
    }
}
