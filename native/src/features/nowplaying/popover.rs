//! What the menu bar icon opens on the Mac: what plays and where its update stands, and what to watch next.
//! It closes on a second click, Esc, or a click anywhere else.

use std::time::{Duration, Instant};

use gpui::{
    div, point, prelude::*, size, AnyElement, App, Bounds, Context, Div, FocusHandle, FontWeight, Global, Pixels,
    Stateful, Window, WindowBounds, WindowHandle, WindowKind, WindowOptions,
};
use gpui_component::switch::Switch;
use gpui_component::Sizable as _;
use tora_core::db::AnimeEntry;
use tora_core::detection::anisthesia::DetectedMediaSession;

use super::dashboard::{continue_list, thumb};
use super::{update_badge, update_of, Ticker};
use crate::app::window;
use crate::features::watchlist::cards::Style;
use crate::model::navigation::Tab;
use crate::model::playing::{continue_watching, next_offline};
use crate::store::{self, actions, list, nav, playing, session, Store};
use crate::ui::covers::{self, CoverCache};
use crate::ui::scale::px;
use crate::ui::theme::*;
use crate::ui::widgets::{heading, icon, icon_button};

const WIDTH: f32 = 330.;
const PAD: f32 = 10.;
const PLAYING: f32 = 104.;
const IDLE: f32 = 40.;
const HEADING: f32 = 24.;
const ROW: f32 = 58.;
const ROWS: usize = 3;
const FOOTER: f32 = 42.;
/// The click that closed it by taking its focus doesn't open it again
const SAME_CLICK: Duration = Duration::from_millis(300);

#[derive(Default)]
struct Open {
    window: Option<WindowHandle<Popover>>,
    /// Opening one takes a turn of the event loop
    opening: bool,
    closed: Option<Instant>,
}

impl Global for Open {}

pub struct Popover {
    ticker: Ticker,
    covers: gpui::Entity<CoverCache>,
    focus: FocusHandle,
    /// It had the keyboard: losing it closes it
    was_active: bool,
}

/// A click on the icon, which is at `icon` on the screen.
pub fn toggle(icon: Bounds<Pixels>, cx: &mut App) {
    let open = cx.default_global::<Open>();
    if open.window.is_some() {
        return close(cx);
    }
    if !open.opening && open.closed.is_none_or(|at| at.elapsed() > SAME_CLICK) {
        show(icon, cx);
    }
}

pub fn close(cx: &mut App) {
    let open = cx.default_global::<Open>();
    let Some(window) = open.window.take() else { return };
    open.closed = Some(Instant::now());
    cx.defer(move |cx| {
        let _ = window.update(cx, |_, window, _| window.remove_window());
    });
}

/// Opens the app's window on a page, in place of this one.
fn leave(cx: &mut App, to: impl FnOnce(&mut App)) {
    close(cx);
    window::show(cx);
    to(cx);
}

/// What to watch next, as in Now Playing.
fn next(cx: &App) -> Vec<&AnimeEntry> {
    let style = Style::now(cx);
    let (l, only) = (list(cx), continue_list(cx));
    let playing = store::playing(cx).session.as_ref().and_then(|s| s.matched_anime_id);
    let found = continue_watching(l.all(), style.library, style.now, |a| {
        Some(a.id) != playing && only.as_ref().is_none_or(|name| l.membership(a.id).lists.contains(name))
    });
    found.into_iter().take(ROWS).collect()
}

/// Under the icon, its middle below the icon's, on the display.
fn place(icon: Bounds<Pixels>, height: f32, display: Option<Bounds<Pixels>>) -> Bounds<Pixels> {
    let mut x = icon.center().x - px(WIDTH / 2.);
    // Other displays' places aren't known: the system's own icons keep it clear of their edge
    if let Some(d) = display.filter(|d| d.contains(&icon.center())) {
        x = x.min(d.right() - px(WIDTH + 8.)).max(d.left() + px(8.));
    }
    Bounds::new(point(x, icon.bottom() + px(5.)), size(px(WIDTH), px(height)))
}

fn show(icon: Bounds<Pixels>, cx: &mut App) {
    let rows = next(cx).len();
    let top = if store::playing(cx).session.is_some() { PLAYING } else { IDLE };
    let below = if rows > 0 { HEADING + ROW * rows as f32 + PAD - 4. } else { 0. };
    let display = cx.primary_display();
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(place(icon, PAD + top + below + FOOTER, display.as_ref().map(|d| d.bounds())))),
        // Its corner is where the icon's place counts from
        display_id: display.map(|d| d.id()),
        titlebar: None,
        focus: true,
        kind: WindowKind::PopUp,
        is_movable: false,
        is_resizable: false,
        is_minimizable: false,
        app_id: Some(crate::app::identity::IDENTIFIER.into()),
        ..Default::default()
    };
    cx.default_global::<Open>().opening = true;
    let opened = cx.open_window(options, |window, cx| {
        cx.new(|cx| {
            store::follow(&[Store::Playing, Store::Session, Store::List], cx);
            cx.observe_window_activation(window, |this: &mut Popover, window, cx| {
                if window.is_window_active() {
                    this.was_active = true;
                } else if this.was_active {
                    close(cx);
                }
            })
            .detach();
            let focus = cx.focus_handle();
            window.focus(&focus, cx);
            Popover { ticker: Ticker::default(), covers: covers::shared(cx), focus, was_active: false }
        })
    });
    cx.spawn(async move |cx| {
        let opened = opened.await;
        cx.update(|cx| {
            let open = cx.default_global::<Open>();
            open.opening = false;
            match opened {
                Ok(window) => open.window = Some(window),
                Err(e) => log::warn!(target: "app", "the menu bar popup could not be opened: {e:#}"),
            }
        });
    })
    .detach();
}

fn playing_block(s: &DetectedMediaSession, cx: &App) -> Stateful<Div> {
    let entry = s.matched_anime_id.and_then(|id| list(cx).get(id));
    let episode = s.parsed.episode_number.map_or("Episode ?".to_string(), |n| format!("Episode {n}"));
    let total = entry.and_then(|a| a.episodes).map(|n| format!(" / {n}")).unwrap_or_default();
    let name = playing::name(s, cx);
    div()
        .id("playing")
        .role(gpui::Role::Button)
        .aria_label(format!("{name}, {episode}"))
        .flex()
        .flex_none()
        .items_center()
        .gap(px(12.))
        .h(px(PLAYING - 6.))
        .mb(px(6.))
        .p(px(8.))
        .rounded(px(10.))
        .cursor_pointer()
        .hover(|s| s.bg(c(BG_TERTIARY)))
        .on_click(|_, _, cx| leave(cx, |cx| nav::open_tab(Tab::NowPlaying, cx)))
        .children(entry.map(|a| thumb(a, 58., 82.)))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(3.))
                .child(div().text_size(px(13.)).font_weight(FontWeight::BOLD).truncate().child(name))
                .child(
                    div()
                        .text_size(px(12.))
                        .text_color(c(ACCENT))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(format!("{episode}{total}")),
                )
                .child(div().flex().pt(px(3.)).child(update_badge(s, cx))),
        )
}

fn idle(cx: &App) -> Div {
    let on = session(cx).settings.recognition_enabled;
    div()
        .flex()
        .flex_none()
        .items_center()
        .h(px(IDLE))
        .px(px(8.))
        .text_size(px(12.5))
        .text_color(c(TEXT_SECONDARY))
        .child(div().flex_1().child(if on { "Nothing playing" } else { "Player detection is off" }))
        .child(
            Switch::new("popover-detection")
                .small()
                .checked(on)
                .tooltip("Player detection")
                .on_click(|_, _, cx| playing::toggle_detection(cx)),
        )
}

fn next_row(a: &AnimeEntry, style: &Style) -> AnyElement {
    let (id, episode, library) = (a.id, a.user_progress + 1, style.library);
    let away = next_offline(a);
    let title = style.titles.title(a).to_string();
    div()
        .id(("next", id as u64))
        .group("next")
        .role(gpui::Role::Button)
        .aria_label(format!("{title}, episode {episode}"))
        .flex()
        .flex_none()
        .items_center()
        .gap(px(10.))
        .h(px(ROW))
        .px(px(8.))
        .rounded(px(10.))
        .cursor_pointer()
        .hover(|s| s.bg(c(BG_TERTIARY)))
        .when(away, |el| el.opacity(0.6))
        .on_click(move |_, _, cx| {
            if library {
                close(cx);
                actions::play_episode(id, episode, cx)
            } else {
                leave(cx, |cx| nav::open_anime(id, false, cx))
            }
        })
        .child(thumb(a, 33., 46.))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .child(div().text_size(px(12.5)).font_weight(FontWeight::SEMIBOLD).truncate().child(title))
                .child(div().text_size(px(11.5)).text_color(c(TEXT_MUTED)).child(if away {
                    format!("Episode {episode} · offline")
                } else {
                    format!("Episode {episode}")
                })),
        )
        .when(library, |el| {
            el.child(
                div()
                    .text_color(c(TEXT_MUTED))
                    .group_hover("next", |s| s.text_color(c(ACCENT)))
                    .child(icon("play").size(px(15.))),
            )
        })
        .into_any_element()
}

impl Render for Popover {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let s = store::playing(cx).session.clone();
        let counts = s.as_ref().is_some_and(|s| update_of(s, cx).ticks());
        self.ticker.run(counts, |this| &mut this.ticker, cx);
        let style = Style::now(cx);
        let rows: Vec<_> = next(cx).into_iter().map(|a| next_row(a, &style)).collect();
        let open = div()
            .id("open-tora")
            .role(gpui::Role::Button)
            .aria_label("Open Tora")
            .px(px(8.))
            .py(px(5.))
            .rounded(px(7.))
            .text_size(px(12.))
            .font_weight(FontWeight::SEMIBOLD)
            .cursor_pointer()
            .hover(|s| s.bg(c(BG_TERTIARY)))
            .child("Open Tora")
            .on_click(|_, _, cx| leave(cx, |_| ()));
        div()
            .image_cache(self.covers.clone())
            .id("popover")
            .track_focus(&self.focus)
            .on_key_down(|event, _, cx| {
                if event.keystroke.key == "escape" {
                    close(cx)
                }
            })
            .size_full()
            .flex()
            .flex_col()
            .px(px(PAD))
            .pt(px(PAD))
            .bg(c(BG_SECONDARY))
            .text_color(c(TEXT_PRIMARY))
            .child(match &s {
                Some(s) => playing_block(s, cx).into_any_element(),
                None => idle(cx).into_any_element(),
            })
            .child(
                div().flex_1().min_h_0().overflow_hidden().when(!rows.is_empty(), |el| {
                    el.child(div().h(px(HEADING)).px(px(8.)).pt(px(5.)).child(heading("Continue watching"))).children(rows)
                }),
            )
            .child(
                div()
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_between()
                    .h(px(FOOTER))
                    .border_t_1()
                    .border_color(c(BORDER_SUBTLE))
                    .child(open)
                    .child(
                        icon_button("popover-settings", "settings", "Settings")
                            .on_click(|_, _, cx| leave(cx, |cx| nav::open_settings(0, cx))),
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_opens_under_the_icon_and_stays_on_the_display() {
        let display = Bounds::new(point(px(0.), px(0.)), size(px(1500.), px(900.)));
        let icon = |x: f32| Bounds::new(point(px(x), px(0.)), size(px(30.), px(36.)));
        let at = place(icon(900.), 200., Some(display));
        assert_eq!((at.center().x, at.top()), (px(915.), px(41.)));
        assert_eq!(place(icon(1460.), 200., Some(display)).right(), px(1492.));
        // On the display to its right
        assert_eq!(place(icon(2400.), 200., Some(display)).center().x, px(2415.));
    }
}
