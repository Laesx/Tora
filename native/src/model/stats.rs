//! Numbers and charts of the Stats tab (port of `src/features/stats/StatsView.tsx`).

use std::collections::HashMap;

use chrono::{Datelike, Days, NaiveDate, Timelike, Weekday};
use tora_core::db::WatchEvent;

use super::dates::local;
use super::history::month_of;

pub const WEEKS: usize = 53;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Month {
    /// See [`super::history::Period::Months`]
    pub month: i32,
    pub episodes: u32,
    pub minutes: u32,
}

/// The last year of watching, by the user's own days.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Activity {
    per_day: HashMap<NaiveDate, u32>,
    /// Days in a row up to today (or yesterday: today isn't over)
    pub streak: u32,
    pub longest: u32,
    /// The last twelve, oldest first
    pub months: Vec<Month>,
    pub weekday: Option<Weekday>,
    pub hour: Option<u32>,
    /// What the episodes were logged by, the most used first
    pub players: Vec<(String, u32)>,
    pub busiest: u32,
}

fn most(counts: &[u32]) -> Option<usize> {
    let max = counts.iter().copied().max().filter(|n| *n > 0)?;
    counts.iter().position(|n| *n == max)
}

impl Activity {
    pub fn new(events: &[WatchEvent], today: NaiveDate) -> Self {
        let mut a = Self::default();
        let first = month_of(today) - 11;
        a.months = (first..first + 12).map(|month| Month { month, ..Month::default() }).collect();
        let (mut weekdays, mut hours) = ([0; 7], [0; 24]);
        let mut players = HashMap::<&str, u32>::new();
        for e in events {
            let at = local(e.t);
            *a.per_day.entry(at.date()).or_default() += 1;
            weekdays[at.weekday().num_days_from_monday() as usize] += 1;
            hours[at.hour() as usize] += 1;
            *players.entry(if e.player == "Manual" { "Manual updates" } else { &e.player }).or_default() += 1;
            let month = month_of(at.date()) - first;
            if let Some(m) = usize::try_from(month).ok().and_then(|m| a.months.get_mut(m)) {
                m.episodes += 1;
                m.minutes += e.minutes;
            }
        }
        a.weekday = most(&weekdays).and_then(|d| Weekday::try_from(d as u8).ok());
        a.hour = most(&hours).map(|h| h as u32);
        a.players = players.into_iter().map(|(name, n)| (name.to_string(), n)).collect();
        a.players.sort_by(|x, y| y.1.cmp(&x.1).then_with(|| x.0.cmp(&y.0)));
        a.busiest = a.per_day.values().copied().max().unwrap_or(0);

        let mut run = 0;
        for back in (0..=366).rev() {
            let on = a.on(today - Days::new(back)) > 0;
            run = if on { run + 1 } else if back == 0 { run } else { 0 };
            a.longest = a.longest.max(run);
        }
        a.streak = run;
        a
    }

    pub fn on(&self, day: NaiveDate) -> u32 {
        self.per_day.get(&day).copied().unwrap_or(0)
    }
}

/// The first day of the year of weeks that ends with today's.
pub fn first_day(today: NaiveDate, monday_first: bool) -> NaiveDate {
    let into_week =
        if monday_first { today.weekday().num_days_from_monday() } else { today.weekday().num_days_from_sunday() };
    today - Days::new(into_week as u64 + (WEEKS as u64 - 1) * 7)
}

/// The columns of `weeks` where a month starts, with its short name; one too close to the edge is left out.
pub fn month_marks(first: NaiveDate, weeks: usize) -> Vec<(usize, String)> {
    (0..weeks.saturating_sub(1))
        .map(|w| (w, first + Days::new(w as u64 * 7)))
        .filter(|(_, d)| d.day() <= 7)
        .map(|(w, d)| (w, d.format("%b").to_string()))
        .collect()
}

/// "45 min", "7.5 h", "1,204 h"
pub fn hours(minutes: u64) -> String {
    let h = minutes as f64 / 60.;
    if h < 1. {
        format!("{minutes} min")
    } else if h < 10. {
        format!("{h:.1} h")
    } else {
        format!("{} h", super::format::grouped(h.round() as u64))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::dates::unix_of;

    const TODAY: NaiveDate = NaiveDate::from_ymd_opt(2026, 11, 4).unwrap();

    fn event(back: u64, hour: u32, player: &str) -> WatchEvent {
        WatchEvent { t: unix_of((TODAY - Days::new(back)).and_hms_opt(hour, 0, 0).unwrap()), minutes: 24, player: player.into() }
    }

    #[test]
    fn streaks() {
        // Nothing yet today: the streak still stands
        let a = Activity::new(&[event(1, 20, "mpv"), event(2, 20, "mpv"), event(9, 9, "Manual")], TODAY);
        assert_eq!((a.streak, a.longest), (2, 2));
        let a = Activity::new(&[event(0, 20, "mpv"), event(1, 20, "mpv")], TODAY);
        assert_eq!((a.streak, a.longest), (2, 2));
        let a = Activity::new(&[event(2, 20, "mpv"), event(3, 20, "mpv"), event(4, 1, "mpv")], TODAY);
        assert_eq!((a.streak, a.longest), (0, 3));
        assert_eq!(Activity::new(&[], TODAY).streak, 0);
    }

    #[test]
    fn when_and_with_what() {
        let events = [event(0, 20, "mpv"), event(0, 20, "mpv"), event(7, 20, "Manual"), event(40, 9, "VLC")];
        let a = Activity::new(&events, TODAY);
        assert_eq!((a.weekday, a.hour), (Some(Weekday::Wed), Some(20)));
        assert_eq!(a.players[0], ("mpv".to_string(), 2));
        assert!(a.players.iter().any(|(p, _)| p == "Manual updates"));
        assert_eq!((a.on(TODAY), a.busiest), (2, 2));
        let last = a.months.last().unwrap();
        assert_eq!((last.month, last.episodes, last.minutes), (2026 * 12 + 10, 2, 48));
        assert_eq!(a.months.len(), 12);
    }

    #[test]
    fn the_year_of_weeks() {
        let first = first_day(TODAY, true);
        assert_eq!(first.weekday(), Weekday::Mon);
        assert_eq!(first + Days::new(52 * 7 + 2), TODAY);
        assert_eq!(first_day(TODAY, false).weekday(), Weekday::Sun);
        assert_eq!(month_marks(first, WEEKS).len(), 12);
        assert_eq!([hours(45), hours(450), hours(72_240)], ["45 min", "7.5 h", "1,204 h"]);
    }
}
