//! Every shortcut, and giving one other keys.

use gpui::{div, prelude::*, px, App, Context, Entity, FontWeight, SharedString, Subscription};
use gpui_component::tooltip::Tooltip;

use super::{button, Group, Row, Settings};
use crate::app::keymap::{self, Shortcut};
use crate::ui::theme::*;
use crate::ui::widgets::icon;

/// The next keys pressed become the shortcut's.
pub struct Recording {
    id: &'static str,
    _keys: Subscription,
}

fn record(this: &Entity<Settings>, id: &'static str, cx: &mut App) -> Recording {
    let weak = this.downgrade();
    let keys = cx.intercept_keystrokes(move |event, _, cx| {
        let _ = weak.update(cx, |this, cx| {
            if this.recording.as_ref().is_none_or(|r| r.id != id) {
                return;
            }
            cx.stop_propagation();
            let key = &event.keystroke;
            // A modifier alone is only the start of it
            if ["shift", "control", "alt", "platform", "function", "cmd", "ctrl"].contains(&key.key.as_str()) {
                return;
            }
            this.recording = None;
            let plain = !key.modifiers.modified();
            let keys = match key.key.as_str() {
                "escape" if plain => return cx.notify(),
                "backspace" | "delete" if plain => String::new(),
                _ => keymap::text_of(key, cx),
            };
            let label = keymap::label(&keys, cx);
            let lost = keymap::change(id, Some(keys), cx);
            this.notice = lost.map(|lost| format!("{label} was “{lost}”, which has no keys now").into());
            cx.notify();
        });
    });
    Recording { id, _keys: keys }
}

impl Settings {
    fn shortcut(&self, s: &Shortcut, cx: &mut Context<Self>) -> Row {
        let id = s.id;
        let recording = self.recording.as_ref().is_some_and(|r| r.id == id);
        let shown: Vec<String> = keymap::keys_of(s, cx).iter().map(|k| keymap::label(k, cx)).collect();
        let text: SharedString = match (recording, shown.is_empty()) {
            (true, _) => "Press the new keys…".into(),
            (_, true) => "None".into(),
            _ => shown.join("   ").into(),
        };
        let changed = keymap::is_changed(s, cx);
        let control = div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(6.))
            .when(changed, |el| {
                el.child(
                    div()
                        .id(SharedString::from(format!("reset-{id}")))
                        .role(gpui::Role::Button)
                        .aria_label("Use its own keys again")
                        .p(px(5.))
                        .rounded(px(6.))
                        .text_color(c(TEXT_MUTED))
                        .cursor_pointer()
                        .hover(|s| s.text_color(c(TEXT_PRIMARY)).bg(c(BG_TERTIARY)))
                        .tooltip(|window, cx| Tooltip::new("Use its own keys again").build(window, cx))
                        .child(icon("rotate-ccw").size(px(13.)))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            let lost = keymap::change(id, None, cx);
                            this.notice = lost.map(|lost| format!("“{lost}” has no keys now").into());
                            cx.notify();
                        })),
                )
            })
            .child(
                div()
                    .id(SharedString::from(format!("keys-{id}")))
                    .role(gpui::Role::Button)
                    .aria_label(format!("{}: {text}. Change", s.label))
                    .min_w(px(96.))
                    .px(px(10.))
                    .py(px(4.))
                    .rounded(px(8.))
                    .border_1()
                    .text_center()
                    .text_size(px(12.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .cursor_pointer()
                    .map(|el| {
                        if recording {
                            el.border_color(c(ACCENT)).bg(ca(ACCENT, 0.14)).text_color(c(ACCENT))
                        } else {
                            el.border_color(if changed { ca(ACCENT, 0.5) } else { c(BORDER_SUBTLE) })
                                .bg(c(BG_PRIMARY))
                                .text_color(if shown.is_empty() { c(TEXT_MUTED) } else { c(TEXT_PRIMARY) })
                                .hover(|s| s.border_color(ca(ACCENT, 0.6)))
                        }
                    })
                    .child(text)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.notice = None;
                        this.recording = (!recording).then(|| record(&cx.entity(), id, cx));
                        cx.notify();
                    })),
            );
        Row::new(s.label.clone(), "", control)
    }

    pub(super) fn shortcuts(&mut self, cx: &mut Context<Self>) -> Vec<Group> {
        let hint = match &self.notice {
            Some(notice) => notice.clone(),
            None => "Click keys to change them: Backspace removes them, Esc keeps them.".into(),
        };
        let all = keymap::shortcuts();
        let any = all.iter().any(|s| keymap::is_changed(s, cx));
        let reset = button("reset-all", "rotate-ccw", "Reset all").map(|el| {
            if any {
                el.on_click(cx.listener(|this, _, _, cx| {
                    keymap::reset_all(cx);
                    this.notice = None;
                    cx.notify();
                }))
            } else {
                el.opacity(0.4).cursor_default()
            }
        });
        let mut groups = vec![Group { title: "Shortcuts", rows: vec![Row::new("Change the shortcuts", hint, reset)] }];
        for s in &all {
            let row = self.shortcut(s, cx);
            match groups.iter_mut().find(|g| g.title == s.group) {
                Some(group) => group.rows.push(row),
                None => groups.push(Group { title: s.group, rows: vec![row] }),
            }
        }
        groups
    }
}
