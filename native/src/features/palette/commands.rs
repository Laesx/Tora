//! What the palette can do besides opening an anime: the commands, and the actions on one anime.

use std::rc::Rc;

use gpui::{App, Hsla, SharedString, Window};
use tora_core::db::BatchAnimeUpdatePatch;
use tora_core::trackers::TrackerFeature;

use crate::app::{keymap, shell, sidebar};
use crate::features::anime_menu::{confirm_delete, status_icon};
use crate::features::settings::{Section, OPTIONS};
use crate::features::watchlist::list_view::set_mode;
use crate::model::edits::Edit;
use crate::model::fuzzy::Record;
use crate::model::navigation::{Direction, Sheet, Tab};
use crate::model::rows::Mode;
use crate::model::status::Status;
use crate::model::watchlist::{Scope, View};
use crate::store::session::{account_name, tracker_label};
use crate::store::{self, actions, list, nav, prefs, session};
use crate::ui::scale;
use crate::ui::theme::*;

type Act = Rc<dyn Fn(&mut Window, &mut App)>;

#[derive(Clone)]
pub struct Command {
    /// Its name among the recent ones; empty: not remembered
    pub id: String,
    pub label: SharedString,
    /// Extra words it is found by
    pub words: &'static [&'static str],
    pub icon: &'static str,
    /// Keys, or what it concerns
    pub hint: Option<String>,
    /// The palette stays open (+1 can be pressed again)
    pub stay: bool,
    /// The icon's own color
    pub color: Option<Hsla>,
    /// Shown in red: it takes something away
    pub danger: bool,
    pub run: Act,
}

impl Command {
    fn new(id: impl Into<String>, icon: &'static str, label: impl Into<SharedString>, run: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        Self { id: id.into(), label: label.into(), words: &[], icon, hint: None, stay: false, color: None, danger: false, run: Rc::new(run) }
    }

    fn words(mut self, words: &'static [&'static str]) -> Self {
        self.words = words;
        self
    }

    fn hint(mut self, hint: Option<String>) -> Self {
        self.hint = hint;
        self
    }

    fn color(mut self, color: Hsla) -> Self {
        self.color = Some(color);
        self
    }

    pub fn record(&self) -> Record {
        Record::new([self.label.as_ref()], self.words.iter().copied())
    }
}

/// Shows an anime in the list and opens it: `details` in the panel, else the chosen way.
pub fn open(id: i64, details: bool, cx: &mut App) {
    if !store::nav(cx).on_list() {
        nav::open_tab(Tab::Watchlist, cx);
    } else if !store::list(cx).shown().any(|a| a.id == id) {
        nav::remember(cx);
    }
    list::reveal(id, cx);
    if details { nav::open_drawer(id, cx) } else { nav::open_anime(id, false, cx) }
}

/// Looks for something on the tracker, in the Search tab.
pub fn search_tracker(text: &str, cx: &App) -> Command {
    let what = text.to_string();
    Command::new("", "compass", format!("Search {} for “{text}”", session(cx).tracker_name()), move |_, cx| {
        nav::search(what.clone(), cx)
    })
}

fn show_view(view: View, cx: &mut App) {
    nav::to_list(cx);
    list::show(cx, |v| *v = view.clone());
}

/// Every command, in the order they are listed.
pub fn all(cx: &App) -> Vec<Command> {
    let s = session(cx);
    let l = store::list(cx);
    let nav = store::nav(cx);
    let key = |id: &str| keymap::hint(id, cx);
    let mut all = Vec::new();
    let tab_keys: Vec<_> = keymap::shortcuts().into_iter().filter(|s| s.group == "Tabs").map(|s| s.id).collect();
    for (i, tab) in Tab::ALL.into_iter().enumerate() {
        if sidebar::unavailable(tab, cx).is_none() {
            let go = Command::new(format!("go-{i}"), sidebar::tab_icon(tab), format!("Go to {}", tab.label()), move |_, cx| {
                nav::open_tab(tab, cx)
            });
            all.push(go.words(tab.keywords()).hint(key(tab_keys[i])));
        }
    }
    if nav.can(Direction::Back) {
        let go = Command::new("back", "arrow-left", "Go Back", |_, cx| nav::go(Direction::Back, cx));
        all.push(go.words(&["previous", "history", "return"]).hint(key("back")));
    }
    if nav.can(Direction::Forward) {
        let go = Command::new("forward", "arrow-right", "Go Forward", |_, cx| nav::go(Direction::Forward, cx));
        all.push(go.words(&["next", "history"]).hint(key("forward")));
    }
    let rescan =
        Command::new("rescan", "hard-drive", "Rescan Library Folders", |_, cx| session::rescan(cx))
            .words(&["scan", "refresh", "files", "disk"])
            .hint(key("rescan"));
    all.extend(Some(rescan).filter(|_| store::prefs(cx).library));
    if s.signed_in() {
        all.push(
            Command::new("sync", "refresh-cw", format!("Sync from {}", s.tracker_name()), |_, cx| session::sync_now(cx))
                .words(&["pull", "refresh", "tracker"])
                .hint(key("sync")),
        );
    }
    if let Some(undo) = l.last_undo() {
        all.push(Command::new("undo", "undo-2", format!("Undo: {undo}"), |_, cx| list::undo(cx)).hint(key("undo")));
    }
    all.push(
        Command::new("random", "shuffle", "Random Anime", |_, cx| {
            let ids = store::list(cx).shown_ids();
            if !ids.is_empty() {
                open(ids[crate::model::dates::random(ids.len())], false, cx);
            }
        })
        .words(&["shuffle", "pick"]),
    );
    for (i, scope) in Scope::TABS.into_iter().enumerate() {
        let label = format!("Show {}", scope.label());
        let keys = ["list_watching", "list_planning", "list_completed", "list_paused", "list_dropped", "list_all"][i];
        let view = View { scope, ..View::default() };
        all.push(Command::new(format!("scope-{i}"), "tv", label, move |_, cx| show_view(view.clone(), cx)).hint(key(keys)));
    }
    for name in &l.list_names {
        let view = View { scope: Scope::Custom(name.clone()), ..View::default() };
        all.push(
            Command::new(format!("list-{name}"), "list-checks", format!("Open List: {name}"), move |_, cx| {
                show_view(view.clone(), cx)
            })
            .words(&["custom list"]),
        );
    }
    for smart in &store::prefs(cx).smart_lists {
        let view = View { scope: Scope::All, filters: smart.filters.clone(), ..View::default() };
        all.push(
            Command::new(format!("smart-{}", smart.name), "funnel", format!("Open Smart List: {}", smart.name), move |_, cx| {
                show_view(view.clone(), cx)
            })
            .words(&["filter"]),
        );
    }
    for (mode, id, name, label) in [
        (Mode::Grid, "view_grid", "layout-grid", "View: Posters"),
        (Mode::Compact, "view_compact", "rows-3", "View: Compact Cards"),
        (Mode::Table, "view_table", "table-2", "View: Table"),
    ] {
        all.push(Command::new(id, name, label, move |_, cx| set_mode(mode, cx)).words(&["layout"]).hint(key(id)));
    }
    all.push(
        Command::new("dock", "panel-right", "Dock or Float Details", |_, cx| {
            prefs::edit(cx, |p| p.drawer_docked = !p.drawer_docked)
        })
        .words(&["drawer", "panel", "side"])
        .hint(key("dock")),
    );
    for (id, icon, label, run) in [
        ("zoom_in", "zoom-in", "Zoom In", (|cx| prefs::step_zoom(true, cx)) as fn(&mut App)),
        ("zoom_out", "zoom-out", "Zoom Out", |cx| prefs::step_zoom(false, cx)),
        ("zoom_reset", "search", "Normal Zoom", |cx| prefs::set_zoom(scale::DEFAULT, cx)),
    ] {
        let zoom = Command::new(id, icon, label, move |_, cx| run(cx));
        all.push(Command { stay: id != "zoom_reset", ..zoom.words(&["size", "scale", "larger", "smaller", "text"]).hint(key(id)) });
    }
    all.push(
        Command::new("monitor", "chart-line", "Performance Graph", |_, cx| crate::app::monitor::show(cx))
            .words(&["memory", "ram", "fps", "frames", "statistics"]),
    );
    for preset in &PRESETS {
        all.push(
            Command::new(format!("theme-{}", preset.id), "palette", format!("Theme: {}", preset.name), move |_, cx| {
                crate::features::settings::use_theme(preset, cx)
            })
            .words(if preset.dark { &["appearance", "color", "dark"] } else { &["appearance", "color", "light"] }),
        );
    }
    for account in s.accounts.iter().filter(|a| !a.active && a.signed_in) {
        let label = format!("Switch to {} ({})", account_name(account), tracker_label(&account.tracker, cx));
        let account = account.clone();
        all.push(
            Command::new(format!("account-{}-{}", account.tracker, account.user_id), "user", label, move |_, cx| {
                session::switch_account(&account, cx)
            })
            .words(&["account", "profile"]),
        );
    }
    all.push(
        Command::new("shortcuts", "keyboard", "Keyboard Shortcuts", shell::show_shortcuts)
            .words(&["keys", "hotkeys", "help"])
            .hint(key("shortcuts")),
    );
    all.push(
        Command::new("fullscreen", "monitor", "Full Screen", |window, _| window.toggle_fullscreen()).hint(key("fullscreen")),
    );
    for section in Section::ALL {
        all.push(
            Command::new(format!("settings-{}", section.label()), "settings", format!("Settings: {}", section.label()), move |_, cx| {
                nav::open_settings(section as usize, cx)
            })
            .words(&["preferences", "options"]),
        );
    }
    for option in OPTIONS {
        all.push(
            Command::new(format!("option-{}", option.label), "settings", format!("Settings: {}", option.label), move |_, cx| {
                nav::open_setting(option.section as usize, option.label, cx)
            })
            .words(option.words),
        );
    }
    all
}

/// Makes a typed edit.
pub fn apply(edit: &Edit, ids: Vec<i64>, cx: &mut App) {
    match edit {
        Edit::Score(score) => list::set_score(ids, *score, cx),
        Edit::Status(status) => list::set_status(ids, status.id(), cx),
        Edit::Progress(episode) => {
            let patch = BatchAnimeUpdatePatch { user_progress: Some(*episode), ..list::patch(ids) };
            list::batch(patch, &format!("episode {episode}"), cx)
        }
    }
}

/// What can be done with one anime, as in its menu.
pub fn for_anime(id: i64, cx: &App) -> Vec<Command> {
    let Some(a) = store::list(cx).get(id) else { return Vec::new() };
    let next = actions::next_episode(id, cx).unwrap_or(1);
    let progress = Some(format!("Ep {}/{}", a.user_progress, a.episodes.map_or("?".into(), |n| n.to_string())));
    let mut all = Vec::new();
    let act = |icon, label: &str, run: Box<dyn Fn(&mut Window, &mut App)>| Command::new("", icon, label.to_string(), run);
    if a.available_episodes.contains(&next) {
        let play = act("play", "Play Next Episode", Box::new(move |_, cx| actions::play_episode(id, next, cx)));
        all.push(play.hint(Some(format!("Ep {next} · on disk"))).color(c(ACCENT)));
    }
    if let Some(last) = a.available_episodes.iter().max().copied().filter(|last| *last != next) {
        let play = act("skip-forward", "Play Last Episode", Box::new(move |_, cx| actions::play_episode(id, last, cx)));
        all.push(play.hint(Some(format!("Ep {last}"))));
    }
    all.push(act("maximize-2", "Open Page", Box::new(move |_, cx| nav::open_sheet(Sheet::Anime(id), cx))).color(c(ACCENT)));
    all.push(act("panel-right-open", "Open Details", Box::new(move |_, cx| open(id, true, cx))).color(c(ACCENT)));
    all.push(act("network", "View Saga", Box::new(move |_, cx| nav::open_sheet(Sheet::Saga(id), cx))).color(c(ACCENT)));
    if a.episodes.is_none_or(|total| a.user_progress < total) {
        let step = act("plus", "+1 Episode", Box::new(move |_, cx| list::step(id, 1, cx)));
        all.push(Command { stay: true, ..step.hint(progress.clone()).color(c(EMERALD_400)) });
    }
    if a.user_progress > 0 {
        let step = act("minus", "−1 Episode", Box::new(move |_, cx| list::step(id, -1, cx)));
        all.push(Command { stay: true, ..step.hint(progress) });
    }
    for status in Status::ALL.into_iter().filter(|s| s.id() != a.user_status) {
        let label = if status == Status::Repeating { "Start Rewatch".into() } else { format!("Move to {}", status.label()) };
        let go = act(status_icon(status), &label, Box::new(move |_, cx| list::set_status(vec![id], status.id(), cx)));
        all.push(go.color(status_color(status.id())));
    }
    if store::prefs(cx).torrents {
        all.push(act("magnet", "Search Torrents", Box::new(move |_, cx| nav::search_torrents(id, cx))).color(c(SKY_400)));
    }
    if actions::has_folder(a, cx) {
        all.push(act("folder-open", actions::OPEN_FOLDER, Box::new(move |_, cx| actions::open_folder(id, cx))).color(c(AMBER_400)));
    }
    let page = format!("Open on {}", session(cx).tracker_name());
    all.push(act("external-link", &page, Box::new(move |_, cx| actions::open_page(id, cx))));
    all.push(act("copy", "Copy Title", Box::new(move |_, cx| actions::copy_titles(&[id], cx))));
    if session(cx).supports(TrackerFeature::CustomLists) {
        let on = store::list(cx).membership(id);
        for name in &store::list(cx).list_names {
            let (is_on, list_name) = (on.lists.contains(name), name.clone());
            let label = if is_on { format!("Remove from {name}") } else { format!("Add to {name}") };
            let icon = if is_on { "list-minus" } else { "list-checks" };
            let toggle = act(icon, &label, Box::new(move |_, cx| list::toggle_list(&[id], &list_name, !is_on, cx)));
            all.push(toggle.color(c(ACCENT)));
        }
    }
    let delete = act("trash", "Delete from List…", Box::new(move |window, cx| confirm_delete(vec![id], window, cx)));
    all.push(Command { danger: true, ..delete });
    all
}
