//! The watch history: periods, what is searched, and the rows of the page (port of `src/features/history/`).

use std::collections::HashMap;
use std::ops::Range;

use chrono::{Datelike, Days, NaiveDate, NaiveDateTime};
use serde::{Deserialize, Serialize};
use tora_core::db::{AniListHistoryStatus, HistoryRow, HistorySource, HistoryTitleFilter, HistoryTitles, ImportStatus, TimelineEpisode};
use tora_core::db::AnimeEntry;

use super::dates::{local, midnight, DateStyle};
use super::format::plural;
use super::fuzzy::{search, Query, Record};
use super::seasons::{Season, SeasonKey};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Source {
    #[default]
    All,
    Tracker,
    Local,
}

impl Source {
    pub fn query(self) -> HistorySource {
        match self {
            Self::All => HistorySource::All,
            Self::Tracker => HistorySource::Anilist,
            Self::Local => HistorySource::Local,
        }
    }
}

/// A span of the calendar. Months count from year 0: `year * 12 + month (0–11)`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Period {
    Day(NaiveDate),
    Season(SeasonKey),
    Year(i32),
    /// Both included; the same one twice is a month
    Months(i32, i32),
}

pub fn month_of(date: NaiveDate) -> i32 {
    date.year() * 12 + date.month0() as i32
}

fn first_day(month: i32) -> NaiveDate {
    NaiveDate::from_ymd_opt(month.div_euclid(12), month.rem_euclid(12) as u32 + 1, 1).unwrap_or_default()
}

/// "2026-11" → its number
fn parse_month(text: &str) -> Option<i32> {
    let (year, month) = text.split_once('-')?;
    Some(year.parse::<i32>().ok()? * 12 + month.parse::<i32>().ok()? - 1)
}

impl Period {
    /// Two months in any order.
    pub fn between(a: i32, b: i32) -> Self {
        Self::Months(a.min(b), a.max(b))
    }

    /// The months it covers; a day covers none by itself.
    pub fn months(self) -> Range<i32> {
        match self {
            Self::Day(_) => 0..0,
            Self::Season(s) => {
                let from = s.year * 12 + s.season as i32 * 3;
                from..from + 3
            }
            Self::Year(y) => y * 12..y * 12 + 12,
            Self::Months(a, b) => a..b + 1,
        }
    }

    /// `[from, to)`, local time.
    pub fn bounds(self) -> (i64, i64) {
        let (from, to) = match self {
            Self::Day(d) => (d, d + Days::new(1)),
            _ => {
                let months = self.months();
                (first_day(months.start), first_day(months.end))
            }
        };
        (midnight(from), midnight(to))
    }

    /// The same kind of period before or after; a range moves by its own length.
    pub fn shift(self, by: i32) -> Self {
        match self {
            Self::Day(d) if by < 0 => Self::Day(d - Days::new(by.unsigned_abs() as u64)),
            Self::Day(d) => Self::Day(d + Days::new(by as u64)),
            Self::Season(s) => Self::Season(s.shift(by)),
            Self::Year(y) => Self::Year(y + by),
            Self::Months(a, b) => {
                let by = by * (b - a + 1);
                Self::Months(a + by, b + by)
            }
        }
    }

    pub fn is_future(self, now: i64) -> bool {
        self.bounds().0 > now
    }

    pub fn label(self, dates: &DateStyle) -> String {
        match self {
            Self::Day(d) => format!("{}, {}", d.format("%a"), dates.written(d, true)),
            Self::Season(s) => s.label(),
            Self::Year(y) => y.to_string(),
            Self::Months(a, b) if a == b => month_label(a),
            Self::Months(a, b) => {
                let short = |m: i32| first_day(m).format("%b").to_string();
                let (from, to) = (a.div_euclid(12), b.div_euclid(12));
                let first = if from == to { short(a) } else { format!("{} {from}", short(a)) };
                format!("{first} – {} {to}", short(b))
            }
        }
    }
}

/// "March 2026"
pub fn month_label(month: i32) -> String {
    first_day(month).format("%B %Y").to_string()
}

/// What the History tab shows.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct HistoryPage {
    pub source: Source,
    pub period: Option<Period>,
    pub search: String,
    /// The episodes of one anime instead: its id and the title it was opened by
    pub anime: Option<(i64, String)>,
}

/// Every title of the anime in the history, and those of the list for them.
pub fn title_records<'a>(rows: &[HistoryTitles], entry: impl Fn(i64) -> Option<&'a AnimeEntry>) -> Vec<Record> {
    rows.iter()
        .map(|row| {
            let mut titles: Vec<&str> = row.titles.iter().map(String::as_str).collect();
            let mut others = Vec::new();
            if let Some(a) = row.media_id.and_then(&entry) {
                titles.push(&a.title_romaji);
                titles.extend(a.title_english.as_deref());
                titles.extend(a.title_native.as_deref());
                others.extend(a.synonyms.iter().map(String::as_str));
            }
            Record::new(titles, others)
        })
        .collect()
}

pub fn title_filter(rows: &[HistoryTitles], records: &[Record], text: &str) -> HistoryTitleFilter {
    let mut filter = HistoryTitleFilter::default();
    for (i, _) in search(records, &Query::new(text)) {
        match rows[i].media_id {
            Some(id) => filter.ids.push(id),
            None => filter.titles.extend(rows[i].titles.iter().cloned()),
        }
    }
    filter
}

/// How far an import got, from the newest activity to the oldest: 0–1.
pub fn import_share(s: &AniListHistoryStatus) -> f32 {
    if s.state.status == ImportStatus::Done {
        return 1.;
    }
    let (Some(newest), Some(earliest), Some(cursor)) = (s.state.newest_at, s.state.earliest_at, s.state.cursor) else {
        return 0.;
    };
    if newest <= earliest {
        return 1.;
    }
    ((newest - cursor) as f32 / (newest - earliest) as f32).clamp(0., 1.)
}

/// "Today", "Yesterday", "Wednesday, 4 November 2026"
pub fn day_label(day: NaiveDate, today: NaiveDate, dates: &DateStyle) -> String {
    match (today - day).num_days() {
        0 => "Today".into(),
        1 => "Yesterday".into(),
        _ => format!("{}, {}", day.format("%A"), dates.written(day, false)),
    }
}

/// A line of the page.
#[derive(Clone, Debug, PartialEq)]
pub enum Line {
    /// The day, how many of the rows are its, and what they add up to
    Day { day: NaiveDate, count: String },
    /// Index into the rows
    Row(usize),
}

pub fn lines(rows: &[HistoryRow]) -> Vec<Line> {
    let mut lines = Vec::with_capacity(rows.len() + rows.len() / 3);
    let day = |r: &HistoryRow| local(r.timestamp_unix).date();
    let mut from = 0;
    while from < rows.len() {
        let date = day(&rows[from]);
        let to = from + rows[from..].iter().take_while(|r| day(r) == date).count();
        let of_day = &rows[from..to];
        let corrections = of_day.iter().filter(|r| r.progress_from.is_some()).count();
        let episodes: u32 = of_day.iter().filter(|r| r.progress_from.is_none()).map(|r| r.episode_count).sum();
        let mut count = plural(episodes as usize, "episode");
        if corrections > 0 {
            count += &format!(" · {}", plural(corrections, "correction"));
        }
        lines.push(Line::Day { day: date, count });
        lines.extend((from..to).map(Line::Row));
        from = to;
    }
    lines
}

/// "Ep 4", "Ep 4–12", "Ep 4–12 (7)" when Tora logged the others itself; a correction: "Ep 7 → 5".
pub fn row_episodes(r: &HistoryRow) -> String {
    if let Some(from) = r.progress_from {
        return format!("Ep {from} → {}", r.episode_to);
    }
    if r.episode_from == r.episode_to {
        return format!("Ep {}", r.episode_from);
    }
    let span = r.episode_to - r.episode_from + 1;
    let some = if r.episode_count < span { format!(" ({})", r.episode_count) } else { String::new() };
    format!("Ep {}–{}{some}", r.episode_from, r.episode_to)
}

/// A day's episodes from one source.
pub struct Sitting<'a> {
    pub day: NaiveDate,
    pub source: &'a str,
    /// The tracker, "Manual update" or the player
    pub player: &'a str,
    pub episodes: Vec<&'a TimelineEpisode>,
}

impl Sitting<'_> {
    /// First and last time; the tracker's merged episodes only have one, near enough.
    pub fn times(&self) -> (NaiveDateTime, NaiveDateTime) {
        let times = || self.episodes.iter().map(|e| e.timestamp_unix);
        (local(times().min().unwrap_or(0)), local(times().max().unwrap_or(0)))
    }

    pub fn about(&self) -> bool {
        self.episodes.iter().any(|e| e.batch)
    }
}

/// One watch-through by months, oldest first.
pub fn sittings<'a>(episodes: &'a [TimelineEpisode], tracker: &'a str) -> Vec<(i32, Vec<Sitting<'a>>)> {
    let mut months: Vec<(i32, Vec<Sitting>)> = Vec::new();
    for e in episodes {
        let day = local(e.timestamp_unix).date();
        let player = match e.source {
            "anilist" => tracker,
            "manual" => "Manual update",
            _ => e.player_name.as_str(),
        };
        if months.last().is_none_or(|(m, _)| *m != month_of(day)) {
            months.push((month_of(day), Vec::new()));
        }
        let Some((_, rows)) = months.last_mut() else { continue };
        match rows.iter_mut().find(|r| r.day == day && r.player == player) {
            Some(row) => row.episodes.push(e),
            None => rows.push(Sitting { day, source: e.source, player, episodes: vec![e] }),
        }
    }
    months
}

/// How strongly a cell is filled: 0 (nothing) to 4 (the busiest).
pub fn heat(count: u32, max: u32) -> usize {
    match (count, max) {
        (0, _) => 0,
        (_, 0..=1) => 4,
        _ => (count * 4).div_ceil(max).min(4) as usize,
    }
}

pub const HEAT: [f32; 5] = [0., 0.3, 0.5, 0.75, 1.];

/// Episodes per month, for the picker.
#[derive(Clone, Debug, Default)]
pub struct Months {
    counts: HashMap<i32, u32>,
    pub max: u32,
    pub first_year: Option<i32>,
}

impl Months {
    pub fn new(counts: &[tora_core::db::MonthCount]) -> Self {
        let counts: HashMap<i32, u32> = counts.iter().filter_map(|c| Some((parse_month(&c.month)?, c.episodes))).collect();
        Self {
            max: counts.values().copied().max().unwrap_or(0),
            first_year: counts.keys().min().map(|m| m.div_euclid(12)),
            counts,
        }
    }

    pub fn of(&self, month: i32) -> u32 {
        self.counts.get(&month).copied().unwrap_or(0)
    }

    pub fn of_year(&self, year: i32) -> u32 {
        (0..12).map(|m| self.of(year * 12 + m)).sum()
    }
}

pub fn season_months(year: i32, season: Season) -> Range<i32> {
    Period::Season(SeasonKey { year, season }).months()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::dates::unix_of;
    use crate::model::test_entries::entry;
    use tora_core::db::{HistoryCursor, MonthCount};

    fn date(y: i32, m: u32, d: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(y, m, d).unwrap()
    }

    fn row(id: i64, day: u32, hour: u32, episodes: Range<u32>) -> HistoryRow {
        let ts = unix_of(date(2026, 11, day).and_hms_opt(hour, 0, 0).unwrap());
        HistoryRow {
            kind: "local",
            id,
            anime_id: Some(1),
            anime_title: "A".into(),
            episode_from: episodes.start,
            episode_to: episodes.end - 1,
            episode_count: episodes.len() as u32,
            player_name: "mpv".into(),
            file_name: String::new(),
            scrobbled_to_tracker: false,
            timestamp_unix: ts,
            progress_from: None,
            rewatch: false,
            cover: None,
            cursor: HistoryCursor { ts, kind: 0, id },
        }
    }

    #[test]
    fn periods() {
        let style = DateStyle::default();
        let november = Period::between(2026 * 12 + 10, 2026 * 12 + 10);
        assert_eq!(november.label(&style), "November 2026");
        let (from, to) = november.bounds();
        assert_eq!((local(from).date(), local(to).date()), (date(2026, 11, 1), date(2026, 12, 1)));
        assert_eq!(november.shift(2).label(&style), "January 2027");
        let range = Period::between(2026 * 12 + 4, 2026 * 12 + 2);
        assert_eq!(range.label(&style), "Mar – May 2026");
        assert_eq!(range.shift(-1).label(&style), "Dec 2025 – Feb 2026");
        assert_eq!(Period::Day(date(2026, 11, 1)).shift(-1).label(&style), "Sat, 31 Oct 2026");
        let fall = Period::Season(SeasonKey { year: 2026, season: Season::Fall });
        assert_eq!(local(fall.bounds().0).date(), date(2026, 10, 1));
        assert_eq!(fall.shift(1).label(&style), "Winter 2027");
        assert!(Period::Year(2027).is_future(from) && !Period::Year(2026).is_future(from));
        // Saved with the page
        let saved = serde_json::to_string(&fall).unwrap();
        assert_eq!(serde_json::from_str::<Period>(&saved).unwrap(), fall);
    }

    #[test]
    fn days_and_their_rows() {
        let mut corrected = row(3, 4, 9, 5..6);
        corrected.progress_from = Some(7);
        let rows = [row(1, 4, 21, 3..4), row(2, 4, 20, 1..3), corrected.clone(), row(4, 2, 9, 1..2)];
        let lines = lines(&rows);
        assert_eq!(lines[0], Line::Day { day: date(2026, 11, 4), count: "3 episodes · 1 correction".into() });
        assert_eq!(lines[1..4], [Line::Row(0), Line::Row(1), Line::Row(2)]);
        assert_eq!(lines[4], Line::Day { day: date(2026, 11, 2), count: "1 episode".into() });
        assert_eq!(row_episodes(&rows[1]), "Ep 1–2");
        assert_eq!(row_episodes(&corrected), "Ep 7 → 5");
        let mut some = row(5, 1, 1, 4..13);
        some.episode_count = 7;
        assert_eq!(row_episodes(&some), "Ep 4–12 (7)");
        let style = DateStyle::default();
        assert_eq!(day_label(date(2026, 11, 3), date(2026, 11, 4), &style), "Yesterday");
        assert_eq!(day_label(date(2026, 11, 2), date(2026, 11, 4), &style), "Monday, 2 November 2026");
    }

    #[test]
    fn searching_titles() {
        let rows = [
            HistoryTitles { media_id: Some(1), titles: vec!["Sousou no Frieren".into()] },
            HistoryTitles { media_id: None, titles: vec!["Some home video".into()] },
        ];
        let mut a = entry(1, "Sousou no Frieren");
        a.title_english = Some("Beyond Journey's End".into());
        let records = title_records(&rows, |id| (id == 1).then_some(&a));
        assert_eq!(title_filter(&rows, &records, "journey").ids, [1]);
        let filter = title_filter(&rows, &records, "home");
        assert!(filter.ids.is_empty() && filter.titles == ["Some home video"]);
    }

    #[test]
    fn a_days_sitting_is_one_row() {
        let episode = |n: u32, day: u32, source| TimelineEpisode {
            episode: n,
            timestamp_unix: unix_of(date(2026, 11, day).and_hms_opt(20, n, 0).unwrap()),
            source,
            player_name: "mpv".into(),
            rewatch: false,
            batch: false,
        };
        let all = [episode(1, 3, "player"), episode(2, 3, "player"), episode(3, 3, "anilist"), episode(4, 9, "manual")];
        let months = sittings(&all, "AniList");
        assert_eq!(months.len(), 1);
        let rows: Vec<_> = months[0].1.iter().map(|s| (s.player, s.episodes.len())).collect();
        assert_eq!(rows, [("mpv", 2), ("AniList", 1), ("Manual update", 1)]);
    }

    #[test]
    fn shades_and_months() {
        assert_eq!([0, 1, 5, 10, 20].map(|n| heat(n, 20)), [0, 1, 1, 2, 4]);
        assert_eq!(heat(1, 1), 4);
        let count = |month: &str, episodes| MonthCount { month: month.into(), episodes };
        let months = Months::new(&[count("2024-12", 3), count("2026-01", 9)]);
        assert_eq!((months.first_year, months.max, months.of_year(2026), months.of(2024 * 12 + 11)), (Some(2024), 9, 9, 3));
    }
}
