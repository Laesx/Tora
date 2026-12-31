//! Back / forward, like a browser's (port of `src/app/navigation.ts` and `useNavHistory.ts`).

use serde::{Deserialize, Serialize};

use super::seasons::SeasonKey;
use super::watchlist::View;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Tab {
    NowPlaying,
    #[default]
    Watchlist,
    Torrents,
    Seasons,
    Schedule,
    Search,
    History,
    Stats,
}

impl Tab {
    /// Sidebar order (Ctrl+1–8)
    pub const ALL: [Self; 8] = [
        Self::NowPlaying,
        Self::Watchlist,
        Self::Torrents,
        Self::Seasons,
        Self::Schedule,
        Self::Search,
        Self::History,
        Self::Stats,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::NowPlaying => "Now Playing",
            Self::Watchlist => "Anime List",
            Self::Torrents => "Torrents",
            Self::Seasons => "Seasons",
            Self::Schedule => "Schedule",
            Self::Search => "Search",
            Self::History => "History",
            Self::Stats => "Stats",
        }
    }

    /// Extra search words of its "Go to" command
    pub fn keywords(self) -> &'static [&'static str] {
        match self {
            Self::NowPlaying => &["playing", "player", "dashboard"],
            Self::Watchlist => &["list", "library"],
            Self::Torrents => &["nyaa", "download", "rss", "feed"],
            Self::Seasons => &["seasonal", "browse"],
            Self::Schedule => &["airing", "calendar", "timetable"],
            Self::Search => &["anilist", "find"],
            Self::History => &["watched", "scrobbles"],
            Self::Stats => &["statistics", "activity", "backlog"],
        }
    }

    /// The roadmap phase that brings it; `None` when it is here
    pub fn arrives_in(self) -> Option<u8> {
        match self {
            Self::Watchlist | Self::NowPlaying | Self::Seasons | Self::Search | Self::Schedule => None,
            Self::History | Self::Stats => Some(5),
            Self::Torrents => Some(6),
        }
    }
}

/// A page over the tab, which stays as it is underneath.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Sheet {
    Anime(i64),
    Saga(i64),
}

impl Sheet {
    pub fn anime(self) -> i64 {
        match self {
            Self::Anime(id) | Self::Saga(id) => id,
        }
    }
}

/// What the tabs show, apart from the anime list.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Pages {
    /// `None`: the one that airs now
    pub season: Option<SeasonKey>,
    /// What was searched on the tracker
    pub search: String,
    /// The Schedule: weeks from this one
    pub week: i32,
}

/// What the user would call "the page": enough to bring it back.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Location {
    pub tab: Tab,
    /// What the anime list shows
    pub list: View,
    pub pages: Pages,
    pub sheet: Option<Sheet>,
    /// The anime open in the drawer
    pub drawer: Option<i64>,
    pub scroll: f32,
}

impl Location {
    /// The same page, wherever it was scrolled to
    fn same_page(&self, other: &Self) -> bool {
        let (a, b) = (&self.pages, &other.pages);
        let tab = match self.tab {
            Tab::Watchlist => self.list == other.list,
            Tab::Seasons => a.season == b.season,
            Tab::Search => a.search == b.search,
            Tab::Schedule => a.week == b.week,
            _ => true,
        };
        self.tab == other.tab && self.sheet == other.sheet && self.drawer == other.drawer && tab
    }
}

const MAX_ENTRIES: usize = 10;

#[derive(Default)]
pub struct History {
    back: Vec<Location>,
    forward: Vec<Location>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    Back,
    Forward,
}

/// `loc` on top, replacing a top entry for the same page
fn push_onto(stack: &mut Vec<Location>, loc: Location) {
    stack.pop_if(|top| top.same_page(&loc));
    stack.push(loc);
    if stack.len() > MAX_ENTRIES {
        stack.remove(0);
    }
}

impl History {
    /// Before every jump, with the page being left.
    pub fn push(&mut self, leaving: Location) {
        push_onto(&mut self.back, leaving);
        self.forward.clear();
    }

    /// Goes back or forward from `current`; entries for the current page are skipped (a drawer opened and
    /// closed again).
    pub fn step(&mut self, dir: Direction, current: Location) -> Option<Location> {
        let (from, to) = match dir {
            Direction::Back => (&mut self.back, &mut self.forward),
            Direction::Forward => (&mut self.forward, &mut self.back),
        };
        while let Some(target) = from.pop() {
            if !target.same_page(&current) {
                push_onto(to, current);
                return Some(target);
            }
        }
        None
    }

    /// Forgets the newest back entries that are the current page (a drawer or a sheet was closed again).
    pub fn drop_same(&mut self, current: &Location) {
        while self.back.pop_if(|top| top.same_page(current)).is_some() {}
    }

    pub fn clear(&mut self) {
        *self = Self::default();
    }

    pub fn can(&self, dir: Direction) -> bool {
        !match dir {
            Direction::Back => &self.back,
            Direction::Forward => &self.forward,
        }
        .is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(tab: Tab, drawer: Option<i64>, scroll: f32) -> Location {
        Location { tab, drawer, scroll, ..Default::default() }
    }

    #[test]
    fn back_and_forward_return_to_the_page_that_was_left() {
        let mut h = History::default();
        h.push(at(Tab::Watchlist, None, 300.));
        h.push(at(Tab::Seasons, None, 0.));
        let seasons = h.step(Direction::Back, at(Tab::Stats, None, 0.)).unwrap();
        assert_eq!(seasons.tab, Tab::Seasons);
        let list = h.step(Direction::Back, seasons.clone()).unwrap();
        assert_eq!((list.tab, list.scroll), (Tab::Watchlist, 300.));
        assert!(!h.can(Direction::Back));
        assert_eq!(h.step(Direction::Forward, list).unwrap(), seasons);
        assert_eq!(h.step(Direction::Forward, seasons).unwrap().tab, Tab::Stats);
        assert!(!h.can(Direction::Forward));
    }

    #[test]
    fn a_jump_forgets_forward() {
        let mut h = History::default();
        h.push(at(Tab::Watchlist, None, 0.));
        let list = h.step(Direction::Back, at(Tab::Stats, None, 0.)).unwrap();
        assert!(h.can(Direction::Forward));
        h.push(list);
        assert!(!h.can(Direction::Forward));
    }

    #[test]
    fn entries_for_the_current_page_are_skipped() {
        let mut h = History::default();
        h.push(at(Tab::Stats, None, 0.));
        h.push(at(Tab::Watchlist, None, 0.));
        // The drawer opened (pushing the list) and closed again
        let back = h.step(Direction::Back, at(Tab::Watchlist, None, 50.)).unwrap();
        assert_eq!(back.tab, Tab::Stats);
    }

    #[test]
    fn closing_what_was_opened_leaves_no_way_back_to_the_same_page() {
        let mut h = History::default();
        let sheet = |sheet| Location { sheet: Some(sheet), ..at(Tab::Watchlist, None, 0.) };
        h.push(at(Tab::Watchlist, None, 10.));
        h.push(sheet(Sheet::Anime(1)));
        // From the saga of 1 back to the list with one close
        h.drop_same(&at(Tab::Watchlist, None, 10.));
        assert_eq!(h.step(Direction::Back, at(Tab::Watchlist, None, 10.)).unwrap().sheet, Some(Sheet::Anime(1)));
        let mut h = History::default();
        h.push(at(Tab::Watchlist, None, 10.));
        h.drop_same(&at(Tab::Watchlist, None, 90.));
        assert!(!h.can(Direction::Back));
    }

    #[test]
    fn the_same_page_is_kept_once_and_the_stack_is_short() {
        let mut h = History::default();
        for scroll in [1., 2., 3.] {
            h.push(at(Tab::Watchlist, None, scroll));
        }
        assert_eq!(h.back.len(), 1);
        assert_eq!(h.back[0].scroll, 3.);
        for id in 0..30 {
            h.push(at(Tab::Watchlist, Some(id), 0.));
        }
        assert_eq!(h.back.len(), MAX_ENTRIES);
        h.drop_same(&at(Tab::Watchlist, Some(29), 7.));
        assert_eq!(h.back.last().unwrap().drawer, Some(28));
    }
}
