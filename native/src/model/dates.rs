//! Dates and times in the user's format (port of `src/lib/dates.ts`). Settings → Appearance picks a
//! format; Auto follows the system's region. Names of days and months are English, like the interface.

use chrono::{DateTime, Datelike, Local, NaiveDate, NaiveDateTime, TimeZone as _, Timelike};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Order {
    Dmy,
    Mdy,
    Ymd,
}

/// How dates and times are written; made from the settings with [`DateStyle::new`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DateStyle {
    pub order: Order,
    pub separator: char,
    pub clock_24h: bool,
}

impl Default for DateStyle {
    fn default() -> Self {
        Self { order: Order::Dmy, separator: '/', clock_24h: true }
    }
}

/// The formats offered in Settings: locale tag as stored in `AppSettings.date_locale` (empty = Auto).
pub const DATE_LOCALES: [(&str, &str); 4] =
    [("", "Auto"), ("en-GB", "Day/month/year"), ("en-US", "Month/day/year"), ("en-CA", "Year-month-day")];

/// `AppSettings.time_format`
pub const TIME_FORMATS: [(&str, &str); 3] = [("auto", "Auto"), ("24h", "24h"), ("12h", "12h")];

const MONTHS: [&str; 12] = [
    "January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November",
    "December",
];

pub fn local(unix: i64) -> NaiveDateTime {
    DateTime::from_timestamp(unix, 0).unwrap_or_default().with_timezone(&Local).naive_local()
}

/// A time on the user's clock. One that a clock change skipped counts as the hour after.
pub fn unix_of(t: NaiveDateTime) -> i64 {
    let of = |t: NaiveDateTime| Local.from_local_datetime(&t).earliest().map(|t| t.timestamp());
    of(t).or_else(|| of(t + chrono::TimeDelta::hours(1))).unwrap_or_else(|| t.and_utc().timestamp())
}

/// When a day starts where the user is.
pub fn midnight(d: NaiveDate) -> i64 {
    unix_of(d.and_time(chrono::NaiveTime::MIN))
}

/// "GMT+1", "GMT+5:30"
pub fn utc_offset() -> String {
    let minutes = Local::now().offset().local_minus_utc() / 60;
    let (sign, minutes) = (if minutes < 0 { '-' } else { '+' }, minutes.abs());
    match minutes % 60 {
        0 => format!("GMT{sign}{}", minutes / 60),
        rest => format!("GMT{sign}{}:{rest:02}", minutes / 60),
    }
}

pub fn now_unix() -> i64 {
    Local::now().timestamp()
}

/// A number below `n`, for things like "open a random anime": the clock is random enough.
pub fn random(n: usize) -> usize {
    let nanos = Local::now().timestamp_nanos_opt().unwrap_or(0) as u64;
    // Clocks tick in steps: mix the digits
    (nanos.wrapping_mul(0x9e37_79b9_7f4a_7c15) >> 33) as usize % n.max(1)
}

/// Today where the user is, as stored: `2026-11-04`
pub fn today_iso() -> String {
    Local::now().date_naive().to_string()
}

/// Calendars start on Sunday where dates put the month first, else on Monday.
pub fn week_starts_monday(style: &DateStyle) -> bool {
    style.order != Order::Mdy
}

pub fn parse_iso(iso: &str) -> Option<NaiveDate> {
    (iso.len() == 10).then(|| NaiveDate::parse_from_str(iso, "%Y-%m-%d").ok()).flatten()
}

impl DateStyle {
    /// `setting` and `system` are locale tags ("en-GB", "es_ES.UTF-8"); `clock` is "auto", "24h" or "12h".
    pub fn new(setting: &str, system: &str, clock: &str) -> Self {
        let tag = if setting.is_empty() { system } else { setting };
        let mut parts = tag.split(['-', '_', '.', '@']);
        let language = parts.next().unwrap_or_default().to_lowercase();
        let region = parts.find(|p| p.len() == 2 && p.chars().all(|c| c.is_ascii_alphabetic()));
        let region = region.map(str::to_uppercase).unwrap_or_else(|| match language.as_str() {
            "en" => "US".into(),
            "ja" => "JP".into(),
            "zh" => "CN".into(),
            "ko" => "KR".into(),
            "sv" => "SE".into(),
            other => other.to_uppercase(),
        });
        let region = region.as_str();
        let order = match region {
            "US" | "PH" => Order::Mdy,
            "CA" | "CN" | "HU" | "IR" | "JP" | "KR" | "LT" | "MN" | "SE" | "TW" | "ZA" => Order::Ymd,
            _ => Order::Dmy,
        };
        let separator = match region {
            "CA" | "LT" | "NL" | "SE" => '-',
            "AT" | "BG" | "BY" | "CH" | "CZ" | "DE" | "DK" | "EE" | "FI" | "HR" | "HU" | "IS" | "KZ" | "LV" | "MK"
            | "NO" | "PL" | "RO" | "RS" | "RU" | "SI" | "SK" | "TR" | "UA" => '.',
            _ => '/',
        };
        let twelve = matches!(region, "US" | "CA" | "AU" | "NZ" | "IN" | "PH" | "PK" | "EG" | "SA" | "MY" | "CO");
        let clock_24h = match clock {
            "24h" => true,
            "12h" => false,
            _ => !twelve,
        };
        Self { order, separator, clock_24h }
    }

    fn join(&self, day: &str, month: &str, year: &str) -> String {
        let parts = match self.order {
            Order::Dmy => [day, month, year],
            Order::Mdy => [month, day, year],
            Order::Ymd => [year, month, day],
        };
        parts.join(&self.separator.to_string())
    }

    pub fn date(&self, d: NaiveDate) -> String {
        self.join(&format!("{:02}", d.day()), &format!("{:02}", d.month()), &d.year().to_string())
    }

    /// A stored `2026-11-04`; anything that isn't a full date stays as it is.
    pub fn iso(&self, iso: &str) -> String {
        parse_iso(iso).map_or_else(|| iso.to_string(), |d| self.date(d))
    }

    pub fn placeholder(&self) -> String {
        self.join("dd", "mm", "yyyy")
    }

    pub fn time(&self, t: NaiveDateTime) -> String {
        if self.clock_24h {
            return format!("{:02}:{:02}", t.hour(), t.minute());
        }
        let (pm, hour) = t.hour12();
        format!("{hour}:{:02} {}", t.minute(), if pm { "PM" } else { "AM" })
    }

    /// "4 November" / "November 4"
    /// "4 November 2026", "November 4, 2026"
    pub fn written(&self, d: NaiveDate, short: bool) -> String {
        let day = self.day_month(d, short);
        let comma = if day.ends_with(|c: char| c.is_ascii_digit()) { "," } else { "" };
        format!("{day}{comma} {}", d.year())
    }

    pub fn day_month(&self, d: NaiveDate, short: bool) -> String {
        let name = MONTHS[d.month0() as usize];
        let name = if short { &name[..3] } else { name };
        match self.order {
            Order::Dmy => format!("{} {name}", d.day()),
            _ => format!("{name} {}", d.day()),
        }
    }

    /// "Wed 21:30"
    pub fn weekday_time(&self, unix: i64) -> String {
        let t = local(unix);
        format!("{} {}", t.weekday(), self.time(t))
    }

    /// "Wednesday, 4 November 2026 at 21:30" (tooltips)
    pub fn exact(&self, unix: i64) -> String {
        let t = local(unix);
        format!("{}, {} at {}", t.format("%A"), self.written(t.date(), false), self.time(t))
    }

    /// AniList's dates with unknown parts: "4 Jul 2026", "Jul 2026", "2026".
    pub fn fuzzy(&self, value: &str) -> String {
        if let Some(d) = parse_iso(value) {
            return self.written(d, true);
        }
        match parse_iso(&format!("{value}-01")) {
            Some(d) => format!("{} {}", &MONTHS[d.month0() as usize][..3], d.year()),
            None => value.to_string(),
        }
    }

    /// The text of a date field → `YYYY-MM-DD`; "" when empty; `None` while it isn't a real date. The
    /// year needs its 4 digits (from 1900), so a half-typed one never counts. A pasted `2026-11-04`
    /// works in any format.
    pub fn parse_field(&self, text: &str) -> Option<String> {
        let fields: Vec<&str> =
            text.split(|c: char| "/-.".contains(c) || c.is_whitespace()).filter(|f| !f.is_empty()).collect();
        let &[a, b, c] = fields.as_slice() else {
            return fields.is_empty().then(String::new);
        };
        let order = if a.len() == 4 { Order::Ymd } else { self.order };
        let (day, month, year) = match order {
            Order::Dmy => (a, b, c),
            Order::Mdy => (b, a, c),
            Order::Ymd => (c, b, a),
        };
        let digits = |s: &str, max: usize| s.len() <= max && s.bytes().all(|b| b.is_ascii_digit());
        if !(digits(day, 2) && digits(month, 2) && digits(year, 4) && year.len() == 4) {
            return None;
        }
        let year: i32 = year.parse().ok()?;
        let date = NaiveDate::from_ymd_opt(year, month.parse().ok()?, day.parse().ok()?)?;
        (year >= 1900).then(|| date.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn style(setting: &str) -> DateStyle {
        DateStyle::new(setting, "", "auto")
    }

    #[test]
    fn formats_follow_the_region() {
        for (tag, date, time) in [
            ("en-GB", "04/11/2026", "21:05"),
            ("en-US", "11/04/2026", "9:05 PM"),
            ("en-CA", "2026-11-04", "9:05 PM"),
            ("de-DE", "04.11.2026", "21:05"),
            ("es_ES.UTF-8", "04/11/2026", "21:05"),
            ("es-ES_tradnl", "04/11/2026", "21:05"),
            ("zh-Hans-CN", "2026/11/04", "21:05"),
            ("ja", "2026/11/04", "21:05"),
            ("", "04/11/2026", "21:05"),
        ] {
            let d = NaiveDate::from_ymd_opt(2026, 11, 4).unwrap();
            assert_eq!(style(tag).date(d), date, "{tag}");
            assert_eq!(style(tag).time(d.and_hms_opt(21, 5, 0).unwrap()), time, "{tag}");
        }
    }

    #[test]
    fn the_settings_win_over_the_system() {
        let s = DateStyle::new("en-GB", "en-US", "12h");
        assert_eq!((s.order, s.clock_24h), (Order::Dmy, false));
        assert_eq!(DateStyle::new("", "en-US", "24h"), DateStyle { order: Order::Mdy, separator: '/', clock_24h: true });
        let midnight = NaiveDate::from_ymd_opt(2026, 1, 1).unwrap().and_hms_opt(0, 7, 0).unwrap();
        assert_eq!(s.time(midnight), "12:07 AM");
        assert_eq!(style("en-GB").time(midnight), "00:07");
    }

    #[test]
    fn stored_dates() {
        let s = style("en-GB");
        assert_eq!(s.iso("2026-11-04"), "04/11/2026");
        assert_eq!(s.iso("2026"), "2026");
        assert_eq!(["2026-07-04", "2026-07", "2026"].map(|d| s.fuzzy(d)), ["4 Jul 2026", "Jul 2026", "2026"]);
        assert_eq!(style("en-US").fuzzy("2026-07-04"), "Jul 4, 2026");
    }

    #[test]
    fn typed_dates() {
        let gb = style("en-GB");
        for (text, iso) in [
            ("4/11/2026", Some("2026-11-04")),
            (" 04.11.2026 ", Some("2026-11-04")),
            ("2026-11-04", Some("2026-11-04")),
            ("", Some("")),
            ("4/11/20", None),
            ("4/11", None),
            ("31/02/2026", None),
            ("4/11/1850", None),
            ("a/b/2026", None),
        ] {
            assert_eq!(gb.parse_field(text).as_deref(), iso, "{text}");
        }
        assert_eq!(style("en-US").parse_field("4/11/2026").as_deref(), Some("2026-04-11"));
        assert_eq!(gb.placeholder(), "dd/mm/yyyy");
    }
}
