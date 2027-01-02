//! The two cards: a poster, and a large one with enough to decide without opening it.

use gpui::{
    div, linear_color_stop, linear_gradient, prelude::*, Context, Corners, Div, FontWeight, Hsla, MouseButton, Pixels,
    Point, SharedString, Stateful,
};
use tora_core::trackers::SeasonalAnime;

use super::{extended_cover, Field, FieldEvent, EXTENDED_HEIGHT};
use crate::features::watchlist::cards::{airing_dot, cover_box, frame, Style};
use crate::model::anime::{enum_label, plain_text};
use crate::model::format::countdown;
use crate::model::rows::Layout;
use crate::model::season_list::{relevant_tags, score};
use crate::model::status::Status;
use crate::store::{self, list, nav, session};
use crate::ui::covers::Cover;
use crate::ui::motion::mix;
use crate::ui::scale::px;
use crate::ui::theme::*;
use crate::ui::widgets::{icon, open_link, tip};

/// White text on a cover.
fn on_cover(size: f32) -> Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(5.))
        .px(px(6.))
        .py(px(2.))
        .rounded(px(6.))
        .bg(ca(0x000000, 0.75))
        .text_color(c(0xffffff))
        .text_size(px(size))
        .font_weight(FontWeight::BOLD)
}

fn kind(a: &SeasonalAnime) -> String {
    let e = &a.entry;
    match e.episodes {
        Some(1) if e.format == "MOVIE" => "Movie".into(),
        Some(n) => format!("{} · {n} ep{}", enum_label(&e.format), if n == 1 { "" } else { "s" }),
        None if e.format.is_empty() => "?".into(),
        None => enum_label(&e.format),
    }
}

/// "Watching 3/12" in the color of its status.
fn place(id: i64, cx: &gpui::App) -> Option<Div> {
    let e = store::list(cx).get(id)?;
    let status = Status::parse(&e.user_status)?;
    let (badge, text) = status_badge(status.id());
    let label = if status == Status::Current { "Watching" } else { status.label() };
    let progress = (e.user_progress > 0 && status != Status::Completed)
        .then(|| format!(" {}/{}", e.user_progress, e.episodes.map_or("?".into(), |n| n.to_string())));
    Some(
        div()
            .flex_none()
            .px(px(7.))
            .py(px(2.))
            .rounded(px(6.))
            .bg(badge)
            .text_color(text)
            .text_size(px(10.5))
            .font_weight(FontWeight::BOLD)
            .child(format!("{label}{}", progress.unwrap_or_default())),
    )
}

fn next_episode(a: &SeasonalAnime, style: &Style) -> Option<Div> {
    let (at, ep) = (a.entry.next_airing_at.filter(|at| *at > style.now)?, a.entry.next_airing_episode?);
    Some(
        on_cover(10.)
            .text_color(c(EMERALD_400))
            .child(icon("clock").size(px(10.)).text_color(c(EMERALD_400)))
            .child(format!("Ep {ep} in {}", countdown(at, style.now))),
    )
}

fn shade() -> Div {
    div().absolute().inset_0().bg(linear_gradient(
        0.,
        linear_color_stop(ca(0x000000, 0.8), 0.),
        linear_color_stop(ca(0x000000, 0.), 0.5),
    ))
}

/// A button that is part of a card: its clicks aren't the card's.
fn small(id: (&'static str, u64), name: &'static str, label: impl Into<SharedString>, strong: bool) -> Stateful<Div> {
    let label = label.into();
    div()
        .id(id)
        .role(gpui::Role::Button)
        .aria_label(label.clone())
        .flex()
        .flex_none()
        .items_center()
        .gap(px(4.))
        .h(px(25.))
        .px(px(9.))
        .rounded(px(8.))
        .text_size(px(11.))
        .font_weight(FontWeight::SEMIBOLD)
        .cursor_pointer()
        .map(|el| {
            if strong {
                el.bg(c(ACCENT)).text_color(c(ON_ACCENT)).hover(|s| s.bg(c(ACCENT_HOVER)))
            } else {
                el.bg(c(BG_TERTIARY)).text_color(c(TEXT_SECONDARY)).hover(|s| s.bg(c(BG_ELEVATED)).text_color(c(TEXT_PRIMARY)))
            }
        })
        .child(icon(name).size(px(12.)))
        .when(!label.is_empty(), |el| el.child(label))
}

/// The cover's, in its card.
pub fn corners(extended: bool) -> Corners<Pixels> {
    if extended {
        Corners { top_left: px(13.), top_right: px(0.), bottom_left: px(13.), bottom_right: px(0.) }
    } else {
        Corners { top_left: px(15.), top_right: px(15.), bottom_left: px(0.), bottom_right: px(0.) }
    }
}

impl Field {
    pub(super) fn card(
        &self,
        a: &SeasonalAnime,
        cover: Cover,
        at: Point<f32>,
        layout: &Layout,
        style: &Style,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let e = &a.entry;
        let title = style.titles.title(e).to_string();
        let mut spoken = format!("{title}, {}", kind(a));
        if let Some(entry) = store::list(cx).get(e.id) {
            spoken.push_str(&format!(", {}", crate::model::status::status_label(&entry.user_status)));
        }
        let hover = self.hovers.get(&e.id).map_or(0., |h| h.get().clamp(0., 1.));
        let selected = self.selection.contains(e.id);
        let aside = self.aside.contains(&e.id) && store::list(cx).get(e.id).is_none();
        let face = if self.extended {
            self.large(a, title, cover, selected, hover, layout, style, cx)
        } else {
            self.poster(a, title, cover, selected, hover, layout, style, cx)
        };
        let lift = if self.extended { 0. } else { -3. * hover };
        self.placed(e.id, at, layout, spoken, cx)
            .when(aside, |el| el.opacity(0.5 + 0.5 * hover))
            .child(div().absolute().top(px(lift)).left_0().size_full().child(face))
    }

    #[allow(clippy::too_many_arguments)]
    fn poster(
        &self,
        a: &SeasonalAnime,
        title: String,
        cover: Cover,
        selected: bool,
        hover: f32,
        layout: &Layout,
        style: &Style,
        cx: &mut Context<Self>,
    ) -> Div {
        let e = &a.entry;
        let id = e.id;
        let corners = corners(false);
        let place = place(id, cx);
        let on_list = place.is_some();
        let add = |status: Status, name, label: &'static str, strong| {
            small((label, id as u64), name, label, strong).on_click(cx.listener(move |_, _, _, cx| {
                cx.stop_propagation();
                list::add_many(vec![id], status, cx);
            }))
        };
        let adds = (!on_list && hover > 0.02).then(|| {
            div()
                .flex()
                .flex_wrap()
                .gap(px(5.))
                .opacity(hover)
                .child(add(Status::Current, "plus", "Watching", true))
                .child(add(Status::Planning, "clock", "Plan", false))
        });
        let studio = a.metadata.studios.iter().find(|s| s.is_animation_studio).map(|s| s.name.clone());
        let mut facts: Vec<String> = studio.or(e.studios.first().cloned()).into_iter().collect();
        facts.extend(e.start_date.as_deref().map(|d| style.dates.fuzzy(d)).filter(|d| !d.is_empty()));
        let meta = if facts.is_empty() { enum_label(&e.format) } else { facts.join(" · ") };
        let text = if selected { c(ACCENT) } else { mix(c(TEXT_PRIMARY), c(ACCENT), hover) };
        frame(selected, hover)
            .rounded(px(16.))
            .flex()
            .flex_col()
            .child(
                cover_box(e, cover, corners, 1. + 0.045 * hover)
                    .w_full()
                    .h(px(layout.cover_h))
                    .flex_none()
                    .child(shade())
                    .child(
                        div()
                            .absolute()
                            .top(px(9.))
                            .left(px(9.))
                            .right(px(9.))
                            .flex()
                            .justify_between()
                            .child(on_cover(10.).children(airing_dot(e, 7., style)).child(kind(a)))
                            .children(score(a).map(rating)),
                    )
                    .child(
                        div()
                            .absolute()
                            .bottom(px(9.))
                            .left(px(9.))
                            .right(px(9.))
                            .flex()
                            .flex_col()
                            .items_start()
                            .gap(px(5.))
                            .children(adds)
                            .children(place)
                            .children(next_episode(a, style)),
                    ),
            )
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .px(px(12.))
                    .py(px(9.))
                    .flex()
                    .flex_col()
                    .justify_between()
                    .child(
                        div()
                            .text_size(px(12.))
                            .line_height(px(16.))
                            .font_weight(FontWeight::BOLD)
                            .text_color(text)
                            .line_clamp(2).text_ellipsis()
                            .child(title),
                    )
                    .child(div().text_size(px(11.)).line_height(px(14.)).text_color(c(TEXT_MUTED)).truncate().child(meta)),
            )
    }

    #[allow(clippy::too_many_arguments)]
    fn large(
        &self,
        a: &SeasonalAnime,
        title: String,
        cover: Cover,
        selected: bool,
        hover: f32,
        layout: &Layout,
        style: &Style,
        cx: &mut Context<Self>,
    ) -> Div {
        let e = &a.entry;
        let id = e.id;
        let corners = corners(true);
        let others: Vec<String> = style.titles.others(e).into_iter().map(String::from).collect();
        let place = place(id, cx);
        let on_list = place.is_some();
        frame(selected, hover * 0.8)
            .rounded(px(14.))
            .flex()
            .child(
                cover_box(e, cover, corners, 1.)
                    .w(px(extended_cover(layout.card_w)))
                    .h(px(EXTENDED_HEIGHT - 2.))
                    .flex_none()
                    .child(shade())
                    .child(
                        div().absolute().top(px(9.)).left(px(9.)).child(
                            on_cover(10.).children(airing_dot(e, 7., style)).child(kind(a)),
                        ),
                    )
                    .child(
                        div()
                            .absolute()
                            .bottom(px(9.))
                            .left(px(9.))
                            .right(px(9.))
                            .flex()
                            .flex_col()
                            .items_start()
                            .gap(px(5.))
                            .children(place)
                            .children(next_episode(a, style)),
                    ),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .p(px(13.))
                    .flex()
                    .flex_col()
                    .gap(px(5.))
                    .child(
                        div()
                            .flex_none()
                            .text_size(px(14.))
                            .line_height(px(19.))
                            .font_weight(FontWeight::BOLD)
                            .text_color(if selected { c(ACCENT) } else { c(TEXT_PRIMARY) })
                            .truncate()
                            .child(title),
                    )
                    .when(!others.is_empty(), |el| {
                        el.child(
                            div()
                                .flex_none()
                                .text_size(px(11.))
                                .line_height(px(15.))
                                .text_color(c(TEXT_MUTED))
                                .truncate()
                                .child(others.join(" · ")),
                        )
                    })
                    .child(self.facts(a, style, cx))
                    .children(self.prequel(a, cx))
                    .child(self.synopsis(a, on_list))
                    .child(self.tag_rows(a, cx))
                    .child(self.buttons(a, on_list, layout.card_w < 580., cx)),
            )
    }

    /// Score, source, start and studios.
    fn facts(&self, a: &SeasonalAnime, style: &Style, cx: &mut Context<Self>) -> Div {
        let e = &a.entry;
        let pill = || {
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap(px(4.))
                .h(px(19.))
                .px(px(6.))
                .rounded(px(5.))
                .border_1()
                .border_color(c(BORDER_SUBTLE))
                .text_size(px(10.5))
                .text_color(c(TEXT_SECONDARY))
        };
        let start = e.start_date.as_deref().map(|d| style.dates.fuzzy(d)).filter(|d| !d.is_empty());
        let source = e.source_material.as_deref().map(enum_label).filter(|s| !s.is_empty());
        let made: Vec<_> = a.metadata.studios.iter().filter(|s| s.is_animation_studio).collect();
        let link = session(cx).descriptor().and_then(|t| t.links.studio.clone());
        let mut studios = pill().flex_shrink(1.).min_w_0().overflow_hidden();
        if made.is_empty() {
            studios = studios.child(div().truncate().child(e.studios.join(", ")));
        }
        for s in &made {
            let url = link.as_ref().map(|t| t.replace("{id}", &s.id.to_string()));
            studios = studios.child(
                div()
                    .id(("studio", (e.id as u64) << 20 | s.id as u64 & 0xfffff))
                    .flex_none()
                    .text_color(c(ACCENT))
                    .child(s.name.clone())
                    .when_some(url, |el, url| {
                        el.role(gpui::Role::Link).hover(|s| s.underline()).on_click(move |_, _, cx| {
                            cx.stop_propagation();
                            open_link(&url, cx)
                        })
                    }),
            );
        }
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(5.))
            .min_w_0()
            .overflow_hidden()
            .children(score(a).map(|s| {
                pill()
                    .text_color(c(AMBER_400))
                    .font_weight(FontWeight::BOLD)
                    .child(icon("star").size(px(9.)).text_color(c(AMBER_400)))
                    .child(format!("{s}%"))
            }))
            .children(source.map(|s| pill().child(s)))
            .children(start.map(|s| pill().child(s)))
            .when(!made.is_empty() || !e.studios.is_empty(), |el| el.child(studios))
    }

    /// "Sequel to …", and where that one is on the list.
    fn prequel(&self, a: &SeasonalAnime, cx: &mut Context<Self>) -> Option<Stateful<Div>> {
        let all = a.metadata.prequels.as_ref()?;
        // One that is on the list says more than one that isn't
        let p = all.iter().find(|p| store::list(cx).get(p.id).is_some()).or(all.first())?;
        let id = p.id;
        let title = session(cx).titles().pick(&p.title_romaji, p.title_english.as_deref(), p.title_native.as_deref()).to_string();
        let place = place(id, cx).unwrap_or_else(|| {
            div().flex_none().text_size(px(10.5)).italic().text_color(c(TEXT_MUTED)).child("Not in list")
        });
        Some(
            div()
                .id(("prequel", a.entry.id as u64))
                .role(gpui::Role::Link)
                .flex()
                .flex_none()
                .items_center()
                .gap(px(6.))
                .h(px(20.))
                .min_w_0()
                .text_size(px(11.5))
                .text_color(c(TEXT_SECONDARY))
                .hover(|s| s.text_color(c(TEXT_PRIMARY)))
                .child(icon("corner-left-up").size(px(12.)).text_color(c(TEXT_MUTED)))
                .child(div().min_w_0().truncate().child(format!("Sequel to {title}")))
                .child(place)
                .on_click(move |event, _, cx| {
                    cx.stop_propagation();
                    nav::open_anime(id, event.modifiers().secondary(cx), cx)
                }),
        )
    }

    /// Takes the room that is left, in whole lines.
    fn synopsis(&self, a: &SeasonalAnime, on_list: bool) -> Div {
        let text = plain_text(&a.entry.synopsis);
        let lines: Vec<&str> = text.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
        let sequel = a.metadata.prequels.as_ref().is_some_and(|p| !p.is_empty());
        let text = if lines.is_empty() { "No synopsis available.".to_string() } else { lines.join(" ") };
        div()
            .flex_1()
            .min_h_0()
            .overflow_hidden()
            .text_size(px(12.))
            .line_height(px(17.))
            .text_color(c(TEXT_SECONDARY))
            .line_clamp(if sequel { 8 } else { 9 + on_list as usize }).text_ellipsis()
            .child(text)
    }

    /// Genres and tags; a click shows only anime with it, another one hides them.
    fn tag_rows(&self, a: &SeasonalAnime, cx: &mut Context<Self>) -> Div {
        let genres = a.entry.genres.len();
        let names = a.entry.genres.iter().map(String::as_str).chain(relevant_tags(a));
        let mut rows = div().flex().flex_none().flex_wrap().gap(px(4.)).max_h(px(44.)).overflow_hidden();
        for (i, name) in names.enumerate().take(24) {
            let (bg, text): (Hsla, Hsla) = match self.tags.of(name) {
                Some(true) => (ca(EMERALD_500, 0.2), c(EMERALD_400)),
                Some(false) => (ca(ROSE_500, 0.2), c(ROSE_400)),
                None if i < genres => (ca(ACCENT, 0.15), c(ACCENT)),
                None => (c(BG_TERTIARY), c(TEXT_SECONDARY)),
            };
            let label = SharedString::from(name.to_string());
            let word = div()
                .id(("tag", (a.entry.id as u64) << 6 | i as u64))
                .flex_none()
                .h(px(20.))
                .flex()
                .items_center()
                .px(px(7.))
                .rounded(px(5.))
                .bg(bg)
                .text_color(text)
                .text_size(px(10.5))
                .child(label.clone());
            // Search has nothing to filter
            rows = rows.child(if self.triage {
                word.tooltip(tip("Show only, hide, off"))
                    .hover(|s| s.opacity(0.8))
                    .on_click(cx.listener(move |_, _, _, cx| {
                        cx.stop_propagation();
                        cx.emit(FieldEvent::Tag(label.to_string()))
                    }))
            } else {
                word
            });
        }
        rows
    }

    /// `tight`: the last one is only its icon.
    fn buttons(&self, a: &SeasonalAnime, on_list: bool, tight: bool, cx: &mut Context<Self>) -> Div {
        let id = a.entry.id;
        let key = id as u64;
        let aside = self.aside.contains(&id);
        let add = |status: Status, name, label: &'static str, strong| {
            small((label, key), name, label, strong).on_click(cx.listener(move |_, _, _, cx| {
                cx.stop_propagation();
                list::add_many(vec![id], status, cx);
            }))
        };
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(6.))
            .pt(px(2.))
            .on_mouse_down(MouseButton::Left, |_, _, _| {})
            .when(!on_list, |el| {
                el.child(add(Status::Current, "plus", "Watching", true)).child(add(Status::Planning, "clock", "Plan", false))
            })
            .child(div().flex_1())
            .children(a.entry.trailer_url.clone().filter(|u| u.starts_with("https://")).map(|url| {
                small(("trailer", key), "play", "Trailer", false).on_click(move |_, _, cx| {
                    cx.stop_propagation();
                    open_link(&url, cx)
                })
            }))
            .when(!on_list && self.triage, |el| {
                let (name, label) = if aside { ("eye", "Bring back") } else { ("eye-off", "Not interested") };
                el.child(small(("aside", key), name, if tight { "" } else { label }, false).aria_label(label).tooltip(tip(label)).on_click(cx.listener(move |_, _, _, cx| {
                    cx.stop_propagation();
                    cx.emit(FieldEvent::NotInterested(vec![id], !aside))
                })))
            })
    }
}

fn rating(score: u32) -> Div {
    on_cover(10.)
        .gap(px(3.))
        .text_color(c(AMBER_400))
        .child(icon("star").size(px(9.)).text_color(c(AMBER_400)))
        .child(format!("{score}%"))
}
