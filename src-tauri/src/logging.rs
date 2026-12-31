//! The logger behind the `log` facade (`tauri-plugin-log`): the console in dev and a rotated file in
//! `tora_core::logging::log_dir`. The frontend writes to the same file (`@tauri-apps/plugin-log`, targets
//! `webview:…`).

use std::path::PathBuf;
use tauri::plugin::TauriPlugin;
use tauri::Runtime;
use tauri_plugin_log::{RotationStrategy, Target, TargetKind, TimezoneStrategy};
use tora_core::logging::LOG_FILE;

const MAX_FILE_BYTES: u128 = 5 * 1024 * 1024;
const KEEP_FILES: usize = 5;

pub fn plugin<R: Runtime>(dir: PathBuf) -> TauriPlugin<R> {
    let level = if cfg!(debug_assertions) {
        log::LevelFilter::Debug
    } else {
        log::LevelFilter::Info
    };
    let mut builder = tauri_plugin_log::Builder::new()
        .clear_targets()
        .target(Target::new(TargetKind::Folder {
            path: dir,
            file_name: Some(LOG_FILE.into()),
        }))
        .level(level)
        .max_file_size(MAX_FILE_BYTES)
        .rotation_strategy(RotationStrategy::KeepSome(KEEP_FILES))
        .timezone_strategy(TimezoneStrategy::UseLocal);
    // Dependencies only when something is wrong
    for noisy in [
        "reqwest",
        "hyper",
        "hyper_util",
        "rustls",
        "tao",
        "wry",
        "tracing",
        "h2",
    ] {
        builder = builder.level_for(noisy, log::LevelFilter::Warn);
    }
    if cfg!(debug_assertions) {
        builder = builder.target(Target::new(TargetKind::Stdout));
    }
    builder.build()
}
