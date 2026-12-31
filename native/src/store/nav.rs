//! Which page is shown, and Back / Forward over the pages before it.

use gpui::App;

use super::{list_entity, nav_entity, prefs};
use crate::model::navigation::{Direction, History, Location, Tab};

#[derive(Default)]
pub struct Nav {
    pub tab: Tab,
    /// The anime in the drawer
    pub drawer: Option<i64>,
    /// Opening the drawer added a page: closing it takes that back
    drawer_pushed: bool,
    pub settings: bool,
    /// The section Settings opens on
    pub settings_section: usize,
    /// The setting it was opened for (its label), taken by it
    pub setting: Option<&'static str>,
    history: History,
    /// How far the list is scrolled (the list says so, without a redraw)
    pub scroll: f32,
    /// Where the list should scroll to, taken by it
    pub scroll_to: Option<f32>,
    /// A modifier held alone for a moment: its shortcuts are shown on what they open
    pub held: Option<Held>,
    pub palette: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Held {
    /// Cmd on the Mac, Ctrl elsewhere
    Secondary,
    Alt,
}

impl Nav {
    pub fn can(&self, dir: Direction) -> bool {
        self.history.can(dir)
    }

    /// Whether the list's own keys (arrows, typing) apply.
    pub fn on_list(&self) -> bool {
        self.tab == Tab::Watchlist && !self.settings
    }
}

fn here(cx: &App) -> Location {
    let nav = super::nav(cx);
    Location { tab: nav.tab, list: super::list(cx).view.clone(), drawer: nav.drawer, scroll: nav.scroll }
}

fn edit(cx: &mut App, change: impl FnOnce(&mut Nav)) {
    nav_entity(cx).update(cx, |nav, cx| {
        change(nav);
        cx.notify();
    });
    let location = here(cx);
    prefs::note(cx, |p| p.location = location);
}

/// Call before leaving a page for another one.
pub fn remember(cx: &mut App) {
    let leaving = here(cx);
    edit(cx, |nav| {
        nav.history.push(leaving);
        nav.drawer_pushed = false;
    });
}

pub fn open_tab(tab: Tab, cx: &mut App) {
    let nav = super::nav(cx);
    if nav.tab == tab && !nav.settings {
        return;
    }
    if nav.tab != tab {
        remember(cx);
    }
    edit(cx, |nav| {
        nav.tab = tab;
        nav.settings = false;
        nav.drawer = None;
    });
}

pub fn open_drawer(id: i64, cx: &mut App) {
    let nav = super::nav(cx);
    if nav.drawer == Some(id) {
        return;
    }
    // Following the arrow keys, or another card while it is open: still one page to go back from
    let pushed = nav.drawer.is_some() && nav.drawer_pushed;
    if !pushed {
        remember(cx);
    }
    edit(cx, |nav| {
        nav.drawer = Some(id);
        nav.drawer_pushed = true;
    });
}

pub fn close_drawer(cx: &mut App) {
    if super::nav(cx).drawer.is_none() {
        return;
    }
    edit(cx, |nav| {
        nav.drawer = None;
        if std::mem::take(&mut nav.drawer_pushed) {
            nav.history.drop_top();
        }
    });
}

pub fn open_settings(section: usize, cx: &mut App) {
    edit(cx, |nav| {
        nav.settings = true;
        nav.settings_section = section;
    });
}

/// Opens Settings on one of its options.
pub fn open_setting(section: usize, label: &'static str, cx: &mut App) {
    edit(cx, |nav| nav.setting = Some(label));
    open_settings(section, cx);
}

pub fn close_settings(cx: &mut App) {
    edit(cx, |nav| nav.settings = false);
}

pub fn go(dir: Direction, cx: &mut App) {
    if super::nav(cx).settings {
        return close_settings(cx);
    }
    let current = here(cx);
    let target = nav_entity(cx).update(cx, |nav, _| nav.history.step(dir, current));
    if let Some(target) = target {
        show(target, cx);
    }
}

/// Goes to `location` as it was.
pub fn show(location: Location, cx: &mut App) {
    let Location { tab, list, drawer, scroll } = location;
    let drawer = drawer.filter(|id| super::list(cx).get(*id).is_some());
    list_entity(cx).update(cx, |l, cx| l.set_view(list, cx));
    edit(cx, |nav| {
        nav.tab = tab;
        nav.drawer = drawer;
        nav.drawer_pushed = false;
        nav.settings = false;
        nav.scroll_to = Some(scroll);
    });
}

/// Another account's list: its pages mean nothing any more.
pub fn reset(cx: &mut App) {
    edit(cx, |nav| {
        nav.history.clear();
        nav.drawer = None;
        nav.scroll_to = Some(0.);
    });
}

/// The view changed itself (search typed, a status picked): only what is remembered for the next start.
pub fn note(cx: &mut App) {
    let location = here(cx);
    prefs::note(cx, |p| p.location = location);
}

pub fn set_held(held: Option<Held>, cx: &mut App) {
    if super::nav(cx).held != held {
        nav_entity(cx).update(cx, |nav, cx| {
            nav.held = held;
            cx.notify();
        });
    }
}

pub fn set_palette(open: bool, cx: &mut App) {
    if super::nav(cx).palette != open {
        nav_entity(cx).update(cx, |nav, cx| {
            nav.palette = open;
            cx.notify();
        });
    }
}
