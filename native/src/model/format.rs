//! Sizes, durations and relative times as text (port of `src/lib/format.ts`).

pub fn bytes(n: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut value = n as f64;
    let mut unit = 0;
    while value >= 1024. && unit < UNITS.len() - 1 {
        value /= 1024.;
        unit += 1;
    }
    let decimals = [0, 0, 1, 2, 2][unit];
    format!("{value:.decimals$} {}", UNITS[unit])
}

/// Time until `at` (unix seconds): "3d 4h", "2h 10m", "5m", "Airing now".
pub fn countdown(at: i64, now: i64) -> String {
    let left = at - now;
    let (days, hours, minutes) = (left / 86_400, left % 86_400 / 3_600, left % 3_600 / 60);
    match () {
        _ if left <= 0 => "Airing now".into(),
        _ if days > 0 => format!("{days}d {hours}h"),
        _ if hours > 0 => format!("{hours}h {minutes}m"),
        _ => format!("{minutes}m"),
    }
}

/// "3 days ago", or "3d ago" when `short`. Weeks cover anything under a month, months under a year.
pub fn relative(at: i64, now: i64, short: bool) -> String {
    const HOUR: i64 = 3_600;
    const DAY: i64 = 24 * HOUR;
    let ago = (now - at).max(0);
    let (size, letter, word) = match ago {
        0..60 => return "just now".into(),
        60..HOUR => (60, "m", "min"),
        HOUR..DAY => (HOUR, "h", "hour"),
        _ if ago < 7 * DAY => (DAY, "d", "day"),
        _ if ago < 30 * DAY => (7 * DAY, "w", "week"),
        _ if ago < 365 * DAY => (30 * DAY, "mo", "month"),
        _ => (365 * DAY, "y", "year"),
    };
    let n = ago / size;
    match word {
        _ if short => format!("{n}{letter} ago"),
        "min" => format!("{n} min ago"),
        "day" if n == 1 => "yesterday".into(),
        _ => format!("{} ago", plural(n as usize, word)),
    }
}

/// "0.8 s", "12 s", "2 min 5 s"
pub fn duration_ms(ms: u64) -> String {
    if ms < 9_950 {
        return format!("{:.1} s", ms as f64 / 1000.);
    }
    let s = (ms + 500) / 1000;
    if s < 60 { format!("{s} s") } else { format!("{} min {} s", s / 60, s % 60) }
}

/// `95` → "1h 35m"
pub fn minutes(total: u64) -> String {
    match (total / 60, total % 60) {
        (0, m) => format!("{m}m"),
        (h, m) => format!("{h}h {m}m"),
    }
}

/// "1 episode", "3 episodes"
pub fn plural(n: usize, word: &str) -> String {
    format!("{n} {word}{}", if n == 1 { "" } else { "s" })
}

/// What to tell about a tracker that couldn't be reached, without the request behind it; `None` for other
/// errors, whose own words help.
pub fn unreachable(error: &str) -> Option<String> {
    let (before, _) = error.split_once(" network error")?;
    let name = before.rsplit(": ").next()?;
    Some(format!("{name} can't be reached"))
}

/// "12,345"
pub fn grouped(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, d) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(d);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes() {
        assert_eq!(
            [0, 900, 2048, 5 << 20, 3 << 30, 5 << 40].map(bytes),
            ["0 B", "900 B", "2 KB", "5.0 MB", "3.00 GB", "5.00 TB"]
        );
    }

    #[test]
    fn times() {
        assert_eq!(countdown(100, 200), "Airing now");
        assert_eq!(countdown(3 * 86_400 + 4 * 3_600, 0), "3d 4h");
        assert_eq!(countdown(7_800, 0), "2h 10m");
        let ago = |s: i64| (relative(0, s, false), relative(0, s, true));
        assert_eq!(ago(30), ("just now".into(), "just now".into()));
        assert_eq!(ago(120), ("2 min ago".into(), "2m ago".into()));
        assert_eq!(ago(86_400), ("yesterday".into(), "1d ago".into()));
        assert_eq!(ago(15 * 86_400), ("2 weeks ago".into(), "2w ago".into()));
        assert_eq!(ago(400 * 86_400), ("1 year ago".into(), "1y ago".into()));
        assert_eq!([800, 12_400, 125_000].map(duration_ms), ["0.8 s", "12 s", "2 min 5 s"]);
        assert_eq!([35, 95].map(minutes), ["35m", "1h 35m"]);
    }

    #[test]
    fn a_lost_connection_is_told_without_the_request() {
        let error = "AniList network error: error sending request for url (https://graphql.anilist.co/)";
        assert_eq!(unreachable(error).as_deref(), Some("AniList can't be reached"));
        assert_eq!(unreachable(&format!("The list was not made: {error}")).as_deref(), Some("AniList can't be reached"));
        assert_eq!(unreachable("AniList is busy"), None);
    }
}
