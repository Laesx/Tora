//! The small window that stays over the others while something plays.

use gpui::{
    div, point, prelude::*, px, size, App, Bounds, Context, FontWeight, Global, MouseButton, Pixels, Window, WindowBounds,
    WindowHandle, WindowKind, WindowOptions,
};

use super::dashboard::thumb;
use super::{update_badge, update_of, Ticker};
use crate::app::window;
use crate::model::playing::Update;
use crate::store::{self, list, playing, prefs, Store};
use crate::ui::covers::CoverCache;
use crate::ui::theme::*;
use crate::ui::widgets::{icon, icon_button};

const SIZE: (f32, f32) = (340., 104.);

#[derive(Default)]
struct Open {
    window: Option<WindowHandle<Mini>>,
    /// Closed by hand: not again for this file
    closed_for: Option<String>,
    /// Opening one takes a turn of the event loop
    opening: bool,
}

impl Global for Open {}

pub struct Mini {
    ticker: Ticker,
    covers: gpui::Entity<CoverCache>,
}

/// Opens and closes it as playback starts and ends.
pub fn init(cx: &mut App) {
    cx.set_global(Open::default());
    cx.observe(&store::playing_entity(cx), |_, cx| follow(cx)).detach();
    cx.observe(&store::prefs_entity(cx), |_, cx| follow(cx)).detach();
}

fn file(cx: &App) -> Option<String> {
    store::playing(cx).session.as_ref().map(|s| s.cleaned_media_title.clone())
}

/// The button in the hero: from now on, or no more.
pub fn toggle(cx: &mut App) {
    cx.global_mut::<Open>().closed_for = None;
    prefs::edit(cx, |p| p.mini_player = !p.mini_player);
}

fn follow(cx: &mut App) {
    let file = file(cx);
    let open = cx.global_mut::<Open>();
    if open.closed_for.is_some() && open.closed_for != file {
        open.closed_for = None;
    }
    let (is_open, opening, closed) = (open.window.is_some(), open.opening, open.closed_for.is_some());
    let wanted = file.is_some() && !closed && prefs(cx).mini_player;
    if wanted && !is_open && !opening {
        show(cx);
    } else if !wanted && is_open {
        close(cx);
    }
}

pub fn close(cx: &mut App) {
    if let Some(window) = cx.try_global::<Open>().and_then(|o| o.window) {
        cx.global_mut::<Open>().window = None;
        cx.defer(move |cx| {
            let _ = window.update(cx, |_, window, _| window.remove_window());
        });
    }
}

/// Where it was, if that is still on a display, else the lower right corner.
fn place(cx: &App) -> Bounds<Pixels> {
    let size = size(px(SIZE.0), px(SIZE.1));
    let was = prefs(cx).mini_place.map(|(x, y)| Bounds::new(point(px(x), px(y)), size));
    let displays: Vec<_> = cx.displays().iter().map(|d| d.bounds()).collect();
    if let Some(was) = was.filter(|w| displays.iter().any(|d| d.contains(&w.center()))) {
        return was;
    }
    let screen = cx.primary_display().map(|d| d.bounds()).unwrap_or_default();
    Bounds::new(point(screen.right() - size.width - px(24.), screen.bottom() - size.height - px(96.)), size)
}

fn show(cx: &mut App) {
    cx.global_mut::<Open>().opening = true;
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(place(cx))),
        titlebar: None,
        focus: false,
        kind: WindowKind::PopUp,
        is_resizable: false,
        is_minimizable: false,
        app_id: Some(crate::app::identity::IDENTIFIER.into()),
        ..Default::default()
    };
    let opened = cx.open_window(options, |window, cx| {
        cx.new(|cx| {
            store::follow(&[Store::Playing, Store::Session, Store::List], cx);
            cx.observe_window_bounds(window, |_, window, cx| {
                let at = window.bounds().origin;
                prefs::note(cx, |p| p.mini_place = Some((at.x.into(), at.y.into())));
            })
            .detach();
            Mini { ticker: Ticker::default(), covers: cx.new(|cx| CoverCache::new(8, cx)) }
        })
    });
    cx.spawn(async move |cx| {
        let opened = opened.await;
        cx.update(|cx| {
            let open = cx.global_mut::<Open>();
            open.opening = false;
            match opened {
                Ok(window) => open.window = Some(window),
                Err(e) => log::warn!(target: "app", "the small window could not be opened: {e:#}"),
            }
            // It may have ended meanwhile
            follow(cx);
        });
    })
    .detach();
}

impl Render for Mini {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let frame = div()
            .image_cache(self.covers.clone())
            .id("mini")
            .size_full()
            .bg(c(BG_SECONDARY))
            .text_color(c(TEXT_PRIMARY))
            .border_1()
            .border_color(ca(ACCENT, 0.45))
            // It has no title bar: all of it moves it
            .on_mouse_down(MouseButton::Left, |_, window, _| window.start_window_move());
        let Some(s) = store::playing(cx).session.clone() else { return frame };
        self.ticker.run(update_of(&s, cx).ticks(), |this| &mut this.ticker, cx);
        let entry = s.matched_anime_id.and_then(|id| list(cx).get(id));
        let episode = s.parsed.episode_number.map_or("Episode ?".to_string(), |n| format!("Episode {n}"));
        let total = entry.and_then(|a| a.episodes).map(|n| format!(" / {n}")).unwrap_or_default();
        let press = |_: &gpui::MouseDownEvent, _: &mut Window, cx: &mut App| cx.stop_propagation();
        let unmatched = update_of(&s, cx) == Update::Unmatched;
        frame
            .flex()
            .items_center()
            .gap(px(12.))
            .p(px(10.))
            .children(entry.map(|a| thumb(a, 58., 82.)))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(3.))
                    .child(div().text_size(px(13.)).font_weight(FontWeight::BOLD).truncate().child(playing::name(&s, cx)))
                    .child(div().text_size(px(12.)).text_color(c(ACCENT)).font_weight(FontWeight::SEMIBOLD).child(format!("{episode}{total}")))
                    .child(div().flex().pt(px(3.)).on_mouse_down(MouseButton::Left, press).child(if unmatched {
                        super::strong("mini-link", "link-2", "Link to an anime".into())
                            .on_click(|_, _, cx| {
                                window::show(cx);
                                store::nav::open_tab(crate::model::navigation::Tab::NowPlaying, cx)
                            })
                            .into_any_element()
                    } else {
                        update_badge(&s, cx)
                    })),
            )
            .child(
                div()
                    .h_full()
                    .flex()
                    .flex_col()
                    .on_mouse_down(MouseButton::Left, press)
                    .child(icon_button("mini-close", "x", "Close for this file").on_click(|_, _, cx| {
                        let file = file(cx);
                        cx.global_mut::<Open>().closed_for = file;
                        close(cx)
                    }))
                    .child(icon_button("mini-open", "maximize-2", "Show Tora").on_click(|_, _, cx| window::show(cx)))
                    .child(div().flex_1())
                    .child(div().flex().justify_center().text_color(c(TEXT_MUTED)).child(icon("grip-horizontal").size(px(13.)))),
            )
    }
}
