//! Spike for the app shell (docs/native-ui-roadmap.md, phase 0): a tray icon on GPUI's event loop, a window that
//! closes to the tray and comes back, one instance, a custom title bar. Holds no Tora data; its lock is in the
//! system's temporary folder.
//!
//! ```text
//! cargo run --release --example shell_spike                 by hand
//! cargo run --release --example shell_spike -- --self-test  closes, reopens, a second launch, quits; exit code 0
//! ```

#[path = "../src/app/single_instance.rs"]
mod single_instance;

use std::time::Duration;

use futures::channel::mpsc::{unbounded, UnboundedSender};
use futures::StreamExt as _;
use gpui::{
    div, prelude::*, px, size, AnyWindowHandle, App, Bounds, Context, Entity, Global, QuitMode, Window, WindowBounds,
    WindowOptions,
};
use gpui_component::{button::Button, h_flex, v_flex, Root, TitleBar};
use single_instance::Instance;
use tray_icon::menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};

/// What reaches the app from outside GPUI: the tray and other launches, from any thread.
enum Outside {
    Show(&'static str),
    Quit,
}

/// State that outlives the window.
struct Store {
    clicks: u32,
    opened: u32,
    last: &'static str,
}

struct Shell {
    store: Entity<Store>,
    window: Option<AnyWindowHandle>,
    /// A window is on its way: opening one takes a turn of the event loop
    opening: bool,
    _tray: TrayIcon,
}

impl Global for Shell {}

struct View {
    store: Entity<Store>,
}

impl Render for View {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let s = self.store.read(cx);
        let text = format!("Window {} of this process, opened by: {}", s.opened, s.last);
        let clicks = format!("Clicked {} times (kept while the window is closed)", s.clicks);
        v_flex()
            .size_full()
            .bg(gpui::rgb(0x0c0e14))
            .text_color(gpui::rgb(0xe5e7eb))
            .child(TitleBar::new().child(h_flex().gap(px(8.)).child("Tora").child("shell spike")))
            .child(
                v_flex().p(px(24.)).gap(px(12.)).items_start().child(text).child(clicks).child(
                    Button::new("click").label("Click").on_click(cx.listener(|this, _, _, cx| {
                        this.store.update(cx, |s, cx| {
                            s.clicks += 1;
                            cx.notify();
                        });
                        cx.notify();
                    })),
                )
                .child(div().child("Close the window, then use the tray icon, its menu, or launch this again.")),
            )
    }
}

/// Brings the window forward, opening a new one when it was closed to the tray.
fn show(why: &'static str, cx: &mut App) {
    if let Some(window) = cx.global::<Shell>().window {
        if window.update(cx, |_, window, _| window.activate_window()).is_ok() {
            cx.activate(true);
            return;
        }
    }
    if std::mem::replace(&mut cx.global_mut::<Shell>().opening, true) {
        return;
    }
    let store = cx.global::<Shell>().store.clone();
    store.update(cx, |s, _| {
        s.opened += 1;
        s.last = why;
    });
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::centered(None, size(px(640.), px(320.)), cx))),
        ..TitleBar::window_options()
    };
    let opened = cx.open_window(options, move |window, cx| {
        let view = cx.new(|_| View { store });
        cx.new(|cx| Root::new(view, window, cx))
    });
    cx.spawn(async move |cx| {
        let opened = opened.await;
        cx.update(|cx| {
            let shell = cx.global_mut::<Shell>();
            shell.opening = false;
            match opened {
                Ok(handle) => shell.window = Some(handle.into()),
                Err(e) => eprintln!("window: {e:#}"),
            }
            cx.activate(true);
        });
    })
    .detach();
}

fn tray(tx: &UnboundedSender<Outside>) -> anyhow::Result<TrayIcon> {
    let image = image::load_from_memory(include_bytes!("../../src-tauri/icons/32x32.png"))?.into_rgba8();
    let (w, h) = image.dimensions();
    let (open, quit) = (MenuItem::new("Show Tora", true, None), MenuItem::new("Quit", true, None));
    let menu = Menu::new();
    menu.append_items(&[&open, &PredefinedMenuItem::separator(), &quit])?;
    let (open, quit) = (open.id().clone(), quit.id().clone());
    let menu_tx = tx.clone();
    MenuEvent::set_event_handler(Some(move |e: MenuEvent| {
        let message = if e.id == open {
            Outside::Show("the tray menu")
        } else if e.id == quit {
            Outside::Quit
        } else {
            return;
        };
        menu_tx.unbounded_send(message).ok();
    }));
    let click_tx = tx.clone();
    TrayIconEvent::set_event_handler(Some(move |e: TrayIconEvent| {
        if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } = e {
            click_tx.unbounded_send(Outside::Show("the tray icon")).ok();
        }
    }));
    Ok(TrayIconBuilder::new()
        .with_icon(Icon::from_rgba(image.into_raw(), w, h)?)
        .with_tooltip("Tora shell spike")
        .with_menu(Box::new(menu))
        // A menu bar icon opens its menu on a click, a Windows one shows the app
        .with_menu_on_left_click(cfg!(target_os = "macos"))
        .build()?)
}

fn main() -> anyhow::Result<()> {
    let self_test = std::env::args().any(|a| a == "--self-test");
    let dir = std::env::temp_dir().join(if self_test { "tora-shell-spike-test" } else { "tora-shell-spike" });
    let (tx, mut rx) = unbounded();
    let launch_tx = tx.clone();
    let _instance = match single_instance::acquire(&dir, move || {
        launch_tx.unbounded_send(Outside::Show("another launch")).ok();
    })? {
        Instance::First(guard) => guard,
        Instance::Second { asked } => {
            eprintln!("already running{}", if asked { ", asked it to show its window" } else { ", but it did not answer" });
            return Ok(());
        }
    };

    let app = gpui_platform::application()
        .with_assets(gpui_kit_assets::Assets)
        // The tray keeps the app alive without a window, on every system
        .with_quit_mode(QuitMode::Explicit);
    // A click on the Dock icon
    app.on_reopen(|cx| show("the Dock", cx));
    app.run(move |cx: &mut App| {
        gpui_component::init(cx);
        // Inside the running loop: macOS needs that
        let tray = match tray(&tx) {
            Ok(tray) => tray,
            Err(e) => {
                eprintln!("tray: {e:#}");
                std::process::exit(1);
            }
        };
        println!("tray icon at {:?}", tray.rect());
        let store = cx.new(|_| Store { clicks: 0, opened: 0, last: "" });
        cx.set_global(Shell { store, window: None, opening: false, _tray: tray });
        show("the start", cx);
        cx.spawn(async move |cx| {
            while let Some(message) = rx.next().await {
                cx.update(|cx| match message {
                    Outside::Show(why) => show(why, cx),
                    Outside::Quit => cx.quit(),
                });
            }
        })
        .detach();
        if self_test {
            run_self_test(dir, cx);
        }
    });
    Ok(())
}

fn run_self_test(dir: std::path::PathBuf, cx: &mut App) {
    fn check(ok: bool, what: &str) {
        println!("{} {what}", if ok { "ok    " } else { "FAILED" });
        if !ok {
            std::process::exit(1);
        }
    }
    cx.spawn(async move |cx| {
        let pause = || cx.background_executor().timer(Duration::from_millis(700));
        pause().await;
        cx.update(|cx| {
            check(cx.windows().len() == 1, "the window opened");
            let store = cx.global::<Shell>().store.clone();
            store.update(cx, |s, _| s.clicks = 3);
            let window = cx.global::<Shell>().window.unwrap();
            window.update(cx, |_, window, _| window.remove_window()).ok();
        });
        pause().await;
        cx.update(|cx| check(cx.windows().is_empty(), "it closed and the app is still running"));
        let second = cx.background_executor().spawn(async move { single_instance::acquire(&dir, || {}) }).await;
        check(matches!(second, Ok(Instance::Second { asked: true })), "a second launch found this one");
        pause().await;
        cx.update(|cx| {
            check(cx.windows().len() == 1, "and it opened the window again");
            let s = cx.global::<Shell>().store.read(cx);
            check(s.opened == 2 && s.clicks == 3 && s.last == "another launch", "with its state kept");
            cx.quit();
        });
    })
    .detach();
}
