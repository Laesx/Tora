//! Text fields of the settings: saved with Enter or when they lose the focus, never per keystroke.

use gpui::{div, prelude::*, px, App, Context, Div, Entity, Focusable as _, Subscription, Window};
use gpui_component::input::{Input, InputEvent, InputState};
use gpui_component::Sizable as _;

use super::{button, Settings};

pub(super) struct Field {
    pub input: Entity<InputState>,
    /// What is saved
    saved: String,
    /// Never shown again: the field empties once it is saved
    secret: bool,
    _typed: Subscription,
}

/// A text field: which one, what is saved, and how a new text is.
pub(super) struct Text {
    pub key: &'static str,
    pub label: &'static str,
    pub value: String,
    pub placeholder: &'static str,
    pub save: fn(String, &mut App),
}

impl Settings {
    /// The field for `text`; it follows what is saved while it isn't being typed in.
    pub(super) fn input(&mut self, text: Text, window: &mut Window, cx: &mut Context<Self>) -> Entity<InputState> {
        let Text { key, value, placeholder, save, .. } = text;
        if let Some(field) = self.fields.get_mut(key) {
            if field.saved != value {
                field.saved = value.clone();
                let input = field.input.clone();
                if !input.read(cx).focus_handle(cx).is_focused(window) {
                    // Not while this view is drawn
                    cx.defer_in(window, move |_, window, cx| input.update(cx, |i, cx| i.set_value(value, window, cx)));
                }
            }
            return field.input.clone();
        }
        let input = cx.new(|cx| InputState::new(window, cx).placeholder(placeholder).default_value(value.clone()));
        let _typed = cx.subscribe_in(&input, window, move |this, input, event, window, cx| {
            if !matches!(event, InputEvent::PressEnter { .. } | InputEvent::Blur) {
                return;
            }
            let text = input.read(cx).value().trim().to_string();
            let Some(field) = this.fields.get_mut(key) else { return };
            if field.secret {
                if !text.is_empty() {
                    input.update(cx, |i, cx| i.set_value("", window, cx));
                    save(text, cx);
                }
                return;
            }
            if field.saved != text {
                field.saved = text.clone();
                save(text, cx);
            }
        });
        self.fields.insert(key, Field { input: input.clone(), saved: value, secret: false, _typed });
        input
    }

    /// A text that is never shown again: the field is empty once it is saved. `masked` as a password.
    pub(super) fn secret(&mut self, text: Text, masked: bool, window: &mut Window, cx: &mut Context<Self>) -> Input {
        let (key, label, new) = (text.key, text.label, !self.fields.contains_key(text.key));
        let input = self.input(Text { value: String::new(), ..text }, window, cx);
        if let Some(field) = self.fields.get_mut(key).filter(|_| new) {
            field.secret = true;
            let input = input.clone();
            cx.defer_in(window, move |_, window, cx| input.update(cx, |i, cx| i.set_masked(masked, window, cx)));
        }
        Input::new(&input).small().when(masked, |el| el.mask_toggle()).aria_label(label)
    }

    pub(super) fn text(&mut self, text: Text, window: &mut Window, cx: &mut Context<Self>) -> Input {
        let label = text.label;
        Input::new(&self.input(text, window, cx)).small().aria_label(label)
    }

    /// A path with a button that opens the system's dialog.
    pub(super) fn path(&mut self, text: Text, folder: bool, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let (key, save) = (text.key, text.save);
        let field = self.text(text, window, cx);
        div().flex().items_center().gap(px(8.)).child(div().flex_1().min_w_0().child(field)).child(
            button((key, 1usize), "folder-open", "Browse…").on_click(move |_, _, cx| {
                let options =
                    gpui::PathPromptOptions { files: !folder, directories: folder, multiple: false, prompt: Some("Choose".into()) };
                let picked = cx.prompt_for_paths(options);
                cx.spawn(async move |cx| {
                    if let Ok(Ok(Some(paths))) = picked.await {
                        if let Some(path) = paths.first() {
                            let path = path.to_string_lossy().into_owned();
                            cx.update(|cx| save(path, cx));
                        }
                    }
                })
                .detach();
            }),
        )
    }
}
