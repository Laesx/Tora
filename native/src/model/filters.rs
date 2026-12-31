//! Combined filters of the anime list, and smart lists: a named set of them. New in the native app.

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};
use tora_core::db::AnimeEntry;

use super::anime::enum_label;
use super::episodes::{latest_aired, unwatched_on_disk};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Disk {
    /// Episodes past the progress are on disk
    Ready,
    /// Any file is on disk
    Any,
    /// Nothing is on disk
    None,
    /// Aired episodes past the progress are not on disk
    Missing,
}

impl Disk {
    pub const ALL: [Self; 4] = [Self::Ready, Self::Any, Self::None, Self::Missing];

    pub fn label(self) -> &'static str {
        match self {
            Self::Ready => "Ready to watch",
            Self::Any => "On disk",
            Self::None => "Not on disk",
            Self::Missing => "Missing episodes",
        }
    }
}

/// All conditions must hold; genres must all be there, formats and airing states are alternatives.
/// Scores are stored scores (0–100).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Filters {
    pub genres: BTreeSet<String>,
    pub formats: BTreeSet<String>,
    pub airing: BTreeSet<String>,
    pub year_from: Option<u32>,
    pub year_to: Option<u32>,
    pub min_score: Option<u32>,
    pub min_average: Option<u32>,
    pub disk: Option<Disk>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SmartList {
    pub name: String,
    pub filters: Filters,
}

impl Filters {
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    pub fn accepts(&self, a: &AnimeEntry, now: i64) -> bool {
        let one_of = |set: &BTreeSet<String>, value: &str| set.is_empty() || set.contains(value);
        let year = a.season_year.or_else(|| a.start_date.as_deref()?.get(..4)?.parse().ok());
        let years = self.year_from.unwrap_or(0)..=self.year_to.unwrap_or(u32::MAX);
        let on_disk = match self.disk {
            None => true,
            Some(Disk::Ready) => unwatched_on_disk(a, a.user_progress) > 0,
            Some(Disk::Any) => a.local_episode_count > 0,
            Some(Disk::None) => a.local_episode_count == 0,
            Some(Disk::Missing) => latest_aired(a, now)
                .is_some_and(|last| (a.user_progress + 1..=last).any(|ep| !a.available_episodes.contains(&ep))),
        };
        on_disk
            && self.genres.iter().all(|g| a.genres.contains(g))
            && one_of(&self.formats, &a.format)
            && one_of(&self.airing, &a.airing_status)
            && (self.year_from.is_none() && self.year_to.is_none() || year.is_some_and(|y| years.contains(&y)))
            && self.min_score.is_none_or(|min| a.user_score >= min as f64)
            && self.min_average.is_none_or(|min| a.average_score.is_some_and(|s| s as u32 >= min))
    }

    /// The conditions in words, one per chip. `score` writes a stored score in the account's format.
    pub fn chips(&self, score: impl Fn(f64) -> String) -> Vec<String> {
        let mut out: Vec<String> = self.genres.iter().cloned().collect();
        out.extend(self.formats.iter().chain(&self.airing).map(|v| enum_label(v)));
        match (self.year_from, self.year_to) {
            (Some(a), Some(b)) if a == b => out.push(a.to_string()),
            (Some(a), Some(b)) => out.push(format!("{a}–{b}")),
            (Some(a), None) => out.push(format!("From {a}")),
            (None, Some(b)) => out.push(format!("Until {b}")),
            (None, None) => {}
        }
        out.extend(self.min_score.map(|s| format!("My score ≥ {}", score(s as f64))));
        out.extend(self.min_average.map(|s| format!("Average ≥ {s}%")));
        out.extend(self.disk.map(|d| d.label().to_string()));
        out
    }
}

/// Adds or removes a value.
pub fn toggle(set: &mut BTreeSet<String>, value: &str) {
    if !set.remove(value) {
        set.insert(value.to_string());
    }
}

/// What the list's entries offer to filter by.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Options {
    pub genres: Vec<String>,
    pub formats: Vec<String>,
    pub years: Vec<u32>,
}

impl Options {
    pub fn of(list: &[AnimeEntry]) -> Self {
        let genres: BTreeSet<&String> = list.iter().flat_map(|a| &a.genres).filter(|g| !g.is_empty()).collect();
        let formats: BTreeSet<&String> = list.iter().map(|a| &a.format).filter(|f| !f.is_empty()).collect();
        let years: BTreeSet<u32> = list.iter().filter_map(|a| a.season_year).filter(|y| *y > 0).collect();
        Self {
            genres: genres.into_iter().cloned().collect(),
            formats: formats.into_iter().cloned().collect(),
            years: years.into_iter().rev().collect(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::test_entries::entry;

    fn sample() -> AnimeEntry {
        let mut a = entry(1, "Show");
        a.genres = vec!["Action".into(), "Drama".into()];
        a.season_year = Some(2020);
        a.user_score = 80.;
        a.average_score = Some(75);
        a.user_progress = 2;
        a
    }

    #[test]
    fn conditions_combine() {
        let a = sample();
        let accepts = |f: Filters| f.accepts(&a, 0);
        assert!(accepts(Filters::default()));
        let mut f = Filters { min_score: Some(80), year_from: Some(2019), year_to: Some(2020), ..Default::default() };
        toggle(&mut f.genres, "Action");
        toggle(&mut f.genres, "Drama");
        toggle(&mut f.formats, "TV");
        toggle(&mut f.formats, "MOVIE");
        assert!(accepts(f.clone()));
        toggle(&mut f.genres, "Comedy");
        assert!(!accepts(f.clone()), "every genre is needed");
        toggle(&mut f.genres, "Comedy");
        toggle(&mut f.formats, "TV");
        assert!(!accepts(f));
        assert!(!accepts(Filters { year_from: Some(2021), ..Default::default() }));
        assert!(!accepts(Filters { min_average: Some(76), ..Default::default() }));
    }

    #[test]
    fn unknown_values_only_pass_without_a_condition() {
        let mut a = sample();
        a.season_year = None;
        a.average_score = None;
        assert!(Filters::default().accepts(&a, 0));
        assert!(!Filters { year_to: Some(2030), ..Default::default() }.accepts(&a, 0));
        assert!(!Filters { min_average: Some(0), ..Default::default() }.accepts(&a, 0));
        a.start_date = Some("2021-04".into());
        assert!(Filters { year_to: Some(2030), ..Default::default() }.accepts(&a, 0));
    }

    #[test]
    fn files_on_disk() {
        let mut a = sample();
        let on = |a: &AnimeEntry| Disk::ALL.map(|d| Filters { disk: Some(d), ..Default::default() }.accepts(a, 0));
        assert_eq!(on(&a), [false, false, true, true]);
        a.local_episode_count = 2;
        a.available_episodes = vec![1, 2];
        assert_eq!(on(&a), [false, true, false, true]);
        a.available_episodes = (1..=12).collect();
        assert_eq!(on(&a), [true, true, false, false]);
    }

    #[test]
    fn chips_and_options() {
        let mut f = Filters { year_from: Some(2020), min_score: Some(80), disk: Some(Disk::Ready), ..Default::default() };
        toggle(&mut f.airing, "RELEASING");
        assert_eq!(f.chips(|s| s.to_string()), ["Airing", "From 2020", "My score ≥ 80", "Ready to watch"]);
        let options = Options::of(&[sample()]);
        assert_eq!((options.genres.len(), options.formats.len(), options.years), (2, 1, vec![2020]));
        // Smart lists survive a restart
        let stored = serde_json::to_string(&SmartList { name: "Airing".into(), filters: f.clone() }).unwrap();
        assert_eq!(serde_json::from_str::<SmartList>(&stored).unwrap().filters, f);
    }
}
