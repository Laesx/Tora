//! What the bars over the lists are made of.

use gpui::{div, prelude::*, App, Entity, FontWeight, SharedString, Styled, Window};
use gpui_component::input::{Input, InputState};
use gpui_component::Sizable as _;

use super::glide::Glide;
use super::theme::*;
use super::widgets::{icon, tip};
use crate::ui::scale::px;

/// Lets any element open a popover.
#[derive(IntoElement)]
pub struct Trigger(pub gpui::Stateful<gpui::Div>, pub bool);

impl gpui_component::Selectable for Trigger {
    fn selected(mut self, selected: bool) -> Self {
        self.1 = selected;
        self
    }

    fn is_selected(&self) -> bool {
        self.1
    }
}

impl RenderOnce for Trigger {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        let open = self.1;
        self.0.aria_expanded(open).when(open, |el| el.border_color(c(ACCENT)))
    }
}

/// One choice of a row of them, the one numbered `key`; the row holds the highlight (`Glide::back`).
pub fn segment(id: impl Into<gpui::ElementId>, glide: &Glide, key: usize, on: bool) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .relative()
        .flex()
        .items_center()
        .gap(px(6.))
        .h(px(26.))
        .px(px(10.))
        .rounded(px(9.))
        .text_size(px(12.))
        .font_weight(FontWeight::SEMIBOLD)
        .cursor_pointer()
        .text_color(glide.ink(key, on, c(TEXT_SECONDARY), c(ON_ACCENT)))
        .when(!on, |el| el.hover(|s| s.text_color(c(TEXT_PRIMARY)).bg(ca(BG_TERTIARY, 0.6))))
        .child(glide.spot(key))
}

/// A search field as tall as the buttons beside it.
pub fn search_field(text: &Entity<InputState>, label: &'static str) -> Input {
    let field = Input::new(text)
        .aria_label(label)
        .prefix(icon("search").size(px(14.)).text_color(c(TEXT_MUTED)))
        .cleanable(true)
        .small();
    // The kit's own `h` is for fields of several lines and does nothing here
    Styled::h(field, px(32.)).px(px(10.)).rounded(px(9.)).bg(c(BG_SECONDARY)).border_color(c(BORDER_SUBTLE))
}

pub fn badge(n: usize, on: bool) -> gpui::Div {
    div()
        .flex_none()
        .px(px(6.))
        .rounded(px(8.))
        .text_size(px(10.))
        .line_height(px(16.))
        .map(|el| if on { el.bg(ca(0x000000, 0.25)) } else { el.bg(c(BG_TERTIARY)).text_color(c(TEXT_MUTED)) })
        .child(n.to_string())
}

pub fn small_button(id: &'static str, name: &'static str, label: impl Into<SharedString>, on: bool) -> gpui::Stateful<gpui::Div> {
    let label = label.into();
    div()
        .id(id)
        .role(gpui::Role::Button)
        .aria_label(label.clone())
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(32.))
        .rounded(px(9.))
        .border_1()
        .border_color(if on { c(ACCENT) } else { c(BORDER_SUBTLE) })
        .bg(if on { c(ACCENT) } else { c(BG_SECONDARY) })
        .text_color(if on { c(ON_ACCENT) } else { c(TEXT_SECONDARY) })
        .cursor_pointer()
        .when(!on, |el| el.hover(|s| s.text_color(c(TEXT_PRIMARY)).border_color(ca(ACCENT, 0.5))))
        .tooltip(tip(label))
        .child(icon(name).size(px(14.)))
}

/// What a button of a bar opens, in the colors of the menus.
pub fn panel(width: f32) -> gpui::Div {
    div()
        .w(px(width))
        .flex()
        .flex_col()
        .rounded(px(12.))
        .bg(c(BG_SECONDARY))
        .border_1()
        .border_color(c(BORDER_SUBTLE))
        .shadow_xl()
        .text_size(px(12.))
}
