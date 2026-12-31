//! Theme, languages and formats, and how the window behaves.

use gpui::{div, prelude::*, px, App, Context, Div, FontWeight, SharedString, Window};
use gpui_component::color_picker::ColorPicker;
use gpui_component::tooltip::Tooltip;
use gpui_component::Sizable as _;

use super::{switch, Group, Row, Settings};
use crate::model::dates::{now_unix, DateStyle, DATE_LOCALES, TIME_FORMATS};
use crate::model::titles::TitleLanguage;
use crate::store::{self, prefs, session};
use crate::ui::theme::*;
use crate::ui::widgets::{icon, segmented};

/// Uses a theme with its own accent. While Tora follows a light system, a light one becomes the system's.
pub fn use_theme(preset: &'static Preset, cx: &mut App) {
    if store::prefs(cx).follow_system && !preset.dark {
        return set_light(preset.id, cx);
    }
    session::change_settings(cx, |s| {
        s.theme = preset.id.into();
        s.accent_color = hex_text(preset.accent);
    });
}

fn set_light(id: &'static str, cx: &mut App) {
    prefs::edit(cx, |p| p.light_theme = id.into());
    session::apply_theme(cx);
}

pub fn set_accent(color: u32, cx: &mut App) {
    session::change_settings(cx, |s| s.accent_color = hex_text(color));
}

/// A small picture of a theme: its background, a card, text and the accent.
fn tile(preset: &'static Preset, on: bool, id: &'static str, pick: impl Fn(&mut App) + 'static) -> impl IntoElement {
    let paint = |color: u32| c(color);
    let line = |w: f32, color: u32| div().h(px(4.)).w(px(w)).rounded(px(2.)).bg(paint(color));
    div()
        .id((id, preset.accent as usize))
        .role(gpui::Role::RadioButton)
        .aria_label(preset.name)
        .aria_selected(on)
        .flex()
        .flex_col()
        .gap(px(6.))
        .cursor_pointer()
        .child(
            div()
                .h(px(70.))
                .rounded(px(10.))
                .border_2()
                .border_color(if on { c(ACCENT) } else { c(BORDER_SUBTLE) })
                .bg(paint(preset.bg[0]))
                .flex()
                .gap(px(6.))
                .p(px(8.))
                .hover(|s| s.border_color(ca(ACCENT, 0.6)))
                .child(
                    div()
                        .w(px(34.))
                        .h_full()
                        .rounded(px(4.))
                        .bg(paint(preset.bg[1]))
                        .flex()
                        .flex_col()
                        .gap(px(4.))
                        .p(px(5.))
                        .child(line(24., preset.accent))
                        .child(line(18., preset.text[2]))
                        .child(line(21., preset.text[2])),
                )
                .child(
                    div()
                        .flex_1()
                        .h_full()
                        .rounded(px(4.))
                        .bg(paint(preset.bg[2]))
                        .flex()
                        .flex_col()
                        .gap(px(5.))
                        .p(px(6.))
                        .child(line(46., preset.text[0]))
                        .child(line(32., preset.text[1]))
                        .child(line(38., preset.accent)),
                ),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(5.))
                .text_size(px(12.))
                .text_color(if on { c(ACCENT) } else { c(TEXT_SECONDARY) })
                .font_weight(FontWeight::MEDIUM)
                .child(icon(if preset.dark { "moon" } else { "sun" }).size(px(12.)))
                .child(preset.name),
        )
        .on_click(move |_, _, cx| pick(cx))
}

fn swatch(name: &'static str, color: u32, on: bool) -> impl IntoElement {
    div()
        .id(name)
        .role(gpui::Role::RadioButton)
        .aria_label(name)
        .aria_selected(on)
        .flex()
        .items_center()
        .justify_center()
        .size(px(24.))
        .rounded_full()
        .bg(c(color))
        .cursor_pointer()
        .border_2()
        .border_color(if on { c(TEXT_PRIMARY) } else { gpui::transparent_black() })
        .hover(|s| s.border_color(c(TEXT_SECONDARY)))
        .tooltip(move |window, cx| Tooltip::new(name).build(window, cx))
        .on_click(move |_, _, cx| set_accent(color, cx))
}

fn labels(choices: &'static [(&'static str, &'static str)]) -> impl Iterator<Item = (String, SharedString)> {
    choices.iter().map(|(id, label)| (id.to_string(), SharedString::from(*label)))
}

impl Settings {
    pub(super) fn appearance(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Vec<Group> {
        let s = session(cx).settings.clone();
        let accent = parse_hex(&s.accent_color).unwrap_or(preset(&s.theme).accent);
        let shown = gpui::Hsla::from(gpui::rgb(accent));
        if self.accent.read(cx).value().map(super::hex_of) != Some(accent) {
            self.accent.update(cx, |picker, cx| picker.set_value(shown, window, cx));
        }
        let p = store::prefs(cx);
        let tiles = |id, now: &str, presets: Vec<&'static Preset>, pick: fn(&'static Preset, &mut App)| -> Div {
            let now = preset(now).id;
            div()
                .grid()
                .grid_cols(3)
                .gap(px(12.))
                .children(presets.into_iter().map(move |p| tile(p, p.id == now, id, move |cx| pick(p, cx))))
        };
        let themes = tiles("theme", &s.theme, PRESETS.iter().collect(), |p, cx| {
            session::change_settings(cx, |s| {
                s.theme = p.id.into();
                s.accent_color = hex_text(p.accent);
            })
        });
        let swatches = div()
            .flex()
            .items_center()
            .gap(px(6.))
            .children(ACCENTS.map(|(name, color)| swatch(name, color, color == accent)))
            .child(ColorPicker::new(&self.accent).small());
        let follow = p.follow_system;
        let hint = if follow { "Used while the system is dark. Picking one uses its accent." } else { "Picking one uses its accent." };
        let mut theme = vec![
            Row::wide("Theme", hint, themes),
            Row::new("Accent color", "The last one is any color you like.", swatches),
            Row::new(
                "Follow the system",
                "A light theme while the system is light, yours while it is dark.",
                switch("follow", "Follow the system", follow, |on, cx| {
                    prefs::edit(cx, |p| p.follow_system = on);
                    session::apply_theme(cx);
                }),
            ),
        ];
        if follow {
            let light = PRESETS.iter().filter(|p| !p.dark).collect();
            theme.push(Row::wide(
                "Theme while the system is light",
                "",
                tiles("light-theme", &p.light_theme, light, |p, cx| set_light(p.id, cx)),
            ));
        }

        let dates = session(cx).dates();
        let now = now_unix();
        let example = |style: &DateStyle| style.exact(now);
        let formats = vec![
            Row::new(
                "Title language",
                "Missing titles fall back to Romaji. Torrent searches always use Romaji.",
                segmented(
                    "language",
                    TitleLanguage::ALL.map(|l| (l.id().to_string(), l.label().into())),
                    &session(cx).titles().id().to_string(),
                    |id, cx| session::change_settings(cx, |s| s.title_language = id),
                ),
            ),
            Row::new(
                "Date format",
                format!("Auto follows the system's region. Now: {}", example(&dates)),
                segmented("dates", labels(&DATE_LOCALES), &s.date_locale, |id, cx| {
                    session::change_settings(cx, |s| s.date_locale = id)
                }),
            ),
            Row::new(
                "Clock",
                "",
                segmented("clock", labels(&TIME_FORMATS), &s.time_format, |id, cx| {
                    session::change_settings(cx, |s| s.time_format = id)
                }),
            ),
            Row::new(
                "Skip openings and endings in time left",
                "Counts 3 minutes less for each full-length episode.",
                switch("skip-op", "Skip openings and endings in time left", s.skip_op_ed, |on, cx| {
                    session::change_settings(cx, |s| s.skip_op_ed = on)
                }),
            ),
        ];
        let behavior = vec![
            Row::new(
                "Reopen where I left off",
                "Starts on the page, list and anime that were open last.",
                switch("reopen", "Reopen where I left off", p.reopen, |on, cx| prefs::edit(cx, |p| p.reopen = on)),
            ),
            Row::new(
                "Dock the details",
                "On wide windows the details sit beside the list instead of over it.",
                switch("dock", "Dock the details", p.drawer_docked, |on, cx| prefs::edit(cx, |p| p.drawer_docked = on)),
            ),
        ];
        vec![
            Group { title: "Theme", rows: theme },
            Group { title: "Language and formats", rows: formats },
            Group { title: "Behavior", rows: behavior },
        ]
    }
}
