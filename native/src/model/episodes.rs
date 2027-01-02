//! What of an anime was watched, has aired and is on disk: totals, ranges, the progress bar (port of
//! `src/lib/episodes.ts`).

use std::collections::HashSet;

use tora_core::db::AnimeEntry;

use super::dates::DateStyle;
use super::format::countdown;

/// Sorted episode numbers as ranges: `[1, 2, 3, 5]` → `["1–3", "5"]`.
fn ranges(episodes: &[u32]) -> Vec<String> {
    episodes
        .chunk_by(|a, b| *b == a + 1)
        .map(|run| match run {
            [one] => one.to_string(),
            _ => format!("{}–{}", run[0], run[run.len() - 1]),
        })
        .collect()
}

fn sorted(episodes: &[u32]) -> Vec<u32> {
    let mut out: Vec<u32> = episodes.iter().copied().filter(|n| *n > 0).collect();
    out.sort_unstable();
    out.dedup();
    out
}

/// "Ep 1–3, 5" (at most `max` ranges); "" for none.
pub fn ranges_text(episodes: &[u32], max: usize) -> String {
    let ranges = ranges(&sorted(episodes));
    if ranges.is_empty() {
        return String::new();
    }
    let more = if ranges.len() > max { ", …" } else { "" };
    format!("Ep {}{more}", ranges[..ranges.len().min(max)].join(", "))
}

fn total(a: &AnimeEntry) -> Option<u32> {
    a.episodes.filter(|n| *n > 0)
}

/// The episode watched last, to see it again; `None` when it isn't on disk.
pub fn previous(a: &AnimeEntry) -> Option<u32> {
    Some(a.user_progress).filter(|n| a.available_episodes.contains(n))
}

/// The last episode that has aired, `None` when unknown. A past `next_airing_at` (data not refreshed
/// since) means that episode has aired too.
pub fn latest_aired(a: &AnimeEntry, now: i64) -> Option<u32> {
    if let Some(next) = a.next_airing_episode.filter(|n| *n > 0) {
        let aired = a.next_airing_at.is_some_and(|at| at > 0 && at <= now);
        return Some(if aired { next } else { next - 1 });
    }
    match a.airing_status.as_str() {
        "FINISHED" => a.episodes,
        "NOT_YET_RELEASED" => Some(0),
        _ => None,
    }
}

/// Taiga's guess for an unknown total while airing: 12, 26 or 52.
pub fn estimated_total(a: &AnimeEntry, now: i64) -> Option<u32> {
    if total(a).is_some() || a.airing_status == "FINISHED" {
        return None;
    }
    let on_disk = a.available_episodes.iter().copied().max().unwrap_or(0);
    match latest_aired(a, now).unwrap_or(0).max(a.user_progress).max(on_disk) {
        0..12 => Some(12),
        12..24 => Some(26),
        24..50 => Some(52),
        _ => None,
    }
}

/// The total in "Ep 5 / 12": `12`, `~12` (estimated) or `?`.
pub fn total_label(a: &AnimeEntry, now: i64) -> String {
    match (total(a), estimated_total(a, now)) {
        (Some(n), _) => n.to_string(),
        (None, Some(n)) => format!("~{n}"),
        (None, None) => "?".into(),
    }
}

/// Episodes on disk past the progress.
pub fn unwatched_on_disk(a: &AnimeEntry, progress: u32) -> usize {
    a.available_episodes.iter().filter(|ep| **ep > progress).count()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StripKind {
    Disk,
    /// On disk, in a library folder that can't be read now
    Offline,
    /// Aired past the progress, not on disk
    Missing,
}

/// A run of episodes in the bar's thin strip; `start` and `width` are parts of the bar (0–1).
#[derive(Clone, Debug, PartialEq)]
pub struct StripRun {
    pub from: u32,
    pub to: u32,
    pub start: f32,
    pub width: f32,
    pub kind: StripKind,
}

/// Taiga's bar: the watched part, plus a thin strip of the episodes on disk and the aired ones past the
/// progress that are missing. Nothing is drawn past the last aired episode.
#[derive(Clone, Debug, PartialEq)]
pub struct EpisodeBar {
    /// 0–1
    pub watched: f32,
    pub strip: Vec<StripRun>,
}

struct Availability {
    on_disk: Vec<u32>,
    missing: Vec<u32>,
    /// Episodes the full bar stands for
    scale: u32,
}

fn availability(a: &AnimeEntry, now: i64) -> Availability {
    let on_disk = sorted(&a.available_episodes);
    let last_on_disk = on_disk.last().copied().unwrap_or(0);
    let aired = latest_aired(a, now);
    // Unknown total: Taiga's estimate, else what is known, plus a short tail while it is still airing
    let known = a.user_progress.max(aired.unwrap_or(0)).max(last_on_disk).max(1);
    let scale = total(a).or_else(|| estimated_total(a, now)).unwrap_or_else(|| match a.airing_status.as_str() {
        "RELEASING" => known + known.div_ceil(10).clamp(1, 12),
        _ => known,
    });
    let have: HashSet<u32> = on_disk.iter().copied().collect();
    let missing = (a.user_progress + 1..=aired.unwrap_or(last_on_disk).min(scale)).filter(|ep| !have.contains(ep)).collect();
    Availability { on_disk, missing, scale }
}

impl EpisodeBar {
    pub fn new(a: &AnimeEntry, now: i64) -> Self {
        let Availability { on_disk, missing, scale } = availability(a, now);
        let kind = |ep: &u32| if a.offline_episodes.contains(ep) { StripKind::Offline } else { StripKind::Disk };
        let mut marks: Vec<(u32, StripKind)> =
            on_disk.iter().filter(|ep| **ep <= scale).map(|ep| (*ep, kind(ep))).collect();
        marks.extend(missing.iter().map(|ep| (*ep, StripKind::Missing)));
        marks.sort_unstable_by_key(|m| m.0);
        let strip = marks
            .chunk_by(|x, y| x.1 == y.1 && y.0 == x.0 + 1)
            .map(|run| {
                let (from, to) = (run[0].0, run[run.len() - 1].0);
                StripRun {
                    from,
                    to,
                    start: (from - 1) as f32 / scale as f32,
                    width: (to - from + 1) as f32 / scale as f32,
                    kind: run[0].1,
                }
            })
            .collect();
        Self { watched: a.user_progress.min(scale) as f32 / scale as f32, strip }
    }
}

/// The bar's tooltip, one line per fact.
/// `files`: also which episodes are on disk.
pub fn bar_tooltip(a: &AnimeEntry, now: i64, dates: &DateStyle, files: bool) -> String {
    let progress = a.user_progress;
    let Availability { on_disk, mut missing, .. } = availability(a, now);
    if !files {
        missing.clear();
    }
    let of = match (total(a), estimated_total(a, now)) {
        (Some(n), _) => n.to_string(),
        (None, Some(n)) => format!("~{n} (estimated total)"),
        (None, None) => "?".into(),
    };
    let mut lines = vec![format!("Watched {progress} / {of}")];
    let (offline, readable): (Vec<u32>, Vec<u32>) = on_disk.iter().partition(|ep| a.offline_episodes.contains(ep));
    // What can be watched in one go: the run right after the progress
    let ready: Vec<u32> = (progress + 1..).take_while(|ep| readable.binary_search(ep).is_ok()).collect();
    if !ready.is_empty() {
        lines.push(format!("Ready to watch: {}", ranges_text(&ready, 1)));
    }
    if !offline.is_empty() {
        lines.push(format!("Offline: {} (library folder can't be read)", ranges_text(&offline, 8)));
    }
    if !missing.is_empty() {
        lines.push(format!("Missing: {}", ranges_text(&missing, 8)));
    } else if on_disk.iter().any(|ep| *ep > progress) {
        lines.push("All aired episodes are on disk".into());
    }
    match (a.next_airing_episode, a.next_airing_at) {
        (Some(ep), Some(at)) if at > now => {
            lines.push(format!("Ep {ep} airs {} (in {})", dates.weekday_time(at), countdown(at, now)));
        }
        _ if a.airing_status == "NOT_YET_RELEASED" => lines.push("Not yet aired".into()),
        _ => {}
    }
    if let Some(total) = total(a) {
        let extra = on_disk.iter().filter(|ep| **ep > total).count();
        if extra > 0 {
            lines.push(format!("{extra} on disk past episode {total}"));
        }
    }
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::test_entries::entry;

    fn airing(episodes: Option<u32>, next: Option<u32>, progress: u32, disk: &[u32]) -> AnimeEntry {
        let mut a = entry(1, "Show");
        a.airing_status = "RELEASING".into();
        a.episodes = episodes;
        a.next_airing_episode = next;
        a.next_airing_at = next.map(|_| 1_000);
        a.user_progress = progress;
        a.available_episodes = disk.to_vec();
        a
    }

    #[test]
    fn episodes_as_ranges() {
        assert_eq!(ranges_text(&[8, 1, 2, 3, 5, 2], 8), "Ep 1–3, 5, 8");
        assert_eq!(ranges_text(&[1, 3, 5], 2), "Ep 1, 3, …");
        assert_eq!(ranges_text(&[], 8), "");
    }

    #[test]
    fn the_previous_episode() {
        let disk = [1, 2, 3, 4, 12];
        assert_eq!(previous(&airing(Some(12), None, 3, &disk)), Some(3));
        assert_eq!(previous(&airing(Some(12), None, 12, &disk)), Some(12));
        // Nothing watched yet, or its file is gone
        assert_eq!(previous(&airing(Some(12), None, 0, &disk)), None);
        assert_eq!(previous(&airing(Some(12), None, 5, &disk)), None);
    }

    #[test]
    fn aired_episodes() {
        let a = airing(Some(12), Some(6), 0, &[]);
        assert_eq!(latest_aired(&a, 0), Some(5));
        assert_eq!(latest_aired(&a, 1_000), Some(6), "its time has passed");
        assert_eq!(latest_aired(&airing(None, None, 0, &[]), 0), None);
        let mut a = entry(1, "Show");
        assert_eq!(latest_aired(&a, 0), Some(12));
        a.airing_status = "NOT_YET_RELEASED".into();
        assert_eq!(latest_aired(&a, 0), Some(0));
    }

    #[test]
    fn unknown_totals_are_estimated() {
        for (progress, label) in [(3, "~12"), (12, "~26"), (30, "~52"), (70, "?")] {
            assert_eq!(total_label(&airing(None, None, progress, &[]), 0), label);
        }
        assert_eq!(total_label(&airing(Some(24), None, 3, &[]), 0), "24");
    }

    #[test]
    fn the_strip_has_disk_offline_and_missing_runs() {
        let mut a = airing(Some(10), Some(9), 3, &[1, 2, 4, 5, 7]);
        a.offline_episodes = vec![7];
        let bar = EpisodeBar::new(&a, 0);
        let runs: Vec<_> = bar.strip.iter().map(|r| (r.from, r.to, r.kind)).collect();
        assert_eq!(runs, [
            (1, 2, StripKind::Disk),
            (4, 5, StripKind::Disk),
            (6, 6, StripKind::Missing),
            (7, 7, StripKind::Offline),
            (8, 8, StripKind::Missing),
        ]);
        assert!((bar.watched - 0.3).abs() < 1e-6);
        assert!((bar.strip[1].start - 0.3).abs() < 1e-6 && (bar.strip[1].width - 0.2).abs() < 1e-6);
    }

    #[test]
    fn a_bar_never_overflows() {
        let mut a = airing(Some(12), None, 15, &[1, 13, 14]);
        a.airing_status = "FINISHED".into();
        let bar = EpisodeBar::new(&a, 0);
        assert_eq!(bar.watched, 1.);
        assert!(bar.strip.iter().all(|r| r.start + r.width <= 1.0001));
    }

    #[test]
    fn the_tooltip_says_what_can_be_watched() {
        let a = airing(Some(12), Some(8), 3, &[4, 5, 7]);
        let text = bar_tooltip(&a, 0, &DateStyle::default(), true);
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines[..3], ["Watched 3 / 12", "Ready to watch: Ep 4–5", "Missing: Ep 6"]);
        assert!(lines[3].starts_with("Ep 8 airs ") && lines[3].ends_with("(in 16m)"), "{}", lines[3]);
        let done = airing(Some(12), Some(6), 3, &[4, 5]);
        assert!(bar_tooltip(&done, 0, &DateStyle::default(), true).contains("All aired episodes are on disk"));
    }
}
