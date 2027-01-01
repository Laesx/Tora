//! Which page is shown, and Back / Forward over the pages before it.

use std::cell::Cell;
use std::rc::Rc;

use gpui::{App, Bounds, Corners, Pixels};

use super::{list_entity, nav_entity, prefs};
use crate::model::history::HistoryPage;
use crate::model::navigation::{Direction, History, Location, Pages, Sheet, Tab};
use crate::model::seasons::SeasonKey;
use crate::model::torrents::{search_title, Part, Search, TorrentsPage};

#[derive(Default)]
pub struct Nav {
    pub tab: Tab,
    /// What the other tabs show
    pub pages: Pages,
    /// The anime in the drawer
    pub drawer: Option<i64>,
    /// The page over the tab
    pub sheet: Option<Sheet>,
    /// Where the cover of the anime being opened is on screen: it glides into its page, which takes this
    pub glide: Option<Glide>,
    /// The cover flying back to its card, from a page that closes
    pub landing: Option<Landing>,
    pub settings: bool,
    /// The section Settings opens on
    pub settings_section: usize,
    /// The setting it was opened for (its label), taken by it
    pub setting: Option<&'static str>,
    history: History,
    /// How far the tab is scrolled (it says so, without a redraw)
    pub scroll: f32,
    /// Where the tab should scroll to, taken by it
    pub scroll_to: Option<f32>,
    /// A modifier held alone for a moment: its shortcuts are shown on what they open
    pub held: Option<Held>,
    pub palette: bool,
}

/// A cover on its way from a list into the anime's page.
#[derive(Clone)]
pub struct Glide {
    pub id: i64,
    pub from: Bounds<Pixels>,
    pub image: Option<std::sync::Arc<gpui::RenderImage>>,
}

/// A cover on its way from the anime's page back to its card. The list or season that shows the card leaves
/// its picture out meanwhile, and says where it is each time it draws it.
#[derive(Clone)]
pub struct Landing {
    pub id: i64,
    pub to: Rc<Cell<Option<Spot>>>,
}

#[derive(Clone, Copy)]
pub struct Spot {
    pub cover: Bounds<Pixels>,
    pub corners: Corners<Pixels>,
    /// What the card scrolls in
    pub within: Bounds<Pixels>,
}

impl Spot {
    /// Not scrolled out of sight.
    pub fn seen(&self) -> bool {
        self.cover.intersects(&self.within)
    }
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
        self.tab == Tab::Watchlist && !self.settings && self.sheet.is_none()
    }
}

fn here(cx: &App) -> Location {
    let nav = super::nav(cx);
    Location {
        tab: nav.tab,
        list: super::list(cx).view.clone(),
        pages: nav.pages.clone(),
        sheet: nav.sheet,
        drawer: nav.drawer,
        scroll: nav.scroll,
    }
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
    edit(cx, |nav| nav.history.push(leaving));
}

/// Something was closed: Back doesn't lead to the page it uncovers.
fn uncovered(cx: &mut App) {
    let current = here(cx);
    edit(cx, |nav| nav.history.drop_same(&current));
}

pub fn open_tab(tab: Tab, cx: &mut App) {
    let nav = super::nav(cx);
    if nav.tab == tab && !nav.settings && nav.sheet.is_none() {
        return;
    }
    if nav.tab != tab || nav.sheet.is_some() {
        remember(cx);
    }
    edit(cx, |nav| {
        nav.tab = tab;
        nav.settings = false;
        nav.sheet = None;
        nav.drawer = None;
    });
}

/// Another page of a tab, from wherever: a season, a search.
pub fn turn(tab: Tab, change: impl FnOnce(&mut Pages), cx: &mut App) {
    let mut pages = super::nav(cx).pages.clone();
    change(&mut pages);
    let nav = super::nav(cx);
    if nav.pages == pages {
        return open_tab(tab, cx);
    }
    remember(cx);
    edit(cx, |nav| {
        nav.tab = tab;
        nav.pages = pages;
        nav.settings = false;
        nav.sheet = None;
        nav.drawer = None;
        nav.scroll_to = Some(0.);
    });
}

/// The page changes by itself (another week, a filter): Back doesn't stop at every step.
pub fn alter(change: impl FnOnce(&mut Pages), cx: &mut App) {
    edit(cx, |nav| change(&mut nav.pages));
}

pub fn open_season(season: SeasonKey, cx: &mut App) {
    turn(Tab::Seasons, |p| p.season = Some(season), cx)
}

pub fn search(text: String, cx: &mut App) {
    turn(Tab::Search, |p| p.search = text, cx)
}

/// The history as `page` says; from another tab, or for one anime's episodes.
pub fn open_history(page: HistoryPage, cx: &mut App) {
    turn(Tab::History, |p| p.history = page, cx)
}

/// Torrents of an anime of the list, whatever the episode; its card comes first.
pub fn search_torrents(id: i64, cx: &mut App) {
    let Some(a) = super::list(cx).get(id) else { return };
    let search = Search { text: search_title(&a.title_romaji), anime: Some(id) };
    show_torrents(Part::Releases, |p| p.search = Some(search), cx)
}

/// The Torrents tab with something else in it.
pub fn show_torrents(part: Part, change: impl FnOnce(&mut TorrentsPage), cx: &mut App) {
    turn(
        Tab::Torrents,
        |p| {
            p.torrents.part = part;
            change(&mut p.torrents);
        },
        cx,
    )
}

/// The list, for another view of it: call before changing what it shows.
pub fn to_list(cx: &mut App) {
    if super::nav(cx).on_list() { remember(cx) } else { open_tab(Tab::Watchlist, cx) }
}

/// Opens an anime the way the user chose (its page, or the details), `other`: the other way.
pub fn open_anime(id: i64, other: bool, cx: &mut App) {
    let quick = super::session(cx).settings.open_anime_with == "quick_edit";
    // The details edit a list entry: there is only the page for anime that aren't on the list
    if quick != other && super::list(cx).get(id).is_some() {
        open_drawer(id, cx)
    } else {
        open_sheet(Sheet::Anime(id), cx)
    }
}

/// The key that opens an anime the other way also closes it: the details, or its page. Returns whether
/// there was something to close.
pub fn close_other(cx: &mut App) -> bool {
    let nav = super::nav(cx);
    let quick = super::session(cx).settings.open_anime_with == "quick_edit";
    match (nav.sheet, nav.drawer) {
        // The details are the usual way: the other one is the page
        (None, Some(id)) if quick => open_sheet(Sheet::Anime(id), cx),
        (_, Some(_)) => close_drawer(cx),
        (Some(Sheet::Anime(_)), None) => close_sheet(cx),
        _ => return false,
    }
    true
}

/// The cover of the closed page starts flying to its card (`None`: it arrived).
pub fn set_landing(landing: Option<Landing>, cx: &mut App) {
    nav_entity(cx).update(cx, |nav, cx| {
        nav.landing = landing;
        cx.notify();
    });
}

/// Like [`open_anime`]; its page takes the cover from where it is in the list.
pub fn open_anime_from(glide: Glide, other: bool, cx: &mut App) {
    let id = glide.id;
    nav_entity(cx).update(cx, |nav, _| nav.glide = Some(glide));
    open_anime(id, other, cx);
}

pub fn open_sheet(sheet: Sheet, cx: &mut App) {
    let nav = super::nav(cx);
    if nav.sheet == Some(sheet) && nav.drawer.is_none() && !nav.settings {
        return;
    }
    remember(cx);
    edit(cx, |nav| {
        nav.sheet = Some(sheet);
        nav.drawer = None;
        nav.settings = false;
    });
}

pub fn close_sheet(cx: &mut App) {
    if super::nav(cx).sheet.is_none() {
        return;
    }
    edit(cx, |nav| {
        nav.sheet = None;
        nav.drawer = None;
    });
    uncovered(cx);
}

pub fn open_drawer(id: i64, cx: &mut App) {
    let nav = super::nav(cx);
    if nav.drawer == Some(id) {
        return;
    }
    // Following the arrow keys, or another card while it is open: still one page to go back from
    if nav.drawer.is_none() {
        remember(cx);
    }
    edit(cx, |nav| nav.drawer = Some(id));
}

pub fn close_drawer(cx: &mut App) {
    if super::nav(cx).drawer.is_none() {
        return;
    }
    edit(cx, |nav| nav.drawer = None);
    uncovered(cx);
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
    let Location { tab, list, pages, sheet, drawer, scroll } = location;
    let drawer = drawer.filter(|id| super::list(cx).get(*id).is_some());
    list_entity(cx).update(cx, |l, cx| l.set_view(list, cx));
    edit(cx, |nav| {
        nav.tab = tab;
        nav.pages = pages;
        nav.sheet = sheet;
        nav.drawer = drawer;
        nav.settings = false;
        nav.scroll_to = Some(scroll);
    });
}

/// Another account's list: its pages mean nothing any more.
pub fn reset(cx: &mut App) {
    edit(cx, |nav| {
        nav.history.clear();
        nav.pages = Pages::default();
        nav.sheet = None;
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
