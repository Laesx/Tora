//! The library folders: where they are, how full their drives are, and which can't be read right now.

use std::collections::BTreeMap;

use gpui::{div, prelude::*, px, App, Context, Div, ExternalPaths, FontWeight, SharedString, Window};
use gpui_component::tooltip::Tooltip;
use tora_core::db::LibraryFolder;

use super::files::Files;
use super::{button, Group, Row, Settings};
use crate::model::dates::now_unix;
use crate::model::format::{bytes, plural, relative};
use crate::store::{self, prefs, session, Tone};
use crate::ui::dialogs::ask;
use crate::ui::theme::*;
use crate::ui::widgets::{icon, segmented};

pub fn browse(cx: &mut App) {
    let options = gpui::PathPromptOptions { files: false, directories: true, multiple: true, prompt: Some("Add".into()) };
    let picked = cx.prompt_for_paths(options);
    cx.spawn(async move |cx| match picked.await {
        Ok(Ok(Some(paths))) => cx.update(|cx| add(&paths, cx)),
        Ok(Err(e)) => cx.update(|cx| store::toast(cx, Tone::Error, format!("{e}"))),
        _ => {}
    })
    .detach();
}

fn add(paths: &[std::path::PathBuf], cx: &mut App) {
    let folders: Vec<String> = paths.iter().filter(|p| p.is_dir()).map(|p| p.to_string_lossy().into_owned()).collect();
    if folders.is_empty() {
        return store::toast(cx, Tone::Error, "Only folders can be added");
    }
    session::add_folders(folders, cx);
}

/// `/Volumes/NAS` is "NAS" and `/` this computer's own disk; Windows names them well itself.
fn drive_name(root: &str) -> &str {
    match root.rsplit('/').next() {
        Some("") if cfg!(target_os = "macos") => "This Mac",
        Some("") => "This computer",
        Some(name) => name,
        None => root,
    }
}

/// A drive's name and how full it is.
fn drive(root: &str, folder: &LibraryFolder, offline: bool) -> Div {
    let (total, free) = (folder.drive_total_bytes, folder.drive_free_bytes);
    let used = if total > 0 { 1. - free as f32 / total as f32 } else { 0. };
    let color = if used > 0.95 { c(ROSE_400) } else { c(ACCENT) };
    div()
        .flex()
        .items_center()
        .gap(px(10.))
        .text_size(px(12.))
        .child(icon("hard-drive").size(px(14.)).text_color(c(TEXT_SECONDARY)))
        .child(div().flex_1().min_w_0().truncate().font_weight(FontWeight::SEMIBOLD).child(drive_name(root).to_string()))
        .when(total > 0 && !offline, |el| {
            el.child(div().text_color(c(TEXT_MUTED)).child(format!("{} free of {}", bytes(free), bytes(total)))).child(
                div().w(px(120.)).h(px(5.)).rounded(px(3.)).bg(c(BG_ELEVATED)).child(
                    div().h_full().rounded(px(3.)).w(gpui::relative(used.clamp(0., 1.))).bg(color),
                ),
            )
        })
}

fn folder_row(f: &LibraryFolder, since: Option<i64>, cx: &App) -> Div {
    let now = now_unix();
    let mut about = vec![plural(f.file_count as usize, "episode"), bytes(f.total_bytes)];
    about.extend(f.last_scanned_at.map(|at| format!("scanned {}", relative(at, now, false))));
    let dates = session(cx).dates();
    let (id, path) = (f.id, f.path.clone());
    let shown = f.path.clone();
    let reveal = f.path.clone();
    div()
        .flex()
        .items_center()
        .gap(px(12.))
        .pl(px(24.))
        .py(px(5.))
        .child(
            div()
                .id(("folder", id as u64))
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .tooltip(move |window, cx| Tooltip::new(shown.clone()).build(window, cx))
                .child(div().truncate().text_size(px(13.)).child(f.path.clone()))
                .child(match since {
                    Some(at) => div()
                        .flex()
                        .items_center()
                        .gap(px(5.))
                        .text_size(px(11.5))
                        .text_color(c(AMBER_400))
                        .child(icon("cloud-off").size(px(12.)))
                        .child(format!("Can't be read since {}. Its {} stay listed", dates.exact(at), plural(f.file_count as usize, "episode"))),
                    None => div().text_size(px(11.5)).text_color(c(TEXT_MUTED)).child(about.join(" · ")),
                }),
        )
        .child(
            button(("show", id as u64), "folder-open", "Open")
                .on_click(move |_, _, cx| store::actions::reveal(reveal.clone(), cx)),
        )
        .child(button(("remove-folder", id as u64), "trash", "Remove").text_color(c(ROSE_400)).on_click(move |_, window, cx| {
            ask(
                "Remove this folder from the library?",
                format!("{path} and its files stay on the disk; Tora only stops listing them."),
                "Remove",
                true,
                move |cx| session::remove_folder(id, cx),
                window,
                cx,
            )
        }))
}

impl Settings {
    pub(super) fn library(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Vec<Group> {
        let on = store::prefs(cx).library;
        let used = Group {
            title: "Files",
            rows: vec![Row::new(
                "Anime on this computer",
                "Off, Tora is only a list: nothing about files, folders or playing them is shown.",
                super::switch("library-on", "Anime on this computer", on, |on, cx| {
                    prefs::edit(cx, |p| {
                        p.library = on;
                        p.columns.set_shown(crate::model::columns::Column::Ready, on);
                    });
                    store::list::load(cx);
                }),
            )],
        };
        if !on {
            return vec![used];
        }
        let files = self.files.get_or_insert_with(|| cx.new(|cx| Files::new(window, cx))).clone();
        let s = store::session(cx);
        let mut drives: BTreeMap<&str, Vec<&LibraryFolder>> = BTreeMap::new();
        for f in &s.folders {
            drives.entry(&f.drive_root).or_default().push(f);
        }
        let any_offline = s.folders.iter().any(|f| s.offline.contains_key(&f.id));
        let listed = drives.into_iter().map(|(root, folders)| {
            let offline = folders.iter().all(|f| s.offline.contains_key(&f.id));
            div()
                .flex()
                .flex_col()
                .gap(px(4.))
                .child(drive(root, folders[0], offline))
                .children(folders.iter().map(|f| folder_row(f, s.offline.get(&f.id).copied(), cx)))
        });
        let listed: Vec<_> = listed.collect();
        let folders = div()
            .id("folders")
            .flex()
            .flex_col()
            .gap(px(14.))
            .rounded(px(10.))
            .drag_over::<ExternalPaths>(|s, _, _, _| s.bg(ca(ACCENT, 0.1)))
            .on_drop(|paths: &ExternalPaths, _, cx| add(paths.paths(), cx))
            .when(s.folders.is_empty(), |el| {
                el.child(
                    div()
                        .flex()
                        .flex_col()
                        .items_center()
                        .gap(px(6.))
                        .py(px(22.))
                        .rounded(px(10.))
                        .border_1()
                        .border_dashed()
                        .border_color(c(BORDER_SUBTLE))
                        .text_size(px(12.5))
                        .text_color(c(TEXT_SECONDARY))
                        .child(icon("folder-plus").size(px(22.)).text_color(c(TEXT_MUTED)))
                        .child("Add the folder your anime is in, or drop it here"),
                )
            })
            .children(listed)
            .child(
                div()
                    .flex()
                    .gap(px(8.))
                    .child(button("add-folder", "folder-plus", "Add folders…").on_click(|_, _, cx| browse(cx)))
                    .when(any_offline, |el| {
                        el.child(button("retry", "refresh-cw", "Try the offline ones now").on_click(|_, _, cx| session::retry_offline(cx)))
                    }),
            );
        let scanning = store::activity_entity(cx).read(cx).scanning();
        let rescan = button("rescan", "refresh-cw", if scanning { "Scanning…" } else { "Rescan" })
            .when(scanning, |el| el.opacity(0.6))
            .when(!scanning, |el| el.on_click(|_, _, cx| session::rescan(cx)));
        let every: [(u32, SharedString); 5] =
            [(0, "Never".into()), (10, "10 min".into()), (30, "30 min".into()), (60, "1 hour".into()), (180, "3 hours".into())];
        vec![
            used,
            Group {
                title: "Library",
                rows: vec![
                    Row::wide("Folders", "New, renamed and deleted files show up by themselves.", folders),
                    Row::new("Rescan", "Reads every folder again and matches every file again.", rescan),
                    Row::wide("Files", "Say which anime a file is when Tora doesn't know, or got it wrong.", files),
                ],
            },
            Group {
                title: "Network folders",
                rows: vec![Row::new(
                    "Scan network folders",
                    "A network drive often doesn't say when its server changed something, so it is looked at this often.",
                    segmented("network", every, &s.settings.library_network_rescan_minutes, |n, cx| {
                        session::change_settings(cx, |s| s.library_network_rescan_minutes = n)
                    }),
                )],
            },
        ]
    }
}
