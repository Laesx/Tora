//! The airing timetable: weeks from Monday to Sunday in local time, what is in each day, and where it all
//! goes on screen (port of `src/features/schedule/schedule.ts`).

use std::collections::{HashMap, HashSet};

use chrono::{Datelike, Days, NaiveDate};
use serde::{Deserialize, Serialize};
use tora_core::db::AnimeEntry;
use tora_core::trackers::AiringScheduleItem;

use super::dates::{local, midnight, unix_of, DateStyle};
use super::status::Status;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SchedulePrefs {
    /// Everything that airs, not only what is on the list
    pub all: bool,
    pub agenda: bool,
    pub watching: bool,
    /// Kept as what is hidden, so that a format or country never seen before shows
    pub hidden_formats: Vec<String>,
    pub hidden_countries: Vec<String>,
}

impl Default for SchedulePrefs {
    fn default() -> Self {
        Self { all: false, agenda: false, watching: false, hidden_formats: Vec::new(), hidden_countries: Vec::new() }
    }
}

pub fn toggle(list: &mut Vec<String>, value: &str) {
    match list.iter().position(|v| v == value) {
        Some(i) => drop(list.remove(i)),
        None => list.push(value.into()),
    }
}

/// The Monday of the week `by` weeks after the one with `date`.
pub fn monday(date: NaiveDate, by: i32) -> NaiveDate {
    let monday = date - Days::new(date.weekday().num_days_from_monday() as u64);
    let days = Days::new(by.unsigned_abs() as u64 * 7);
    if by < 0 { monday - days } else { monday + days }
}

/// `[from, to)` of the week that starts on `monday`.
pub fn bounds(monday: NaiveDate) -> (i64, i64) {
    (midnight(monday), midnight(monday + Days::new(7)))
}

/// "26 Oct – 1 Nov", with the year when it isn't this one.
pub fn week_label(monday: NaiveDate, today: NaiveDate, dates: &DateStyle) -> String {
    let sunday = monday + Days::new(6);
    let year = monday.year() != today.year() || sunday.year() != monday.year();
    let text = |d: NaiveDate| {
        let day = dates.day_month(d, true);
        if year { format!("{day} {}", d.year()) } else { day }
    };
    format!("{} – {}", text(monday), text(sunday))
}

pub fn country_label(code: &str) -> &str {
    match code {
        "JP" => "Japan",
        "CN" => "China",
        "KR" => "South Korea",
        "TW" => "Taiwan",
        other => other,
    }
}

/// "12", "1–12", "1, 3, 5"
pub fn episodes_label(episodes: &[u32]) -> String {
    match episodes {
        [] => String::new(),
        [one] => one.to_string(),
        [first, .., last] if (last - first) as usize == episodes.len() - 1 => format!("{first}–{last}"),
        all => all.iter().map(u32::to_string).collect::<Vec<_>>().join(", "),
    }
}

/// One anime airing at a time; a whole season released at once is one airing.
#[derive(Clone, Debug, PartialEq)]
pub struct Airing {
    /// Its place in the week's items
    pub item: usize,
    pub episodes: Vec<u32>,
}

/// An anime of the list that usually airs in the week and doesn't.
#[derive(Clone, Debug, PartialEq)]
pub struct Break {
    pub id: i64,
    /// When the episode would have aired
    pub expected: i64,
    pub next_episode: u32,
    pub next_at: i64,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Row {
    Slot { at: i64, airings: Vec<Airing> },
    Break(Break),
}

impl Row {
    pub fn at(&self) -> i64 {
        match self {
            Self::Slot { at, .. } => *at,
            Self::Break(b) => b.expected,
        }
    }
}

/// Who passes the scope and the list status.
pub fn passes(prefs: &SchedulePrefs, entry: Option<&AnimeEntry>) -> bool {
    let status = entry.and_then(|e| Status::parse(&e.user_status));
    if !prefs.all && matches!(status, None | Some(Status::Dropped)) {
        return false;
    }
    !prefs.watching || matches!(status, Some(Status::Current | Status::Repeating))
}

/// Anime that air weekly on a day of `[from, to)` and have nothing in it (`scheduled`): their next episode
/// comes later. The slot is found by going back whole weeks from it.
pub fn breaks<'a>(
    entries: impl IntoIterator<Item = &'a AnimeEntry>,
    scheduled: &HashSet<i64>,
    (from, to): (i64, i64),
    now: i64,
) -> Vec<Break> {
    let mut out = Vec::new();
    for e in entries {
        let (Some(next_at), Some(next_episode)) = (e.next_airing_at, e.next_airing_episode) else { continue };
        if e.airing_status != "RELEASING" || e.user_status == Status::Dropped.id() {
            continue;
        }
        if next_at <= now || next_at < to || scheduled.contains(&e.id) {
            continue;
        }
        // By the clock on the wall, which a daylight saving change doesn't move
        let next = local(next_at);
        let mut weeks = 0;
        let mut expected = next_at;
        while expected >= to {
            weeks += 1;
            expected = unix_of(next - Days::new(7 * weeks));
        }
        // Before its first episode there is no break
        if expected >= from && next_episode as u64 > weeks {
            out.push(Break { id: e.id, expected, next_episode, next_at });
        }
    }
    out
}

/// The rows of each day, by time. `shown`: the week's items that pass every filter, in order.
pub fn days(monday: NaiveDate, items: &[AiringScheduleItem], shown: &[usize], breaks: Vec<Break>) -> [Vec<Row>; 7] {
    let mut days: [Vec<Row>; 7] = Default::default();
    let day_of = |at: i64| (local(at).date() - monday).num_days().clamp(0, 6) as usize;
    for &item in shown {
        let it = &items[item];
        let day = &mut days[day_of(it.airing_at)];
        let slot = match day.iter_mut().rev().find(|row| row.at() == it.airing_at) {
            Some(Row::Slot { airings, .. }) => airings,
            _ => {
                day.push(Row::Slot { at: it.airing_at, airings: Vec::new() });
                let Some(Row::Slot { airings, .. }) = day.last_mut() else { continue };
                airings
            }
        };
        match slot.iter_mut().find(|a| items[a.item].media.id == it.media.id) {
            Some(same) => {
                same.episodes.push(it.episode);
                same.episodes.sort_unstable();
            }
            None => slot.push(Airing { item, episodes: vec![it.episode] }),
        }
    }
    for b in breaks {
        days[day_of(b.expected)].push(Row::Break(b));
    }
    for day in &mut days {
        day.sort_by_key(Row::at);
    }
    days
}

/// How often each value occurs, the most frequent first.
pub fn counts<'a>(values: impl IntoIterator<Item = &'a str>) -> Vec<(String, usize)> {
    let mut counts = HashMap::<&str, usize>::new();
    for v in values {
        *counts.entry(v).or_default() += 1;
    }
    let mut counts: Vec<_> = counts.into_iter().map(|(v, n)| (v.to_string(), n)).collect();
    counts.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    counts
}

// ---------------------------------------------------------------------------------------------------
// Where everything goes

/// What is at a place of the board: indexes into the days, their rows and the airings of a slot.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum What {
    Day(usize),
    Now,
    Time { day: usize, row: usize },
    Card { day: usize, row: usize, airing: usize },
    Break { day: usize, row: usize },
    /// A day without anything
    Nothing(usize),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Place {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    pub what: What,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Board {
    pub places: Vec<Place>,
    pub height: f32,
    /// The line down the left of each day: x, from, to
    pub lines: Vec<(f32, f32, f32)>,
    /// Where today starts, when it is in the week
    pub today: Option<f32>,
}

pub const DAY: f32 = 44.;
pub const CARD: f32 = 86.;
const GAP: f32 = 6.;
const TIME: f32 = 24.;
const NOW: f32 = 32.;
/// Between the line and what hangs off it
pub const INDENT: f32 = 16.;
/// The times' column in the agenda
const TIMES: f32 = 122.;
/// The narrowest cards get in the agenda
const AGENDA_CARD: f32 = 270.;

/// `width`: what there is for the seven days. `today`: its day and the time, for the "now" marker.
pub fn board(days: &[Vec<Row>; 7], agenda: bool, width: f32, today: Option<(usize, i64)>) -> Board {
    let mut board = Board::default();
    let gap = 14.;
    let column = ((width - gap * 6.) / 7.).floor();
    for (d, rows) in days.iter().enumerate() {
        let (x, w) = if agenda { (0., width) } else { (d as f32 * (column + gap), column) };
        let top = if agenda { board.height } else { 0. };
        let now = today.filter(|(day, _)| *day == d).map(|(_, now)| now);
        if now.is_some() {
            board.today = Some(top);
        }
        let mut y = top;
        board.places.push(Place { x, y, w, h: DAY, what: What::Day(d) });
        y += DAY;
        let line = y;
        let mut marked = now.is_none();
        let inner = x + INDENT;
        for (r, row) in rows.iter().enumerate() {
            if !marked && row.at() > now.unwrap_or(0) {
                board.places.push(Place { x, y, w, h: NOW, what: What::Now });
                y += NOW;
                marked = true;
            }
            let n = match row {
                Row::Slot { airings, .. } => airings.len(),
                Row::Break(_) => 1,
            };
            let what = |i| match row {
                Row::Slot { .. } => What::Card { day: d, row: r, airing: i },
                Row::Break(_) => What::Break { day: d, row: r },
            };
            let time = What::Time { day: d, row: r };
            if agenda {
                board.places.push(Place { x: inner, y, w: TIMES - 8., h: TIME, what: time });
                let room = w - INDENT - TIMES;
                let cols = (((room + GAP) / (AGENDA_CARD + GAP)) as usize).max(1);
                let cw = ((room - (cols as f32 - 1.) * GAP) / cols as f32).floor();
                for i in 0..n {
                    let (col, line) = (i % cols, i / cols);
                    board.places.push(Place {
                        x: inner + TIMES + col as f32 * (cw + GAP),
                        y: y + line as f32 * (CARD + GAP),
                        w: cw,
                        h: CARD,
                        what: what(i),
                    });
                }
                y += n.div_ceil(cols) as f32 * (CARD + GAP) + 8.;
            } else {
                board.places.push(Place { x: inner, y, w: w - INDENT, h: TIME, what: time });
                y += TIME;
                for i in 0..n {
                    board.places.push(Place { x: inner - 6., y, w: w - INDENT + 6., h: CARD, what: what(i) });
                    y += CARD + GAP;
                }
                y += 8.;
            }
        }
        if rows.is_empty() {
            board.places.push(Place { x: inner, y, w: w - INDENT, h: TIME, what: What::Nothing(d) });
            y += TIME + 8.;
        }
        if !marked {
            board.places.push(Place { x, y, w, h: NOW, what: What::Now });
            y += NOW;
        }
        board.lines.push((x, line, y));
        board.height = board.height.max(y + if agenda { 14. } else { 0. });
    }
    board
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::test_entries::entry;

    const MONDAY: NaiveDate = NaiveDate::from_ymd_opt(2026, 10, 26).unwrap();

    fn at(day: u64, hour: u32) -> i64 {
        unix_of((MONDAY + Days::new(day)).and_hms_opt(hour, 0, 0).unwrap())
    }

    fn airing(id: i64, day: u64, hour: u32, episode: u32) -> AiringScheduleItem {
        AiringScheduleItem { episode, airing_at: at(day, hour), media: entry(id, "A"), country: Some("JP".into()) }
    }

    #[test]
    fn weeks() {
        let sunday = NaiveDate::from_ymd_opt(2026, 11, 1).unwrap();
        assert_eq!(monday(sunday, 0), MONDAY);
        assert_eq!(monday(MONDAY, 1).to_string(), "2026-11-02");
        assert_eq!(monday(MONDAY, -1).to_string(), "2026-10-19");
        let (from, to) = bounds(MONDAY);
        assert_eq!((local(from).date(), local(to).date()), (MONDAY, monday(MONDAY, 1)));
        let style = DateStyle::default();
        assert_eq!(week_label(MONDAY, sunday, &style), "26 Oct – 1 Nov");
        assert_eq!(week_label(monday(MONDAY, 9), sunday, &style), "28 Dec 2026 – 3 Jan 2027");
    }

    #[test]
    fn episodes_released_together_are_one_card() {
        let items = [airing(1, 0, 9, 2), airing(1, 0, 9, 1), airing(2, 0, 9, 5), airing(1, 2, 9, 3)];
        let days = days(MONDAY, &items, &[0, 1, 2, 3], Vec::new());
        assert_eq!(days[0], [Row::Slot {
            at: at(0, 9),
            airings: vec![Airing { item: 0, episodes: vec![1, 2] }, Airing { item: 2, episodes: vec![5] }],
        }]);
        assert_eq!(days[2].len(), 1);
        assert_eq!(episodes_label(&[1, 2, 3]), "1–3");
        assert_eq!(episodes_label(&[1, 3]), "1, 3");
        assert_eq!(episodes_label(&[7]), "7");
    }

    #[test]
    fn a_week_without_the_usual_episode_is_a_break() {
        let mut e = entry(1, "Weekly");
        e.airing_status = "RELEASING".into();
        e.user_status = "CURRENT".into();
        e.next_airing_at = Some(at(9, 20));
        e.next_airing_episode = Some(5);
        let week = bounds(MONDAY);
        let now = at(1, 0);
        let found = breaks([&e], &HashSet::new(), week, now);
        assert_eq!(found, [Break { id: 1, expected: at(2, 20), next_episode: 5, next_at: at(9, 20) }]);
        assert_eq!(breaks([&e], &HashSet::from([1]), week, now), []);
        // Its first episode is still to come
        e.next_airing_episode = Some(1);
        assert_eq!(breaks([&e], &HashSet::new(), week, now), []);
        e.next_airing_episode = Some(5);
        e.user_status = "DROPPED".into();
        assert_eq!(breaks([&e], &HashSet::new(), week, now), []);
    }

    #[test]
    fn scope_and_status() {
        let mut prefs = SchedulePrefs::default();
        let mut e = entry(1, "A");
        e.user_status = "PLANNING".into();
        assert!(passes(&prefs, Some(&e)) && !passes(&prefs, None));
        prefs.watching = true;
        assert!(!passes(&prefs, Some(&e)));
        prefs = SchedulePrefs { all: true, ..prefs };
        prefs.watching = false;
        assert!(passes(&prefs, None));
    }

    #[test]
    fn nothing_overlaps_on_the_board() {
        let items: Vec<_> = (0..9).map(|i| airing(i, if i < 5 { 1 } else { 3 }, 9 + (i / 3) as u32, 1)).collect();
        let days = days(MONDAY, &items, &(0..9).collect::<Vec<_>>(), Vec::new());
        for agenda in [false, true] {
            let b = board(&days, agenda, 1040., Some((1, at(1, 9) + 60)));
            assert_eq!(b.places.iter().filter(|p| matches!(p.what, What::Card { .. })).count(), 9);
            assert_eq!(b.places.iter().filter(|p| p.what == What::Now).count(), 1);
            for (i, p) in b.places.iter().enumerate() {
                assert!(p.x + p.w <= 1041. && p.y + p.h <= b.height + 1., "{p:?}");
                for q in &b.places[i + 1..] {
                    let apart = p.x + p.w <= q.x || q.x + q.w <= p.x || p.y + p.h <= q.y || q.y + q.h <= p.y;
                    assert!(apart, "{p:?} {q:?}");
                }
            }
        }
    }
}
