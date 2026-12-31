//! The version, the data, the season rules and the backups of the settings.

use gpui::{div, prelude::*, px, App, Context, FontWeight, SharedString};
use gpui_component::spinner::Spinner;
use gpui_component::Sizable as _;
use tora_core::app::AppInfo;
use tora_core::db::SettingsBackupInfo;
use tora_core::updates::{relations_info, RelationsInfo};

use super::playback::toggle;
use super::{button, Group, Row, Settings};
use crate::model::dates::now_unix;
use crate::model::format::{bytes, grouped, relative};
use crate::store::{self, session, toast, torrents, Tone};
use crate::ui::dialogs::ask;
use crate::ui::theme::*;
use crate::ui::widgets::{open_link, text_button};

const RELEASES: &str = "https://github.com/Laesx/Tora/releases";
/// Backups listed at first
const FEW: usize = 5;

/// Read when the settings open.
#[derive(Default)]
pub struct Facts {
    pub app: Option<AppInfo>,
    pub memory: Option<u64>,
    relations: Option<RelationsInfo>,
    checking: bool,
    backups: Vec<SettingsBackupInfo>,
    all_backups: bool,
}

fn restored(result: Result<tora_core::db::AppSettings, String>, cx: &mut App) {
    match result {
        Ok(settings) => {
            session::set_settings(settings, cx);
            session::reload_folders(cx);
            torrents::load(false, cx);
            torrents::load_client(cx);
            toast(cx, Tone::Success, "The settings are back");
        }
        Err(e) => toast(cx, Tone::Error, format!("The backup could not be restored: {e}")),
    }
}

impl Settings {
    pub(super) fn refresh_facts(&mut self, cx: &mut Context<Self>) {
        let view = cx.weak_entity();
        let work = |core: std::sync::Arc<tora_core::app::AppCore>| async move {
            let app = core.app_info().await?;
            core.blocking(move |db| {
                Ok((app, tora_core::system::memory_used(), relations_info(), db.list_settings_backups().unwrap_or_default()))
            })
            .await
        };
        store::run(cx, work, move |facts, cx| {
            let _ = view.update(cx, |this, cx| {
                if let Ok((app, memory, relations, backups)) = facts {
                    let all_backups = this.facts.all_backups;
                    this.facts =
                        Facts { app: Some(app), memory, relations: Some(relations), checking: this.facts.checking, backups, all_backups };
                    cx.notify();
                }
            });
        });
    }

    fn check_relations(&mut self, cx: &mut Context<Self>) {
        self.facts.checking = true;
        cx.notify();
        let view = cx.weak_entity();
        store::run(cx, |core| async move { core.update_relations().await }, move |found, cx| {
            match found {
                // The event says it
                Ok(Some(_)) => {}
                Ok(None) => toast(cx, Tone::Success, "The season rules are up to date"),
                Err(e) => toast(cx, Tone::Error, format!("The season rules could not be updated: {}", torrents::short(&e))),
            }
            let _ = view.update(cx, |this, cx| {
                this.facts.checking = false;
                this.refresh_facts(cx);
                cx.notify();
            });
        });
    }

    pub(super) fn about(&mut self, cx: &mut Context<Self>) -> Vec<Group> {
        let s = store::session(cx);
        let (dates, check) = (s.dates(), s.settings.check_updates_on_startup);
        let facts = &self.facts;
        let app = facts.app.as_ref();
        let folder = app.map(|a| a.data_dir.clone()).unwrap_or_default();
        let version = div()
            .flex()
            .items_center()
            .gap(px(12.))
            .child(div().text_size(px(13.)).font_weight(FontWeight::BOLD).child(concat!("Tora Preview ", env!("CARGO_PKG_VERSION"))))
            .child(button("releases", "external-link", "Releases").on_click(|_, _, cx| open_link(RELEASES, cx)));
        let size = app.map(|a| format!("{} · {}", bytes(a.db_size_bytes), a.data_dir)).unwrap_or_default();
        let rules: SharedString = facts
            .relations
            .as_ref()
            .map_or(String::new(), |r| {
                format!("{} rules of {} that say which season an episode number belongs to.", grouped(r.rule_count as u64), dates.fuzzy(&r.last_modified))
            })
            .into();
        let update = if facts.checking {
            Spinner::new().small().into_any_element()
        } else {
            button("relations", "refresh-cw", "Look for newer ones")
                .on_click(cx.listener(|this, _, _, cx| this.check_relations(cx)))
                .into_any_element()
        };
        let now = now_unix();
        let shown = if facts.all_backups { facts.backups.len() } else { FEW };
        let backups = facts.backups.iter().take(shown).enumerate().map(|(i, b)| {
            let (file, when) = (b.file_name.clone(), dates.exact(b.created_at));
            div()
                .flex()
                .items_center()
                .gap(px(12.))
                .py(px(3.))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(div().text_size(px(12.5)).font_weight(FontWeight::SEMIBOLD).child(format!("{when} · {}", relative(b.created_at, now, false))))
                        .child(div().truncate().text_size(px(11.)).text_color(c(TEXT_MUTED)).child(b.summary.clone())),
                )
                .child(button(("restore", i), "rotate-ccw", "Restore").on_click(move |_, window, cx| {
                    let file = file.clone();
                    let act = move |cx: &mut App| {
                        let file = file.clone();
                        store::run(cx, |core| async move { core.blocking(move |db| db.restore_settings_backup(&file)).await }, restored)
                    };
                    let title = format!("Restore the settings of {when}?");
                    ask(title, "The settings of now are backed up first. Your list and your account stay as they are.", "Restore", false, act, window, cx)
                }))
        });
        let backups: Vec<_> = backups.collect();
        let more = facts.backups.len() > FEW && !facts.all_backups;
        let none = backups.is_empty();
        let list = div()
            .flex()
            .flex_col()
            .gap(px(6.))
            .children(backups)
            .when(none, |el| el.child(div().text_size(px(12.)).text_color(c(TEXT_MUTED)).child("There is none yet.")))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .pt(px(4.))
                    .child(button("backup-now", "archive", "Back up now").on_click(cx.listener(|_, _, _, cx| {
                        let view = cx.weak_entity();
                        store::run(cx, |core| async move { core.blocking(|db| db.backup_settings_now()).await }, move |saved, cx| {
                            match saved {
                                Ok(_) => toast(cx, Tone::Success, "The settings are backed up"),
                                Err(e) => toast(cx, Tone::Error, format!("The settings could not be backed up: {e}")),
                            }
                            let _ = view.update(cx, |this, cx| this.refresh_facts(cx));
                        });
                    })))
                    .when(more, |el| {
                        el.child(text_button("all-backups", "Show all").on_click(cx.listener(|this, _, _, cx| {
                            this.facts.all_backups = true;
                            cx.notify();
                        })))
                    }),
            );
        vec![
            Group {
                title: "Tora",
                rows: vec![
                    Row::new("Version", "A preview of the new Tora, next to the one you know.", version),
                    Row::new(
                        "Your data",
                        size,
                        button("data-folder", "folder-open", "Open").on_click(move |_, _, cx| store::actions::reveal(folder.clone(), cx)),
                    ),
                ],
            },
            Group {
                title: "Season rules",
                rows: vec![
                    Row::new("Season rules", rules, update),
                    Row::new(
                        "Look for new rules at startup",
                        "",
                        toggle("check-startup", check, |s, on| s.check_updates_on_startup = on),
                    ),
                ],
            },
            Group {
                title: "Backups",
                rows: vec![Row::wide(
                    "Backups of the settings",
                    "Made when Tora starts and when something changed, at most once an hour. The newest 20 are kept.",
                    list,
                )],
            },
        ]
    }
}
