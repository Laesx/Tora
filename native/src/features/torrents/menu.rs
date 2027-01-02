//! What can be done with a release.

use gpui::{App, ClipboardItem, Pixels, Point, Window};
use gpui_component::menu::PopupMenuItem;
use tora_core::torrents::board::{AnimeReleaseCard, BoardRelease};
use tora_core::torrents::config::{FilterAction, TorrentFilter};
use tora_core::torrents::query::quote_value;

use super::rules;
use crate::model::torrents::{group_query, only_group, request};
use crate::store::{self, nav, toast, torrents, Tone};
use crate::ui::popup;
use crate::ui::scale::px;
use crate::ui::theme::*;
use crate::ui::widgets::{icon, open_link};

fn copy(text: String, what: &str, cx: &mut App) {
    cx.write_to_clipboard(ClipboardItem::new_string(text));
    toast(cx, Tone::Info, format!("{what} copied"));
}

fn item(name: &'static str, color: gpui::Hsla, label: String, act: impl Fn(&mut Window, &mut App) + 'static) -> PopupMenuItem {
    use gpui::Styled as _;
    PopupMenuItem::new(label).icon(icon(name).text_color(color)).on_click(move |_, window, cx| act(window, cx))
}

pub fn open(at: Point<Pixels>, card: AnimeReleaseCard, r: BoardRelease, window: &mut Window, cx: &mut App) {
    popup::open(at, window, cx, move |menu, _, cx| {
        let get = request(&r, &card);
        let mut menu = menu
            .min_w(px(240.))
            .item(item("download", c(ACCENT), "Download now".into(), move |_, cx| torrents::download(vec![get.clone()], cx)));
        if !r.magnet_url.is_empty() {
            let link = r.magnet_url.clone();
            menu = menu.item(item("magnet", c(TEXT_SECONDARY), "Copy magnet link".into(), move |_, cx| {
                copy(link.clone(), "Magnet link", cx)
            }));
        }
        let name = r.title.clone();
        menu = menu.item(item("copy", c(TEXT_SECONDARY), "Copy name".into(), move |_, cx| copy(name.clone(), "Name", cx)));
        if !r.view_url.is_empty() {
            let url = r.view_url.clone();
            menu = menu.item(item("external-link", c(TEXT_SECONDARY), "Open release page".into(), move |_, cx| open_link(&url, cx)));
        }
        if let Some(group) = r.group.clone() {
            menu = menu.separator();
            if let Some(id) = card.anime_id {
                let now = store::torrents(cx).fansubs(id).to_vec();
                let has = now.iter().any(|g| g.eq_ignore_ascii_case(&group));
                if !(has && now.len() == 1) {
                    let g = group.clone();
                    menu = menu.item(item("pin", c(ACCENT), format!("Only {group} for this anime"), move |_, cx| {
                        torrents::set_fansubs(id, vec![g.clone()], cx)
                    }));
                }
                if !now.is_empty() {
                    let (mut next, g) = (now.clone(), group.clone());
                    let label = if has {
                        next.retain(|n| !n.eq_ignore_ascii_case(&g));
                        format!("No longer {group} for this anime")
                    } else {
                        next.push(g);
                        format!("{group} when {} has none", now.last().cloned().unwrap_or_default())
                    };
                    let name = if has { "pin-off" } else { "plus" };
                    menu = menu.item(item(name, c(ACCENT), label, move |_, cx| torrents::set_fansubs(id, next.clone(), cx)));
                }
            }
            let first = store::torrents(cx).rules.as_ref().and_then(|r| r.priority.tiers.first().and_then(|t| only_group(&t.query)));
            if !first.is_some_and(|g| g.eq_ignore_ascii_case(&group)) {
                let g = group.clone();
                menu = menu.item(item("arrow-up-to-line", c(EMERALD_400), format!("Prefer {group} everywhere"), move |_, cx| {
                    torrents::prefer(&g, cx)
                }));
            }
            let g = group.clone();
            menu = menu.item(item("eye-off", c(ROSE_400), format!("Hide {group} everywhere"), move |_, cx| torrents::hide_group(&g, cx)));
        }
        let (query, anime) = (like(&r), card.anime_id);
        menu = menu.separator().item(item("funnel", c(AMBER_400), "New filter from this release…".into(), move |window, cx| {
            let filter = TorrentFilter {
                id: 0,
                name: String::new(),
                enabled: true,
                action: FilterAction::Discard,
                query: query.clone(),
                anime_ids: anime.into_iter().collect(),
            };
            rules::edit_filter(filter, window, cx)
        }));
        if let Some(id) = card.anime_id.filter(|id| store::list(cx).get(*id).is_some()) {
            menu = menu.item(item("panel-right-open", c(ACCENT), "Anime details".into(), move |_, cx| nav::open_drawer(id, cx)));
        }
        menu
    });
}

/// A query for releases like this one.
fn like(r: &BoardRelease) -> String {
    let mut parts = Vec::new();
    parts.extend(r.group.as_deref().map(group_query));
    parts.extend(r.traits.resolution.map(|n| format!("res:{n}")));
    parts.extend(r.traits.codec.as_ref().map(|codec| format!("codec:{codec}")));
    if parts.is_empty() {
        parts.push(quote_value(&r.title));
    }
    parts.join(" ")
}
