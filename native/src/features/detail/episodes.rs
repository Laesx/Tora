//! The episodes on disk: releases (filter, pin), a cell per episode, the files, and the extras.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::rc::Rc;

use gpui::{div, prelude::*, uniform_list, Context, Div, FontWeight, Hsla, SharedString, Stateful, UniformListScrollHandle};
use gpui_component::tooltip::Tooltip;
use tora_core::db::{AnimeEntry, LocalEpisodeFile};

use super::{section, Panels};
use crate::model::details::episode_pages;
use crate::model::format::{bytes, plural};
use crate::model::releases::{effective_release, episode_files, episode_of, extra_kind, Release, EXTRA_KINDS};
use crate::store::{self, actions, list, session};
use crate::ui::scale::px;
use crate::ui::scroller;
use crate::ui::theme::*;
use crate::ui::widgets::{chip, icon};

/// Colors of the releases, in their order
const COLORS: [u32; 6] = [0x38bdf8, 0xa78bfa, 0xfbbf24, 0x34d399, 0xfb7185, 0x2dd4bf];
const ROW: f32 = 32.;
const LIST_MAX: f32 = 320.;

fn color(index: usize) -> Hsla {
    c(COLORS[index % COLORS.len()])
}

fn name(r: &Release) -> String {
    match r.groups.is_empty() {
        true => r.folder_name.clone(),
        false => r.groups.iter().map(|g| format!("[{g}]")).collect::<Vec<_>>().join(" "),
    }
}

fn badge(kind: &str) -> &'static str {
    match kind {
        "special" => "SP",
        "recap" => "Recap",
        "opening" => "OP",
        "ending" => "ED",
        "preview" => "PV",
        _ => "Extra",
    }
}

struct Row {
    file: LocalEpisodeFile,
    badge: String,
    release: Option<Hsla>,
    offline: bool,
}

fn small_action(id: SharedString, name: &'static str, label: &'static str) -> Stateful<Div> {
    div()
        .id(id)
        .role(gpui::Role::Button)
        .aria_label(label)
        .flex_none()
        .p(px(4.))
        .rounded(px(5.))
        .text_color(c(TEXT_SECONDARY))
        .cursor_pointer()
        .hover(|s| s.bg(c(ACCENT)).text_color(c(ON_ACCENT)))
        .tooltip(move |window, cx| Tooltip::new(label).build(window, cx))
        .child(icon(name).size(px(12.)))
}

fn file_row(row: &Row) -> Stateful<Div> {
    let f = &row.file;
    let (played, shown) = (f.file_path.clone(), f.file_path.clone());
    let (file_name, path) = (f.file_name.clone(), f.file_path.clone());
    let why = match f.match_kind.as_deref() {
        Some("folder") => Some("Matched by its folder"),
        Some("fuzzy") => Some("Matched by a similar title"),
        _ => None,
    };
    let tag = |text: String, color: Hsla| {
        div().flex_none().max_w(px(110.)).truncate().px(px(5.)).rounded(px(4.)).bg(color.opacity(0.14)).text_color(color).text_size(px(10.)).child(text)
    };
    div()
        .id(("file", f.id as u64))
        .flex()
        .items_center()
        .gap(px(7.))
        .h(px(ROW))
        .w_full()
        .px(px(10.))
        .text_size(px(11.5))
        .hover(|s| s.bg(ca(BG_TERTIARY, 0.7)))
        .opacity(if row.offline { 0.45 } else if f.watched { 0.65 } else { 1. })
        .child(div().w(px(42.)).flex_none().font_weight(FontWeight::SEMIBOLD).text_color(c(ACCENT)).child(row.badge.clone()))
        .children(row.release.map(|color| div().flex_none().size(px(7.)).rounded_full().bg(color)))
        .children(f.release_group.clone().map(|g| tag(g, c(TEXT_SECONDARY))))
        .children(f.resolution.clone().map(|r| tag(r, c(EMERALD_400))))
        .child(
            div()
                .id(("name", f.id as u64))
                .flex_1()
                .min_w_0()
                .truncate()
                .child(file_name)
                .tooltip(move |window, cx| {
                    let text = match why {
                        Some(why) => format!("{path}\n{why}"),
                        None => path.clone(),
                    };
                    Tooltip::new(text).build(window, cx)
                }),
        )
        .when(row.offline, |el| el.child(icon("cloud-off").size(px(12.)).text_color(c(TEXT_MUTED))))
        .child(div().flex_none().text_size(px(10.)).text_color(c(TEXT_MUTED)).child(bytes(f.file_size)))
        .child(small_action(format!("play-{}", f.id).into(), "play", "Play this file").on_click(move |_, _, cx| {
            let name = played.rsplit(['/', '\\']).next().unwrap_or_default().to_string();
            actions::play_file(played.clone(), name, cx)
        }))
        .child(
            small_action(format!("reveal-{}", f.id).into(), "folder-open", actions::OPEN_FOLDER)
                .on_click(move |_, _, cx| actions::reveal(shown.clone(), cx)),
        )
}

/// Only the rows on screen are built.
fn file_list(id: &'static str, scroll: &UniformListScrollHandle, rows: Vec<Row>) -> Div {
    let height = (rows.len() as f32 * ROW).min(LIST_MAX);
    let rows = Rc::new(rows);
    div().rounded(px(10.)).border_1().border_color(c(BORDER_SUBTLE)).bg(ca(BG_PRIMARY, 0.6)).overflow_hidden().child(scroller::inner(
        scroll,
        uniform_list(id, rows.len(), move |range, _, _| rows[range].iter().map(file_row).collect::<Vec<_>>())
            .h(px(height))
            .w_full(),
    ))
}

impl Panels {
    fn release_chips(&self, id: i64, pinned: Option<&str>, cx: &mut Context<Self>) -> Div {
        let playing = effective_release(&self.releases, pinned);
        let all = chip("all-releases", "All", self.release.is_none()).on_click(cx.listener(|this, _, _, cx| {
            this.release = None;
            cx.notify();
        }));
        let chips = self.releases.iter().enumerate().map(|(i, r)| {
            let on = self.release.as_deref() == Some(&r.key);
            let plays = playing == Some(i);
            let is_pinned = plays && pinned.is_some();
            let (key, pin_key) = (r.key.clone(), r.key.clone());
            let details = format!("{}\n{} · {}", r.folder, plural(r.files.len(), "file"), bytes(r.total_bytes));
            let pin_label = match (is_pinned, plays) {
                (true, _) => "Pinned. Click to unpin",
                (_, true) => "Plays by default. Click to pin",
                _ => "Pin this release",
            };
            chip(("release", i), "", on)
                .max_w_full()
                .tooltip(move |window, cx| Tooltip::new(details.clone()).build(window, cx))
                .child(div().flex_none().size(px(7.)).rounded_full().bg(color(i)))
                .child(div().min_w_0().truncate().child(name(r)))
                .children(r.resolution.clone().map(|r| div().text_color(c(TEXT_MUTED)).child(r)))
                .child(div().flex_none().text_color(c(TEXT_MUTED)).child(plural(r.episodes.len(), "ep")))
                .child(
                    div()
                        .id(("pin", i))
                        .role(gpui::Role::Button)
                        .aria_label(pin_label)
                        .text_color(if is_pinned { c(ACCENT) } else if plays { c(TEXT_SECONDARY) } else { ca(TEXT_MUTED, 0.5) })
                        .hover(|s| s.text_color(c(ACCENT)))
                        .tooltip(move |window, cx| Tooltip::new(pin_label).build(window, cx))
                        .child(icon("pin").size(px(12.)))
                        .on_click(move |_, _, cx| {
                            cx.stop_propagation();
                            list::pin_release(id, (!is_pinned).then(|| pin_key.clone()), cx)
                        }),
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.release = (!on).then(|| key.clone());
                    cx.notify();
                }))
        });
        let chips: Vec<_> = chips.collect();
        div().flex().flex_wrap().gap(px(6.)).child(all).children(chips)
    }

    /// The episodes, `across` in a row, and their files.
    pub fn episodes(&self, a: &AnimeEntry, across: u16, titled: bool, cx: &mut Context<Self>) -> Div {
        let total = a.episodes;
        let pinned = store::list(cx).pins.get(&a.id).cloned();
        let offline: HashSet<i64> = session(cx).offline.keys().copied().collect();
        let filtered = self.releases.iter().position(|r| self.release.as_deref() == Some(&r.key));
        let shown = match filtered {
            Some(i) => &self.releases[i..=i],
            None => &self.releases[..],
        };
        let files: BTreeMap<u32, &LocalEpisodeFile> = episode_files(shown, total, pinned.as_deref());
        let mut copies: HashMap<u32, usize> = HashMap::new();
        for ep in shown.iter().flat_map(|r| &r.episodes) {
            *copies.entry(*ep).or_default() += 1;
        }
        let last = files.keys().next_back().copied().unwrap_or(0);
        let count = total.filter(|n| *n > 0).unwrap_or(12).max(a.user_progress).max(last);
        let pages = episode_pages(count);
        // The page with the next episode, until another is picked
        let next = (a.user_progress + 1).min(count);
        let page = self.page.unwrap_or_else(|| pages.iter().position(|(_, to)| next <= *to).unwrap_or(0)).min(pages.len() - 1);

        let title = actions::title(a.id, cx);
        let playing = store::playing(cx).episode_of(a.id);
        let (from, to) = pages[page];
        let cells = (from..=to).map(|ep| {
            let file = files.get(&ep);
            let watched = ep <= a.user_progress;
            let away = file.is_some_and(|f| offline.contains(&f.folder_id));
            let copies = copies.get(&ep).copied().unwrap_or(0);
            let (bg, fg, border) = match (file.is_some(), watched) {
                _ if playing == Some(ep) => (c(ACCENT), c(ON_ACCENT), c(ACCENT)),
                _ if away => (ca(BG_TERTIARY, 0.5), c(TEXT_MUTED), ca(TEXT_MUTED, 0.5)),
                (true, false) => (ca(ACCENT, 0.18), c(ACCENT), ca(ACCENT, 0.6)),
                (true, true) => (ca(EMERALD_500, 0.16), c(EMERALD_400), ca(EMERALD_500, 0.45)),
                (false, true) => (ca(EMERALD_500, 0.05), ca(EMERALD_400, 0.7), ca(EMERALD_500, 0.16)),
                (false, false) => (c(BG_TERTIARY), c(TEXT_MUTED), c(BORDER_SUBTLE)),
            };
            let tip = match (file.is_some(), away, copies) {
                _ if playing == Some(ep) => format!("Episode {ep} is playing"),
                (_, true, _) => format!("Episode {ep}: its folder is offline"),
                (true, _, n) if n > 1 => format!("Play episode {ep} ({n} releases)"),
                (true, ..) => format!("Play episode {ep}"),
                _ => format!("Episode {ep} is not on disk"),
            };
            let play = file.map(|f| (f.file_path.clone(), format!("{title} · Episode {ep}")));
            div()
                .id(("episode", ep as u64))
                .role(gpui::Role::Button)
                .aria_label(tip.clone())
                .relative()
                .flex()
                .items_center()
                .justify_center()
                .h(px(28.))
                .rounded(px(6.))
                .border_1()
                .when(away, |el| el.border_dashed())
                .bg(bg)
                .text_color(fg)
                .border_color(border)
                .text_size(px(11.5))
                .when(file.is_some(), |el| el.font_weight(FontWeight::SEMIBOLD))
                .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
                .child(ep.to_string())
                .when(copies > 1, |el| {
                    el.child(div().absolute().top(px(0.)).right(px(3.)).text_size(px(8.)).line_height(px(10.)).child(copies.to_string()))
                })
                .when_some(play, |el, (path, what)| {
                    el.cursor_pointer()
                        .hover(|s| s.border_color(fg))
                        .on_click(move |_, _, cx| actions::play_file(path.clone(), what.clone(), cx))
                })
        });

        let mut rows = Vec::new();
        let mut extras = Vec::new();
        for r in shown {
            let index = self.releases.iter().position(|x| x.key == r.key).unwrap_or(0);
            for f in &r.files {
                match episode_of(f, total) {
                    Some(ep) => rows.push((ep, index, f)),
                    None => extras.push((extra_kind(f).to_string(), index, f)),
                }
            }
        }
        rows.sort_by(|a, b| (a.0, a.1, &a.2.file_name).cmp(&(b.0, b.1, &b.2.file_name)));
        let kind_place = |k: &str| EXTRA_KINDS.iter().position(|(id, _)| *id == k);
        extras.sort_by(|a, b| (kind_place(&a.0), &a.2.file_name).cmp(&(kind_place(&b.0), &b.2.file_name)));
        let many = self.releases.len() > 1;
        let row = |badge: String, index: usize, f: &LocalEpisodeFile| Row {
            file: f.clone(),
            badge,
            release: many.then(|| color(index)),
            offline: offline.contains(&f.folder_id),
        };
        let mut before = None;
        let file_rows: Vec<Row> = rows
            .into_iter()
            .map(|(ep, index, f)| {
                let first = before.replace(ep) != Some(ep);
                row(if first { format!("Ep {ep}") } else { String::new() }, index, f)
            })
            .collect();
        let extra_rows: Vec<Row> = extras.into_iter().map(|(kind, index, f)| row(badge(&kind).into(), index, f)).collect();

        let fold = |id: &'static str, open: bool, label: String| {
            div()
                .id(id)
                .role(gpui::Role::Button)
                .aria_label(label.clone())
                .aria_expanded(open)
                .flex()
                .items_center()
                .gap(px(5.))
                .text_size(px(12.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(c(TEXT_SECONDARY))
                .cursor_pointer()
                .hover(|s| s.text_color(c(TEXT_PRIMARY)))
                .child(icon(if open { "chevron-down" } else { "chevron-right" }).size(px(13.)))
                .child(label)
        };
        let summary = match self.releases.len() {
            0 => "none on disk".to_string(),
            1 => format!("{} on disk", files.len()),
            n => format!("{} on disk · {}", files.len(), plural(n, "release")),
        };
        div()
            .flex()
            .flex_col()
            .gap(px(10.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .when(titled, |el| el.child(section("Episodes")))
                    .child(div().text_size(px(11.)).text_color(c(TEXT_MUTED)).child(summary)),
            )
            .when(many, |el| el.child(self.release_chips(a.id, pinned.as_deref(), cx)))
            .when(pages.len() > 1, |el| {
                el.child(div().flex().flex_wrap().gap(px(4.)).children(pages.iter().enumerate().map(|(i, (from, to))| {
                    chip(("page", i), format!("{from}–{to}"), i == page).h(px(22.)).px(px(7.)).on_click(cx.listener(
                        move |this, _, _, cx| {
                            this.page = Some(i);
                            cx.notify();
                        },
                    ))
                })))
            })
            .child(div().grid().grid_cols(across).gap(px(5.)).children(cells))
            .when(!file_rows.is_empty(), |el| {
                let label = plural(file_rows.len(), "file");
                el.child(fold("files", self.files_open, label).on_click(cx.listener(|this, _, _, cx| {
                    this.files_open = !this.files_open;
                    cx.notify();
                })))
                .when(self.files_open, |el| el.child(file_list("file-rows", &self.files_scroll, file_rows)))
            })
            .when(!extra_rows.is_empty(), |el| {
                let mut counts: BTreeMap<Option<usize>, usize> = BTreeMap::new();
                for r in &extra_rows {
                    *counts.entry(kind_place(extra_kind(&r.file))).or_default() += 1;
                }
                let what: Vec<String> =
                    counts.iter().filter_map(|(i, n)| Some(format!("{}: {n}", EXTRA_KINDS.get((*i)?)?.1))).collect();
                el.child(fold("extras", self.extras, format!("Extras · {}", what.join(" · "))).on_click(cx.listener(
                    |this, _, _, cx| {
                        this.extras = !this.extras;
                        cx.notify();
                    },
                )))
                .when(self.extras, |el| el.child(file_list("extra-rows", &self.extras_scroll, extra_rows)))
            })
    }
}
