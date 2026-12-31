//! Orders of the anime list (port of `src/features/watchlist/sort.ts`).

use std::cmp::Ordering;

use serde::{Deserialize, Serialize};
use tora_core::db::{remaining_minutes_per_episode, AnimeEntry};

use super::episodes::{latest_aired, unwatched_on_disk};
use super::fuzzy::fold;
use super::seasons::Season;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SortKey {
    Updated,
    Title,
    Score,
    Started,
    Completed,
    Notes,
    Progress,
    ProgressPct,
    Remaining,
    Ready,
    Behind,
    TimeLeft,
    NextAiring,
    AverageScore,
    StartDate,
    Season,
    Episodes,
    Format,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SortDir {
    Asc,
    Desc,
}

impl SortDir {
    pub fn flipped(self) -> Self {
        if self == Self::Asc { Self::Desc } else { Self::Asc }
    }
}

/// The sort menu: sections, in order.
pub const SORT_GROUPS: [(&str, &[SortKey]); 3] = [
    ("My list", &[SortKey::Updated, SortKey::Title, SortKey::Score, SortKey::Started, SortKey::Completed, SortKey::Notes]),
    (
        "Progress",
        &[
            SortKey::Progress,
            SortKey::ProgressPct,
            SortKey::Remaining,
            SortKey::Ready,
            SortKey::Behind,
            SortKey::TimeLeft,
        ],
    ),
    (
        "Airing",
        &[
            SortKey::NextAiring,
            SortKey::AverageScore,
            SortKey::StartDate,
            SortKey::Season,
            SortKey::Episodes,
            SortKey::Format,
        ],
    ),
];

impl SortKey {
    pub fn label(self) -> &'static str {
        match self {
            Self::Updated => "Last updated",
            Self::Title => "Title",
            Self::Score => "My score",
            Self::Started => "Date started",
            Self::Completed => "Date completed",
            Self::Notes => "Notes",
            Self::Progress => "Episodes watched",
            Self::ProgressPct => "Progress %",
            Self::Remaining => "Episodes left",
            Self::Ready => "Unwatched on disk",
            Self::Behind => "Aired, not watched",
            Self::TimeLeft => "Time left",
            Self::NextAiring => "Next episode airs",
            Self::AverageScore => "Average score",
            Self::StartDate => "Airing start date",
            Self::Season => "Season",
            Self::Episodes => "Total episodes",
            Self::Format => "Format",
        }
    }

    /// The direction it starts in
    pub fn natural_dir(self) -> SortDir {
        match self {
            Self::Title | Self::Notes | Self::Remaining | Self::TimeLeft | Self::NextAiring | Self::Format => SortDir::Asc,
            _ => SortDir::Desc,
        }
    }
}

/// What an entry is sorted by. Progress and date are those before a pending +1 / −1, so a card stays put
/// while it is being clicked.
#[derive(Clone, Copy)]
pub struct SortContext<'a> {
    pub progress: u32,
    pub updated_at: i64,
    /// The title as shown
    pub title: &'a str,
    /// `AppSettings.skip_op_ed`: time left leaves out openings and endings
    pub skip_op_ed: bool,
    pub now: i64,
}

/// Minutes left to finish; `None` when the total is unknown.
pub fn time_left_minutes(a: &AnimeEntry, progress: u32, skip_op_ed: bool) -> Option<u64> {
    let total = a.episodes.filter(|n| *n > 0)?;
    Some(total.saturating_sub(progress) as u64 * remaining_minutes_per_episode(a.duration, skip_op_ed))
}

enum Value {
    Number(f64),
    Text(String),
}

/// `None` = unknown
fn value(key: SortKey, a: &AnimeEntry, c: &SortContext) -> Option<Value> {
    let number = |n: f64| Some(Value::Number(n));
    let known = |n: f64| (n > 0.).then_some(Value::Number(n));
    let text = |t: &str| (!t.is_empty()).then(|| Value::Text(t.to_string()));
    let date = |d: &Option<String>| text(d.as_deref().unwrap_or_default());
    let total = a.episodes.filter(|n| *n > 0);
    match key {
        SortKey::Updated => known(c.updated_at as f64),
        SortKey::Title => text(&title_key(c.title)),
        SortKey::Score => known(a.user_score),
        SortKey::Started => date(&a.user_started_at),
        SortKey::Completed => date(&a.user_completed_at),
        SortKey::Notes => text(&title_key(a.user_notes.trim())),
        SortKey::Progress => number(c.progress as f64),
        SortKey::ProgressPct => number(c.progress as f64 / total? as f64),
        SortKey::Remaining => number(total?.saturating_sub(c.progress) as f64),
        SortKey::Ready => number(unwatched_on_disk(a, c.progress) as f64),
        SortKey::Behind => number(latest_aired(a, c.now)?.saturating_sub(c.progress) as f64),
        SortKey::TimeLeft => number(time_left_minutes(a, c.progress, c.skip_op_ed)? as f64),
        SortKey::NextAiring => known(a.next_airing_at? as f64),
        SortKey::AverageScore => known(a.average_score? as f64),
        SortKey::StartDate => date(&a.start_date),
        SortKey::Season => {
            let season = a.season.as_deref().and_then(Season::parse).map_or(0, |s| s as u32);
            known((a.season_year? * 4 + season) as f64)
        }
        SortKey::Episodes => number(total? as f64),
        SortKey::Format => text(&a.format),
    }
}

/// Titles compare without case or diacritics.
pub fn title_key(title: &str) -> String {
    fold(title)
}

/// Sorts `items` (indexes into `list`): unknown values last whatever the direction, then by title.
pub fn sort<'a>(
    items: &mut [usize],
    list: &'a [AnimeEntry],
    key: SortKey,
    dir: SortDir,
    context: impl Fn(&'a AnimeEntry) -> SortContext<'a>,
) {
    let keys: std::collections::HashMap<usize, (Option<Value>, String)> = items
        .iter()
        .map(|&i| {
            let c = context(&list[i]);
            (i, (value(key, &list[i], &c), title_key(c.title)))
        })
        .collect();
    items.sort_by(|a, b| {
        let ((x, title_x), (y, title_y)) = (&keys[a], &keys[b]);
        let by_value = match (x, y) {
            (None, None) => Ordering::Equal,
            (None, _) => Ordering::Greater,
            (_, None) => Ordering::Less,
            (Some(x), Some(y)) => {
                let order = match (x, y) {
                    (Value::Number(x), Value::Number(y)) => x.total_cmp(y),
                    (Value::Text(x), Value::Text(y)) => x.cmp(y),
                    _ => Ordering::Equal,
                };
                if dir == SortDir::Desc { order.reverse() } else { order }
            }
        };
        by_value.then_with(|| title_x.cmp(title_y)).then(a.cmp(b))
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::test_entries::entry;

    fn order(list: &[AnimeEntry], key: SortKey, dir: SortDir) -> Vec<i64> {
        let mut items: Vec<usize> = (0..list.len()).collect();
        sort(&mut items, list, key, dir, |a| SortContext {
            progress: a.user_progress,
            updated_at: a.updated_at,
            title: &a.title_romaji,
            skip_op_ed: false,
            now: 0,
        });
        items.into_iter().map(|i| list[i].id).collect()
    }

    #[test]
    fn unknown_values_are_last_in_both_directions() {
        let mut list = vec![entry(1, "A"), entry(2, "B"), entry(3, "C")];
        list[0].user_score = 0.;
        list[1].user_score = 70.;
        list[2].user_score = 90.;
        assert_eq!(order(&list, SortKey::Score, SortDir::Desc), [3, 2, 1]);
        assert_eq!(order(&list, SortKey::Score, SortDir::Asc), [2, 3, 1]);
    }

    #[test]
    fn titles_ignore_case_and_accents_and_break_ties() {
        let list = [entry(1, "élan"), entry(2, "Echo"), entry(3, "zeta"), entry(4, "Fate")];
        assert_eq!(order(&list, SortKey::Title, SortDir::Asc), [2, 1, 4, 3]);
        assert_eq!(order(&list, SortKey::Title, SortDir::Desc), [3, 4, 1, 2]);
        // Same progress everywhere: by title, also descending
        assert_eq!(order(&list, SortKey::Progress, SortDir::Desc), [2, 1, 4, 3]);
    }

    #[test]
    fn seasons_and_progress() {
        let mut list = vec![entry(1, "A"), entry(2, "B"), entry(3, "C")];
        for (a, (season, year, progress, total)) in
            list.iter_mut().zip([("FALL", 2025, 3, 12), ("WINTER", 2026, 6, 12), ("SUMMER", 2025, 5, 0)])
        {
            a.season = Some(season.into());
            a.season_year = Some(year);
            a.user_progress = progress;
            a.episodes = Some(total);
        }
        assert_eq!(order(&list, SortKey::Season, SortDir::Desc), [2, 1, 3]);
        assert_eq!(order(&list, SortKey::ProgressPct, SortDir::Desc), [2, 1, 3]);
        assert_eq!(order(&list, SortKey::Remaining, SortDir::Asc), [2, 1, 3]);
    }

    #[test]
    fn time_left_can_skip_openings_and_endings() {
        let mut a = entry(1, "A");
        assert_eq!(time_left_minutes(&a, 10, false), Some(48));
        assert_eq!(time_left_minutes(&a, 10, true), Some(42));
        a.episodes = None;
        assert_eq!(time_left_minutes(&a, 10, true), None);
    }

    #[test]
    fn every_sort_is_in_the_menu_once() {
        let mut all: Vec<SortKey> = SORT_GROUPS.iter().flat_map(|(_, keys)| keys.iter().copied()).collect();
        assert_eq!(all.len(), 18);
        all.sort_by_key(|k| k.label());
        all.dedup();
        assert_eq!(all.len(), 18);
    }
}
