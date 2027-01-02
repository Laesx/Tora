//! How one anime looks in the list: a poster, a compact card or a table row.

use gpui::{
    canvas, div, linear_color_stop, linear_gradient, point, prelude::*, AnyElement, App, BoxShadow, Corners, Div,
    FontWeight, Hsla, MouseButton, Pixels, SharedString, Stateful,
};
use gpui_component::tooltip::Tooltip;
use gpui_component::Icon;
use tora_core::db::AnimeEntry;

use crate::model::columns::Column;
use crate::model::dates::DateStyle;
use crate::model::episodes::{bar_tooltip, total_label, unwatched_on_disk, EpisodeBar, StripKind};
use crate::model::format::{countdown, minutes, plural, relative};
use crate::model::rows::{Layout, Mode};
use crate::model::scores::ScoreFormat;
use crate::model::sort::time_left_minutes;
use crate::model::titles::TitleLanguage;
use crate::store::{list, session};
use crate::ui::covers::{paint_cover, Cover};
use crate::ui::motion::mix;
use crate::ui::scale::px;
use crate::ui::theme::*;
use crate::ui::widgets::icon;

/// What every card needs to know about the settings.
pub struct Style {
    pub titles: TitleLanguage,
    pub scores: ScoreFormat,
    pub dates: DateStyle,
    /// Files on this computer are shown
    pub library: bool,
    pub skip_op_ed: bool,
    pub now: i64,
}

impl Style {
    pub fn now(cx: &App) -> Self {
        let s = session(cx);
        Self {
            titles: s.titles(),
            scores: s.score_format,
            dates: s.dates(),
            library: crate::store::prefs(cx).library,
            skip_op_ed: s.settings.skip_op_ed,
            now: crate::model::dates::now_unix(),
        }
    }
}

/// One anime in one frame.
pub struct Face<'a> {
    pub a: &'a AnimeEntry,
    pub cover: Cover,
    pub selected: bool,
    /// 0–1
    pub hover: f32,
    /// The watched part of the bar, on its way to where it belongs
    pub watched: f32,
    pub style: &'a Style,
}

fn star(size: f32) -> Icon {
    icon("star").size(px(size)).text_color(c(AMBER_400))
}

/// A cover filling its box; the box has the cover's own color until it is there.
pub fn cover_box(a: &AnimeEntry, cover: Cover, corners: Corners<Pixels>, zoom: f32) -> Div {
    let behind = a.cover_color.as_deref().and_then(parse_hex).map_or(c(BG_TERTIARY), |hex| ca(hex, 0.35));
    div()
        .relative()
        .rounded_tl(corners.top_left)
        .rounded_tr(corners.top_right)
        .rounded_bl(corners.bottom_left)
        .rounded_br(corners.bottom_right)
        .bg(behind)
        .children(cover.image.map(|image| {
            div().absolute().inset_0().opacity(cover.alpha).child(
                canvas(|_, _, _| (), move |b, _, window, _| paint_cover(b, &image, corners, zoom, window)).size_full(),
            )
        }))
}

/// Where the cover is in a card, and how wide.
pub fn cover_place(l: &Layout) -> (f32, f32, f32) {
    match l.mode {
        Mode::Grid => (1., 1., l.card_w - 2.),
        Mode::Compact => (15., 15., 80.),
        Mode::Table => (12., 7., 29.),
    }
}

/// The cover's, in its card.
pub fn corners(mode: Mode) -> Corners<Pixels> {
    match mode {
        Mode::Grid => Corners { top_left: px(15.), top_right: px(15.), bottom_left: px(0.), bottom_right: px(0.) },
        Mode::Compact => Corners::all(px(12.)),
        Mode::Table => Corners::all(px(5.)),
    }
}

/// Green while it airs, red before it does.
pub fn airing_dot(a: &AnimeEntry, size: f32, style: &Style) -> Option<Stateful<Div>> {
    let (color, label) = match a.airing_status.as_str() {
        "RELEASING" => (EMERALD_400, match (a.next_airing_episode, a.next_airing_at) {
            (Some(ep), Some(at)) if at > style.now => format!("Airing · Ep {ep} in {}", countdown(at, style.now)),
            _ => "Airing".to_string(),
        }),
        "NOT_YET_RELEASED" => (ROSE_500, match &a.start_date {
            Some(date) => format!("Not yet aired · starts {}", style.dates.fuzzy(date)),
            None => "Not yet aired".to_string(),
        }),
        _ => return None,
    };
    Some(dot(("airing", a.id as u64), color, size, label))
}

/// Changes the tracker doesn't have yet.
fn pending_dot(a: &AnimeEntry, size: f32) -> Option<Stateful<Div>> {
    a.sync_pending.then(|| dot(("pending", a.id as u64), AMBER_400, size, "Not synced yet".into()))
}

fn dot(id: (&'static str, u64), color: u32, size: f32, label: String) -> Stateful<Div> {
    div()
        .id(id)
        .flex_none()
        .size(px(size))
        .rounded_full()
        .bg(c(color))
        .shadow(vec![BoxShadow {
            color: ca(0x000000, 0.6),
            offset: point(px(0.), px(0.)),
            blur_radius: px(0.),
            spread_radius: px(2.),
            inset: false,
        }])
        .tooltip(move |window, cx| Tooltip::new(label.clone()).build(window, cx))
}

/// "Rewatch", "Rewatch #2" the second time.
fn rewatch_label(a: &AnimeEntry) -> Option<String> {
    (a.user_status == "REPEATING").then(|| match a.user_repeats {
        0 => "Rewatch".to_string(),
        n => format!("Rewatch #{}", n + 1),
    })
}

/// The bar in a box `width` wide. Its strips are placed in whole runs: a box per episode would leave
/// hairlines between them, as each rounds to pixels on its own.
pub fn progress_bar(f: &Face, width: f32, height: f32, radius: f32) -> Stateful<Div> {
    let bar = EpisodeBar::new(f.a, f.style.now);
    let tooltip: SharedString = bar_tooltip(f.a, f.style.now, &f.style.dates, f.style.library).into();
    let r = px(radius);
    let mut el = div()
        .id(("bar", f.a.id as u64))
        .relative()
        .w(px(width))
        .h(px(height))
        .rounded(r)
        .bg(c(BG_TERTIARY))
        .tooltip(move |window, cx| {
            let lines: Vec<SharedString> = tooltip.lines().map(|l| l.to_string().into()).collect();
            Tooltip::element(move |_, _| div().flex().flex_col().children(lines.clone())).build(window, cx)
        });
    let watched = f.watched.clamp(0., 1.) * width;
    if watched > 0.5 {
        el = el.child(div().absolute().top_0().bottom_0().left_0().w(px(watched.max(radius * 2.))).rounded(r).bg(c(ACCENT)));
    }
    for run in bar.strip.iter().filter(|_| f.style.library) {
        let color = match run.kind {
            StripKind::Disk => c(STRIP),
            StripKind::Offline => ca(STRIP, 0.35),
            StripKind::Missing => ca(TEXT_MUTED, 0.45),
        };
        // Inside the round ends
        let x = (run.start * width).max(radius);
        let end = ((run.start + run.width) * width).min(width - radius);
        el = el.child(div().absolute().bottom_0().h(px(3.)).left(px(x)).w(px((end - x).max(2.))).bg(color));
    }
    el
}

/// −1 / +1. Its clicks never reach the card.
pub fn step_button(a: &AnimeEntry, delta: i32, on_cover: bool) -> Stateful<Div> {
    let id = a.id;
    let off = if delta < 0 { a.user_progress == 0 } else { a.episodes.is_some_and(|total| a.user_progress >= total) };
    let (name, label) = if delta < 0 { ("minus", "−1 episode") } else { ("plus", "+1 episode") };
    div()
        .id((name, id as u64))
        .role(gpui::Role::Button)
        .aria_label(label)
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(20.))
        .rounded(px(6.))
        .map(|el| {
            if on_cover {
                el.bg(c(BG_ELEVATED)).border_1().border_color(c(BORDER_SUBTLE)).text_color(c(TEXT_PRIMARY))
            } else {
                el.text_color(c(TEXT_MUTED))
            }
        })
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .map(|el| {
            if off {
                return el.opacity(0.35);
            }
            el.cursor_pointer()
                .hover(|s| if on_cover { s.bg(c(ACCENT)).text_color(c(ON_ACCENT)) } else { s.bg(c(BG_TERTIARY)).text_color(c(ACCENT)) })
                .tooltip(move |window, cx| Tooltip::new(label).build(window, cx))
                .on_click(move |_, _, cx| list::step(id, delta, cx))
        })
        .child(icon(name).size(px(12.)))
}

fn progress_text(f: &Face) -> String {
    format!("{} / {}", f.a.user_progress, total_label(f.a, f.style.now))
}

/// Border, background and shadow of a card.
pub fn frame(selected: bool, h: f32) -> Div {
    div()
        .size_full()
        .bg(c(BG_SECONDARY))
        .when(selected, |el| el.bg(mix(c(BG_SECONDARY), c(ACCENT), 0.12)))
        .border_1()
        .border_color(if selected { c(ACCENT) } else { mix(c(BORDER_SUBTLE), ca(ACCENT, 0.7), h) })
        .shadow(
            [
                selected.then(|| BoxShadow {
                    color: ca(ACCENT, 0.3),
                    offset: point(px(0.), px(0.)),
                    blur_radius: px(0.),
                    spread_radius: px(2.),
                    inset: false,
                }),
                (h > 0.01).then(|| BoxShadow {
                    color: ca(0x000000, if is_dark() { 0.45 } else { 0.18 } * h),
                    offset: point(px(0.), px(10. * h)),
                    blur_radius: px(22.),
                    spread_radius: px(-4.),
                    inset: false,
                }),
            ]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>(),
        )
}

fn title_color(f: &Face) -> Hsla {
    if f.selected { c(ACCENT) } else { mix(c(TEXT_PRIMARY), c(ACCENT), f.hover) }
}

/// The average and the user's own score, on a cover.
fn score_chip(f: &Face) -> Option<Div> {
    let a = f.a;
    let average = a.average_score.filter(|s| *s > 0);
    if average.is_none() && a.user_score <= 0. {
        return None;
    }
    let part = || div().flex().items_center().gap(px(3.));
    Some(
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(6.))
            .px(px(6.))
            .py(px(2.))
            .rounded(px(6.))
            .bg(ca(0x000000, 0.75))
            .text_size(px(10.))
            .font_weight(FontWeight::BOLD)
            .children(average.map(|s| part().text_color(c(AMBER_400)).child(star(9.)).child(format!("{s}%"))))
            .when(a.user_score > 0., |el| {
                el.child(
                    part()
                        .text_color(c(0xffffff))
                        .child(icon("user").size(px(9.)).text_color(c(ACCENT)))
                        .child(f.style.scores.label(a.user_score)),
                )
            }),
    )
}

pub fn poster(f: Face, l: &Layout) -> AnyElement {
    let a = f.a;
    let title = f.style.titles.title(a).to_string();
    let score = score_chip(&f);
    let ep = progress_text(&f);
    let meta = a.studios.first().cloned().unwrap_or_else(|| crate::model::anime::enum_label(&a.format));
    let show_steps = f.hover > 0.02 || f.selected;
    let steps = if f.selected { 1. } else { f.hover };
    let bar = progress_bar(&f, l.card_w - 2., 10., 0.);
    let text = title_color(&f);
    let corners = corners(Mode::Grid);
    let (now, zoom) = (f.style.now, 1. + 0.045 * f.hover);
    let dots = [airing_dot(a, 10., f.style)].into_iter().flatten();
    let marks = div()
        .absolute()
        .top(px(10.))
        .left(px(10.))
        .right(px(10.))
        .flex()
        .items_center()
        .justify_between()
        .child(div().flex().children(dots))
        .child(
            div().flex().items_center().gap(px(8.)).children(pending_dot(a, 10.)).children(rewatch_label(a).map(|n| {
                div()
                    .px(px(6.))
                    .py(px(1.))
                    .rounded(px(6.))
                    .bg(ca(0x000000, 0.75))
                    .text_color(c(0xffffff))
                    .text_size(px(10.))
                    .font_weight(FontWeight::BOLD)
                    .child(n)
            })),
        );
    frame(f.selected, f.hover)
        .rounded(px(16.))
        .flex()
        .flex_col()
        .child(
            cover_box(a, f.cover, corners, zoom)
                .w_full()
                .h(px(l.cover_h))
                .flex_none()
                .child(div().absolute().inset_0().bg(linear_gradient(
                    0.,
                    linear_color_stop(ca(0x000000, 0.85), 0.),
                    linear_color_stop(ca(0x000000, 0.), 0.6),
                )))
                .child(marks)
                .child(
                    div()
                        .absolute()
                        .bottom(px(10.))
                        .left(px(12.))
                        .right(px(12.))
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(6.))
                        .text_color(c(0xffffff))
                        .child(
                            div()
                                .text_size(px(12.))
                                .font_weight(FontWeight::BOLD)
                                .truncate()
                                .child(format!("Ep {ep}")),
                        )
                        .children(score),
                ),
        )
        .child(
            div().relative().flex_none().child(bar).when(show_steps, |el| {
                el.child(div().absolute().top(px(-5.)).left(px(6.)).opacity(steps).child(step_button(a, -1, true)))
                    .child(div().absolute().top(px(-5.)).right(px(6.)).opacity(steps).child(step_button(a, 1, true)))
            }),
        )
        .child(
            div()
                .flex_1()
                .min_h_0()
                .p(px(12.))
                .flex()
                .flex_col()
                .justify_between()
                .child(
                    div()
                        .text_size(px(12.))
                        .line_height(px(16.))
                        .font_weight(FontWeight::BOLD)
                        .text_color(text)
                        .truncate()
                        .child(title),
                )
                .child(
                    div()
                        .flex()
                        .justify_between()
                        .gap(px(8.))
                        .text_size(px(11.))
                        .line_height(px(14.))
                        .text_color(c(TEXT_MUTED))
                        .child(div().truncate().child(meta))
                        .when(a.updated_at > 0, |row| {
                            row.child(div().flex_none().child(relative(a.updated_at, now, true)))
                        }),
                ),
        )
        .into_any_element()
}

/// Parts of a line with dots between them.
fn dotted(parts: Vec<AnyElement>) -> Div {
    let mut el = div().flex().items_center().gap(px(5.)).min_w_0().text_size(px(11.)).text_color(c(TEXT_MUTED));
    for (i, part) in parts.into_iter().enumerate() {
        if i > 0 {
            el = el.child("·");
        }
        el = el.child(part);
    }
    el
}

pub fn compact(f: Face, l: &Layout) -> AnyElement {
    let a = f.a;
    let title = f.style.titles.title(a).to_string();
    let corners = corners(Mode::Compact);
    let text_w = l.card_w - 28. - 80. - 16. - 2.;
    let bar = progress_bar(&f, text_w - 48., 10., 5.);
    let mut first: Vec<AnyElement> = Vec::new();
    if let Some(studio) = a.studios.first() {
        first.push(div().truncate().child(studio.clone()).into_any_element());
    }
    if a.updated_at > 0 {
        let when = relative(a.updated_at, f.style.now, false);
        first.push(
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap(px(4.))
                .child(icon("clock").size(px(11.)))
                .child(when)
                .into_any_element(),
        );
    }
    let mut second: Vec<AnyElement> = Vec::new();
    if let (Some(ep), Some(at)) = (a.next_airing_episode, a.next_airing_at.filter(|at| *at > f.style.now)) {
        second.push(
            div()
                .flex_none()
                .text_color(c(EMERALD_400))
                .child(format!("Ep {ep} in {}", countdown(at, f.style.now)))
                .into_any_element(),
        );
    }
    if !a.genres.is_empty() {
        let genres = a.genres.iter().take(3).cloned().collect::<Vec<_>>().join(", ");
        second.push(div().truncate().child(genres).into_any_element());
    }
    let mut scores: Vec<AnyElement> = Vec::new();
    if let Some(s) = a.average_score.filter(|s| *s > 0) {
        scores.push(
            div().flex().items_center().gap(px(3.)).child(star(10.)).child(format!("{s}%")).into_any_element(),
        );
    }
    if a.user_score > 0. {
        scores.push(
            div()
                .flex()
                .items_center()
                .gap(px(3.))
                .text_color(c(TEXT_PRIMARY))
                .child(icon("user").size(px(10.)).text_color(c(ACCENT)))
                .child(f.style.scores.label(a.user_score))
                .into_any_element(),
        );
    }
    let label = |text: String| {
        div()
            .flex_none()
            .px(px(7.))
            .py(px(1.))
            .rounded(px(5.))
            .bg(c(BG_TERTIARY))
            .text_size(px(10.))
            .text_color(c(TEXT_SECONDARY))
            .child(text)
    };
    let (ep, color) = (progress_text(&f), title_color(&f));
    frame(f.selected, f.hover)
        .rounded(px(16.))
        .flex()
        .gap(px(16.))
        .p(px(14.))
        .child(
            cover_box(a, f.cover, corners, 1. + 0.03 * f.hover)
                .flex_none()
                .w(px(80.))
                .h(px(l.cover_h))
                .children(airing_dot(a, 10., f.style).map(|d| div().absolute().top(px(6.)).left(px(6.)).child(d)))
                .children(pending_dot(a, 10.).map(|d| div().absolute().top(px(6.)).right(px(6.)).child(d))),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .justify_between()
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(3.))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap(px(8.))
                                .child(
                                    div()
                                        .min_w_0()
                                        .truncate()
                                        .text_size(px(14.))
                                        .line_height(px(20.))
                                        .font_weight(FontWeight::BOLD)
                                        .text_color(color)
                                        .child(title),
                                )
                                .child(
                                    div().flex().flex_none().gap(px(6.)).children(rewatch_label(a).map(label)).when(
                                        !a.format.is_empty(),
                                        |el| el.child(label(crate::model::anime::enum_label(&a.format))),
                                    ),
                                ),
                        )
                        .child(dotted(first).h(px(15.)))
                        .child(dotted(second).h(px(15.))),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(3.))
                        .child(
                            div()
                                .px(px(24.))
                                .flex()
                                .items_center()
                                .justify_between()
                                .text_size(px(12.))
                                .line_height(px(16.))
                                .child(
                                    div()
                                        .font_weight(FontWeight::BOLD)
                                        .text_color(c(ACCENT))
                                        .child(format!("Ep {ep}")),
                                )
                                .child(dotted(scores)),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(4.))
                                .child(step_button(a, -1, false))
                                .child(bar)
                                .child(step_button(a, 1, false)),
                        ),
                ),
        )
        .into_any_element()
}

/// A row of the table. `score_menu`: what a click on the score does.
pub fn row(
    f: Face,
    columns: &[(Column, f32)],
    odd: bool,
    score_menu: impl Fn(&gpui::MouseDownEvent, &mut gpui::Window, &mut App) + 'static,
) -> AnyElement {
    let a = f.a;
    let selected = f.selected;
    let base = if odd { mix(c(BG_PRIMARY), c(BG_SECONDARY), 0.45) } else { c(BG_PRIMARY) };
    let back = mix(base, c(BG_TERTIARY), 0.7 * f.hover);
    let mut el = div()
        .size_full()
        .flex()
        .items_center()
        .rounded(px(10.))
        .bg(if selected { mix(back, c(ACCENT), 0.16) } else { back })
        .text_size(px(12.))
        .text_color(c(TEXT_SECONDARY));
    let none = || div().text_color(c(TEXT_MUTED)).child("–");
    let started_shown = columns.iter().any(|(column, _)| *column == Column::Started);
    let mut cover = Some(Cover { image: f.cover.image.clone(), alpha: f.cover.alpha });
    let mut score_menu = Some(score_menu);
    for &(column, width) in columns {
        let cell = div().flex_none().w(px(width)).px(px(10.)).overflow_hidden();
        el = el.child(match column {
            Column::Title => {
                let mut line: Vec<String> = Vec::new();
                if !a.studios.is_empty() {
                    line.push(a.studios.join(", "));
                }
                if let Some(at) = a.user_started_at.as_deref().filter(|_| !started_shown) {
                    line.push(format!("Started {}", f.style.dates.iso(at)));
                }
                let cover = cover.take().unwrap_or(Cover { image: None, alpha: 0. });
                cell.flex()
                    .items_center()
                    .gap(px(12.))
                    .child(
                        cover_box(a, cover, corners(Mode::Table), 1.).flex_none().w(px(29.)).h(px(41.)).children(
                            airing_dot(a, 8., f.style)
                                .map(|d| div().absolute().top(px(3.)).left(px(3.)).child(d)),
                        ),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(6.))
                                    .children(pending_dot(a, 8.))
                                    .children(rewatch_label(a).map(|n| {
                                        div().flex_none().text_size(px(10.)).text_color(c(ACCENT)).child(n)
                                    }))
                                    .child(
                                        div()
                                            .min_w_0()
                                            .truncate()
                                            .text_size(px(13.))
                                            .line_height(px(18.))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(title_color(&f))
                                            .child(f.style.titles.title(a).to_string()),
                                    ),
                            )
                            .when(!line.is_empty(), |el| {
                                el.child(
                                    div()
                                        .truncate()
                                        .text_size(px(11.))
                                        .line_height(px(15.))
                                        .text_color(c(TEXT_MUTED))
                                        .child(line.join(" · ")),
                                )
                            }),
                    )
            }
            Column::Format => cell.truncate().child(crate::model::anime::enum_label(&a.format)),
            Column::Progress => cell.child(
                div()
                    .pl(px(24.))
                    .pb(px(2.))
                    .text_size(px(11.))
                    .line_height(px(14.))
                    .truncate()
                    .child(progress_text(&f)),
            ).child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .child(step_button(a, -1, false))
                    .child(progress_bar(&f, (width - 20. - 48.).max(20.), 10., 5.))
                    .child(step_button(a, 1, false)),
            ),
            Column::Score => {
                let menu = score_menu.take();
                cell.child(
                    div()
                        .id(("score", a.id as u64))
                        .flex()
                        .items_center()
                        .gap(px(4.))
                        .mx(px(-6.))
                        .px(px(6.))
                        .py(px(3.))
                        .rounded(px(6.))
                        .cursor_pointer()
                        .hover(|s| s.bg(c(BG_TERTIARY)))
                        .tooltip(|window, cx| Tooltip::new("Set your score").build(window, cx))
                        .when_some(menu, |el, menu| {
                            el.on_mouse_down(MouseButton::Left, move |event, window, cx| {
                                cx.stop_propagation();
                                menu(event, window, cx);
                            })
                        })
                        .child(if a.user_score > 0. {
                            div()
                                .truncate()
                                .font_weight(FontWeight::BOLD)
                                .text_color(c(AMBER_400))
                                .child(f.style.scores.label(a.user_score))
                        } else {
                            none()
                        }),
                )
            }
            Column::AverageScore => cell.child(match a.average_score.filter(|s| *s > 0) {
                Some(s) => div().flex().items_center().gap(px(4.)).child(star(10.)).child(format!("{s}%")),
                None => none(),
            }),
            Column::Season => cell.child(crate::features::seasons::link(a).truncate()),
            Column::Started | Column::Completed => {
                let date = if column == Column::Started { &a.user_started_at } else { &a.user_completed_at };
                cell.truncate().child(match date.as_deref().filter(|d| !d.is_empty()) {
                    Some(date) => div().child(f.style.dates.iso(date)),
                    None => none(),
                })
            }
            Column::NextAiring => cell.truncate().child(
                match (a.next_airing_episode, a.next_airing_at.filter(|at| *at > f.style.now)) {
                    (Some(ep), Some(at)) => {
                        div().text_color(c(EMERALD_400)).child(format!("Ep {ep} · {}", countdown(at, f.style.now)))
                    }
                    _ => div().text_color(c(TEXT_MUTED)).child(match a.airing_status.as_str() {
                        "FINISHED" => "Finished",
                        "NOT_YET_RELEASED" => "Not yet aired",
                        _ => "–",
                    }),
                },
            ),
            Column::Ready => cell.truncate().child(match unwatched_on_disk(a, a.user_progress) {
                0 => none(),
                n => div().text_color(c(EMERALD_400)).child(format!("{n} ready")),
            }),
            Column::TimeLeft => cell.truncate().child(
                match time_left_minutes(a, a.user_progress, f.style.skip_op_ed).filter(|m| *m > 0) {
                    Some(m) => div().child(minutes(m)),
                    None => none(),
                },
            ),
            Column::Notes => cell.child(match a.user_notes.trim().lines().next() {
                Some(note) => {
                    let all: SharedString = a.user_notes.trim().to_string().into();
                    div().child(
                        div()
                            .id(("notes", a.id as u64))
                            .truncate()
                            .tooltip(move |window, cx| {
                                let all = all.clone();
                                Tooltip::element(move |_, _| div().max_w(px(360.)).child(all.clone())).build(window, cx)
                            })
                            .child(note.to_string()),
                    )
                }
                None => none(),
            }),
            Column::Updated => cell.truncate().child(if a.updated_at > 0 {
                div().child(relative(a.updated_at, f.style.now, false))
            } else {
                none()
            }),
        });
    }
    el.into_any_element()
}

/// What a screen reader says for a card.
pub fn spoken(a: &AnimeEntry, style: &Style) -> String {
    let mut text = format!("{}, episode {} of {}", style.titles.title(a), a.user_progress, total_label(a, style.now));
    if a.user_score > 0. {
        text += &format!(", scored {}", style.scores.label_of(a.user_score));
    }
    let ready = unwatched_on_disk(a, a.user_progress);
    if ready > 0 {
        text += &format!(", {} ready to watch", plural(ready, "episode"));
    }
    text
}
