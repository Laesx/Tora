//! The tray icon (the menu bar's on the Mac) and what goes with it: closing and minimizing to the tray, and
//! starting with the computer.
//!
//! Hiding means closing the window: the stores go on without one, and [`window::show`] opens it where it was.

use futures::channel::mpsc::unbounded;
use futures::StreamExt as _;
use gpui::{App, Global, WindowId};
use tora_core::db::AppSettings;
use tray_icon::menu::{CheckMenuItem, Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};

use super::identity::{APP_NAME, IDENTIFIER};
use super::start::Launch;
use super::window;
use crate::store::{self, playing, session};
use crate::ui::covers;

/// The argument of the entry that starts Tora with the computer
pub const AUTOSTART_ARG: &str = "--autostart";
/// The Mac keeps an app without windows in its Dock; elsewhere closing the window ends it, or hides it here
pub const HIDES: bool = !cfg!(target_os = "macos");

/// What the settings say about it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Wishes {
    icon: bool,
    minimize: bool,
    close: bool,
    autostart: bool,
    detection: bool,
}

impl Wishes {
    fn of(s: &AppSettings) -> Self {
        Self {
            icon: s.tray_icon_enabled,
            minimize: s.tray_icon_enabled && s.minimize_to_tray && cfg!(windows),
            close: s.tray_icon_enabled && s.close_to_tray && HIDES,
            autostart: s.start_with_windows,
            detection: s.recognition_enabled,
        }
    }
}

struct Tray {
    icon: TrayIcon,
    now_playing: MenuItem,
    detection: CheckMenuItem,
    label: Option<String>,
    wishes: Wishes,
}

impl Global for Tray {}

enum Asked {
    Show,
    /// The icon's place on the screen
    #[cfg(target_os = "macos")]
    Popover(gpui::Bounds<gpui::Pixels>),
    Detection,
    Quit,
}

fn build(wishes: Wishes, cx: &mut App) -> anyhow::Result<Tray> {
    let image = image::load_from_memory(include_bytes!("../../../src-tauri/icons/32x32.png"))?.into_rgba8();
    let (w, h) = image.dimensions();
    let now_playing = MenuItem::new("Nothing playing", false, None);
    let show = MenuItem::new(format!("Show {APP_NAME}"), true, None);
    let detection = CheckMenuItem::new("Player detection", true, wishes.detection, None);
    let quit = MenuItem::new(format!("Quit {APP_NAME}"), true, None);
    let menu = Menu::new();
    let line = PredefinedMenuItem::separator;
    menu.append_items(&[&now_playing, &line(), &show, &detection, &line(), &quit])?;

    // The tray calls from outside GPUI
    let (tx, mut asked) = unbounded();
    let (show, detection_id, quit) = (show.id().clone(), detection.id().clone(), quit.id().clone());
    let menu_tx = tx.clone();
    MenuEvent::set_event_handler(Some(move |e: MenuEvent| {
        let what = match e.id {
            id if id == show => Asked::Show,
            id if id == detection_id => Asked::Detection,
            id if id == quit => Asked::Quit,
            _ => return,
        };
        let _ = menu_tx.unbounded_send(what);
    }));
    #[cfg(target_os = "macos")]
    TrayIconEvent::set_event_handler(Some(move |e: TrayIconEvent| {
        if let TrayIconEvent::Click { rect, button: MouseButton::Left, button_state: MouseButtonState::Down, .. } = e {
            let _ = tx.unbounded_send(Asked::Popover(in_points(rect)));
        }
    }));
    #[cfg(not(target_os = "macos"))]
    TrayIconEvent::set_event_handler(Some(move |e: TrayIconEvent| {
        if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } = e {
            let _ = tx.unbounded_send(Asked::Show);
        }
    }));
    cx.spawn(async move |cx| {
        while let Some(what) = asked.next().await {
            cx.update(|cx| match what {
                Asked::Show => window::show(cx),
                #[cfg(target_os = "macos")]
                Asked::Popover(icon) => crate::features::nowplaying::popover::toggle(icon, cx),
                Asked::Detection => {
                    // The mark follows the setting, not the click
                    let tray = cx.global::<Tray>();
                    tray.detection.set_checked(tray.wishes.detection);
                    playing::toggle_detection(cx)
                }
                Asked::Quit => cx.quit(),
            });
        }
    })
    .detach();

    let icon = TrayIconBuilder::new()
        .with_icon(Icon::from_rgba(image.into_raw(), w, h)?)
        .with_tooltip(APP_NAME)
        .with_menu(Box::new(menu))
        // A left click opens what plays on the Mac, and shows the app on Windows; the menu is on the right one
        .with_menu_on_left_click(false)
        .build()?;
    icon.set_visible(wishes.icon)?;
    Ok(Tray { icon, now_playing, detection, label: None, wishes })
}

/// The icon's place in points. It comes in pixels without their scale, which its height tells: a menu bar is 22
/// to 24 points high on a plain display, and up to 40 on one with a notch, which always has two pixels a point.
#[cfg(target_os = "macos")]
fn in_points(rect: tray_icon::Rect) -> gpui::Bounds<gpui::Pixels> {
    let scale = if rect.size.height >= 40 { 2. } else { 1. };
    let at = |v: f64| gpui::px((v / scale) as f32);
    gpui::Bounds::new(
        gpui::point(at(rect.position.x), at(rect.position.y)),
        gpui::size(at(rect.size.width.into()), at(rect.size.height.into())),
    )
}

/// Once the engine runs: the settings are read.
pub fn init(settings: &AppSettings, cx: &mut App) {
    let wishes = Wishes::of(settings);
    match build(wishes, cx) {
        Ok(tray) => cx.set_global(tray),
        // Closing the window then ends the app, as without the setting
        Err(e) => return log::warn!(target: "app", "no tray icon: {e:#}"),
    }
    sync_autostart(wishes.autostart, cx);
    cx.observe(&store::session_entity(cx), |_, cx| follow_settings(cx)).detach();
    cx.observe(&store::playing_entity(cx), |_, cx| {
        let label = store::playing(cx).label.clone();
        let tray = cx.global_mut::<Tray>();
        if tray.label != label {
            tray.now_playing.set_text(label.as_deref().unwrap_or("Nothing playing"));
            let _ = tray.icon.set_tooltip(Some(label.as_deref().unwrap_or(APP_NAME)));
            tray.label = label;
        }
    })
    .detach();
}

fn follow_settings(cx: &mut App) {
    let now = Wishes::of(&session(cx).settings);
    let tray = cx.global_mut::<Tray>();
    let before = std::mem::replace(&mut tray.wishes, now);
    if before == now {
        return;
    }
    tray.detection.set_checked(now.detection);
    if before.icon != now.icon {
        if let Err(e) = tray.icon.set_visible(now.icon) {
            log::warn!(target: "app", "the tray icon could not be changed: {e}");
        }
        // Without the icon there would be no way back to a hidden window
        if !now.icon && HIDES && store::main_window(cx).is_none() {
            window::show(cx);
        }
    }
    if before.autostart != now.autostart {
        sync_autostart(now.autostart, cx);
    }
}

fn wishes(cx: &App) -> Option<Wishes> {
    cx.try_global::<Tray>().map(|t| t.wishes)
}

/// Whether minimizing the window hides it here.
pub fn takes_minimized(cx: &App) -> bool {
    wishes(cx).is_some_and(|w| w.minimize)
}

/// A window is gone. Without the main one the app ends, unless it goes on here or in the Dock. The menu bar's
/// popup never keeps it alive.
pub fn window_closed(id: WindowId, cx: &mut App) {
    let main = store::main_window(cx).map(|w| w.window_id());
    if main.is_none_or(|main| main == id) {
        covers::shared(cx).update(cx, |covers, cx| covers.clear(cx));
    }
    if main != Some(id) {
        return;
    }
    store::set_window(None, cx);
    if HIDES && !wishes(cx).is_some_and(|w| w.close || w.minimize) {
        cx.quit();
    }
}

/// Started with the computer and told to stay out of sight.
pub fn starts_hidden(settings: &AppSettings) -> bool {
    settings.tray_icon_enabled && settings.start_with_windows && settings.start_hidden
}

/// Makes the system's entry match the setting. Only for the app itself: a debug build or one with another data
/// folder would point the entry at itself.
fn sync_autostart(on: bool, cx: &App) {
    let launch = cx.global::<Launch>();
    if cfg!(debug_assertions) || !launch.dirs.own {
        return;
    }
    launch.runtime.spawn_blocking(move || {
        let result = (|| -> anyhow::Result<()> {
            let app = std::env::current_exe()?;
            let entry = auto_launch::AutoLaunchBuilder::new()
                .set_app_name(APP_NAME)
                .set_app_path(&app.to_string_lossy())
                .set_macos_launch_mode(auto_launch::MacOSLaunchMode::LaunchAgent)
                .set_bundle_identifiers(&[IDENTIFIER])
                .set_args(&[AUTOSTART_ARG])
                .build()?;
            match (entry.is_enabled()?, on) {
                (false, true) => entry.enable()?,
                (true, false) => entry.disable()?,
                _ => return Ok(()),
            }
            log::info!(target: "app", "start with the computer: {}", if on { "on" } else { "off" });
            Ok(())
        })();
        if let Err(e) = result {
            log::warn!(target: "app", "the startup entry could not be changed: {e:#}");
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hiding_needs_the_icon() {
        let mut s = AppSettings { tray_icon_enabled: false, close_to_tray: true, minimize_to_tray: true, ..Default::default() };
        let without = Wishes::of(&s);
        assert!(!without.close && !without.minimize);
        s.tray_icon_enabled = true;
        assert_eq!(Wishes::of(&s).close, HIDES);
        assert!(!starts_hidden(&s));
        (s.start_with_windows, s.start_hidden) = (true, true);
        assert!(starts_hidden(&s));
        s.tray_icon_enabled = false;
        assert!(!starts_hidden(&s));
    }
}
