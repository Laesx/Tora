//! The torrents board: what the feeds or a search found, what is ticked, and the rules behind it.

use std::collections::HashSet;
use std::rc::Rc;

use gpui::App;
use tora_core::app::AppCore;
use tora_core::db::Database;
use tora_core::events::AutoDownload;
use tora_core::torrents::board::TorrentBoard;
use tora_core::torrents::config::{
    self, BoardOptions, FansubOverride, FilterAction, PriorityConfig, PriorityTier, SearchFeed, TorrentFeed, TorrentFilter,
};
use tora_core::torrents::client::{detect_app, DetectedApp};
use tora_core::torrents::remote::{RemoteClientInfo, RemoteClientInput};
use tora_core::torrents::DownloadRequest;

use super::{list, nav, run, toast, torrents_entity, Tone};
use crate::model::format::{plural, unreachable};
use crate::model::torrents::{group_query, only_group, Choices, TorrentsPage};

/// The feeds and rules, as saved.
#[derive(Clone)]
pub struct Rules {
    pub feeds: Vec<TorrentFeed>,
    pub searches: Vec<SearchFeed>,
    pub filters: Vec<TorrentFilter>,
    pub priority: PriorityConfig,
    pub fansubs: Vec<FansubOverride>,
    pub options: BoardOptions,
}

/// Where torrents go: the app of this computer, or the qBittorrent of another one.
#[derive(Default)]
pub struct Client {
    pub app: Option<DetectedApp>,
    /// Its address (without what may be a key) and how it is signed in to; never a secret
    pub remote: Option<RemoteClientInfo>,
    pub testing: bool,
    /// Its version, or why it can't be reached
    pub answer: Option<Result<String, String>>,
}

#[derive(Default)]
pub struct Torrents {
    pub client: Client,
    pub board: Option<Rc<TorrentBoard>>,
    pub rules: Option<Rc<Rules>>,
    pub choices: Choices,
    /// Being asked for
    pub loading: bool,
    pub sending: bool,
    pub error: Option<String>,
    /// What the board was asked for, and for which account
    asked: Option<(TorrentsPage, u64)>,
    /// The list it was made with
    list: u64,
    waiting: bool,
    /// Only the newest answer counts
    turn: u64,
}

impl Torrents {
    pub fn fansubs(&self, anime: i64) -> &[String] {
        self.rules
            .as_ref()
            .and_then(|r| r.fansubs.iter().find(|f| f.anime_id == anime))
            .map_or(&[], |f| f.groups.as_slice())
    }
}

fn edit(cx: &mut App, change: impl FnOnce(&mut Torrents)) {
    torrents_entity(cx).update(cx, |t, cx| {
        change(t);
        cx.notify();
    });
}

pub fn choose(cx: &mut App, change: impl FnOnce(&mut Choices)) {
    edit(cx, |t| change(&mut t.choices));
}

fn read_rules(db: &Database) -> Result<Rules, String> {
    Ok(Rules {
        feeds: config::load_feeds(db)?,
        searches: config::load_search_feeds(db)?,
        filters: config::load_filters(db)?,
        priority: config::load_priority(db)?,
        fansubs: config::load_fansubs(db)?,
        options: config::load_board_options(db)?,
    })
}

/// What the tab shows (parts don't matter: the board stays the same).
fn wanted(cx: &App) -> (TorrentsPage, u64) {
    let page = TorrentsPage { part: Default::default(), ..super::nav(cx).pages.torrents.clone() };
    (page, super::list(cx).account)
}

/// Asks for the board when it isn't the one the tab shows, and again a moment after the list changed. For
/// the tab, while it is drawn. General feeds are never fetched here.
pub fn ensure(cx: &mut App) {
    let revision = super::list(cx).revision;
    let want = wanted(cx);
    let t = super::torrents(cx);
    if t.asked.as_ref() != Some(&want) {
        let switched = t.asked.as_ref().is_some_and(|(_, account)| *account != want.1);
        edit(cx, |t| {
            if switched {
                *t = Torrents { turn: t.turn, client: std::mem::take(&mut t.client), ..Torrents::default() };
            }
            t.board = None;
            t.error = None;
        });
        load(false, cx);
    } else if t.list != revision && !t.waiting && !t.loading {
        // Several edits in a row are one reading
        edit(cx, |t| t.waiting = true);
        cx.spawn(async move |cx| {
            cx.background_executor().timer(std::time::Duration::from_millis(400)).await;
            cx.update(|cx| {
                edit(cx, |t| t.waiting = false);
                load(false, cx);
            });
        })
        .detach();
    }
}

/// `force`: fetches the feeds (or the search) again.
pub fn load(force: bool, cx: &mut App) {
    let want = wanted(cx);
    let revision = super::list(cx).revision;
    let source = want.0.source();
    let mut turn = 0;
    edit(cx, |t| {
        t.turn += 1;
        turn = t.turn;
        t.loading = true;
        t.asked = Some(want);
        t.list = revision;
    });
    let work = move |core: std::sync::Arc<AppCore>| async move {
        let rules = core.blocking(read_rules).await?;
        let board = tora_core::torrents::get_board(core.db.clone(), core.torrents.clone(), source, force).await?;
        Ok::<_, String>((rules, board))
    };
    run(cx, work, move |found, cx| {
        if super::torrents(cx).turn != turn {
            return;
        }
        if let Ok((_, board)) = &found {
            if force && !board.errors.is_empty() {
                toast(cx, Tone::Error, board.errors.iter().map(|e| short(e)).collect::<Vec<_>>().join(" · "));
            }
        }
        edit(cx, |t| {
            t.loading = false;
            match found {
                Ok((rules, board)) => {
                    t.rules = Some(Rc::new(rules));
                    t.board = Some(Rc::new(board));
                    t.error = None;
                }
                Err(e) => t.error = Some(short(&e)),
            }
        });
    });
}

/// A failed request says its whole address and cause; the site is enough.
pub fn short(error: &str) -> String {
    unreachable(error).unwrap_or_else(|| error.to_string())
}

/// The background refresh fetched the feeds.
pub fn refreshed(cx: &mut App) {
    if super::torrents(cx).asked.as_ref().is_some_and(|(page, _)| page.search.is_none()) {
        load(false, cx);
    }
}

pub fn auto_downloaded(result: AutoDownload, cx: &mut App) {
    if result.count > 0 {
        toast(cx, Tone::Success, format!("Sent {} to your torrent app: {}", plural(result.count, "new episode"), result.titles.join(", ")));
    }
    if !result.failed.is_empty() {
        toast(cx, Tone::Error, format!("Not downloaded: {}", result.failed.join(" · ")));
    }
    list::reload(result.bound_anime_ids, cx);
    refreshed(cx);
}

/// Hands releases to the torrent app.
pub fn download(requests: Vec<DownloadRequest>, cx: &mut App) {
    if requests.is_empty() || super::torrents(cx).sending {
        return;
    }
    edit(cx, |t| t.sending = true);
    let work = move |core: std::sync::Arc<AppCore>| async move {
        tora_core::torrents::download_releases(core.db.clone(), core.torrents.clone(), requests).await
    };
    run(cx, work, |sent, cx| {
        edit(cx, |t| t.sending = false);
        let sent = match sent {
            Ok(sent) => sent,
            Err(e) => return toast(cx, Tone::Error, format!("The download failed: {}", short(&e))),
        };
        let (ok, failed): (Vec<_>, Vec<_>) = sent.results.into_iter().partition(|r| r.ok);
        if !ok.is_empty() {
            let app = if sent.app.label.is_empty() { "the system's torrent app" } else { sent.app.label.as_str() };
            // What the result adds: qBittorrent chose the folder, and why
            let remote = sent.app.source == "remote";
            let notes: HashSet<_> =
                ok.iter().filter(|_| remote).filter_map(|r| r.message.split_once(" (").map(|(_, note)| note.trim_end_matches(')').to_string())).collect();
            let notes = if notes.is_empty() { String::new() } else { format!(" ({})", notes.into_iter().collect::<Vec<_>>().join(", ")) };
            toast(cx, Tone::Success, format!("Sent {} to {app}{notes}", plural(ok.len(), "torrent")));
        }
        if !failed.is_empty() {
            let why: HashSet<_> = failed.iter().map(|r| short(&r.message)).collect();
            let why = why.into_iter().collect::<Vec<_>>().join(" · ");
            toast(cx, Tone::Error, format!("{} not sent: {why}", plural(failed.len(), "torrent")));
        }
        let keys: HashSet<_> = ok.into_iter().map(|r| r.key).collect();
        choose(cx, |c| c.ticked.retain(|key, _| !keys.contains(key)));
        list::reload(sent.bound_anime_ids, cx);
        load(false, cx);
    });
}

// ---------------------------------------------------------------------------------------------------------
// Where they go

pub fn load_client(cx: &mut App) {
    let path = super::session(cx).settings.torrent_app_path.clone();
    let work = |core: std::sync::Arc<AppCore>| async move {
        let app = core.blocking(move |_| Ok(detect_app(&path))).await?;
        Ok::<_, String>((app, core.torrent_remote().await?))
    };
    run(cx, work, |found, cx| match found {
        Ok((app, remote)) => edit(cx, |t| {
            t.client.app = Some(app);
            t.client.remote = Some(remote);
        }),
        Err(e) => toast(cx, Tone::Error, format!("The torrent app could not be looked up: {e}")),
    });
}

/// `None` for the address or the secret keeps what is saved.
pub fn save_remote(cx: &mut App, change: impl FnOnce(&mut RemoteClientInput)) {
    let Some(now) = super::torrents(cx).client.remote.as_ref() else { return };
    let mut input = RemoteClientInput { url: None, auth: now.auth, username: now.username.clone(), secret: None };
    change(&mut input);
    run(cx, |core| async move { core.save_torrent_remote(input).await }, |saved, cx| match saved {
        Ok(remote) => edit(cx, |t| {
            t.client.remote = Some(remote);
            t.client.answer = None;
        }),
        Err(e) => toast(cx, Tone::Error, format!("The connection could not be saved: {e}")),
    });
}

pub fn test_remote(cx: &mut App) {
    if super::torrents(cx).client.testing {
        return;
    }
    edit(cx, |t| (t.client.testing, t.client.answer) = (true, None));
    run(cx, |core| async move { core.test_torrent_remote().await }, |answer, cx| {
        edit(cx, |t| (t.client.testing, t.client.answer) = (false, Some(answer.map_err(|e| short(&e)))));
    });
}

// ---------------------------------------------------------------------------------------------------------
// The rules

/// Saves something of the rules, then shows the board they make.
fn save(what: &'static str, work: impl FnOnce(&Database) -> Result<(), String> + Send + 'static, cx: &mut App) {
    run(cx, move |core| async move { core.blocking(work).await }, move |saved, cx| {
        if let Err(e) = saved {
            toast(cx, Tone::Error, format!("The {what} could not be saved: {e}"));
        }
        load(false, cx);
    });
}

/// Shows the change at once and saves it.
fn change<T: Clone + Send + 'static>(
    cx: &mut App,
    what: &'static str,
    part: fn(&mut Rules) -> &mut T,
    act: impl FnOnce(&mut T),
    store: fn(&Database, T) -> Result<T, String>,
) {
    let Some(mut rules) = super::torrents(cx).rules.as_deref().cloned() else { return };
    act(part(&mut rules));
    let value = part(&mut rules).clone();
    edit(cx, |t| t.rules = Some(Rc::new(rules)));
    save(what, move |db| store(db, value).map(|_| ()), cx);
}

pub fn feeds(cx: &mut App, act: impl FnOnce(&mut Vec<TorrentFeed>)) {
    change(cx, "feeds", |r| &mut r.feeds, act, config::save_feeds);
}

pub fn searches(cx: &mut App, act: impl FnOnce(&mut Vec<SearchFeed>)) {
    change(cx, "search feeds", |r| &mut r.searches, act, config::save_search_feeds);
}

pub fn filters(cx: &mut App, act: impl FnOnce(&mut Vec<TorrentFilter>)) {
    change(cx, "filters", |r| &mut r.filters, act, config::save_filters);
}

pub fn priority(cx: &mut App, act: impl FnOnce(&mut PriorityConfig)) {
    change(cx, "release priority", |r| &mut r.priority, act, config::save_priority);
}

pub fn options(cx: &mut App, act: impl FnOnce(&mut BoardOptions)) {
    change(cx, "options", |r| &mut r.options, act, config::save_board_options);
}

pub fn set_fansubs(anime: i64, groups: Vec<String>, cx: &mut App) {
    edit(cx, |t| {
        let Some(rules) = &mut t.rules else { return };
        let all = &mut Rc::make_mut(rules).fansubs;
        match all.iter_mut().find(|f| f.anime_id == anime) {
            Some(f) => f.groups = groups.clone(),
            None => all.push(FansubOverride { anime_id: anime, groups: groups.clone() }),
        }
        all.retain(|f| !f.groups.is_empty());
    });
    save("release groups", move |db| config::set_anime_fansubs(db, anime, groups).map(|_| ()), cx);
}

/// A number no item has yet.
pub fn free_id(ids: impl Iterator<Item = i64>) -> i64 {
    ids.max().unwrap_or(0) + 1
}

/// The group before every other one.
pub fn prefer(group: &str, cx: &mut App) {
    let query = group_query(group);
    let name = group.to_string();
    priority(cx, move |p| {
        p.tiers.retain(|t| only_group(&t.query).is_none_or(|g| !g.eq_ignore_ascii_case(&name)));
        let id = free_id(p.tiers.iter().map(|t| t.id));
        p.tiers.insert(0, PriorityTier { id, query, enabled: true });
    });
    toast(cx, Tone::Success, format!("{group} comes first now"));
}

/// Never shows releases of the group.
pub fn hide_group(group: &str, cx: &mut App) {
    let (name, query) = (format!("Hide {group}"), group_query(group));
    let label = group.to_string();
    filters(cx, move |all| {
        let id = free_id(all.iter().map(|f| f.id));
        all.push(TorrentFilter { id, name, enabled: true, action: FilterAction::Discard, query, anime_ids: Vec::new() });
    });
    super::toast_with(cx, format!("Releases by {label} are hidden"), "See filters", |cx| {
        nav::alter(|p| p.torrents.part = crate::model::torrents::Part::Rules, cx)
    });
}
