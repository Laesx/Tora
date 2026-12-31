//! Where torrents go, which folder they are saved in, and how often the feeds are read.

use gpui::{div, prelude::*, px, App, Context, Div, FontWeight, SharedString, Window};
use gpui_component::input::Input;
use gpui_component::spinner::Spinner;
use gpui_component::Sizable as _;
use tora_core::db::PathMapping;
use tora_core::torrents::remote::RemoteAuth;

use super::fields::Text;
use super::playback::toggle;
use super::{button, switch, Group, Row, Settings};
use crate::store::{self, prefs, session, torrents};
use crate::ui::theme::*;
use crate::ui::widgets::{icon, icon_button, segmented};

const REMOTE: &str = "remote";

fn turn(on: bool, cx: &mut App) {
    prefs::edit(cx, |p| p.torrents = on);
    if !on {
        session::change_settings(cx, |s| s.torrent_auto_download = false);
        if store::nav(cx).tab == crate::model::navigation::Tab::Torrents {
            store::nav::open_tab(crate::model::navigation::Tab::Watchlist, cx);
            store::nav::open_settings(super::Section::Torrents as usize, cx);
        }
    }
}

/// How the app was found.
fn found(source: &str) -> &'static str {
    match source {
        "custom" => "The one you chose",
        "association" => "It opens .torrent files on this computer",
        "none" => "Whatever opens torrents on this computer. It can't be told where to save them",
        _ => "Found on this computer",
    }
}

fn pick_app(cx: &mut App) {
    let options = gpui::PathPromptOptions { files: true, directories: false, multiple: false, prompt: Some("Choose".into()) };
    let picked = cx.prompt_for_paths(options);
    cx.spawn(async move |cx| {
        if let Ok(Ok(Some(paths))) = picked.await {
            if let Some(path) = paths.first() {
                let path = path.to_string_lossy().into_owned();
                cx.update(|cx| use_app(path, cx));
            }
        }
    })
    .detach();
}

fn use_app(path: String, cx: &mut App) {
    session::change_settings(cx, |s| s.torrent_app_path = path);
    torrents::load_client(cx);
}

/// The settings remember one half of a pair at a time.
fn map(index: usize, change: impl FnOnce(&mut PathMapping), cx: &mut App) {
    session::change_settings(cx, |s| {
        let all = &mut s.torrent_path_mappings;
        if index == all.len() {
            all.push(PathMapping { local: String::new(), remote: String::new() });
        }
        if let Some(m) = all.get_mut(index) {
            change(m);
        }
        all.retain(|m| !(m.local.trim().is_empty() && m.remote.trim().is_empty()));
    })
}

/// Keys of the fields and what each of them saves: one pair of functions for every row there can be.
macro_rules! pairs {
    ($($n:literal),*) => {
        [$((
            concat!("map-local-", $n),
            concat!("map-remote-", $n),
            (|text, cx| map($n, |m| m.local = text, cx)) as fn(String, &mut App),
            (|text, cx| map($n, |m| m.remote = text, cx)) as fn(String, &mut App),
        )),*]
    };
}

type Pair = (&'static str, &'static str, fn(String, &mut App), fn(String, &mut App));
const PAIRS: [Pair; 8] = pairs!(0, 1, 2, 3, 4, 5, 6, 7);

impl Settings {
    pub(super) fn torrents(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Vec<Group> {
        let on = store::prefs(cx).torrents;
        let mut groups = vec![Group {
            title: "Torrents",
            rows: vec![Row::new(
                "Torrents",
                "The tab with new releases, and the searches from an anime. Off, nothing is downloaded by itself either.",
                switch("torrents-on", "Torrents", on, turn),
            )],
        }];
        if !on {
            return groups;
        }
        let s = store::session(cx).settings.clone();
        let remote = s.torrent_send_to == REMOTE;
        let to = [("app".to_string(), "This computer's app".into()), (REMOTE.to_string(), "Another qBittorrent".into())];
        let mut rows = vec![Row::new(
            "Send torrents to",
            "Another qBittorrent is one you reach by its Web UI: a server, a NAS or a seedbox.",
            segmented("send-to", to, &s.torrent_send_to, |to, cx| session::change_settings(cx, |s| s.torrent_send_to = to)),
        )];
        if remote {
            rows.extend(self.remote(window, cx));
        } else {
            rows.push(self.local_app(&s.torrent_app_path, cx));
        }
        let category = Text {
            key: "torrent-category",
            label: "Category",
            value: s.torrent_category.clone(),
            placeholder: "None",
            save: |text, cx| session::change_settings(cx, |s| s.torrent_category = text),
        };
        rows.push(Row::new(
            "Category",
            "qBittorrent files them under it.",
            div().w(px(200.)).child(self.text(category, window, cx)),
        ));
        groups.push(Group { title: "Torrent app", rows });

        let folder = Text {
            key: "torrent-folder",
            label: "Download folder",
            value: s.torrent_download_folder.clone(),
            placeholder: "Where the torrent app puts them",
            save: |text, cx| {
                session::change_settings(cx, |s| s.torrent_download_folder = text);
                session::reload_folders(cx);
            },
        };
        let mut rows = vec![
            Row::wide(
                "Download folder",
                "For anime without a folder of their own. It becomes a library folder.",
                self.path(folder, true, window, cx),
            ),
            Row::new(
                "A folder for each anime",
                "Named after the anime, inside the download folder.",
                toggle("torrent-subfolder", s.torrent_create_subfolder, |s, on| s.torrent_create_subfolder = on),
            ),
        ];
        if remote {
            rows.push(self.mappings(&s.torrent_path_mappings, window, cx));
        }
        groups.push(Group { title: "Folders", rows });

        let every: [(u32, SharedString); 6] = [
            (0, "Never".into()),
            (15, "15 min".into()),
            (30, "30 min".into()),
            (60, "1 hour".into()),
            (180, "3 hours".into()),
            (360, "6 hours".into()),
        ];
        groups.push(Group {
            title: "Feeds",
            rows: vec![
                Row::new(
                    "Refresh the feeds",
                    "Besides when you ask for it.",
                    segmented("feed-minutes", every, &s.torrent_refresh_minutes, |n, cx| {
                        session::change_settings(cx, |s| s.torrent_refresh_minutes = n)
                    }),
                ),
                Row::new(
                    "Download new episodes by themselves",
                    "After each refresh, what would be ticked is sent to the torrent app.",
                    toggle("torrent-auto", s.torrent_auto_download, |s, on| s.torrent_auto_download = on),
                )
                .under(s.torrent_refresh_minutes > 0),
            ],
        });
        groups
    }

    fn local_app(&self, chosen: &str, cx: &App) -> Row {
        let app = store::torrents(cx).client.app.as_ref();
        let (name, hint) = app.map_or(("Looking for it…".into(), ""), |a| (a.label.clone(), found(&a.source)));
        let path = app.map(|a| a.path.clone()).unwrap_or_default();
        Row::wide(
            "Torrent app",
            hint,
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .child(icon("download").size(px(16.)).text_color(c(ACCENT)))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(div().text_size(px(13.)).font_weight(FontWeight::SEMIBOLD).child(name))
                        .when(!path.is_empty(), |el| {
                            el.child(div().truncate().text_size(px(11.)).text_color(c(TEXT_MUTED)).child(path))
                        }),
                )
                .child(button("torrent-app", "folder-open", "Choose…").on_click(|_, _, cx| pick_app(cx)))
                .when(!chosen.is_empty(), |el| {
                    el.child(button("torrent-app-auto", "rotate-ccw", "Find it").on_click(|_, _, cx| use_app(String::new(), cx)))
                }),
        )
    }

    /// The connection. The address and the secret are only ever written: the address may hold a key.
    fn remote(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Vec<Row> {
        let client = &store::torrents(cx).client;
        let Some(now) = client.remote.clone() else { return Vec::new() };
        let (testing, answer) = (client.testing, client.answer.clone());
        let address = Text {
            key: "remote-url",
            label: "Address",
            value: String::new(),
            placeholder: "http://server:8080",
            save: |text, cx| torrents::save_remote(cx, |r| r.url = Some(text)),
        };
        let hint: SharedString = if now.has_url {
            format!("Saved: {}. Type another one to replace it.", now.url).into()
        } else {
            "Of qBittorrent's Web UI, or a client proxy address of qui.".into()
        };
        let mut rows = vec![Row::wide("Address", hint, self.secret(address, false, window, cx))];
        let ways = [
            (RemoteAuth::None, "Nothing".into()),
            (RemoteAuth::ApiKey, "API key".into()),
            (RemoteAuth::Login, "Name and password".into()),
        ];
        rows.push(Row::new(
            "Sign in with",
            match now.auth {
                RemoteAuth::None => "For a qui address, or a qBittorrent that lets this network in.",
                RemoteAuth::ApiKey => "qBittorrent 5.2 and newer can make one.",
                RemoteAuth::Login => "The ones of the Web UI.",
            },
            segmented("remote-auth", ways, &now.auth, |auth, cx| torrents::save_remote(cx, |r| r.auth = auth)),
        ));
        let secret_hint = if now.has_secret { "Saved. Type another one to replace it." } else { "" };
        let secret = |label| Text {
            key: "remote-secret",
            label,
            value: String::new(),
            placeholder: "",
            save: |text, cx| torrents::save_remote(cx, |r| r.secret = Some(text)),
        };
        let field = |input: Input| div().w(px(240.)).child(input);
        match now.auth {
            RemoteAuth::None => {}
            RemoteAuth::ApiKey => {
                let input = self.secret(secret("API key"), true, window, cx);
                rows.push(Row::new("API key", secret_hint, field(input)).under(true));
            }
            RemoteAuth::Login => {
                let name = Text {
                    key: "remote-name",
                    label: "Name",
                    value: now.username.clone(),
                    placeholder: "admin",
                    save: |text, cx| torrents::save_remote(cx, |r| r.username = text),
                };
                let name = self.text(name, window, cx);
                rows.push(Row::new("Name", "", field(name)).under(true));
                let input = self.secret(secret("Password"), true, window, cx);
                rows.push(Row::new("Password", secret_hint, field(input)).under(true));
            }
        }
        let (hint, color): (SharedString, _) = match &answer {
            None => ("Asks qBittorrent for its version.".into(), c(TEXT_MUTED)),
            Some(Ok(version)) => (format!("Connected to qBittorrent {version}").into(), c(EMERALD_400)),
            Some(Err(e)) => (e.clone().into(), c(ROSE_400)),
        };
        rows.push(Row::wide(
            "Connection",
            "",
            div()
                .flex()
                .items_center()
                .gap(px(12.))
                .child(if testing {
                    Spinner::new().small().into_any_element()
                } else {
                    button("remote-test", "plug", "Test it")
                        .when(!now.has_url, |el| el.opacity(0.45))
                        .when(now.has_url, |el| el.on_click(|_, _, cx| torrents::test_remote(cx)))
                        .into_any_element()
                })
                .child(div().flex_1().min_w_0().text_size(px(12.)).text_color(color).child(hint)),
        ));
        rows
    }

    /// The same folder as this computer and as the server call it; the last row is for another one.
    fn mappings(&mut self, all: &[PathMapping], window: &mut Window, cx: &mut Context<Self>) -> Row {
        let shown = (all.len() + 1).min(PAIRS.len());
        let mut lines: Vec<Div> = Vec::new();
        for (i, (local, remote, save_local, save_remote)) in PAIRS.into_iter().take(shown).enumerate() {
            let now = all.get(i);
            let here = Text {
                key: local,
                label: "Folder on this computer",
                value: now.map(|m| m.local.clone()).unwrap_or_default(),
                placeholder: if cfg!(windows) { "Z:\\Anime" } else { "/Volumes/Anime" },
                save: save_local,
            };
            let there = Text {
                key: remote,
                label: "The same folder on the server",
                value: now.map(|m| m.remote.clone()).unwrap_or_default(),
                placeholder: "/data/anime",
                save: save_remote,
            };
            let here = self.text(here, window, cx);
            let there = self.text(there, window, cx);
            lines.push(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(div().flex_1().min_w_0().child(here))
                    .child(icon("arrow-right").flex_none().size(px(14.)).text_color(c(TEXT_MUTED)))
                    .child(div().flex_1().min_w_0().child(there))
                    .child(div().w(px(28.)).when(now.is_some(), |el| {
                        el.child(icon_button(("drop-map", i), "x", "Remove").on_click(move |_, _, cx| {
                            session::change_settings(cx, |s| {
                                if i < s.torrent_path_mappings.len() {
                                    s.torrent_path_mappings.remove(i);
                                }
                            })
                        }))
                    })),
            );
        }
        Row::wide(
            "The same folders on the server",
            "How this computer and the server call the same folder. Anime in a folder that isn't here go where qBittorrent puts them.",
            div().flex().flex_col().gap(px(8.)).children(lines),
        )
    }
}
