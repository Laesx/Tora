//! A small card for an anime that a page points to (relations, recommendations): its place in the list, or
//! a quick add when it isn't on it. A click opens it the way the user chose, with Cmd / Ctrl the other way.

use gpui::{div, img, prelude::*, App, Div, FontWeight, ObjectFit, SharedString, Stateful};
use tora_core::trackers::MediaRelation;

use crate::model::anime::enum_label;
use crate::model::status::{status_label, Status};
use crate::store::{self, list, nav, session};
use crate::ui::covers::optimized_cover_url;
use crate::ui::scale::px;
use crate::ui::theme::*;
use crate::ui::widgets::{icon, tag, tip};

pub const HEIGHT: f32 = 84.;
/// The narrowest a card gets in a grid, and the gap between them
pub const MIN_WIDTH: f32 = 230.;
pub const GAP: f32 = 8.;

pub fn title_of(m: &MediaRelation, cx: &App) -> String {
    let titles = session(cx).titles();
    match store::list(cx).get(m.id) {
        Some(a) => titles.title(a).to_string(),
        None => titles.pick(&m.title_romaji, m.title_english.as_deref(), m.title_native.as_deref()).to_string(),
    }
}

/// `label`: how it is related ("Sequel", "Recommended by 42").
pub fn media_card(m: &MediaRelation, label: impl Into<SharedString>, cx: &App) -> Stateful<Div> {
    let id = m.id;
    let title = title_of(m, cx);
    let entry = store::list(cx).get(id);
    let mut facts: Vec<String> = m.format.as_deref().map(enum_label).into_iter().collect();
    facts.extend(m.year.map(|y| y.to_string()));
    facts.extend(m.episodes.filter(|n| *n > 1).map(|n| format!("{n} eps")));
    let cover = entry.map(|e| e.cover_image.clone()).or_else(|| m.cover_image.clone()).unwrap_or_default();
    let place = match entry {
        Some(e) => {
            let (badge, text) = status_badge(&e.user_status);
            let progress = (e.user_progress > 0 && e.user_status != Status::Completed.id())
                .then(|| format!(" {}/{}", e.user_progress, e.episodes.map_or("?".into(), |n| n.to_string())));
            tag(format!("{}{}", status_label(&e.user_status), progress.unwrap_or_default()), text).bg(badge)
        }
        None => div().flex_none().italic().child("Not in list"),
    };
    let on_disk = entry.is_some_and(|e| e.local_episode_count > 0);
    div()
        .id(("media", id as u64))
        .group("media")
        .role(gpui::Role::Button)
        .aria_label(title.clone())
        .relative()
        .flex()
        .gap(px(10.))
        .h(px(HEIGHT))
        .p(px(7.))
        .rounded(px(11.))
        .border_1()
        .border_color(c(BORDER_SUBTLE))
        .bg(ca(BG_PRIMARY, 0.55))
        .cursor_pointer()
        .hover(|s| s.border_color(ca(ACCENT, 0.6)).opacity(1.))
        .when(entry.is_none(), |el| el.opacity(0.78))
        .tooltip(tip(title.clone()))
        .child(div().w(px(48.)).h_full().flex_none().rounded(px(6.)).bg(c(BG_ELEVATED)).when(!cover.is_empty(), |el| {
            let url = SharedString::from(optimized_cover_url(&cover, false));
            el.child(img(url).size_full().rounded(px(6.)).object_fit(ObjectFit::Cover))
        }))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .child(
                    div()
                        .text_size(px(10.5))
                        .line_height(px(14.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(c(ACCENT))
                        .truncate()
                        .child(label.into()),
                )
                .child(div().text_size(px(12.)).line_height(px(16.)).font_weight(FontWeight::MEDIUM).line_clamp(2).text_ellipsis().child(title))
                .child(
                    div()
                        .mt_auto()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .text_size(px(10.5))
                        .text_color(c(TEXT_MUTED))
                        .child(place)
                        .when(on_disk, |el| el.child(icon("hard-drive").size(px(11.)).text_color(c(EMERALD_400))))
                        .child(div().min_w_0().truncate().child(facts.join(" · "))),
                ),
        )
        .when(entry.is_none(), |el| {
            el.child(
                div()
                    .id(("add", id as u64))
                    .role(gpui::Role::Button)
                    .aria_label("Add to Plan to Watch")
                    .absolute()
                    .top(px(5.))
                    .right(px(5.))
                    .p(px(4.))
                    .rounded(px(6.))
                    .bg(c(BG_TERTIARY))
                    .text_color(c(TEXT_SECONDARY))
                    .invisible()
                    .group_hover("media", |s| s.visible())
                    .hover(|s| s.bg(c(ACCENT)).text_color(c(ON_ACCENT)))
                    .tooltip(tip("Add to Plan to Watch"))
                    .child(icon("plus").size(px(13.)))
                    .on_click(move |_, _, cx| {
                        cx.stop_propagation();
                        list::add(id, Status::Planning, cx)
                    }),
            )
        })
        .on_click(move |event, _, cx| nav::open_anime(id, event.modifiers().secondary(cx), cx))
}
