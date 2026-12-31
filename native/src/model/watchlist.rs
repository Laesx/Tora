//! Which anime the list shows, and in what order (port of `useWatchlist.ts`).

use std::collections::{HashMap, HashSet};

use serde::{Deserialize, Serialize};
use tora_core::db::AnimeEntry;

use super::filters::Filters;
use super::fuzzy::{Query, Record};
use super::sort::{self, SortContext, SortDir, SortKey};
use super::status::Status;
use super::titles::TitleLanguage;

/// The part of the list that is shown when nothing is searched for.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Scope {
    Status(Status),
    All,
    /// One of the tracker's custom lists
    Custom(String),
}

impl Default for Scope {
    fn default() -> Self {
        Self::Status(Status::Current)
    }
}

impl Scope {
    /// The tabs of the toolbar (Alt+1–6)
    pub const TABS: [Self; 6] = [
        Self::Status(Status::Current),
        Self::Status(Status::Planning),
        Self::Status(Status::Completed),
        Self::Status(Status::Paused),
        Self::Status(Status::Dropped),
        Self::All,
    ];

    pub fn label(&self) -> &str {
        match self {
            Self::Status(s) => s.label(),
            Self::All => "All Anime",
            Self::Custom(name) => name,
        }
    }
}

/// What the list shows: a page for Back / Forward.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct View {
    pub scope: Scope,
    pub search: String,
    pub filters: Filters,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SortPrefs {
    pub key: SortKey,
    pub dir: SortDir,
    /// All Anime and custom lists show their anime grouped by status
    pub group: bool,
}

impl Default for SortPrefs {
    fn default() -> Self {
        Self { key: SortKey::Updated, dir: SortDir::Desc, group: false }
    }
}

impl SortPrefs {
    /// Picks a sort: a new one starts in its natural direction, the same one flips.
    pub fn pick(&mut self, key: SortKey) {
        self.dir = if key == self.key { self.dir.flipped() } else { key.natural_dir() };
        self.key = key;
    }
}

/// An entry before its pending +1 / −1: it is sorted and grouped by this until the change is saved.
#[derive(Clone, Debug, PartialEq)]
pub struct Snapshot {
    pub status: String,
    pub progress: u32,
    pub updated_at: i64,
}

/// An entry's custom lists.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Membership {
    pub lists: Vec<String>,
    pub hidden: bool,
}

/// Everything the selection depends on besides the view.
pub struct Inputs<'a> {
    pub list: &'a [AnimeEntry],
    /// One per entry of `list`
    pub records: &'a [Record],
    pub snapshots: &'a HashMap<i64, Snapshot>,
    pub membership: &'a HashMap<i64, Membership>,
    pub language: TitleLanguage,
    pub skip_op_ed: bool,
    pub now: i64,
}

/// A run of anime (indexes into the list), under a heading when the list is grouped.
#[derive(Clone, Debug, PartialEq)]
pub struct Group {
    pub status: Option<Status>,
    pub items: Vec<usize>,
}

impl Inputs<'_> {
    fn hidden(&self, a: &AnimeEntry) -> bool {
        self.membership.get(&a.id).is_some_and(|m| m.hidden)
    }

    fn status(&self, a: &AnimeEntry) -> Option<Status> {
        Status::parse(self.snapshots.get(&a.id).map_or(&a.user_status, |s| &s.status))
    }

    fn in_scope(&self, scope: &Scope, a: &AnimeEntry) -> bool {
        match scope {
            Scope::All => true,
            Scope::Status(tab) => !self.hidden(a) && self.status(a).is_some_and(|s| s.tab() == *tab),
            Scope::Custom(name) => self.membership.get(&a.id).is_some_and(|m| m.lists.contains(name)),
        }
    }

    /// A search covers every list and is always grouped by status; the filters apply to both.
    pub fn select(&self, view: &View, sort: &SortPrefs) -> Vec<Group> {
        let query = Query::new(&view.search);
        let searching = !view.search.trim().is_empty();
        let mut items: Vec<usize> = (0..self.list.len())
            .filter(|&i| {
                let a = &self.list[i];
                let found = if searching { self.records[i].score(&query).is_some() } else { self.in_scope(&view.scope, a) };
                found && view.filters.accepts(a, self.now)
            })
            .collect();
        sort::sort(&mut items, self.list, sort.key, sort.dir, |a| {
            let before = self.snapshots.get(&a.id);
            SortContext {
                progress: before.map_or(a.user_progress, |s| s.progress),
                updated_at: before.map_or(a.updated_at, |s| s.updated_at),
                title: self.language.title(a),
                skip_op_ed: self.skip_op_ed,
                now: self.now,
            }
        });
        if !searching && !(sort.group && can_group(view)) {
            return vec![Group { status: None, items }];
        }
        let mut groups: Vec<Group> =
            Status::GROUPS.map(|status| Group { status: Some(status), items: Vec::new() }).into();
        groups.push(Group { status: None, items: Vec::new() });
        for i in items {
            let status = self.status(&self.list[i]);
            groups.iter_mut().find(|g| g.status == status).unwrap().items.push(i);
        }
        groups.retain(|g| !g.items.is_empty());
        groups
    }

    /// Entries per tab, in the order of [`Scope::TABS`].
    pub fn counts(&self) -> [usize; 6] {
        let mut by_status: HashMap<Status, usize> = HashMap::new();
        for a in self.list.iter().filter(|a| !self.hidden(a)) {
            if let Some(s) = Status::parse(&a.user_status) {
                *by_status.entry(s.tab()).or_default() += 1;
            }
        }
        Scope::TABS.map(|tab| match tab {
            Scope::Status(s) => by_status.get(&s).copied().unwrap_or(0),
            _ => self.list.len(),
        })
    }

    /// The tab that shows an anime when nothing is searched for.
    pub fn home(&self, a: &AnimeEntry) -> Scope {
        match Status::parse(&a.user_status) {
            Some(s) if !self.hidden(a) => Scope::Status(s.tab()),
            _ => Scope::All,
        }
    }
}

/// Views that mix statuses can be grouped.
pub fn can_group(view: &View) -> bool {
    view.search.trim().is_empty() && !matches!(view.scope, Scope::Status(_))
}

/// How many entries each custom list has.
pub fn list_counts(membership: &HashMap<i64, Membership>, present: &HashSet<i64>) -> HashMap<String, usize> {
    let mut counts = HashMap::new();
    for (_, m) in membership.iter().filter(|(id, _)| present.contains(id)) {
        for name in &m.lists {
            *counts.entry(name.clone()).or_default() += 1;
        }
    }
    counts
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::test_entries::entry;

    struct Data {
        list: Vec<AnimeEntry>,
        records: Vec<Record>,
        snapshots: HashMap<i64, Snapshot>,
        membership: HashMap<i64, Membership>,
    }

    impl Data {
        fn new(entries: &[(i64, &str, &str)]) -> Self {
            let list: Vec<AnimeEntry> = entries
                .iter()
                .map(|(id, title, status)| AnimeEntry { user_status: status.to_string(), updated_at: *id, ..entry(*id, title) })
                .collect();
            let records = list.iter().map(Record::anime).collect();
            Self { list, records, snapshots: HashMap::new(), membership: HashMap::new() }
        }

        fn inputs(&self) -> Inputs<'_> {
            Inputs {
                list: &self.list,
                records: &self.records,
                snapshots: &self.snapshots,
                membership: &self.membership,
                language: TitleLanguage::Romaji,
                skip_op_ed: false,
                now: 0,
            }
        }

        fn ids(&self, view: &View, sort: &SortPrefs) -> Vec<(Option<Status>, Vec<i64>)> {
            let ids = |g: Group| (g.status, g.items.iter().map(|i| self.list[*i].id).collect());
            self.inputs().select(view, sort).into_iter().map(ids).collect()
        }
    }

    fn sample() -> Data {
        Data::new(&[
            (1, "Frieren", "CURRENT"),
            (2, "Bleach", "REPEATING"),
            (3, "Naruto", "PLANNING"),
            (4, "Frieren Movie", "COMPLETED"),
        ])
    }

    fn view(scope: Scope, search: &str) -> View {
        View { scope, search: search.into(), ..Default::default() }
    }

    #[test]
    fn rewatching_shows_under_watching() {
        let d = sample();
        assert_eq!(d.ids(&View::default(), &SortPrefs::default()), [(None, vec![2, 1])]);
        assert_eq!(d.inputs().counts(), [2, 1, 1, 0, 0, 4]);
    }

    #[test]
    fn a_search_covers_every_list_grouped_by_status() {
        let d = sample();
        let found = d.ids(&view(Scope::Status(Status::Planning), "frieren"), &SortPrefs::default());
        assert_eq!(found, [(Some(Status::Current), vec![1]), (Some(Status::Completed), vec![4])]);
        assert!(d.ids(&view(Scope::All, "nothing like it"), &SortPrefs::default()).is_empty());
    }

    #[test]
    fn only_mixed_views_are_grouped() {
        let d = sample();
        let grouped = SortPrefs { group: true, ..Default::default() };
        assert_eq!(d.ids(&View::default(), &grouped).len(), 1);
        let all = d.ids(&view(Scope::All, ""), &grouped);
        assert_eq!(all.iter().map(|g| g.0.unwrap()).collect::<Vec<_>>(), [
            Status::Current,
            Status::Repeating,
            Status::Planning,
            Status::Completed
        ]);
    }

    #[test]
    fn hidden_entries_leave_the_status_tabs_only() {
        let mut d = sample();
        d.membership.insert(1, Membership { lists: vec!["Best".into()], hidden: true });
        assert_eq!(d.ids(&View::default(), &SortPrefs::default()), [(None, vec![2])]);
        assert_eq!(d.ids(&view(Scope::Custom("Best".into()), ""), &SortPrefs::default()), [(None, vec![1])]);
        assert_eq!(d.ids(&view(Scope::All, ""), &SortPrefs::default())[0].1.len(), 4);
        assert_eq!(d.inputs().counts()[0], 1);
        assert_eq!(d.inputs().home(&d.list[0]), Scope::All);
        assert_eq!(d.inputs().home(&d.list[1]), Scope::Status(Status::Current));
    }

    #[test]
    fn a_pending_step_keeps_its_place_and_tab() {
        let mut d = sample();
        d.list[0].user_status = "COMPLETED".into();
        d.list[0].updated_at = 99;
        d.snapshots.insert(1, Snapshot { status: "CURRENT".into(), progress: 0, updated_at: 1 });
        assert_eq!(d.ids(&View::default(), &SortPrefs::default()), [(None, vec![2, 1])]);
    }

    #[test]
    fn picking_a_sort_again_flips_it() {
        let mut sort = SortPrefs::default();
        sort.pick(SortKey::Title);
        assert_eq!(sort.dir, SortDir::Asc);
        sort.pick(SortKey::Title);
        assert_eq!(sort.dir, SortDir::Desc);
    }
}
