//! Questions: a yes / no, and one line (or a few) of text.

use std::rc::Rc;

use gpui::{div, prelude::*, App, Context, Entity, Focusable as _, SharedString, Subscription, Window};
use gpui_component::button::{Button, ButtonVariant, ButtonVariants as _};
use gpui_component::input::{Input, InputEvent, InputState, Textarea, TextareaState};
use gpui_component::WindowExt as _;

use super::theme::*;
use crate::ui::scale::px;

/// Asks before doing something, with the button that does it.
pub fn ask(
    title: impl Into<SharedString>,
    text: impl Into<SharedString>,
    ok: &'static str,
    danger: bool,
    act: impl Fn(&mut App) + 'static,
    window: &mut Window,
    cx: &mut App,
) {
    let (title, text, act) = (title.into(), text.into(), Rc::new(act));
    window.open_alert_dialog(cx, move |dialog, _, _| {
        let act = act.clone();
        let variant = if danger { ButtonVariant::Danger } else { ButtonVariant::Primary };
        dialog.confirm().title(title.clone()).description(text.clone()).ok_text(ok).ok_variant(variant).on_ok(
            move |_, _, cx| {
                act(cx);
                true
            },
        )
    });
}

/// What a prompt asks for.
pub struct Prompt {
    pub title: SharedString,
    pub hint: SharedString,
    pub placeholder: SharedString,
    pub value: String,
    pub ok: &'static str,
    /// A second button that takes the text differently ("Append")
    pub other: Option<&'static str>,
    pub multi_line: bool,
}

impl Prompt {
    pub fn new(title: impl Into<SharedString>, ok: &'static str) -> Self {
        Self {
            title: title.into(),
            hint: SharedString::default(),
            placeholder: SharedString::default(),
            value: String::new(),
            ok,
            other: None,
            multi_line: false,
        }
    }
}

/// `Err`: why the text isn't accepted; the prompt stays open. The flag: the second button was used.
type Accept = Rc<dyn Fn(&str, bool, &mut App) -> Result<(), String>>;

enum Field {
    Line(Entity<InputState>),
    Text(Entity<TextareaState>),
}

struct PromptView {
    hint: SharedString,
    field: Field,
    ok: &'static str,
    other: Option<&'static str>,
    accept: Accept,
    error: Option<String>,
    _enter: Subscription,
}

impl PromptView {
    fn submit(&mut self, other: bool, window: &mut Window, cx: &mut Context<Self>) {
        let text = match &self.field {
            Field::Line(input) => input.read(cx).value().to_string(),
            Field::Text(input) => input.read(cx).value().to_string(),
        };
        let accept = self.accept.clone();
        match accept(&text, other, cx) {
            Ok(()) => window.close_dialog(cx),
            Err(e) => {
                self.error = Some(e);
                cx.notify();
            }
        }
    }
}

impl Render for PromptView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .when(!self.hint.is_empty(), |el| {
                el.child(div().text_size(px(13.)).text_color(c(TEXT_SECONDARY)).child(self.hint.clone()))
            })
            .child(match &self.field {
                Field::Line(input) => Input::new(input).into_any_element(),
                Field::Text(input) => Textarea::new(input).into_any_element(),
            })
            .when_some(self.error.clone(), |el, e| {
                el.child(div().text_size(px(12.)).text_color(c(ROSE_400)).child(e))
            })
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap(px(8.))
                    .child(Button::new("cancel").label("Cancel").on_click(|_, window, cx| window.close_dialog(cx)))
                    .when_some(self.other, |el, other| {
                        el.child(
                            Button::new("other")
                                .label(other)
                                .on_click(cx.listener(|this, _, window, cx| this.submit(true, window, cx))),
                        )
                    })
                    .child(
                        Button::new("ok")
                            .primary()
                            .label(self.ok)
                            .on_click(cx.listener(|this, _, window, cx| this.submit(false, window, cx))),
                    ),
            )
    }
}

pub fn prompt(
    prompt: Prompt,
    accept: impl Fn(&str, bool, &mut App) -> Result<(), String> + 'static,
    window: &mut Window,
    cx: &mut App,
) {
    let Prompt { title, hint, placeholder, value, ok, other, multi_line } = prompt;
    let accept: Accept = Rc::new(accept);
    // In several lines Enter is a new line; with Cmd / Ctrl it is done
    let entered = move |event: &InputEvent| {
        matches!(event, InputEvent::PressEnter { secondary, .. } if !multi_line || *secondary)
    };
    let (view, focus) = if multi_line {
        let input = cx.new(|cx| TextareaState::new(window, cx).placeholder(placeholder).rows(5).default_value(value));
        let focus = input.focus_handle(cx);
        let view = cx.new(|cx| {
            let enter = cx.subscribe_in(&input, window, move |this: &mut PromptView, _, event, window, cx| {
                if entered(event) {
                    this.submit(false, window, cx);
                }
            });
            PromptView { hint, field: Field::Text(input.clone()), ok, other, accept, error: None, _enter: enter }
        });
        (view, focus)
    } else {
        let input = cx.new(|cx| InputState::new(window, cx).placeholder(placeholder).default_value(value));
        let focus = input.focus_handle(cx);
        let view = cx.new(|cx| {
            let enter = cx.subscribe_in(&input, window, move |this: &mut PromptView, _, event, window, cx| {
                if entered(event) {
                    this.submit(false, window, cx);
                }
            });
            PromptView { hint, field: Field::Line(input.clone()), ok, other, accept, error: None, _enter: enter }
        });
        // Typing replaces what is there
        window.defer(cx, move |window, cx| input.update(cx, |input, cx| input.select_all(window, cx)));
        (view, focus)
    };
    window.open_dialog(cx, move |dialog, _, _| dialog.title(title.clone()).w(px(420.)).child(view.clone()));
    window.defer(cx, move |window, cx| window.focus(&focus, cx));
}
