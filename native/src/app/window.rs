//! The main window: opened where it was, reopened from the Dock, and what it shows before the engine runs.

use gpui::{
    div, point, prelude::*, px, size, App, Bounds, Context, Entity, Focusable, Pixels, Subscription, Window,
    WindowBounds, WindowOptions,
};
use gpui_component::{Root, TitleBar};

use super::identity::APP_NAME;
use super::shell::Shell;
use super::start::{Problem, Welcome};
use crate::store::prefs::{self, WindowPlace};
use crate::store::{self, session};
use crate::ui::scale;
use crate::ui::theme::*;
use crate::ui::widgets::mark;

const DEFAULT_SIZE: (f32, f32) = (1320., 860.);
const MIN_SIZE: (f32, f32) = (860., 560.);

/// What the app is doing, whether a window is open or not.
#[derive(Clone, Default)]
pub enum Stage {
    /// The engine is starting
    #[default]
    Opening,
    /// First run: import or start empty
    Welcome,
    Running,
    /// Tora crashed, or can't start
    Problem { title: String, details: String, can_start: bool },
}

struct CurrentStage(Stage);

impl gpui::Global for CurrentStage {}

pub fn set_stage(stage: Stage, cx: &mut App) {
    cx.set_global(CurrentStage(stage));
}

enum Content {
    Opening,
    Welcome(Entity<Welcome>),
    Running(Entity<Shell>),
    Problem(Entity<Problem>),
}

/// The window's root view: the current stage.
pub struct Main {
    content: Content,
    _subscriptions: Vec<Subscription>,
}

impl Main {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let stage = cx.observe_global_in::<CurrentStage>(window, |this, window, cx| this.enter(window, cx));
        let bounds = cx.observe_window_bounds(window, |_, window, cx| {
            remember_place(window, cx);
            if store::ready(cx) {
                prefs::fit_zoom(window, cx);
            }
        });
        let appearance = cx.observe_window_appearance(window, |_, _, cx| {
            if store::ready(cx) && store::prefs(cx).follow_system {
                cx.defer(session::apply_theme);
            }
        });
        let visibility = window.observe_window_visibility(|visibility, window, cx| {
            // Windows only reports minimized ones
            if cfg!(windows) && !visibility.is_visible() && super::tray::takes_minimized(cx) {
                window.remove_window();
            }
        });
        let mut this = Self { content: Content::Opening, _subscriptions: vec![stage, bounds, appearance, visibility] };
        this.enter(window, cx);
        this
    }

    fn enter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.content = match cx.global::<CurrentStage>().0.clone() {
            Stage::Opening => Content::Opening,
            Stage::Welcome => Content::Welcome(cx.new(|_| Welcome::new())),
            Stage::Running => {
                prefs::fit_zoom(window, cx);
                let shell = cx.new(|cx| Shell::new(window, cx));
                window.focus(&shell.focus_handle(cx), cx);
                Content::Running(shell)
            }
            Stage::Problem { title, details, can_start } => {
                Content::Problem(cx.new(|_| Problem { title, details, can_start }))
            }
        };
        cx.notify();
    }
}

impl Render for Main {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let bare = |content: gpui::AnyElement| {
            div()
                .size_full()
                .flex()
                .flex_col()
                .child(TitleBar::new())
                .child(div().flex_1().min_h_0().child(content))
                .into_any_element()
        };
        div().size_full().bg(c(BG_PRIMARY)).text_color(c(TEXT_PRIMARY)).text_size(scale::px(14.)).child(match &self.content {
            Content::Opening => {
                bare(div().size_full().flex().items_center().justify_center().child(mark(scale::px(96.))).into_any_element())
            }
            Content::Welcome(view) => bare(view.clone().into_any_element()),
            Content::Problem(view) => bare(view.clone().into_any_element()),
            Content::Running(shell) => shell.clone().into_any_element(),
        })
    }
}

fn remember_place(window: &mut Window, cx: &mut App) {
    let shown = window.window_bounds();
    let bounds = shown.get_bounds();
    let place = WindowPlace {
        x: bounds.origin.x.into(),
        y: bounds.origin.y.into(),
        width: bounds.size.width.into(),
        height: bounds.size.height.into(),
        maximized: matches!(shown, WindowBounds::Maximized(_)),
        fullscreen: matches!(shown, WindowBounds::Fullscreen(_)),
    };
    prefs::note(cx, |p| p.window = Some(place));
}

/// `place` if its title bar can still be reached on one of the displays (a monitor may be gone).
fn reachable(place: &WindowPlace, displays: &[Bounds<Pixels>]) -> bool {
    let bar = Bounds::new(
        point(px(place.x + 60.), px(place.y)),
        size(px((place.width - 120.).max(60.)), px(30.)),
    );
    let big_enough = place.width >= 300. && place.height >= 200.;
    big_enough && displays.iter().any(|d| {
        let shared = d.intersect(&bar);
        shared.size.width >= px(60.) && shared.size.height >= px(20.)
    })
}

fn bounds(cx: &App) -> WindowBounds {
    let displays: Vec<_> = cx.displays().iter().map(|d| d.bounds()).collect();
    let place = store::prefs(cx).window.filter(|p| reachable(p, &displays));
    let Some(p) = place else {
        let (w, h) = DEFAULT_SIZE;
        return WindowBounds::Windowed(Bounds::centered(None, size(px(w), px(h)), cx));
    };
    let bounds = Bounds::new(point(px(p.x), px(p.y)), size(px(p.width), px(p.height)));
    match p {
        WindowPlace { fullscreen: true, .. } => WindowBounds::Fullscreen(bounds),
        WindowPlace { maximized: true, .. } => WindowBounds::Maximized(bounds),
        _ => WindowBounds::Windowed(bounds),
    }
}

/// Brings the window forward, opening one when it was closed (the Mac app goes on without a window).
pub fn show(cx: &mut App) {
    if let Some(window) = store::main_window(cx) {
        if window.update(cx, |_, window, _| window.activate_window()).is_ok() {
            cx.activate(true);
            return;
        }
    }
    let mut options = WindowOptions {
        window_bounds: Some(bounds(cx)),
        window_min_size: Some(size(px(MIN_SIZE.0), px(MIN_SIZE.1))),
        app_id: Some(super::identity::IDENTIFIER.into()),
        ..TitleBar::window_options()
    };
    if let Some(bar) = &mut options.titlebar {
        bar.title = Some(APP_NAME.into());
    }
    if crate::dev::probe::enabled() {
        // Frame costs are also read while the window is behind another one
        options.inactive_frame_interval = None;
    }
    let opened = cx.open_window(options, |window, cx| {
        store::set_window(Some(window.window_handle()), cx);
        let main = cx.new(|cx| Main::new(window, cx));
        cx.new(|cx| Root::new(main, window, cx))
    });
    cx.spawn(async move |cx| {
        if let Err(e) = opened.await {
            log::error!(target: "app", "the window could not be opened: {e:#}");
        }
        cx.update(|cx| cx.activate(true));
    })
    .detach();
}

#[cfg(test)]
mod tests {
    use super::*;

    fn place(x: f32, y: f32) -> WindowPlace {
        WindowPlace { x, y, width: 1000., height: 700., maximized: false, fullscreen: false }
    }

    #[test]
    fn a_window_on_a_display_that_is_gone_is_not_restored() {
        let one = [Bounds::new(point(px(0.), px(0.)), size(px(1920.), px(1080.)))];
        assert!(reachable(&place(100., 100.), &one));
        assert!(reachable(&place(-500., 0.), &one));
        assert!(!reachable(&place(2500., 100.), &one));
        assert!(!reachable(&place(100., -400.), &one));
        assert!(!reachable(&place(100., 1070.), &one));
    }
}
