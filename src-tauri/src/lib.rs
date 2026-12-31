//! The Tauri app: the window, the tray and the React frontend's commands over the engine (`tora-core`).

mod commands;
mod logging;
mod memory;
mod tray;
mod webview_failures;

use std::sync::Arc;
use tauri::{AppHandle, Emitter, Manager};
use tora_core::app::{AppCore, CoreConfig};
use tora_core::data_migration;
use tora_core::events::CoreEvent;

/// App identifier of debug builds (`pnpm tauri dev`): their data lives apart from the release build's.
#[cfg(debug_assertions)]
const DEV_IDENTIFIER: &str = "ToraDev";

/// Hands the engine's events to the frontend, and to the window and tray where they show something.
/// Runs on the engine's threads: nothing here may block.
fn on_core_event(app: &AppHandle, event: CoreEvent) {
    match &event {
        CoreEvent::NowPlayingLabel(label) => return tray::set_now_playing(app, label.as_deref()),
        CoreEvent::SettingsChanged(settings) => tray::show_detection(app, settings.recognition_enabled),
        _ => {}
    }
    let _ = app.emit(event.name(), event.payload());
    // Signing in happens in the browser: back to Tora
    if let (CoreEvent::AuthUpdated(_), Some(window)) = (&event, app.get_webview_window("main")) {
        let _ = window.unminimize();
        let _ = window.set_focus();
    }
}

/// Release builds: WebView2 stops handling browser shortcuts (Ctrl+J downloads, Ctrl+F find, Ctrl+P
/// print, Ctrl+R reload, zoom, DevTools…). Keys still reach the page, so the app's own shortcuts work;
/// clipboard and undo keys are unaffected. Debug builds keep them for DevTools.
#[cfg(windows)]
fn disable_browser_accelerator_keys(app: &tauri::App) {
    let Some(window) = app.get_webview_window("main") else {
        return;
    };
    let result = window.with_webview(|webview| {
        use webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2Settings3;
        use windows_core::Interface;
        let apply = || -> windows_core::Result<()> {
            unsafe {
                let settings: ICoreWebView2Settings3 =
                    webview.controller().CoreWebView2()?.Settings()?.cast()?;
                settings.SetAreBrowserAcceleratorKeysEnabled(false)
            }
        };
        if let Err(e) = apply() {
            log::warn!(target: "webview", "failed to disable browser accelerator keys: {}", e);
        }
    });
    if let Err(e) = result {
        log::warn!(target: "webview", "with_webview failed: {}", e);
    }
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    #[allow(unused_mut)]
    let mut context = tauri::generate_context!();
    // Debug builds keep their own data (`%APPDATA%\ToraDev`, `%LOCALAPPDATA%\ToraDev`): Tauri derives
    // every data folder, the WebView2 profile and the single-instance lock from the identifier, so a dev
    // build never migrates or rewrites the release build's library and both can run side by side
    #[cfg(debug_assertions)]
    {
        let config = context.config_mut();
        config.identifier = DEV_IDENTIFIER.to_string();
        for window in &mut config.app.windows {
            window.title = format!("{} (dev)", window.title);
        }
    }
    let log_dir = tora_core::logging::log_dir(&context.config().identifier);
    tora_core::logging::install_panic_hook();
    // Before the builder: Tauri creates the main window (and its WebView2 profile) before `setup`.
    // Release builds only: the legacy folders belong to the installed app
    if !cfg!(debug_assertions) {
        data_migration::migrate_legacy_data_dirs(&context.config().identifier);
    }

    tauri::Builder::default()
        // First (the plugin requires it): a second launch focuses this instance and exits, so a window
        // hidden in the tray never ends up with two processes writing the same database
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            tray::show_main_window(app)
        }))
        // Next, so every other plugin and `setup` can log
        .plugin(logging::plugin(log_dir.clone()))
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .plugin(tauri_plugin_process::init())
        .plugin(tauri_plugin_autostart::init(
            tauri_plugin_autostart::MacosLauncher::LaunchAgent,
            Some(vec![tray::AUTOSTART_ARG]),
        ))
        // Size, position and maximized state of the main window, restored before `setup` shows it
        // (never its visibility: `setup` decides that, start in the tray included)
        .plugin(
            tauri_plugin_window_state::Builder::new()
                .with_state_flags(tray::WINDOW_STATE_FLAGS)
                .build(),
        )
        .setup(move |app| {
            let app_data = app
                .path()
                .app_data_dir()
                .unwrap_or_else(|_| std::path::PathBuf::from("."));
            log::info!(
                target: "app",
                "Tora {} starting ({} build), data in {}",
                app.package_info().version,
                if cfg!(debug_assertions) { "debug" } else { "release" },
                app_data.display()
            );
            let handle = app.handle().clone();
            let core = AppCore::start(
                CoreConfig { data_dir: app_data, log_dir: log_dir.clone() },
                tauri::async_runtime::handle().inner().clone(),
                Arc::new(move |event| on_core_event(&handle, event)),
            )
            .expect("Failed to start Tora's engine");
            let startup_settings = core.db.get_settings().unwrap_or_default();
            app.manage(core);

            // The main window is created hidden (tauri.conf.json): shown here unless Windows started
            // Tora with "Start in the tray" on, so it never flashes before hiding
            if let Err(e) = tray::init(app.handle(), &startup_settings) {
                log::warn!(target: "app", "tray icon failed: {}", e);
            }
            if let Some(window) = app.get_webview_window("main") {
                // A crashed WebView2 leaves a black window: log it, reload or restart
                #[cfg(windows)]
                webview_failures::watch(&window);
                if tray::starts_hidden(&startup_settings) {
                    log::info!(target: "app", "started in the tray");
                    #[cfg(windows)]
                    memory::set_low_memory_target(&window, true);
                } else {
                    let _ = window.show();
                }
            }
            let autostart_handle = app.handle().clone();
            let start_with_windows = startup_settings.start_with_windows;
            tauri::async_runtime::spawn_blocking(move || {
                tray::sync_autostart(&autostart_handle, start_with_windows)
            });

            #[cfg(windows)]
            if !cfg!(debug_assertions) {
                disable_browser_accelerator_keys(app);
            }

            Ok(())
        })
        .on_window_event(|window, event| match event {
            // Close to tray (atomics only: this runs on the main thread)
            tauri::WindowEvent::CloseRequested { api, .. } => {
                if tray::close_to_tray(window.app_handle()) {
                    api.prevent_close();
                    tray::hide_to_tray(window);
                }
            }
            // Minimizing sends a 0×0 resize, restoring the real size
            tauri::WindowEvent::Resized(_) => {
                let minimized = window.is_minimized().unwrap_or(false);
                #[cfg(windows)]
                if let Some(webview) = window.app_handle().get_webview_window(window.label()) {
                    memory::set_low_memory_target(&webview, minimized);
                }
                if minimized && tray::minimize_to_tray(window.app_handle()) {
                    tray::hide_to_tray(window);
                }
            }
            _ => {}
        })
        .invoke_handler(tauri::generate_handler![
            commands::get_anime_list,
            commands::get_anime_entries,
            commands::update_anime_entry,
            commands::batch_update_anime_entries,
            commands::get_custom_lists,
            commands::get_score_format,
            commands::get_anime_page,
            commands::get_saga,
            commands::load_more_characters,
            commands::get_release_preferences,
            commands::set_release_preference,
            commands::get_not_interested,
            commands::set_not_interested,
            commands::set_anime_custom_lists,
            commands::create_custom_list,
            commands::delete_custom_list,
            commands::rename_custom_list,
            commands::batch_delete_anime_entries,
            commands::add_or_upsert_anime,
            commands::delete_anime_entry,
            commands::get_trackers,
            commands::get_tracker_state,
            commands::get_stored_accounts,
            commands::switch_tracker_account,
            commands::remove_stored_account,
            commands::refresh_tracker_profile,
            commands::sync_tracker_list,
            commands::get_sync_status,
            commands::search_remote_anime,
            commands::get_season,
            commands::get_airing_schedule,
            commands::list_cached_seasons,
            commands::get_library_folders,
            commands::add_library_folder,
            commands::remove_library_folder,
            commands::get_drive_summaries,
            commands::scan_library,
            commands::quick_scan_library,
            commands::get_scan_progress,
            commands::get_library_status,
            commands::retry_offline_folders,
            commands::get_local_episodes,
            commands::bind_title_alias,
            commands::play_episode_file,
            commands::reveal_in_explorer,
            commands::create_demo_library_files,
            commands::test_parse_filename,
            commands::dismiss_playback_session,
            commands::get_playback_session,
            commands::confirm_playback_update,
            commands::link_detected_episode_to_anime,
            commands::get_watch_history,
            commands::get_system_locale,
            commands::list_history,
            commands::get_history_month_counts,
            commands::get_history_titles,
            commands::get_history_timeline,
            commands::get_anilist_history_status,
            commands::start_anilist_history_import,
            commands::pause_anilist_history_import,
            commands::refresh_anilist_history,
            commands::clear_anilist_history,
            commands::get_watch_stats,
            commands::get_stats,
            commands::get_app_info,
            commands::get_recent_logs,
            commands::get_process_memory,
            commands::check_relations_update,
            commands::get_relations_info,
            commands::get_changelog,
            commands::get_media_metadata,
            commands::get_torrent_board,
            commands::download_releases,
            commands::get_torrent_feeds,
            commands::save_torrent_feeds,
            commands::get_torrent_search_feeds,
            commands::save_torrent_search_feeds,
            commands::get_torrent_filters,
            commands::save_torrent_filters,
            commands::get_torrent_priority,
            commands::save_torrent_priority,
            commands::get_torrent_fansubs,
            commands::set_anime_fansubs,
            commands::get_torrent_board_options,
            commands::save_torrent_board_options,
            commands::parse_torrent_query,
            commands::detect_torrent_app,
            commands::get_torrent_remote,
            commands::save_torrent_remote,
            commands::test_torrent_remote,
            commands::list_settings_backups,
            commands::backup_settings_now,
            commands::restore_settings_backup,
            commands::get_app_settings,
            commands::save_app_settings,
            commands::open_external_url,
            commands::sign_out_tracker,
            commands::start_tracker_sign_in,
        ])
        .run(context)
        .expect("error while running Tora application");
}
