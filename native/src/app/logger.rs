//! The log file (`<data folder>/logs/tora.log`, the last 5 of 5 MB each), the same lines as the Tauri app's.
//! `TORA_LOG=<level>` also prints them.

use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use log::{Level, LevelFilter, Log, Metadata, Record};

const MAX_BYTES: u64 = 5 * 1024 * 1024;
const KEPT: u32 = 4;

/// Tora's own targets (`log::info!(target: "sync", …)`) and crates; the rest only from `warn`.
fn is_ours(target: &str) -> bool {
    !target.contains("::") || target.starts_with("tora")
}

struct Output {
    file: Option<File>,
    size: u64,
}

struct Logger {
    path: PathBuf,
    out: Mutex<Output>,
    ours: LevelFilter,
    /// Also to stderr, up to this level
    stderr: LevelFilter,
}

fn open(path: &Path) -> Output {
    let file = OpenOptions::new().create(true).append(true).open(path).ok();
    let size = file.as_ref().and_then(|f| f.metadata().ok()).map_or(0, |m| m.len());
    Output { file, size }
}

fn numbered(path: &Path, n: u32) -> PathBuf {
    path.with_extension(format!("{n}.log"))
}

/// `tora.log` → `tora.1.log` → … ; the oldest goes.
fn rotate(path: &Path) {
    for n in (1..KEPT).rev() {
        let _ = fs::rename(numbered(path, n), numbered(path, n + 1));
    }
    let _ = fs::rename(path, numbered(path, 1));
}

impl Log for Logger {
    fn enabled(&self, m: &Metadata) -> bool {
        // A cover that didn't load, a backtrace each: `ui::covers` shows a blank one and tries again later
        if m.target() == "gpui::asset_cache" {
            return false;
        }
        m.level() <= if is_ours(m.target()) { self.ours } else { LevelFilter::Warn.min(self.ours) }
    }

    fn log(&self, r: &Record) {
        if !self.enabled(r.metadata()) {
            return;
        }
        let now = chrono::Local::now().format("%Y-%m-%d %H:%M:%S%.3f");
        let line = format!("[{now}][{}][{}] {}\n", r.level(), r.target(), r.args());
        if r.level() <= self.stderr {
            eprint!("{line}");
        }
        let mut out = self.out.lock().unwrap_or_else(|e| e.into_inner());
        if out.size > MAX_BYTES {
            out.file = None;
            rotate(&self.path);
            *out = open(&self.path);
        }
        if let Some(file) = &mut out.file {
            if file.write_all(line.as_bytes()).is_ok() {
                out.size += line.len() as u64;
            }
        }
        // The last lines before a crash matter most
        if r.level() == Level::Error {
            if let Some(file) = &mut out.file {
                let _ = file.flush();
            }
        }
    }

    fn flush(&self) {}
}

pub fn install(dir: &Path) {
    let _ = fs::create_dir_all(dir);
    let path = dir.join(format!("{}.log", tora_core::logging::LOG_FILE));
    let ours = if cfg!(debug_assertions) { LevelFilter::Debug } else { LevelFilter::Info };
    let stderr = std::env::var("TORA_LOG").ok().and_then(|l| l.parse().ok()).unwrap_or(LevelFilter::Off);
    let logger = Logger { out: Mutex::new(open(&path)), path, ours: ours.max(stderr), stderr };
    log::set_max_level(logger.ours);
    let _ = log::set_boxed_logger(Box::new(logger));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn old_files_are_numbered_and_dropped() {
        let dir = std::env::temp_dir().join(format!("tora-native-log-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("tora.log");
        for n in 0..6 {
            fs::write(&path, format!("{n}")).unwrap();
            rotate(&path);
        }
        let read = |n| fs::read_to_string(numbered(&path, n)).ok();
        assert_eq!((read(1), read(4), read(5)), (Some("5".into()), Some("2".into()), None));
        assert!(!path.exists());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn dependencies_only_warn() {
        let logger = Logger {
            path: PathBuf::new(),
            out: Mutex::new(Output { file: None, size: 0 }),
            ours: LevelFilter::Debug,
            stderr: LevelFilter::Off,
        };
        let on = |target: &str, level| logger.enabled(&Metadata::builder().target(target).level(level).build());
        assert!(on("sync", Level::Debug) && on("tora_core::db", Level::Info));
        assert!(on("reqwest::connect", Level::Warn) && !on("reqwest::connect", Level::Info));
    }
}
