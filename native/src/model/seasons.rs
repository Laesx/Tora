//! Anime seasons (port of `src/lib/seasons.ts`). They follow broadcast quarters, like Taiga:
//! Winter = Jan–Mar, Spring = Apr–Jun, Summer = Jul–Sep, Fall = Oct–Dec.

use chrono::{Datelike, NaiveDate};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "UPPERCASE")]
pub enum Season {
    Winter,
    Spring,
    Summer,
    Fall,
}

impl Season {
    pub const ALL: [Self; 4] = [Self::Winter, Self::Spring, Self::Summer, Self::Fall];

    /// The trackers' name: `FALL`
    pub fn parse(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|s| s.name().eq_ignore_ascii_case(id))
    }

    pub fn name(self) -> &'static str {
        ["Winter", "Spring", "Summer", "Fall"][self as usize]
    }
}

/// Ordered by time.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct SeasonKey {
    pub year: i32,
    pub season: Season,
}

impl SeasonKey {
    pub fn of(date: NaiveDate) -> Self {
        Self { year: date.year(), season: Season::ALL[date.month0() as usize / 3] }
    }

    pub fn shift(self, by: i32) -> Self {
        let n = self.year * 4 + self.season as i32 + by;
        Self { year: n.div_euclid(4), season: Season::ALL[n.rem_euclid(4) as usize] }
    }

    pub fn label(self) -> String {
        format!("{} {}", self.season.name(), self.year)
    }
}

/// "Fall 2026", "2026", or "" from an entry's fields.
pub fn season_text(season: Option<&str>, year: Option<u32>) -> String {
    let name = season.and_then(Season::parse).map(Season::name);
    match (name, year) {
        (Some(name), Some(year)) => format!("{name} {year}"),
        (Some(name), None) => name.to_string(),
        (None, Some(year)) => year.to_string(),
        (None, None) => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn seasons_are_quarters() {
        let of = |m| SeasonKey::of(NaiveDate::from_ymd_opt(2026, m, 1).unwrap()).label();
        assert_eq!([of(1), of(3), of(4), of(9), of(12)], [
            "Winter 2026", "Winter 2026", "Spring 2026", "Summer 2026", "Fall 2026"
        ]);
    }

    #[test]
    fn shifting_crosses_years() {
        let fall = SeasonKey { year: 2026, season: Season::Fall };
        assert_eq!(fall.shift(1).label(), "Winter 2027");
        assert_eq!(fall.shift(-4).label(), "Fall 2025");
        assert_eq!(fall.shift(1).shift(-1), fall);
        assert!(fall < fall.shift(1));
    }

    #[test]
    fn text_from_what_is_known() {
        assert_eq!(season_text(Some("FALL"), Some(2026)), "Fall 2026");
        assert_eq!(season_text(None, Some(2026)), "2026");
        assert_eq!(season_text(Some(""), None), "");
    }
}
