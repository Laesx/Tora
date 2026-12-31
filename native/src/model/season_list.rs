//! What the Seasons tab shows of a season: formats, tags, order and groups (port of the filters of
//! `src/features/seasons`).

use std::cmp::Ordering;
use std::collections::{BTreeMap, HashMap, HashSet};

use serde::{Deserialize, Serialize};
use tora_core::trackers::SeasonalAnime;

use super::fuzzy::{Query, Record};
use super::sort::SortDir;
use super::status::Status;
use super::titles::TitleLanguage;

/// The first season the trackers have something for
pub const FIRST_YEAR: i32 = 1940;

pub const FORMATS: [&str; 7] = ["TV", "TV_SHORT", "ONA", "MOVIE", "OVA", "SPECIAL", "MUSIC"];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SeasonSort {
    #[default]
    Popularity,
    Airing,
    Score,
    Title,
}

impl SeasonSort {
    pub const ALL: [Self; 4] = [Self::Popularity, Self::Airing, Self::Score, Self::Title];

    pub fn label(self) -> &'static str {
        ["Popularity", "Airing date", "Score", "Title"][self as usize]
    }

    pub fn natural(self) -> SortDir {
        match self {
            Self::Popularity | Self::Score => SortDir::Desc,
            Self::Airing | Self::Title => SortDir::Asc,
        }
    }
}

/// Kept on this device.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SeasonPrefs {
    pub sort: SeasonSort,
    pub dir: SortDir,
    pub group: bool,
    /// Large cards with the synopsis
    pub extended: bool,
    pub formats: Vec<String>,
    pub not_on_list: bool,
}

impl Default for SeasonPrefs {
    fn default() -> Self {
        Self {
            sort: SeasonSort::Popularity,
            dir: SortDir::Desc,
            group: true,
            extended: false,
            formats: FORMATS[..4].iter().map(|f| f.to_string()).collect(),
            not_on_list: false,
        }
    }
}

impl SeasonPrefs {
    pub fn toggle_format(&mut self, format: &str) {
        match self.formats.iter().position(|f| f == format) {
            Some(i) => drop(self.formats.remove(i)),
            None => self.formats.push(format.into()),
        }
    }
}

/// Genres and tags to show only, or to hide.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Tags(BTreeMap<String, bool>);

impl Tags {
    /// `Some(true)`: only anime with it; `Some(false)`: none with it.
    pub fn of(&self, name: &str) -> Option<bool> {
        self.0.get(name).copied()
    }

    /// Only → hide → off
    pub fn cycle(&mut self, name: &str) {
        match self.of(name) {
            None => drop(self.0.insert(name.into(), true)),
            Some(true) => drop(self.0.insert(name.into(), false)),
            Some(false) => drop(self.0.remove(name)),
        }
    }

    pub fn remove(&mut self, name: &str) {
        self.0.remove(name);
    }

    pub fn clear(&mut self) {
        self.0.clear();
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn iter(&self) -> impl Iterator<Item = (&str, bool)> {
        self.0.iter().map(|(name, only)| (name.as_str(), *only))
    }

    fn lets(&self, a: &SeasonalAnime) -> bool {
        self.0.is_empty() || {
            let names: HashSet<&str> = names(a).collect();
            self.0.iter().all(|(name, only)| names.contains(name.as_str()) == *only)
        }
    }
}

/// The tags that say something about an anime, the strongest first; never a spoiler.
pub fn relevant_tags(a: &SeasonalAnime) -> Vec<&str> {
    let mut tags: Vec<_> = a.metadata.tags.iter().filter(|t| !t.is_spoiler && t.rank.unwrap_or(0) >= 50).collect();
    tags.sort_by_key(|t| std::cmp::Reverse(t.rank));
    tags.into_iter().map(|t| t.name.as_str()).filter(|n| !a.entry.genres.iter().any(|g| g == n)).collect()
}

fn names(a: &SeasonalAnime) -> impl Iterator<Item = &str> {
    a.entry.genres.iter().map(String::as_str).chain(relevant_tags(a))
}

/// A genre or tag of the season, and how many of its anime have it.
#[derive(Clone, Debug, PartialEq)]
pub struct TagOption {
    pub name: String,
    pub count: usize,
}

/// The genres, then the tags; the most frequent first.
pub fn tag_options(items: &[SeasonalAnime]) -> [Vec<TagOption>; 2] {
    let mut counts = [HashMap::<&str, usize>::new(), HashMap::new()];
    for a in items {
        for g in &a.entry.genres {
            *counts[0].entry(g).or_default() += 1;
        }
        for t in relevant_tags(a) {
            *counts[1].entry(t).or_default() += 1;
        }
    }
    counts.map(|counts| {
        let mut options: Vec<_> =
            counts.into_iter().map(|(name, count)| TagOption { name: name.into(), count }).collect();
        options.sort_by(|a, b| b.count.cmp(&a.count).then_with(|| a.name.cmp(&b.name)));
        options
    })
}

pub fn score(a: &SeasonalAnime) -> Option<u32> {
    a.entry.average_score.or(a.metadata.mean_score).filter(|s| *s > 0)
}

/// What is known comes first, whichever way it is sorted.
fn known_first<T: Ord>(a: Option<T>, b: Option<T>, dir: SortDir) -> Ordering {
    match (a, b) {
        (Some(a), Some(b)) if dir == SortDir::Desc => b.cmp(&a),
        (Some(a), Some(b)) => a.cmp(&b),
        (a, b) => b.is_some().cmp(&a.is_some()),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Part {
    /// No heading: everything
    All,
    Status(Status),
    NotOnList,
    NotInterested,
}

impl Part {
    pub fn label(self) -> &'static str {
        match self {
            Self::All => "",
            Self::Status(Status::Current) => "Watching",
            Self::Status(status) => status.label(),
            Self::NotOnList => "Not on my list",
            Self::NotInterested => "Not interested",
        }
    }
}

/// Anime under one heading, by their place in the season.
#[derive(Clone, Debug, PartialEq)]
pub struct Section {
    pub part: Part,
    pub items: Vec<usize>,
}

pub struct Wanted<'a> {
    pub prefs: &'a SeasonPrefs,
    pub text: &'a str,
    pub tags: &'a Tags,
    pub not_interested: &'a HashSet<i64>,
    /// The list status of an anime
    pub status: &'a dyn Fn(i64) -> Option<Status>,
    pub titles: TitleLanguage,
}

/// How many there are of each format, whatever else is filtered.
pub fn format_counts(items: &[SeasonalAnime]) -> [usize; FORMATS.len()] {
    FORMATS.map(|f| items.iter().filter(|a| a.entry.format == f).count())
}

/// The season as it is shown: sections in order, "Not interested" last.
pub fn arrange(items: &[SeasonalAnime], records: &[Record], w: &Wanted) -> Vec<Section> {
    let query = Query::new(w.text);
    let mut shown: Vec<usize> = (0..items.len())
        .filter(|&i| {
            let a = &items[i];
            // A format Tora doesn't know has no chip to bring it back with
            let format = &a.entry.format;
            (w.prefs.formats.contains(format) || !FORMATS.contains(&format.as_str()))
                && w.tags.lets(a)
                && !(w.prefs.not_on_list && (w.status)(a.entry.id).is_some())
                && (query.is_empty() || records[i].score(&query).is_some())
        })
        .collect();
    let dir = w.prefs.dir;
    shown.sort_by(|&x, &y| {
        let (a, b) = (&items[x], &items[y]);
        let by = match w.prefs.sort {
            SeasonSort::Popularity => known_first(a.popularity, b.popularity, dir),
            SeasonSort::Airing => known_first(a.entry.start_date.as_deref(), b.entry.start_date.as_deref(), dir),
            SeasonSort::Score => known_first(score(a), score(b), dir),
            SeasonSort::Title => {
                let title = |a: &SeasonalAnime| Some(w.titles.title(&a.entry).to_lowercase());
                known_first(title(a), title(b), dir)
            }
        };
        by.then_with(|| known_first(a.popularity, b.popularity, SortDir::Desc)).then_with(|| x.cmp(&y))
    });

    let part = |id: i64| match (w.status)(id) {
        // Being on the list says more than having been put aside once
        Some(_) if !w.prefs.group => Part::All,
        Some(Status::Repeating) => Part::Status(Status::Current),
        Some(status) => Part::Status(status),
        None if w.not_interested.contains(&id) => Part::NotInterested,
        None if w.prefs.group => Part::NotOnList,
        None => Part::All,
    };
    const ORDER: [Part; 8] = [
        Part::All,
        Part::Status(Status::Current),
        Part::Status(Status::Planning),
        Part::Status(Status::Completed),
        Part::Status(Status::Paused),
        Part::Status(Status::Dropped),
        Part::NotOnList,
        Part::NotInterested,
    ];
    let mut sections = ORDER.map(|part| Section { part, items: Vec::new() });
    for i in shown {
        let part = part(items[i].entry.id);
        if let Some(section) = sections.iter_mut().find(|s| s.part == part) {
            section.items.push(i);
        }
    }
    sections.into_iter().filter(|s| !s.items.is_empty()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::test_entries::entry;
    use tora_core::trackers::{MediaMetadata, MediaTag};

    fn anime(id: i64, title: &str, format: &str, popularity: Option<u32>) -> SeasonalAnime {
        let mut entry = entry(id, title);
        entry.format = format.into();
        entry.genres = vec!["Drama".into()];
        SeasonalAnime { entry, popularity, metadata: MediaMetadata::default() }
    }

    fn tag(name: &str, rank: u32, is_spoiler: bool) -> MediaTag {
        MediaTag { name: name.into(), rank: Some(rank), is_spoiler }
    }

    fn season() -> Vec<SeasonalAnime> {
        let mut items = vec![
            anime(1, "Alpha", "TV", Some(10)),
            anime(2, "Beta", "TV", Some(90)),
            anime(3, "Gamma", "OVA", Some(50)),
            anime(4, "Delta", "MOVIE", None),
            anime(5, "Epsilon", "TV", Some(40)),
        ];
        items[1].metadata.tags = vec![tag("Ghost", 40, false), tag("Magic", 60, false), tag("Twist", 99, true)];
        items[4].metadata.tags = vec![tag("Drama", 90, false), tag("School", 80, false), tag("Magic", 95, false)];
        items
    }

    fn ids(prefs: &SeasonPrefs, text: &str, tags: &Tags) -> Vec<(Part, Vec<i64>)> {
        let items = season();
        let records: Vec<_> = items.iter().map(|a| Record::anime(&a.entry)).collect();
        let status = |id| match id {
            2 => Some(Status::Repeating),
            _ => None,
        };
        let not_interested = HashSet::from([2, 5]);
        let wanted = Wanted {
            prefs,
            text,
            tags,
            not_interested: &not_interested,
            status: &status,
            titles: TitleLanguage::default(),
        };
        arrange(&items, &records, &wanted)
            .into_iter()
            .map(|s| (s.part, s.items.iter().map(|i| items[*i].entry.id).collect()))
            .collect()
    }

    #[test]
    fn sections() {
        let mut prefs = SeasonPrefs::default();
        // The OVA is off; an anime on the list is never "not interested"; unknown popularity comes last
        assert_eq!(ids(&prefs, "", &Tags::default()), [
            (Part::Status(Status::Current), vec![2]),
            (Part::NotOnList, vec![1, 4]),
            (Part::NotInterested, vec![5]),
        ]);
        prefs.group = false;
        prefs.toggle_format("OVA");
        assert_eq!(ids(&prefs, "", &Tags::default()), [(Part::All, vec![2, 3, 1, 4]), (Part::NotInterested, vec![5])]);
        prefs.not_on_list = true;
        prefs.sort = SeasonSort::Title;
        prefs.dir = SortDir::Asc;
        assert_eq!(ids(&prefs, "", &Tags::default())[0].1, [1, 4, 3]);
        assert_eq!(ids(&prefs, "gam", &Tags::default()), [(Part::All, vec![3])]);
    }

    #[test]
    fn unknown_values_stay_last_both_ways() {
        let prefs = SeasonPrefs { dir: SortDir::Asc, group: false, ..Default::default() };
        assert_eq!(ids(&prefs, "", &Tags::default())[0].1, [1, 2, 4]);
    }

    #[test]
    fn tags() {
        let items = season();
        assert_eq!(relevant_tags(&items[1]), ["Magic"]);
        assert_eq!(relevant_tags(&items[4]), ["Magic", "School"]);
        let [genres, tags] = tag_options(&items);
        assert_eq!((genres[0].name.as_str(), genres[0].count), ("Drama", 5));
        assert_eq!(tags.iter().map(|t| (t.name.as_str(), t.count)).collect::<Vec<_>>(), [("Magic", 2), ("School", 1)]);

        let prefs = SeasonPrefs { group: false, ..Default::default() };
        let mut wanted = Tags::default();
        wanted.cycle("Magic");
        assert_eq!(ids(&prefs, "", &wanted), [(Part::All, vec![2]), (Part::NotInterested, vec![5])]);
        wanted.cycle("Magic");
        assert_eq!(ids(&prefs, "", &wanted), [(Part::All, vec![1, 4])]);
        wanted.cycle("Magic");
        assert!(wanted.is_empty());
    }
}
