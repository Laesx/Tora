//! Tora's native interface: GPUI over the `tora-core` engine (docs/native-ui-roadmap.md).
//!
//! ```text
//! tora-native [--data <folder>]     its own data folder by default, never the installed Tora's
//! TORA_LOG=<level>                  also print the log
//! TORA_FRAME_PROBE=1                print frame CPU times every 2 s
//! ```

// No console window beside the app on Windows; debug builds keep it for the log
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod dev;
mod features;
mod model;
mod store;
mod ui;

use std::sync::Arc;
use std::time::{Duration, Instant};

use futures::channel::mpsc::unbounded;
use futures::StreamExt as _;
use gpui::{App, Menu, MenuItem, OsAction, QuitMode};

use app::identity::{Dirs, APP_NAME};
use app::keymap::{self, *};
use app::single_instance::{self, Instance};
use app::start::{self, Launch};
use app::tray;
use app::window::{self, Stage};
use store::prefs;
use ui::covers::{self, CoverHttp};

#[cfg(target_os = "macos")]
#[global_allocator]
static ALLOCATOR: app::alloc::Allocator = app::alloc::Allocator;

fn exit_with(message: &str) -> ! {
    log::error!(target: "app", "{message}");
    eprintln!("{message}");
    std::process::exit(1);
}

/// The lock of the data folder. After a crash the old process may still be ending.
fn lock(dirs: &Dirs, after_crash: bool, show: impl Fn() + Clone + Send + 'static) -> single_instance::Guard {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        match single_instance::acquire(&dirs.data, show.clone()) {
            Ok(Instance::First(guard)) => return guard,
            Ok(Instance::Second { asked: false }) if after_crash && Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(200));
            }
            // It shows its window
            Ok(Instance::Second { .. }) => std::process::exit(0),
            Err(e) => exit_with(&format!("The data folder {} can't be used: {e}", dirs.data.display())),
        }
    }
}

fn menus(cx: &App) {
    let about = vec![
        MenuItem::action("Settings…", OpenSettings),
        MenuItem::separator(),
        MenuItem::action(format!("Hide {APP_NAME}"), Hide),
        MenuItem::action(format!("Quit {APP_NAME}"), Quit),
    ];
    let edit = vec![
        MenuItem::action("Undo", Undo),
        MenuItem::separator(),
        MenuItem::os_action("Cut", gpui_component::input::Cut, OsAction::Cut),
        MenuItem::os_action("Copy", gpui_component::input::Copy, OsAction::Copy),
        MenuItem::os_action("Paste", gpui_component::input::Paste, OsAction::Paste),
        MenuItem::os_action("Select All", gpui_component::input::SelectAll, OsAction::SelectAll),
    ];
    let go = vec![
        MenuItem::action("Quick Jump", OpenPalette),
        MenuItem::action("Back", GoBack),
        MenuItem::action("Forward", GoForward),
        MenuItem::separator(),
        MenuItem::action("Sync", SyncNow),
        MenuItem::action("Rescan Library", Rescan),
    ];
    let window = vec![
        MenuItem::action("Minimize", Minimize),
        MenuItem::action("Full Screen", ToggleFullscreen),
        MenuItem::action("Close", CloseWindow),
    ];
    cx.set_menus([
        Menu::new(APP_NAME).items(about),
        Menu::new("Edit").items(edit),
        Menu::new("Go").items(go),
        Menu::new("Window").items(window),
    ]);
}

fn window_actions(cx: &mut App) {
    cx.on_action(|_: &Quit, cx| cx.quit());
    cx.on_action(|_: &Hide, cx| cx.hide());
    cx.on_action(|_: &Minimize, cx| {
        store::in_window(cx, |window, _| window.minimize_window());
    });
    cx.on_action(|_: &CloseWindow, cx| {
        store::in_window(cx, |window, _| window.remove_window());
    });
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let dirs = match Dirs::resolve(&args) {
        Ok(dirs) => dirs,
        Err(e) => {
            eprintln!("{e}");
            std::process::exit(2);
        }
    };
    app::logger::install(&dirs.logs);
    let crash = app::crash::report(&dirs.logs, &args);
    let (show, mut shows) = unbounded();
    let _guard = lock(&dirs, crash.is_some(), move || {
        let _ = show.unbounded_send(());
    });
    app::crash::install(&dirs.logs);
    log::info!(target: "app", "{APP_NAME} {} in {}", app::identity::VERSION, dirs.data.display());

    let runtime = match tokio::runtime::Builder::new_multi_thread().enable_all().thread_name("tora").build() {
        Ok(runtime) => runtime,
        Err(e) => exit_with(&format!("Tora can't start its threads: {e}")),
    };
    let http = match CoverHttp::new(dirs.covers.clone(), runtime.handle().clone()) {
        Ok(http) => Arc::new(http),
        Err(e) => exit_with(&format!("Tora can't start its network client: {e:#}")),
    };
    let quiet = crash.is_none() && dirs.has_library() && args.iter().any(|a| a == tray::AUTOSTART_ARG);
    let launch = Launch { dirs, runtime: runtime.handle().clone(), quiet };

    let application = gpui_platform::application()
        .with_assets(gpui_kit_assets::AllAssets)
        .with_http_client(http)
        // `tray::window_closed` decides
        .with_quit_mode(QuitMode::Explicit);
    // A click on the Dock icon
    application.on_reopen(window::show);
    application.run(move |cx: &mut App| {
        gpui_component::init(cx);
        app::notify::init(cx);
        covers::init(cx);
        store::init_prefs(&launch.dirs, cx);
        cx.set_global(launch);
        ui::theme::apply(&ui::theme::PRESETS[0], ui::theme::PRESETS[0].accent, cx);
        keymap::install(cx);
        window_actions(cx);
        menus(cx);
        cx.on_window_closed(|cx, id| tray::window_closed(id, cx)).detach();
        cx.on_app_quit(|cx| {
            if store::ready(cx) {
                store::list::save_steps_blocking(cx);
            }
            prefs::flush(cx);
            async {}
        })
        .detach();
        cx.spawn(async move |cx| {
            while shows.next().await.is_some() {
                cx.update(window::show);
            }
        })
        .detach();
        match crash {
            Some(details) => window::set_stage(
                Stage::Problem { title: "Tora closed unexpectedly".into(), details, can_start: true },
                cx,
            ),
            None => start::begin(cx),
        }
        if !quiet {
            window::show(cx);
        }
    });
}
