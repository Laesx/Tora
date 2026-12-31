//! Throwaway GPUI prototype of two Tora screens, to judge GPUI for a native front-end (see NOTES.md).
//!
//! Read-only: the list is read once from a copy of the given data folder (`data.rs`); the only network
//! access is cover pictures from the AniList / MyAnimeList CDNs (`covers.rs`).
//!
//! ```text
//! tora-native-gpui --data <folder holding tora_library.db | snapshot .db>
//! TORA_FRAME_PROBE=1        print frame CPU times every 2 s
//! TORA_NO_VIEW_CACHE=1      embed the grid uncached (to measure what caching it saves)
//! TORA_COVER_CACHE=<n>      decoded covers kept (default 96)
//! TORA_LOG=<level>          stderr log level of GPUI, the kit and the engine (default warn)
//! --open <n>                open the drawer on the n-th card at startup (screenshots)
//! --saga <n>                open a made-up saga of n anime at startup (F2 or Ctrl / Cmd+G: 120)
//! --tour                    scripted hover / scroll / drawer walk with frame times per phase (tour.rs)
//! ```

mod covers;
mod data;
mod drawer;
#[allow(dead_code)]
mod model;
mod motion;
mod probe;
mod saga;
mod saga_data;
mod saga_layout;
mod theme;
mod tour;
mod watchlist;

use std::path::PathBuf;
use std::sync::Arc;

use gpui::{
    actions, div, prelude::*, px, size, App, Bounds, Context, Entity, FocusHandle, KeyBinding, StyleRefinement,
    Subscription, TitlebarOptions, Window, WindowBounds, WindowOptions,
};
use gpui_component::Root;

use crate::covers::{CoverCache, CoverHttp};
use crate::drawer::{Drawer, OpenSaga};
use crate::saga::{OpenFromSaga, SagaView};
use crate::theme::*;
use crate::watchlist::{FilterChanged, OpenAnime, Toolbar, Watchlist, TOOLBAR_HEIGHT};

actions!(tora, [CloseDrawer, MadeUpSaga, Quit]);

pub struct Shell {
    pub toolbar: Entity<Toolbar>,
    pub watchlist: Entity<Watchlist>,
    pub drawer: Entity<Drawer>,
    pub saga: Entity<SagaView>,
    covers: Entity<CoverCache>,
    focus: FocusHandle,
    cache_grid: bool,
    _subscriptions: Vec<Subscription>,
}

impl Shell {
    fn new(source: PathBuf, entries: Arc<Vec<tora_core::db::AnimeEntry>>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let max_covers = std::env::var("TORA_COVER_CACHE").ok().and_then(|v| v.parse().ok()).unwrap_or(96);
        let covers = cx.new(|cx| CoverCache::new(max_covers, cx));
        let toolbar = cx.new(|cx| Toolbar::new(&entries, window, cx));
        let watchlist = cx.new(|_| Watchlist::new(entries.clone(), covers.clone()));
        let drawer = cx.new(|_| Drawer::new(entries.clone()));
        let saga = cx.new(|cx| SagaView::new(source, entries, cx));
        let from_drawer = cx.subscribe(&drawer, |this: &mut Self, _, OpenSaga(ix), cx| {
            let ix = *ix;
            this.drawer.update(cx, |d, cx| d.close(cx));
            this.saga.update(cx, |s, cx| s.open_entry(ix, cx));
        });
        let from_saga = cx.subscribe(&saga, |this: &mut Self, _, OpenFromSaga(ix), cx| {
            let ix = *ix;
            this.drawer.update(cx, |d, cx| d.open(ix, cx));
        });
        let open = cx.subscribe(&watchlist, |this: &mut Self, _, OpenAnime(ix), cx| {
            let ix = *ix;
            this.drawer.update(cx, |d, cx| d.open(ix, cx));
        });
        let filter = cx.subscribe(&toolbar, |this: &mut Self, _, f: &FilterChanged, cx| {
            this.watchlist.update(cx, |w, cx| w.set_filter(f, cx));
        });
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        Self {
            toolbar,
            watchlist,
            drawer,
            saga,
            covers,
            focus,
            cache_grid: !std::env::var("TORA_NO_VIEW_CACHE").is_ok_and(|v| v == "1"),
            _subscriptions: vec![open, filter, from_drawer, from_saga],
        }
    }
}

impl Shell {
    /// Opens the drawer on the n-th card shown.
    pub fn open_nth(&mut self, n: usize, cx: &mut Context<Self>) {
        if let Some(ix) = self.watchlist.read(cx).shown_at(n) {
            self.drawer.update(cx, |d, cx| d.open(ix, cx));
        }
    }
}

impl Render for Shell {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        probe::frame_start();
        // Cached views: a frame that redraws the shell (the drawer's animation, a toolbar hover) replays
        // the grid's last frame instead of building it again. A cached view needs a definite size.
        let under = !self.saga.read(cx).covers_all();
        let (toolbar, grid, saga, drawer) = if self.cache_grid {
            let mut bar = StyleRefinement::default();
            bar.size.width = Some(gpui::relative(1.).into());
            bar.size.height = Some(px(TOOLBAR_HEIGHT).into());
            let mut rest = StyleRefinement::default();
            rest.size.width = Some(gpui::relative(1.).into());
            rest.flex_grow = Some(1.);
            rest.min_size.height = Some(px(0.).into());
            let mut over = StyleRefinement::default();
            over.position = Some(gpui::Position::Absolute);
            over.inset.top = Some(px(0.).into());
            over.inset.left = Some(px(0.).into());
            over.size.width = Some(gpui::relative(1.).into());
            over.size.height = Some(gpui::relative(1.).into());
            (
                self.toolbar.clone().cached(bar).into_any_element(),
                self.watchlist.clone().cached(rest).into_any_element(),
                self.saga.clone().cached(over.clone()).into_any_element(),
                self.drawer.clone().cached(over).into_any_element(),
            )
        } else {
            (
                self.toolbar.clone().into_any_element(),
                self.watchlist.clone().into_any_element(),
                div().absolute().top_0().left_0().size_full().child(self.saga.clone()).into_any_element(),
                div().absolute().top_0().left_0().size_full().child(self.drawer.clone()).into_any_element(),
            )
        };
        div()
            // Every picture below loads through the bounded cover cache
            .image_cache(self.covers.clone())
            .id("shell")
            .track_focus(&self.focus)
            .key_context("Shell")
            .on_action(cx.listener(|this, _: &CloseDrawer, _, cx| {
                if this.drawer.read(cx).is_open() {
                    this.drawer.update(cx, |d, cx| d.close(cx));
                } else if this.saga.read(cx).is_open() {
                    this.saga.update(cx, |s, cx| s.close(cx));
                }
            }))
            .on_action(cx.listener(|this, _: &MadeUpSaga, _, cx| {
                this.saga.update(cx, |s, cx| s.open_made_up(120, cx));
            }))
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .bg(c(BG_PRIMARY))
            .text_color(c(TEXT_PRIMARY))
            .text_size(px(14.))
            // Not drawn at all under the saga's sheet
            .when(under, |el| el.child(toolbar).child(grid))
            .child(saga)
            .child(drawer)
            .when(probe::enabled(), |el| el.child(probe::frame_end_marker()))
    }
}

/// Plain stderr logger for the `log` crate (GPUI, the kit and the engine log through it).
struct StderrLog(log::LevelFilter);

impl log::Log for StderrLog {
    fn enabled(&self, m: &log::Metadata) -> bool {
        m.level() <= self.0
    }
    fn log(&self, r: &log::Record) {
        if self.enabled(r.metadata()) {
            eprintln!("[{} {}] {}", r.level(), r.target(), r.args());
        }
    }
    fn flush(&self) {}
}

fn main() {
    let level = std::env::var("TORA_LOG").ok().and_then(|l| l.parse().ok()).unwrap_or(log::LevelFilter::Warn);
    log::set_boxed_logger(Box::new(StderrLog(level))).ok();
    log::set_max_level(level);
    let open_at_start: Option<usize> = std::env::args()
        .skip_while(|a| a != "--open")
        .nth(1)
        .and_then(|n| n.parse().ok());
    let saga_at_start: Option<usize> = std::env::args()
        .skip_while(|a| a != "--saga")
        .nth(1)
        .and_then(|n| n.parse().ok());
    let tour = std::env::args().any(|a| a == "--tour");
    let path = match data::data_path_from_env() {
        Ok(p) => p,
        Err(e) => {
            eprintln!("{e:#}");
            std::process::exit(2);
        }
    };
    let loaded = match data::load(&path) {
        Ok(l) => l,
        Err(e) => {
            eprintln!("could not read {}: {e:#}", path.display());
            std::process::exit(1);
        }
    };
    eprintln!("{} list entries read in {} ms", loaded.entries.len(), loaded.millis);
    let entries = Arc::new(loaded.entries);
    let http = match CoverHttp::new(48 * 1024 * 1024) {
        Ok(h) => Arc::new(h),
        Err(e) => {
            eprintln!("http client: {e:#}");
            std::process::exit(1);
        }
    };

    gpui_platform::application()
        .with_assets(gpui_kit_assets::Assets)
        .with_http_client(http)
        .run(move |cx: &mut App| {
            gpui_component::init(cx);
            theme::install(cx);
            cx.bind_keys([
                KeyBinding::new("escape", CloseDrawer, Some("Shell")),
                KeyBinding::new(if cfg!(target_os = "macos") { "cmd-q" } else { "ctrl-q" }, Quit, None),
                KeyBinding::new("f2", MadeUpSaga, Some("Shell")),
                // F2 needs fn on a Mac keyboard
                KeyBinding::new(if cfg!(target_os = "macos") { "cmd-g" } else { "ctrl-g" }, MadeUpSaga, Some("Shell")),
            ]);
            cx.on_action(|_: &Quit, cx| cx.quit());
            cx.on_window_closed(|cx, _| cx.quit()).detach();

            let bounds = Bounds::centered(None, size(px(1400.), px(900.)), cx);
            let options = WindowOptions {
                titlebar: Some(TitlebarOptions { title: Some("Tora (GPUI prototype)".into()), ..Default::default() }),
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                // GPUI draws a window that isn't the active one at 30 fps: right for a user, wrong for a
                // measurement running in the background
                inactive_frame_interval: if tour { None } else { WindowOptions::default().inactive_frame_interval },
                ..Default::default()
            };
            let entries = entries.clone();
            let path = path.clone();
            cx.open_window(options, move |window, cx| {
                let shell = cx.new(|cx| Shell::new(path, entries, window, cx));
                if let Some(n) = open_at_start {
                    shell.update(cx, |s, cx| s.open_nth(n, cx));
                }
                if let Some(n) = saga_at_start {
                    shell.update(cx, |s, cx| s.saga.update(cx, |s, cx| s.open_made_up(n, cx)));
                }
                if tour {
                    shell.update(cx, |_, cx| tour::start(window, cx));
                }
                cx.new(|cx| Root::new(shell, window, cx))
            })
            .detach();
            cx.activate(true);
        });
}
