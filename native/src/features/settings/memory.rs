//! What takes Tora's memory: a box for each part, as large as it is, and the same as a list.

use gpui::{div, prelude::*, relative, App, Context, Div, FontWeight, SharedString};
use gpui_component::tooltip::Tooltip;

use super::{button, Row, Settings};
use crate::app::{alloc, monitor};
use crate::model::format::bytes;
use crate::model::memory::{parts, Measured, Part};
use crate::model::treemap::{self, Tile};
use crate::store;
use crate::ui::covers;
use crate::ui::scale::px;
use crate::ui::theme::*;

const MAP_W: f32 = 500.;
const MAP_H: f32 = 224.;

/// What only the engine's side or the system can tell. Not on the UI thread.
pub(super) fn measure() -> Measured {
    let map = tora_core::system::memory_map().unwrap_or_default();
    Measured {
        total: tora_core::system::memory_used().unwrap_or(0),
        // SAFETY: only reads a counter
        database: unsafe { rusqlite::ffi::sqlite3_memory_used() }.max(0) as u64,
        graphics: map.graphics,
        libraries: map.libraries,
        threads: map.threads,
        ..Measured::default()
    }
}

/// And what the interface holds.
pub(super) fn finish(m: &mut Measured, cx: &App) {
    m.own = alloc::live() as u64;
    m.covers = covers::shared(cx).read(cx).bytes() as u64;
    m.list = store::list(cx).cost() as u64;
}

fn fill(part: &Part) -> gpui::Hsla {
    if part.own { ca(ACCENT, 0.3) } else { ca(TEXT_MUTED, 0.22) }
}

fn edge(part: &Part) -> gpui::Hsla {
    if part.own { ca(ACCENT, 0.75) } else { ca(TEXT_MUTED, 0.5) }
}

fn share(part: &Part, total: u64) -> String {
    format!("{:.0}%", part.bytes as f64 * 100. / total.max(1) as f64)
}

fn tile(part: &Part, t: &Tile) -> impl IntoElement {
    let (w, h) = (t.w * MAP_W, t.h * MAP_H);
    let text = SharedString::from(format!("{}: {}. {}", part.label, bytes(part.bytes), part.info));
    div().absolute().left(relative(t.x)).top(relative(t.y)).w(relative(t.w)).h(relative(t.h)).p(px(1.)).child(
        div()
            .id(part.label)
            .aria_label(text.clone())
            .size_full()
            .overflow_hidden()
            .rounded(px(4.))
            .border_1()
            .border_color(edge(part))
            .bg(fill(part))
            .hover(|s| s.border_color(c(TEXT_PRIMARY)))
            .tooltip(move |window, cx| Tooltip::new(text.clone()).build(window, cx))
            .when(w > 64. && h > 26., |el| {
                el.px(px(7.))
                    .py(px(5.))
                    .child(div().truncate().text_size(px(12.5)).font_weight(FontWeight::SEMIBOLD).child(part.label))
                    .when(h > 46., |el| {
                        el.child(div().truncate().text_size(px(12.)).text_color(c(TEXT_SECONDARY)).child(bytes(part.bytes)))
                    })
            }),
    )
}

fn line(part: &Part, total: u64) -> Div {
    div()
        .flex()
        .items_center()
        .gap(px(8.))
        .h(px(26.))
        .text_size(px(13.))
        .child(div().flex_none().size(px(10.)).rounded(px(3.)).border_1().border_color(edge(part)).bg(fill(part)))
        .child(div().flex_1().min_w_0().truncate().child(part.label))
        .child(div().font_weight(FontWeight::SEMIBOLD).child(bytes(part.bytes)))
        .child(div().w(px(36.)).text_right().text_color(c(TEXT_MUTED)).child(share(part, total)))
}

impl Settings {
    pub(super) fn memory(&self, cx: &mut Context<Self>) -> Row {
        let buttons = div()
            .flex()
            .gap(px(8.))
            .child(button("memory", "refresh-cw", "Refresh").on_click(cx.listener(|this, _, _, cx| this.refresh_facts(cx))))
            .child(button("monitor", "chart-line", "Live graph").on_click(|_, _, cx| monitor::show(cx)));
        let Some(m) = self.facts.memory.filter(|m| m.total > 0) else { return Row::wide("Memory", buttons) };
        let all = parts(&m);
        let sum: u64 = all.iter().map(|p| p.bytes).sum();
        let values: Vec<u64> = all.iter().map(|p| p.bytes).collect();
        let tiles = treemap::layout(&values, MAP_W / MAP_H);
        let map = div()
            .relative()
            .flex_1()
            .min_w(px(260.))
            .h(px(MAP_H))
            .children(all.iter().zip(&tiles).map(|(part, t)| tile(part, t)));
        let list = div().flex_none().w(px(264.)).flex().flex_col().children(all.iter().map(|p| line(p, sum)));
        Row::wide(
            "Memory",
            div().flex().flex_col().gap(px(12.)).child(div().flex().flex_wrap().gap(px(18.)).child(map).child(list)).child(buttons),
        )
        .note(format!("{} in use", bytes(m.total)))
    }
}
