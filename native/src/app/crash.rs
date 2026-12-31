//! A crash shows what happened instead of closing the window without a word: the panic of the interface is
//! written next to the log and Tora starts again with a panel about it.
//!
//! Only panics of the main thread end the app (GPUI's event loop can't be unwound through); those of the
//! engine's threads are logged and come back as errors.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

/// The argument of the process started after a crash
pub const AFTER_CRASH: &str = "--after-crash";
const REPORT: &str = "crash.txt";
/// A second crash within this time isn't followed by another start: it would only crash again
const LOOP_GUARD: Duration = Duration::from_secs(30);

fn report_path(logs: &Path) -> PathBuf {
    logs.join(REPORT)
}

/// Logs every panic, and starts Tora again after one of the main thread.
pub fn install(logs: &Path) {
    tora_core::logging::install_panic_hook();
    let main = std::thread::current().id();
    let report = report_path(logs);
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        previous(info);
        if std::thread::current().id() != main {
            return;
        }
        let recent = fs::metadata(&report)
            .and_then(|m| m.modified())
            .is_ok_and(|at| SystemTime::now().duration_since(at).is_ok_and(|ago| ago < LOOP_GUARD));
        let backtrace = std::backtrace::Backtrace::force_capture();
        let text = format!("Tora Preview {}\n{info}\n\n{backtrace}\n", super::identity::VERSION);
        let _ = fs::write(&report, text);
        if recent {
            return;
        }
        if let Ok(exe) = std::env::current_exe() {
            let args = std::env::args().skip(1).filter(|a| a != AFTER_CRASH);
            let _ = std::process::Command::new(exe).args(args).arg(AFTER_CRASH).spawn();
        }
        // Unwinding would go through the system's event loop
        std::process::abort();
    }));
}

/// What the last crash was, when this process was started because of one.
pub fn report(logs: &Path, args: &[String]) -> Option<String> {
    args.iter().any(|a| a == AFTER_CRASH).then(|| {
        fs::read_to_string(report_path(logs)).unwrap_or_else(|e| format!("The crash report can't be read: {e}"))
    })
}
