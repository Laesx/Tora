//! The table's header: sort by a click, drag to reorder, drag an edge to resize, right-click to choose.

use gpui::{div, prelude::*, Context, DragMoveEvent, FontWeight, MouseButton, Pixels, Point, SharedString, Window};
use gpui_component::menu::PopupMenuItem;

use super::list_view::{refresh, ListView};
use crate::model::columns::Column;
use crate::model::rows::PAD;
use crate::model::sort::SortDir;
use crate::store::{self, prefs};
use crate::ui::popup;
use crate::ui::scale::{dp, px};
use crate::ui::theme::*;
use crate::ui::widgets::icon;

const HEIGHT: f32 = 34.;

struct DragColumn(Column);

/// The edge right of the n-th shown column.
struct DragEdge(usize);

struct Dragged {
    label: SharedString,
    grabbed: Point<Pixels>,
}

impl Render for Dragged {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().pl(self.grabbed.x - px(10.)).pt(self.grabbed.y - px(10.)).child(
            div()
                .px(px(10.))
                .py(px(5.))
                .rounded(px(8.))
                .bg(c(BG_ELEVATED))
                .border_1()
                .border_color(c(ACCENT))
                .shadow_lg()
                .text_size(px(12.))
                .text_color(c(TEXT_PRIMARY))
                .font_weight(FontWeight::SEMIBOLD)
                .child(self.label.clone()),
        )
    }
}

struct Nothing;

impl Render for Nothing {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}

fn resize(event: &DragMoveEvent<DragEdge>, cx: &mut gpui::App) {
    let DragEdge(edge) = *event.drag(cx);
    let left = event.bounds.left() + px(PAD);
    let total = dp(event.bounds.size.width) - PAD * 2.;
    let pointer = dp(event.event.position.x - left);
    prefs::edit(cx, |p| {
        let Some((column, widens)) = p.columns.resized_at(edge) else { return };
        let mut x = 0.;
        for (c, width) in p.columns.layout(total) {
            if c == column {
                // The side away from the title stays where it is
                let to = if widens { pointer - x } else { x + width - pointer };
                p.columns.resize(column, to, total);
                return;
            }
            x += width;
        }
    });
}

fn choose(at: Point<Pixels>, window: &mut Window, cx: &mut gpui::App) {
    popup::open(at, window, cx, |mut menu, _, cx| {
        menu = menu.label("Columns");
        let columns = &store::prefs(cx).columns;
        for column in columns.ordered() {
            let shown = columns.is_shown(column);
            menu = menu.item(
                PopupMenuItem::new(column.label())
                    .checked(shown)
                    .disabled(column == Column::Title)
                    .on_click(move |_, _, cx| prefs::edit(cx, |p| p.columns.set_shown(column, !shown))),
            );
        }
        menu.separator().item(
            PopupMenuItem::new("Reset Table").on_click(|_, _, cx| prefs::edit(cx, |p| p.columns.reset())),
        )
    });
}

pub fn header(columns: &[(Column, f32)], cx: &mut Context<ListView>) -> impl IntoElement {
    let sort = store::prefs(cx).sort;
    let count = columns.len();
    let mut row = div()
        .id("table-header")
        .role(gpui::Role::Row)
        .relative()
        .flex()
        .flex_none()
        .h(px(HEIGHT))
        .px(px(PAD))
        .border_b_1()
        .border_color(c(BORDER_SUBTLE))
        .on_drag_move(|event: &DragMoveEvent<DragEdge>, _, cx| resize(event, cx))
        .on_mouse_down(MouseButton::Right, |event, window, cx| choose(event.position, window, cx));
    let mut x = PAD;
    let mut edges = Vec::new();
    for (i, &(column, width)) in columns.iter().enumerate() {
        let sorted = sort.key == column.sort();
        let arrow = if sort.dir == SortDir::Asc { "chevron-up" } else { "chevron-down" };
        row = row.child(
            div()
                .id(("column", i))
                .role(gpui::Role::ColumnHeader)
                .aria_label(column.label())
                .flex_none()
                .w(px(width))
                .h_full()
                .px(px(10.))
                .flex()
                .items_center()
                .gap(px(4.))
                .text_size(px(11.))
                .font_weight(FontWeight::BOLD)
                .text_color(if sorted { c(ACCENT) } else { c(TEXT_MUTED) })
                .border_x_2()
                .border_color(gpui::transparent_black())
                .cursor_pointer()
                .hover(|s| s.text_color(c(TEXT_PRIMARY)))
                .on_click(cx.listener(move |_, _, _, cx| {
                    cx.stop_propagation();
                    prefs::edit(cx, |p| p.sort.pick(column.sort()));
                    refresh(cx);
                }))
                .on_drag(DragColumn(column), move |_, grabbed, _, cx| {
                    cx.new(|_| Dragged { label: column.label().into(), grabbed })
                })
                .drag_over::<DragColumn>(|s, _, _, _| s.bg(ca(ACCENT, 0.12)).border_color(c(ACCENT)))
                .on_drop(move |dragged: &DragColumn, _, cx| {
                    let moved = dragged.0;
                    prefs::edit(cx, |p| {
                        // Dropped on a column further right it goes after it, else in front
                        let from = p.columns.visible().iter().position(|c| *c == moved);
                        let to = if from.is_some_and(|from| from < i) { i + 1 } else { i };
                        p.columns.move_to(moved, to);
                    });
                })
                .child(div().truncate().child(column.label()))
                .when(sorted, |el| el.child(icon(arrow).size(px(12.)))),
        );
        x += width;
        if i + 1 < count {
            edges.push(
                div()
                    .id(("edge", i))
                    .absolute()
                    .top_0()
                    .left(px(x - 4.))
                    .w(px(8.))
                    .h_full()
                    .flex()
                    .justify_center()
                    .cursor_col_resize()
                    .occlude()
                    .hover(|s| s.bg(ca(ACCENT, 0.35)))
                    .on_drag(DragEdge(i), |_, _, _, cx| cx.new(|_| Nothing))
                    .on_click(move |event, _, cx| {
                        cx.stop_propagation();
                        if event.click_count() == 2 {
                            prefs::edit(cx, |p| {
                                if let Some((column, _)) = p.columns.resized_at(i) {
                                    p.columns.reset_width(column);
                                }
                            });
                        }
                    })
                    .child(div().w(px(1.)).h(px(HEIGHT * 0.5)).mt(px(HEIGHT * 0.25)).bg(c(BORDER_SUBTLE))),
            );
        }
    }
    row.children(edges)
}
