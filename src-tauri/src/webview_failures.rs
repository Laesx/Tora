//! WebView2 process failures (`ProcessFailed` on the main webview). Every failure is logged with its
//! kind, reason and exit code. A dead page renderer reloads the page; a dead browser process restarts
//! Tora, because a WebView2 whose browser process ended is closed for good: the window stays black,
//! and the recognition poll (it runs in the page) stops.
//!
//! The browser process crashes seen so far all came from a DLL that other software injects into
//! every process: RivaTuner Statistics Server's `RTSSHooks64.dll` (the MSI Afterburner overlay), a
//! few seconds after startup. WebView2 keeps the dumps in `<WebView2 profile>\EBWebView\Crashpad`.

use std::time::{SystemTime, UNIX_EPOCH};

/// Restarts after a browser process crash (`<count>:<unix seconds of the last one>`), read again by
/// the restarted process, which inherits this process's environment: a crash at every start can't
/// restart Tora forever.
const RESTARTS_ENV: &str = "TORA_WEBVIEW_RESTARTS";
/// Set when the window was hidden in the tray: the restarted process stays there too.
const RESTART_HIDDEN_ENV: &str = "TORA_RESTART_HIDDEN";
/// Restarts in a row allowed while each crash comes within `QUICK_RESTART_SECS` of the last restart.
const MAX_QUICK_RESTARTS: u32 = 3;
const QUICK_RESTART_SECS: u64 = 120;
/// From the browser process crash to the restart.
#[cfg(windows)]
const RESTART_DELAY: std::time::Duration = std::time::Duration::from_millis(1500);
/// An unresponsive renderer is reported every few seconds until it answers again: logged at most
/// once per this many seconds.
const UNRESPONSIVE_LOG_SECS: u64 = 60;

/// The restart count to record for a browser process crash at `now`, or None when Tora already
/// restarted `MAX_QUICK_RESTARTS` times, each crash within `QUICK_RESTART_SECS` of the restart before.
fn next_restart(previous: Option<&str>, now: u64) -> Option<u32> {
    let (count, last) = previous
        .and_then(|value| value.split_once(':'))
        .and_then(|(count, last)| Some((count.parse::<u32>().ok()?, last.parse::<u64>().ok()?)))
        .unwrap_or((0, 0));
    let count = if now.saturating_sub(last) <= QUICK_RESTART_SECS { count } else { 0 };
    (count < MAX_QUICK_RESTARTS).then_some(count + 1)
}

/// Whether this process was restarted after a browser process crash while hidden in the tray. Clears
/// the flag, so a later restart (an app update) shows the window again.
pub fn take_restart_hidden() -> bool {
    let hidden = std::env::var_os(RESTART_HIDDEN_ENV).is_some();
    if hidden {
        std::env::remove_var(RESTART_HIDDEN_ENV);
    }
    hidden
}

fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Registers the `ProcessFailed` handler on `window`'s webview (from `setup`).
#[cfg(windows)]
pub fn watch(window: &tauri::WebviewWindow) {
    use tauri::Manager;
    let app = window.app_handle().clone();
    let result = window.with_webview(move |webview| {
        if let Err(e) = imp::register(&webview, app) {
            log::warn!(target: "webview", "watching for WebView2 process failures failed: {}", e);
        }
    });
    if let Err(e) = result {
        log::warn!(target: "webview", "with_webview failed: {}", e);
    }
}

#[cfg(windows)]
mod imp {
    use std::sync::atomic::{AtomicU64, Ordering};

    use tauri::{AppHandle, Manager};
    use tauri_plugin_dialog::{DialogExt, MessageDialogKind};
    use webview2_com::Microsoft::Web::WebView2::Win32::*;
    use webview2_com::{take_pwstr, ProcessFailedEventHandler};
    use windows_core::{Interface, PWSTR};

    use super::*;

    static LAST_UNRESPONSIVE_LOG: AtomicU64 = AtomicU64::new(0);

    pub(super) fn register(
        webview: &tauri::webview::PlatformWebview,
        app: AppHandle,
    ) -> windows_core::Result<()> {
        let handler = ProcessFailedEventHandler::create(Box::new(move |sender, args| {
            if let Some(args) = args {
                on_failure(&app, sender, &args);
            }
            Ok(())
        }));
        let mut token = 0i64;
        unsafe {
            webview
                .controller()
                .CoreWebView2()?
                .add_ProcessFailed(&handler, &mut token)
        }
    }

    /// Runs on the main thread, inside WebView2's callback: nothing here may block.
    fn on_failure(app: &AppHandle, sender: Option<ICoreWebView2>, args: &ICoreWebView2ProcessFailedEventArgs) {
        let mut kind = COREWEBVIEW2_PROCESS_FAILED_KIND::default();
        if unsafe { args.ProcessFailedKind(&mut kind) }.is_err() {
            return;
        }
        let detail = describe(args);
        match kind {
            COREWEBVIEW2_PROCESS_FAILED_KIND_BROWSER_PROCESS_EXITED => restart(app, &detail),
            COREWEBVIEW2_PROCESS_FAILED_KIND_RENDER_PROCESS_EXITED => {
                log::error!(target: "webview", "the page's renderer process ended ({}): reloading", detail);
                if let Some(webview) = sender {
                    if let Err(e) = unsafe { webview.Reload() } {
                        log::warn!(target: "webview", "reloading the page failed: {}", e);
                    }
                }
            }
            COREWEBVIEW2_PROCESS_FAILED_KIND_RENDER_PROCESS_UNRESPONSIVE => {
                let now = unix_now();
                let last = LAST_UNRESPONSIVE_LOG.load(Ordering::Relaxed);
                if now.saturating_sub(last) >= UNRESPONSIVE_LOG_SECS {
                    LAST_UNRESPONSIVE_LOG.store(now, Ordering::Relaxed);
                    log::warn!(target: "webview", "the page's renderer process is unresponsive ({})", detail);
                }
            }
            // An embedded frame (a trailer): the page keeps working
            COREWEBVIEW2_PROCESS_FAILED_KIND_FRAME_RENDER_PROCESS_EXITED => {
                log::info!(target: "webview", "an embedded frame's renderer process ended ({})", detail);
            }
            // GPU, utility and helper processes: WebView2 starts them again
            _ => log::warn!(
                target: "webview",
                "a WebView2 {} process ended ({})",
                kind_name(kind),
                detail
            ),
        }
    }

    /// The browser process is gone and the webview with it: only a new process brings the window back.
    fn restart(app: &AppHandle, detail: &str) {
        let now = unix_now();
        let previous = std::env::var(RESTARTS_ENV).ok();
        let Some(count) = next_restart(previous.as_deref(), now) else {
            log::error!(
                target: "webview",
                "WebView2's browser process ended ({}) again soon after {} restarts: not restarting",
                detail,
                MAX_QUICK_RESTARTS
            );
            app.dialog()
                .message(
                    "Tora's window stopped working: WebView2 keeps crashing right after Tora starts. \
                     Programs that inject into every app, such as the RivaTuner (MSI Afterburner) \
                     overlay, can cause this. The log has the details.",
                )
                .title("Tora")
                .kind(MessageDialogKind::Error)
                .show(|_| {});
            return;
        };
        log::error!(target: "webview", "WebView2's browser process ended ({}): restarting Tora", detail);
        std::env::set_var(RESTARTS_ENV, format!("{}:{}", count, now));
        let hidden = app
            .get_webview_window("main")
            .is_some_and(|w| !w.is_visible().unwrap_or(true));
        if hidden {
            std::env::set_var(RESTART_HIDDEN_ENV, "1");
        }
        // The crashed browser's renderer and GPU processes end on their own: the new process starts
        // a browser of its own in the same profile once they are gone
        let app = app.clone();
        std::thread::spawn(move || {
            std::thread::sleep(RESTART_DELAY);
            app.request_restart();
        });
    }

    /// "reason crashed, exit code 0xC0000005, Audio Service"
    fn describe(args: &ICoreWebView2ProcessFailedEventArgs) -> String {
        let Ok(args) = args.cast::<ICoreWebView2ProcessFailedEventArgs2>() else {
            return "no details".to_string();
        };
        let mut parts = Vec::new();
        let mut reason = COREWEBVIEW2_PROCESS_FAILED_REASON::default();
        if unsafe { args.Reason(&mut reason) }.is_ok() {
            parts.push(format!("reason {}", reason_name(reason)));
        }
        let mut code = 0i32;
        if unsafe { args.ExitCode(&mut code) }.is_ok() {
            parts.push(format!("exit code 0x{:08X}", code as u32));
        }
        let mut description = PWSTR::null();
        if unsafe { args.ProcessDescription(&mut description) }.is_ok() && !description.is_null() {
            let description = take_pwstr(description);
            if !description.is_empty() {
                parts.push(description);
            }
        }
        parts.join(", ")
    }

    fn kind_name(kind: COREWEBVIEW2_PROCESS_FAILED_KIND) -> &'static str {
        match kind {
            COREWEBVIEW2_PROCESS_FAILED_KIND_GPU_PROCESS_EXITED => "GPU",
            COREWEBVIEW2_PROCESS_FAILED_KIND_UTILITY_PROCESS_EXITED => "utility",
            COREWEBVIEW2_PROCESS_FAILED_KIND_SANDBOX_HELPER_PROCESS_EXITED => "sandbox helper",
            _ => "helper",
        }
    }

    fn reason_name(reason: COREWEBVIEW2_PROCESS_FAILED_REASON) -> String {
        match reason {
            COREWEBVIEW2_PROCESS_FAILED_REASON_UNEXPECTED => "unexpected".into(),
            COREWEBVIEW2_PROCESS_FAILED_REASON_UNRESPONSIVE => "unresponsive".into(),
            COREWEBVIEW2_PROCESS_FAILED_REASON_TERMINATED => "terminated".into(),
            COREWEBVIEW2_PROCESS_FAILED_REASON_CRASHED => "crashed".into(),
            COREWEBVIEW2_PROCESS_FAILED_REASON_LAUNCH_FAILED => "launch failed".into(),
            COREWEBVIEW2_PROCESS_FAILED_REASON_OUT_OF_MEMORY => "out of memory".into(),
            // Normal / abnormal exit, code integrity failure (newer than these bindings)
            other => other.0.to_string(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn first_crash_restarts() {
        assert_eq!(next_restart(None, 1_000), Some(1));
        assert_eq!(next_restart(Some("garbage"), 1_000), Some(1));
    }

    #[test]
    fn quick_crashes_stop_after_the_limit() {
        assert_eq!(next_restart(Some("1:1000"), 1_010), Some(2));
        assert_eq!(next_restart(Some("2:1000"), 1_000 + QUICK_RESTART_SECS), Some(3));
        assert_eq!(next_restart(Some("3:1000"), 1_010), None);
    }

    #[test]
    fn a_later_crash_starts_counting_again() {
        assert_eq!(next_restart(Some("3:1000"), 1_001 + QUICK_RESTART_SECS), Some(1));
    }
}
