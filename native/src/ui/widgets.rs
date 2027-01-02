//! Small pieces used by several screens.

use std::sync::{Arc, LazyLock};

use gpui::{
    div, img, prelude::*, AnyView, App, Div, ElementId, FontWeight, Hsla, Image, ImageFormat, Pixels, SharedString, Stateful, Window,
};
use gpui_component::tooltip::Tooltip;
use gpui_component::Icon;

use super::glide::Glide;
use super::theme::*;
use crate::ui::scale::px;

/// A Lucide icon by its file name ("folder-open").
pub fn icon(name: &'static str) -> Icon {
    Icon::default().path(format!("icons/{name}.svg"))
}

static MARK: LazyLock<Arc<Image>> = LazyLock::new(|| {
    let svg = include_str!("../../../src/assets/tora-mark.svg");
    // It is drawn at its own size and then scaled: at 512 it would take 8 MB for a small logo
    let svg = svg.replacen("<svg ", r#"<svg width="96" height="96" "#, 1);
    Arc::new(Image::from_bytes(ImageFormat::Svg, svg.into_bytes()))
});

/// Tora's mark in its own colors.
pub fn mark(size: Pixels) -> gpui::Img {
    img(MARK.clone()).size(size).flex_none()
}

/// A rounded square button with an icon, as in the sidebar.
pub fn icon_box(id: impl Into<ElementId>, name: &'static str, active: bool) -> Stateful<Div> {
    div()
        .id(id)
        .flex()
        .items_center()
        .justify_center()
        .size(px(30.))
        .rounded(px(9.))
        .border_1()
        .border_color(if active { c(ACCENT) } else { c(BORDER_SUBTLE) })
        .bg(c(BG_PRIMARY))
        .text_color(if active { c(ACCENT) } else { c(TEXT_SECONDARY) })
        .cursor_pointer()
        .hover(|s| s.text_color(c(TEXT_PRIMARY)).border_color(ca(ACCENT, 0.5)))
        .child(icon(name).size(px(15.)))
}

/// Keys, as on a keyboard hint.
pub fn keys(text: impl Into<SharedString>) -> Div {
    div()
        .flex_none()
        .px(px(6.))
        .py(px(1.))
        .rounded(px(5.))
        .bg(c(BG_TERTIARY))
        .text_color(c(TEXT_SECONDARY))
        .text_size(px(11.))
        .child(text.into())
}

/// A small label with a tinted background.
pub fn tag(text: impl Into<SharedString>, color: Hsla) -> Div {
    div()
        .flex_none()
        .px(px(6.))
        .py(px(1.))
        .rounded(px(5.))
        .bg(color.opacity(0.15))
        .text_color(color)
        .text_size(px(11.))
        .child(text.into())
}

/// A round chip that can be on or off.
pub fn chip(id: impl Into<ElementId>, text: impl Into<SharedString>, on: bool) -> Stateful<Div> {
    div()
        .id(id)
        .flex()
        .flex_none()
        .items_center()
        .gap(px(6.))
        .h(px(26.))
        .px(px(10.))
        .rounded(px(8.))
        .border_1()
        .border_color(if on { ca(ACCENT, 0.6) } else { c(BORDER_SUBTLE) })
        .bg(if on { ca(ACCENT, 0.14) } else { c(BG_SECONDARY) })
        .text_size(px(12.))
        .text_color(if on { c(ACCENT) } else { c(TEXT_SECONDARY) })
        .cursor_pointer()
        .hover(|s| s.border_color(ca(ACCENT, 0.5)).text_color(if on { c(ACCENT) } else { c(TEXT_PRIMARY) }))
        .child(text.into())
}

/// A box to tick, with what it does beside it.
pub fn checkbox(id: impl Into<ElementId>, text: impl Into<SharedString>, on: bool) -> Stateful<Div> {
    let text = text.into();
    div()
        .id(id)
        .role(gpui::Role::CheckBox)
        .aria_label(text.clone())
        .aria_selected(on)
        .flex()
        .flex_none()
        .items_center()
        .gap(px(6.))
        .text_size(px(12.))
        .text_color(c(TEXT_MUTED))
        .cursor_pointer()
        .hover(|s| s.text_color(c(TEXT_PRIMARY)))
        .child(
            div()
                .flex()
                .items_center()
                .justify_center()
                .size(px(14.))
                .rounded(px(4.))
                .border_1()
                .border_color(if on { c(ACCENT) } else { c(TEXT_MUTED) })
                .when(on, |el| el.bg(c(ACCENT)).child(icon("check").size(px(10.)).text_color(c(ON_ACCENT)))),
        )
        .child(text)
}

/// A heading over a group of rows.
pub fn heading(text: impl Into<SharedString>) -> Div {
    div()
        .text_size(px(11.))
        .font_weight(gpui::FontWeight::BOLD)
        .text_color(c(TEXT_MUTED))
        .child(text.into())
}

/// A page with nothing in it: an icon, a line and a hint.
pub fn empty(name: &'static str, title: impl Into<SharedString>, hint: impl Into<SharedString>) -> Div {
    div()
        .size_full()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(px(8.))
        .p(px(32.))
        .child(icon(name).size(px(34.)).text_color(c(TEXT_MUTED)))
        .child(div().text_size(px(15.)).font_weight(gpui::FontWeight::SEMIBOLD).child(title.into()))
        .child(div().max_w(px(420.)).text_center().text_size(px(13.)).text_color(c(TEXT_SECONDARY)).child(hint.into()))
}

/// Opens a link in the browser. Never on the UI thread: Windows handles other messages meanwhile, and the window
/// can't be drawn in the middle of a click.
pub fn open_link(url: &str, cx: &mut App) {
    let url = url.to_string();
    let open = |core: Arc<tora_core::app::AppCore>| async move {
        core.blocking(move |_| tora_core::system::open_url(&url)).await
    };
    crate::store::run(cx, open, |opened, cx| {
        if let Err(e) = opened {
            crate::store::toast(cx, crate::store::Tone::Error, e);
        }
    });
}

/// The tooltip of an element: `.tooltip(tip("Close"))`.
pub fn tip(text: impl Into<SharedString>) -> impl Fn(&mut Window, &mut App) -> AnyView + 'static {
    let text = text.into();
    move |window, cx| Tooltip::new(text.clone()).build(window, cx)
}

/// Words that act: "Show all".
pub fn text_button(id: impl Into<ElementId>, text: impl Into<SharedString>) -> Stateful<Div> {
    let text = text.into();
    div()
        .id(id)
        .role(gpui::Role::Button)
        .aria_label(text.clone())
        .flex()
        .flex_none()
        .items_center()
        .gap(px(4.))
        .text_size(px(11.5))
        .font_weight(gpui::FontWeight::SEMIBOLD)
        .text_color(c(ACCENT))
        .cursor_pointer()
        .hover(|s| s.underline())
        .child(text)
}

/// A small button that is only an icon, with its name in a tooltip.
pub fn icon_button(id: impl Into<ElementId>, name: &'static str, label: impl Into<SharedString>) -> Stateful<Div> {
    let label = label.into();
    div()
        .id(id)
        .role(gpui::Role::Button)
        .aria_label(label.clone())
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(26.))
        .rounded(px(7.))
        .text_color(c(TEXT_MUTED))
        .cursor_pointer()
        .hover(|s| s.bg(c(BG_TERTIARY)).text_color(c(TEXT_PRIMARY)))
        .tooltip(tip(label))
        .child(icon(name).size(px(14.)))
}

/// A few choices next to each other, one of them on.
pub fn segmented<T: Clone + PartialEq + 'static>(
    id: &'static str,
    choices: impl IntoIterator<Item = (T, SharedString)>,
    now: &T,
    pick: impl Fn(T, &mut App) + Clone + 'static,
) -> Segmented {
    let choices = choices.into_iter().map(|(value, label)| {
        let (on, pick) = (value == *now, pick.clone());
        let pick: Box<dyn Fn(&mut App)> = Box::new(move |cx| pick(value.clone(), cx));
        (label, on, pick)
    });
    Segmented { id, choices: choices.collect() }
}

#[derive(IntoElement)]
pub struct Segmented {
    id: &'static str,
    choices: Vec<(SharedString, bool, Box<dyn Fn(&mut App)>)>,
}

impl RenderOnce for Segmented {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let id = self.id;
        let glide = window.use_keyed_state(id, cx, |_, _| Glide::default()).read(cx).clone();
        let highlight = glide.back(self.choices.iter().position(|(_, on, _)| *on), c(ACCENT), px(7.));
        let choices = self.choices.into_iter().enumerate().map(|(i, (label, on, pick))| {
            div()
                .id((id, i))
                .relative()
                .role(gpui::Role::RadioButton)
                .aria_label(label.clone())
                .aria_selected(on)
                .px(px(10.))
                .py(px(4.))
                .rounded(px(7.))
                .text_size(px(12.))
                .font_weight(FontWeight::SEMIBOLD)
                .cursor_pointer()
                .text_color(glide.ink(i, on, c(TEXT_SECONDARY), c(ON_ACCENT)))
                .child(glide.spot(i))
                .child(label)
                .when(!on, |el| el.hover(|s| s.text_color(c(TEXT_PRIMARY))).on_click(move |_, _, cx| pick(cx)))
        });
        div()
            .flex()
            .flex_none()
            .gap(px(2.))
            .p(px(3.))
            .rounded(px(10.))
            .bg(c(BG_PRIMARY))
            .border_1()
            .border_color(c(BORDER_SUBTLE))
            .relative()
            .child(highlight)
            .children(choices)
    }
}
