//! For finding out what goes wrong: how a file name is read, the log, the memory.

use gpui::{div, prelude::*, px, App, ClipboardItem, Context, Div, Entity, FontWeight, SharedString, Subscription, Window};
use gpui_component::input::{Input, InputEvent, InputState};
use tora_core::app::FilenameTestResult;

use super::{button, Group, Row, Settings};
use crate::features::nowplaying::dashboard::cover;
use crate::model::format::bytes;
use crate::store::{self, nav, toast, Tone};
use crate::ui::theme::*;
use crate::ui::widgets::chip;

const SAMPLES: [(&str, &str); 4] = [
    ("Usual", "[SubsPlease] Sousou no Frieren - 25 (1080p) [A12B3C4D].mkv"),
    ("With a season", "[EMBER] Bocchi the Rock! - S02E12 [1080p] [HEVC WEBRip 10bit] [Dual-Audio].mkv"),
    ("Second version", "[Erai-raws] Dandadan - 09v2 [1080p][HEVC 10bit][Multiple Subtitle][99AABBCC].mkv"),
    ("In folders", "Spice and Wolf/Season 2/03 - Wolf and the Gap.mkv"),
];

/// Lines of the log that are copied
const LINES: usize = 200;

/// Reads a name as the library does.
pub struct Parser {
    input: Entity<InputState>,
    /// The name it is for, and what was read
    read: Option<(String, FilenameTestResult)>,
    _typed: Subscription,
}

impl Parser {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input = cx.new(|cx| InputState::new(window, cx).placeholder("A file name, a path or a window title"));
        let _typed = cx.subscribe(&input, |this, _, event, cx| {
            if matches!(event, InputEvent::Change) {
                this.test(cx);
            }
        });
        Self { input, read: None, _typed }
    }

    fn test(&mut self, cx: &mut Context<Self>) {
        let name = self.input.read(cx).value().trim().to_string();
        if name.is_empty() {
            self.read = None;
            return cx.notify();
        }
        let (view, asked) = (cx.weak_entity(), name.clone());
        store::run(cx, |core| async move { core.test_filename(name).await }, move |found, cx| {
            let _ = view.update(cx, |this, cx| {
                if this.input.read(cx).value().trim() == asked {
                    this.read = found.ok().map(|found| (asked, found));
                    cx.notify();
                }
            });
        });
    }
}

fn fact(label: &'static str, value: String) -> Option<Div> {
    (!value.is_empty()).then(|| {
        div()
            .min_w(px(110.))
            .max_w(px(320.))
            .px(px(11.))
            .py(px(7.))
            .rounded(px(9.))
            .bg(c(BG_PRIMARY))
            .border_1()
            .border_color(c(BORDER_SUBTLE))
            .child(div().text_size(px(10.5)).text_color(c(TEXT_MUTED)).child(label))
            .child(div().truncate().text_size(px(12.5)).font_weight(FontWeight::SEMIBOLD).child(value))
    })
}

fn facts(found: &FilenameTestResult) -> Div {
    let p = &found.parsed;
    let number = |n: Option<u32>| n.map(|n| n.to_string()).unwrap_or_default();
    let text = |t: &Option<String>| t.clone().unwrap_or_default();
    let episode = match (p.episode_number, p.episode_number_alt) {
        (Some(a), Some(b)) => format!("{a}, also {b}"),
        (a, _) => number(a),
    };
    let all = [
        fact("Title", p.anime_title.clone()),
        fact("Season", number(p.anime_season)),
        fact("Episode", episode),
        fact("Version", number(p.episode_version)),
        fact("Episode title", text(&p.episode_title)),
        fact("Kind", text(&p.anime_type)),
        fact("Release group", text(&p.release_group)),
        fact("Resolution", text(&p.video_resolution)),
        fact("Source", text(&p.source)),
        fact("Video", p.video_term.join(", ")),
        fact("Audio", p.audio_term.join(", ")),
        fact("Subtitles", text(&p.subtitles)),
        fact("Checksum", text(&p.file_checksum)),
    ];
    div().flex().flex_wrap().gap(px(8.)).children(all.into_iter().flatten())
}

impl Render for Parser {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let samples = SAMPLES.iter().enumerate().map(|(i, (label, name))| {
            chip(("sample", i), *label, false).role(gpui::Role::Button).on_click(cx.listener(move |this, _, window, cx| {
                this.input.update(cx, |input, cx| input.set_value(*name, window, cx));
                this.test(cx);
            }))
        });
        let samples: Vec<_> = samples.collect();
        let matched = self.read.as_ref().map(|(_, found)| {
            let line = div().flex().items_center().gap(px(10.)).text_size(px(12.5));
            match (found.matched_anime_id, &found.matched_anime_title) {
                (Some(id), Some(title)) => line
                    .child(cover(found.matched_cover_image.as_deref().unwrap_or_default(), 30., 42.))
                    .child(div().text_color(c(TEXT_SECONDARY)).child("Your list calls it"))
                    .child(
                        div()
                            .id("matched")
                            .role(gpui::Role::Button)
                            .aria_label(title.clone())
                            .min_w_0()
                            .truncate()
                            .font_weight(FontWeight::BOLD)
                            .text_color(c(ACCENT))
                            .cursor_pointer()
                            .child(title.clone())
                            .on_click(move |_, _, cx| {
                                nav::close_settings(cx);
                                nav::open_drawer(id, cx)
                            }),
                    ),
                _ => line.text_color(c(AMBER_400)).child("It matches nothing on your list."),
            }
        });
        div()
            .flex()
            .flex_col()
            .gap(px(10.))
            .child(Input::new(&self.input).aria_label("A file name").cleanable(true))
            .child(div().flex().flex_wrap().gap(px(6.)).children(samples))
            .children(self.read.as_ref().map(|(_, found)| facts(found)))
            .children(matched)
    }
}

fn copy_log(cx: &mut App) {
    store::run(cx, |core| async move { core.recent_logs(LINES).await }, |text, cx| match text {
        Ok(text) => {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
            toast(cx, Tone::Info, format!("The last {LINES} lines are copied"));
        }
        Err(e) => toast(cx, Tone::Error, format!("The log could not be read: {e}")),
    });
}

impl Settings {
    pub(super) fn diagnostics(&mut self, _: &mut Window, cx: &mut Context<Self>) -> Vec<Group> {
        let folder = self.facts.app.as_ref().map(|a| a.log_dir.clone()).unwrap_or_default();
        let memory: SharedString = self.facts.memory.map_or("Not known on this system".into(), |n| bytes(n).into());
        let log = div()
            .flex()
            .gap(px(8.))
            .child(button("copy-log", "copy", "Copy the end of it").on_click(|_, _, cx| copy_log(cx)))
            .child(button("open-log", "folder-open", "Open").on_click({
                let folder = folder.clone();
                move |_, _, cx| store::actions::reveal(folder.clone(), cx)
            }));
        vec![
            Group {
                title: "File names",
                rows: vec![Row::wide(
                    "Try a file name",
                    "What Tora reads in it, and which anime of your list it belongs to.",
                    self.parser.clone(),
                )],
            },
            Group {
                title: "This copy of Tora",
                rows: vec![
                    Row::new("Log", folder, log),
                    Row::new(
                        "Memory",
                        "What Tora uses right now, as the system's monitor counts it.",
                        div()
                            .flex()
                            .items_center()
                            .gap(px(12.))
                            .child(div().text_size(px(13.)).font_weight(FontWeight::BOLD).child(memory))
                            .child(button("memory", "refresh-cw", "Look again").on_click(cx.listener(|this, _, _, cx| this.refresh_facts(cx)))),
                    ),
                ],
            },
        ]
    }
}
