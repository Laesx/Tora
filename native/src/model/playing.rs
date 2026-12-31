//! What the playing file does to the list, and what Now Playing shows while nothing plays.

use chrono::{Days, NaiveDate};
use tora_core::db::AnimeEntry;
use tora_core::detection::anisthesia::DetectedMediaSession;

use super::dates::parse_iso;
use super::episodes::{latest_aired, unwatched_on_disk};

const RECENT_DAYS: u64 = 14;

/// Where the list update of the playing episode stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Update {
    /// No anime of the list is called that
    Unmatched,
    /// Matched, but the name has no episode number
    NoEpisode,
    Done,
    /// At or below the progress: a rewatch changes nothing
    Seen,
    /// Manual mode: the user says when
    Ask(u32),
    OnClose,
    /// Seconds left
    Counting(u64),
    /// The player isn't in front
    Paused(u64),
}

impl Update {
    pub fn of(s: &DetectedMediaSession, delay: u64, now: i64) -> Self {
        if s.matched_anime_id.is_none() {
            return Self::Unmatched;
        }
        let Some(episode) = s.parsed.episode_number else { return Self::NoEpisode };
        if s.auto_synced {
            Self::Done
        } else if s.is_already_seen() {
            Self::Seen
        } else if s.awaiting_confirmation {
            Self::Ask(episode)
        } else if s.waiting_for_close {
            Self::OnClose
        } else {
            match s.update_due_at {
                Some(due) => Self::Counting((due - now).max(0) as u64),
                None => Self::Paused(s.update_remaining_seconds.unwrap_or(delay)),
            }
        }
    }

    /// Whether its text changes every second.
    pub fn ticks(self) -> bool {
        matches!(self, Self::Counting(n) if n > 0)
    }
}

/// "1:05" from a minute on, else "42 s".
pub fn clock(seconds: u64) -> String {
    if seconds >= 60 { format!("{}:{:02}", seconds / 60, seconds % 60) } else { format!("{seconds} s") }
}

pub fn same_file(a: &DetectedMediaSession, b: &DetectedMediaSession) -> bool {
    a.cleaned_media_title == b.cleaned_media_title && a.player_name == b.player_name
}

/// The best name there is for what plays.
pub fn title(s: &DetectedMediaSession) -> &str {
    let known = s.matched_anime_title.as_deref().unwrap_or_default();
    [known, &s.parsed.anime_title, &s.cleaned_media_title].into_iter().find(|t| !t.is_empty()).unwrap_or("Unknown")
}

fn watching(a: &AnimeEntry) -> bool {
    matches!(a.user_status.as_str(), "CURRENT" | "REPEATING")
}

/// The next episode is only in a library folder that can't be read right now.
pub fn next_offline(a: &AnimeEntry) -> bool {
    a.offline_episodes.contains(&(a.user_progress + 1))
}

/// Anime being watched whose next episode is on disk: the ones that play now first, then the latest. Without
/// `files` the ones whose next episode is out.
pub fn continue_watching<'a>(
    all: &'a [AnimeEntry],
    files: bool,
    now: i64,
    shown: impl Fn(&AnimeEntry) -> bool,
) -> Vec<&'a AnimeEntry> {
    let there = |a: &AnimeEntry| {
        let next = a.user_progress + 1;
        if files { a.available_episodes.contains(&next) } else { latest_aired(a, now).is_some_and(|last| next <= last) }
    };
    let mut found: Vec<_> = all
        .iter()
        .filter(|a| watching(a) && there(a) && shown(a))
        .collect();
    found.sort_by_key(|a| (next_offline(a), std::cmp::Reverse(a.updated_at)));
    found
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Totals {
    pub on_disk: usize,
    pub anime_on_disk: usize,
    pub watching: usize,
    pub airing: usize,
}

pub fn totals(all: &[AnimeEntry]) -> Totals {
    let mut t = Totals::default();
    for a in all {
        if watching(a) {
            t.watching += 1;
            t.airing += (a.airing_status == "RELEASING") as usize;
        }
        if !matches!(a.user_status.as_str(), "COMPLETED" | "DROPPED") {
            let n = unwatched_on_disk(a, a.user_progress);
            t.on_disk += n;
            t.anime_on_disk += (n > 0) as usize;
        }
    }
    t
}

/// What started and what finished airing in the last two weeks, newest first. An anime that did both (a
/// film, a single special) only finished.
pub fn recently_aired(all: &[AnimeEntry], today: NaiveDate) -> (Vec<&AnimeEntry>, Vec<&AnimeEntry>) {
    let from = today - Days::new(RECENT_DAYS);
    let recent = |date: &Option<String>| date.as_deref().and_then(parse_iso).is_some_and(|d| d >= from && d <= today);
    let listed = || all.iter().filter(|a| a.user_status != "DROPPED");
    let mut finished: Vec<_> = listed().filter(|a| a.airing_status == "FINISHED" && recent(&a.end_date)).collect();
    let mut started: Vec<_> =
        listed().filter(|a| recent(&a.start_date) && !finished.iter().any(|f| f.id == a.id)).collect();
    finished.sort_by(|a, b| b.end_date.cmp(&a.end_date));
    started.sort_by(|a, b| b.start_date.cmp(&a.start_date));
    (started, finished)
}

/// Episodes left, and the minutes they take; only once it finished airing.
pub fn to_finish(a: &AnimeEntry, skip_op_ed: bool) -> Option<(u32, u64)> {
    let left = a.episodes?.checked_sub(a.user_progress).filter(|n| *n > 0)?;
    let minutes = super::sort::time_left_minutes(a, a.user_progress, skip_op_ed)?;
    (a.airing_status == "FINISHED").then_some((left, minutes))
}

/// Episodes that are on disk now and weren't, past the progress of anime being watched: `(id, episode)` with
/// the first new one of each.
pub fn new_on_disk(before: &AnimeEntry, after: &AnimeEntry) -> Option<u32> {
    if !watching(after) {
        return None;
    }
    let new = |ep: &&u32| **ep > after.user_progress && !before.available_episodes.contains(ep);
    after.available_episodes.iter().filter(new).min().copied()
}

#[cfg(test)]
pub fn test_session(file: &str) -> DetectedMediaSession {
    DetectedMediaSession {
        player_id: "mpv".into(),
        player_name: "mpv".into(),
        process_id: 1,
        executable_path: String::new(),
        raw_window_title: file.into(),
        cleaned_media_title: file.into(),
        parsed: tora_core::detection::anitomy::parse_filename(file),
        matched_anime_id: None,
        matched_anime_title: None,
        matched_cover_image: None,
        matched_current_progress: None,
        matched_total_episodes: None,
        detected_at_unix: 0,
        auto_synced: false,
        update_due_at: None,
        update_remaining_seconds: None,
        awaiting_confirmation: false,
        waiting_for_close: false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::test_entries::entry;

    #[test]
    fn the_update_of_a_playing_file() {
        let mut s = test_session("Frieren - 05.mkv");
        assert_eq!(Update::of(&s, 120, 0), Update::Unmatched);
        assert_eq!(title(&s), "Frieren");
        s.matched_anime_id = Some(1);
        s.matched_current_progress = Some(4);
        assert_eq!(Update::of(&s, 120, 0), Update::Paused(120));
        s.update_due_at = Some(130);
        assert_eq!(Update::of(&s, 120, 100), Update::Counting(30));
        assert_eq!(Update::of(&s, 120, 200), Update::Counting(0));
        assert!(!Update::Counting(0).ticks());
        s.awaiting_confirmation = true;
        assert_eq!(Update::of(&s, 120, 0), Update::Ask(5));
        s.matched_current_progress = Some(5);
        assert_eq!(Update::of(&s, 120, 0), Update::Seen);
        s.auto_synced = true;
        assert_eq!(Update::of(&s, 120, 0), Update::Done);
        s.parsed.episode_number = None;
        assert_eq!(Update::of(&s, 120, 0), Update::NoEpisode);
    }

    #[test]
    fn a_countdown_as_a_clock() {
        assert_eq!([clock(5), clock(59), clock(60), clock(125)], ["5 s", "59 s", "1:00", "2:05"]);
    }

    fn on_disk(id: i64, status: &str, progress: u32, episodes: &[u32]) -> AnimeEntry {
        AnimeEntry {
            user_status: status.into(),
            user_progress: progress,
            available_episodes: episodes.to_vec(),
            updated_at: id,
            ..entry(id, "A")
        }
    }

    #[test]
    fn continue_watching_needs_the_next_episode() {
        let offline = AnimeEntry { offline_episodes: vec![2], ..on_disk(9, "CURRENT", 1, &[2]) };
        let all = [
            on_disk(1, "CURRENT", 3, &[4, 5]),
            on_disk(2, "CURRENT", 3, &[5]),
            on_disk(3, "PLANNING", 0, &[1]),
            on_disk(4, "REPEATING", 0, &[1]),
            offline,
        ];
        let ids: Vec<i64> = continue_watching(&all, true, 0, |_| true).iter().map(|a| a.id).collect();
        assert_eq!(ids, [4, 1, 9]);
        let t = totals(&all);
        assert_eq!((t.on_disk, t.anime_on_disk, t.watching), (6, 5, 4));
    }

    #[test]
    fn what_aired_lately() {
        let dated = |id, status: &str, start: &str, end: Option<&str>| AnimeEntry {
            airing_status: status.into(),
            start_date: Some(start.into()),
            end_date: end.map(Into::into),
            ..entry(id, "A")
        };
        let all = [
            dated(1, "RELEASING", "2026-12-20", None),
            dated(2, "FINISHED", "2026-10-01", Some("2026-12-25")),
            dated(3, "FINISHED", "2026-12-24", Some("2026-12-24")),
            dated(4, "RELEASING", "2026-12-01", None),
            dated(5, "RELEASING", "2026-12", None),
        ];
        let (started, finished) = recently_aired(&all, NaiveDate::from_ymd_opt(2026, 12, 31).unwrap());
        assert_eq!(started.iter().map(|a| a.id).collect::<Vec<_>>(), [1]);
        assert_eq!(finished.iter().map(|a| a.id).collect::<Vec<_>>(), [2, 3]);
    }

    #[test]
    fn a_new_episode_is_told_once_it_can_be_watched() {
        let before = on_disk(1, "CURRENT", 3, &[1, 2, 3, 4]);
        assert_eq!(new_on_disk(&before, &on_disk(1, "CURRENT", 3, &[3, 4, 5, 6])), Some(5));
        assert_eq!(new_on_disk(&before, &on_disk(1, "CURRENT", 6, &[4, 5, 6])), None);
        assert_eq!(new_on_disk(&before, &on_disk(1, "PLANNING", 3, &[5])), None);
        assert_eq!(new_on_disk(&before, &before), None);
    }
}
