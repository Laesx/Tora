//! Dragging anime: the list dims and a board of statuses and custom lists takes the drop.

use std::time::Duration;

use gpui::{div, ease_out_quint, prelude::*, Animation, AnimationExt as _, Context, Entity, FontWeight, Hsla, Pixels, Point, Window};
use tora_core::trackers::TrackerFeature;

use super::list_view::ListView;
use crate::features::anime_menu::status_icon;
use crate::model::status::Status;
use crate::model::watchlist::Scope;
use crate::store::{self, list, session};
use crate::ui::covers::{optimized_cover_url, paint_cover, CoverCache};
use crate::ui::scale::px;
use crate::ui::theme::*;
use crate::ui::widgets::icon;

/// How long a card is held before the board comes up.
pub const HOLD: Duration = Duration::from_millis(250);
/// How long the board is there before it takes a drop.
pub const SEEN: Duration = Duration::from_millis(200);

/// What is dragged; the list knows which anime.
pub struct DragAnime;

/// What follows the pointer: up to three covers and how many there are.
pub struct Ghost {
    ids: Vec<i64>,
    /// Where on the card it was grabbed: GPUI keeps that point under the pointer
    grabbed: Point<Pixels>,
    covers: Entity<CoverCache>,
}

impl Ghost {
    pub fn new(ids: Vec<i64>, grabbed: Point<Pixels>, covers: Entity<CoverCache>) -> Self {
        Self { ids, grabbed, covers }
    }
}

impl Render for Ghost {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let shown = self.ids.len().min(3);
        let mut pile = div().relative().w(px(56. + 14. * shown as f32)).h(px(92.));
        // The first one on top
        for (i, id) in self.ids.iter().take(3).enumerate().rev() {
            let Some(url) = store::list(cx).get(*id).map(|a| optimized_cover_url(&a.cover_image, false)) else { continue };
            let cover = self.covers.update(cx, |covers, cx| covers.cover(&url, window, cx));
            pile = pile.child(
                div()
                    .absolute()
                    .left(px(14. * i as f32))
                    .top(px(8. - 3. * i as f32))
                    .w(px(56.))
                    .h(px(80.))
                    .rounded(px(8.))
                    .bg(c(BG_TERTIARY))
                    .shadow_lg()
                    .children(cover.image.map(|image| {
                        gpui::canvas(|_, _, _| (), move |b, _, window, _| {
                            paint_cover(b, &image, gpui::Corners::all(px(8.)), 1., window)
                        })
                        .size_full()
                    })),
            );
        }
        if self.ids.len() > 1 {
            pile = pile.child(
                div()
                    .absolute()
                    .top_0()
                    .left(px(44. + 14. * (shown as f32 - 1.)))
                    .h(px(22.))
                    .px(px(7.))
                    .flex()
                    .items_center()
                    .rounded(px(11.))
                    .bg(c(ACCENT))
                    .text_color(c(ON_ACCENT))
                    .text_size(px(12.))
                    .font_weight(FontWeight::BOLD)
                    .child(self.ids.len().to_string()),
            );
        }
        div().pl(self.grabbed.x + px(14.)).pt(self.grabbed.y + px(14.)).child(pile)
    }
}

/// Where a drop goes.
#[derive(Clone)]
enum Target {
    Status(Status),
    List(String),
    Unlist(String),
}

fn drop_on(target: &Target, ids: Vec<i64>, cx: &mut Context<ListView>) {
    match target {
        Target::Status(status) => {
            let l = store::list(cx);
            let moved = ids.into_iter().filter(|id| l.get(*id).is_some_and(|a| a.user_status != status.id())).collect();
            list::set_status(moved, status.id(), cx);
        }
        Target::List(name) => list::toggle_list(&ids, name, true, cx),
        Target::Unlist(name) => list::toggle_list(&ids, name, false, cx),
    }
}

fn tile(id: String, target: Target, color: Hsla, on: bool, armed: bool, cx: &mut Context<ListView>) -> gpui::Stateful<gpui::Div> {
    div()
        .id(gpui::ElementId::Name(id.into()))
        .w(px(168.))
        .rounded(px(14.))
        .border_2()
        .border_color(c(BORDER_SUBTLE))
        .map(|el| {
            if !on {
                return el.border_dashed().opacity(0.5);
            }
            el.bg(ca(BG_TERTIARY, 0.5))
                .drag_over::<DragAnime>(move |s, _, _, _| if armed { s.border_color(color).bg(color.opacity(0.2)) } else { s })
                .on_drop(cx.listener(move |this, _: &DragAnime, _, cx| {
                    if let Some(drag) = this.dragging.take().filter(|d| d.armed()) {
                        drop_on(&target, drag.ids, cx);
                    }
                    cx.notify();
                }))
        })
}

pub fn board(ids: Vec<i64>, armed: bool, cx: &mut Context<ListView>) -> impl IntoElement {
    let l = store::list(cx);
    let count = ids.len();
    let mut on_status = [0usize; Status::ALL.len()];
    for a in l.all() {
        if let Some(i) = Status::ALL.iter().position(|s| s.id() == a.user_status) {
            on_status[i] += 1;
        }
    }
    let shared = {
        let mut statuses = ids.iter().filter_map(|id| l.get(*id)).map(|a| a.user_status.clone());
        let first = statuses.next().unwrap_or_default();
        statuses.all(|s| s == first).then_some(first)
    };
    let names = if session(cx).supports(TrackerFeature::CustomLists) { l.list_names.clone() } else { Vec::new() };
    let inside = |name: &String| ids.iter().filter(|id| l.membership(**id).lists.contains(name)).count();
    let lists: Vec<(String, usize, usize)> =
        names.iter().map(|n| (n.clone(), inside(n), l.list_counts.get(n).copied().unwrap_or(0))).collect();
    let viewing = match &l.view.scope {
        Scope::Custom(name) if l.view.search.is_empty() => Some((name.clone(), inside(name))),
        _ => None,
    };

    let small = |text: String| div().truncate().text_size(px(11.)).text_color(c(TEXT_MUTED)).child(text);
    let mut statuses = div().flex().flex_wrap().gap(px(12.)).w(px(168. * 3. + 24.));
    for (i, status) in Status::ALL.into_iter().enumerate() {
        let current = shared.as_deref() == Some(status.id());
        let color = status_badge(status.id()).0;
        statuses = statuses.child(
            tile(format!("drop-{}", status.id()), Target::Status(status), color, !current, armed, cx)
                .h(px(104.))
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(5.))
                .child(icon(status_icon(status)).size(px(22.)).text_color(color))
                .child(div().text_size(px(13.)).font_weight(FontWeight::BOLD).child(status.label()))
                .child(small(if current { "They are here".into() } else { format!("{} anime", on_status[i]) })),
        );
    }
    let list_tile = |el: gpui::Stateful<gpui::Div>, name: String, note: String| {
        el.h(px(48.))
            .px(px(12.))
            .flex()
            .flex_col()
            .justify_center()
            .child(div().truncate().text_size(px(12.)).font_weight(FontWeight::BOLD).child(name))
            .child(small(note))
    };
    let mut tiles = Vec::new();
    if let Some((name, inside)) = viewing {
        let el = tile("unlist".into(), Target::Unlist(name.clone()), c(ROSE_400), inside > 0, armed, cx);
        tiles.push(list_tile(el, "Remove from list".into(), name));
    }
    for (name, inside, total) in lists {
        let el = tile(format!("list-{name}"), Target::List(name.clone()), c(ACCENT), inside < count, armed, cx);
        let note = if inside == count { "In this list".to_string() } else { format!("{total} anime") };
        tiles.push(list_tile(el, name, note));
    }
    let title = |text: String| {
        div().text_size(px(12.)).font_weight(FontWeight::SEMIBOLD).text_color(c(TEXT_SECONDARY)).child(text)
    };
    div()
        .absolute()
        .inset_0()
        .occlude()
        .flex()
        .items_center()
        .justify_center()
        .p(px(16.))
        .bg(ca(BG_PRIMARY, 0.65))
        .child(
            div()
                .max_h_full()
                .flex()
                .flex_col()
                .gap(px(12.))
                .p(px(16.))
                .rounded(px(22.))
                .bg(c(BG_SECONDARY))
                .border_1()
                .border_color(c(BORDER_SUBTLE))
                .shadow_xl()
                .child(title(format!("Move {} to…", if count == 1 { "1 anime".into() } else { format!("{count} anime") })))
                .child(statuses)
                .when(!tiles.is_empty(), |el| {
                    el.child(title("Custom lists".into()).pt(px(4.))).child(
                        div()
                            .id("drop-lists")
                            .min_h_0()
                            .w(px(168. * 3. + 24.))
                            .flex()
                            .flex_wrap()
                            .gap(px(12.))
                            .overflow_y_scroll()
                            .children(tiles),
                    )
                })
                .child(div().text_center().text_size(px(11.)).text_color(c(TEXT_MUTED)).child("Esc to cancel")),
        )
        .with_animation("board", Animation::new(Duration::from_millis(140)).with_easing(ease_out_quint()), |el, t| {
            el.opacity(t)
        })
}
