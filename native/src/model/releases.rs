//! The files of one anime as releases, and which file plays an episode (port of `src/lib/releases.ts`).
//!
//! A release is a folder. A folder is split by release group only when two groups hold the same episode
//! there (English and Spanish copies side by side); groups that take turns stay one release.
//!
//! Without a pinned release the oldest one on disk plays (its earliest file date): a newer download never
//! displaces the release that was there first.

use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet, HashMap};

use tora_core::db::LocalEpisodeFile;

pub struct Release {
    /// `<folder key>|<group>`, or `<folder key>|*` for a whole folder; stored as the anime's preference
    pub key: String,
    /// Parent folder as on disk
    pub folder: String,
    pub folder_name: String,
    /// Release groups, most files first
    pub groups: Vec<String>,
    /// Most common resolution
    pub resolution: Option<String>,
    /// Extras included
    pub files: Vec<LocalEpisodeFile>,
    pub episodes: BTreeSet<u32>,
    pub total_bytes: u64,
    /// Earliest file date (unix seconds)
    pub oldest: i64,
}

/// Kinds of extras (`LocalEpisodeFile::extra_kind`) in display order, with their headings.
pub const EXTRA_KINDS: [(&str, &str); 6] = [
    ("special", "Specials & OVAs"),
    ("recap", "Recaps"),
    ("opening", "Openings"),
    ("ending", "Endings"),
    ("preview", "Previews & trailers"),
    ("other", "Other"),
];

const WHOLE_FOLDER: &str = "*";

fn split_path(path: &str) -> (&str, &str) {
    match path.rfind(['\\', '/']) {
        Some(i) if i > 0 => (&path[..i], &path[i + 1..]),
        _ => (path, path),
    }
}

fn folder_key(dir: &str) -> String {
    dir.replace('/', "\\").trim_end_matches('\\').to_lowercase()
}

fn key_folder(key: &str) -> &str {
    key.rsplit_once('|').map_or(key, |(folder, _)| folder)
}

/// The episode a file plays: its number, or 1 for the unnumbered file of a one-episode anime.
pub fn episode_of(file: &LocalEpisodeFile, total: Option<u32>) -> Option<u32> {
    file.episode_number.or((total == Some(1) && file.extra_kind.is_none()).then_some(1))
}

pub fn extra_kind(file: &LocalEpisodeFile) -> &str {
    file.extra_kind.as_deref().unwrap_or("other")
}

/// Height of a resolution label ("1080p", "1920x1080", "4K") for ranking; 0 when unknown.
pub fn resolution_height(label: &str) -> u32 {
    let label = label.to_lowercase();
    if label == "4k" {
        return 2160;
    }
    let numbers = |s: &str| s.split(|c: char| !c.is_ascii_digit()).find_map(|n| (n.len() >= 3).then(|| n.parse().ok())?);
    let height = label.split_once('x').and_then(|(_, h)| numbers(h));
    height.or_else(|| numbers(&label)).unwrap_or(0)
}

fn most_common<'a>(values: impl Iterator<Item = Option<&'a String>>) -> Vec<String> {
    let mut counts: BTreeMap<&String, usize> = BTreeMap::new();
    for v in values.flatten().filter(|v| !v.is_empty()) {
        *counts.entry(v).or_default() += 1;
    }
    let mut out: Vec<_> = counts.into_iter().collect();
    out.sort_by_key(|(_, n)| Reverse(*n));
    out.into_iter().map(|(v, _)| v.clone()).collect()
}

/// Oldest first.
pub fn group_releases(files: &[LocalEpisodeFile], total: Option<u32>) -> Vec<Release> {
    let mut by_folder: BTreeMap<String, Vec<&LocalEpisodeFile>> = BTreeMap::new();
    for f in files {
        by_folder.entry(folder_key(split_path(&f.file_path).0)).or_default().push(f);
    }
    let mut releases = Vec::new();
    for (folder, files) in by_folder {
        // Two groups with a common episode are two releases
        let mut group_of: HashMap<u32, &str> = HashMap::new();
        let group = |f: &LocalEpisodeFile| f.release_group.clone().unwrap_or_default();
        let overlap = files.iter().any(|f| {
            let name = f.release_group.as_deref().unwrap_or_default();
            episode_of(f, total).is_some_and(|ep| *group_of.entry(ep).or_insert(name) != name)
        });
        let mut parts: BTreeMap<String, Vec<&LocalEpisodeFile>> = BTreeMap::new();
        for f in files {
            parts.entry(if overlap { group(f) } else { WHOLE_FOLDER.into() }).or_default().push(f);
        }
        for (part, files) in parts {
            let dir = split_path(&files[0].file_path).0;
            releases.push(Release {
                key: format!("{folder}|{part}"),
                folder: dir.to_string(),
                folder_name: split_path(dir).1.to_string(),
                groups: most_common(files.iter().map(|f| f.release_group.as_ref())),
                resolution: most_common(files.iter().map(|f| f.resolution.as_ref())).into_iter().next(),
                episodes: files.iter().filter_map(|f| episode_of(f, total)).collect(),
                total_bytes: files.iter().map(|f| f.file_size).sum(),
                oldest: files.iter().map(|f| f.modified_unix).filter(|t| *t > 0).min().unwrap_or(i64::MAX),
                files: files.into_iter().cloned().collect(),
            });
        }
    }
    releases.sort_by(|a, b| a.oldest.cmp(&b.oldest).then_with(|| a.key.cmp(&b.key)));
    releases
}

/// The release that plays: the pinned one; when its folder was split or merged since, the oldest release
/// of that folder; else the oldest on disk.
pub fn effective_release(releases: &[Release], pinned: Option<&str>) -> Option<usize> {
    let pinned = pinned.and_then(|key| {
        let same_folder = || releases.iter().position(|r| key_folder(&r.key) == key_folder(key));
        releases.iter().position(|r| r.key == key).or_else(same_folder)
    });
    pinned.or((!releases.is_empty()).then_some(0))
}

/// Episode → the file that plays it: from the release that plays, else the most complete one that has it.
/// Of two files for one episode in a release the newest wins (a v2 replaces a v1).
pub fn episode_files<'a>(
    releases: &'a [Release],
    total: Option<u32>,
    pinned: Option<&str>,
) -> BTreeMap<u32, &'a LocalEpisodeFile> {
    let first = effective_release(releases, pinned);
    let mut order: Vec<usize> = (0..releases.len()).collect();
    order.sort_by_key(|&i| {
        let r = &releases[i];
        let height = r.resolution.as_deref().map_or(0, resolution_height);
        (Some(i) != first, Reverse(r.episodes.len()), Reverse(height), r.oldest)
    });
    let mut out: BTreeMap<u32, &LocalEpisodeFile> = BTreeMap::new();
    for i in order {
        let mut newest: BTreeMap<u32, &LocalEpisodeFile> = BTreeMap::new();
        for f in &releases[i].files {
            let Some(ep) = episode_of(f, total) else { continue };
            if newest.get(&ep).is_none_or(|best| f.modified_unix > best.modified_unix) {
                newest.insert(ep, f);
            }
        }
        for (ep, f) in newest {
            out.entry(ep).or_insert(f);
        }
    }
    out
}

/// The file "play episode `ep`" opens. A single file with no number also counts as episode 1.
pub fn pick_file(files: &[LocalEpisodeFile], ep: u32, total: Option<u32>, pinned: Option<&str>) -> Option<LocalEpisodeFile> {
    let releases = group_releases(files, total);
    let found = episode_files(&releases, total, pinned).get(&ep).map(|f| (*f).clone());
    found.or_else(|| (ep == 1 && files.len() == 1).then(|| files[0].clone()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::test_entries::file;

    #[test]
    fn a_folder_is_one_release_until_two_groups_share_an_episode() {
        let turns = [file(r"D:\Show\a1.mkv", Some(1), Some("A"), 10), file(r"D:\Show\b2.mkv", Some(2), Some("B"), 20)];
        let releases = group_releases(&turns, Some(12));
        assert_eq!(releases.len(), 1);
        assert_eq!(releases[0].key, r"d:\show|*");
        assert_eq!(releases[0].folder_name, "Show");

        let shared = [
            file("/Anime/Show/a1.mkv", Some(1), Some("A"), 10),
            file("/Anime/Show/b1.mkv", Some(1), Some("B"), 20),
            file("/Anime/Show/b2.mkv", Some(2), Some("B"), 30),
        ];
        let keys: Vec<String> = group_releases(&shared, Some(12)).into_iter().map(|r| r.key).collect();
        assert_eq!(keys, [r"\anime\show|A", r"\anime\show|B"]);
    }

    #[test]
    fn the_oldest_release_plays_unless_another_is_pinned() {
        let files = [
            file(r"D:\New\1.mkv", Some(1), None, 200),
            file(r"D:\New\2.mkv", Some(2), None, 210),
            file(r"D:\Old\1.mkv", Some(1), None, 100),
        ];
        let play = |ep, pinned| pick_file(&files, ep, Some(12), pinned).map(|f| f.file_path);
        assert_eq!(play(1, None).as_deref(), Some(r"D:\Old\1.mkv"));
        assert_eq!(play(2, None).as_deref(), Some(r"D:\New\2.mkv"), "the oldest one doesn't have it");
        assert_eq!(play(1, Some(r"d:\new|*")).as_deref(), Some(r"D:\New\1.mkv"));
        assert_eq!(play(1, Some(r"d:\new|SomeGroup")).as_deref(), Some(r"D:\New\1.mkv"), "same folder, merged since");
        assert_eq!(play(1, Some(r"d:\gone|*")).as_deref(), Some(r"D:\Old\1.mkv"));
        assert_eq!(play(3, None), None);
    }

    #[test]
    fn a_v2_replaces_a_v1() {
        let files = [file(r"D:\S\01v2.mkv", Some(1), None, 20), file(r"D:\S\01.mkv", Some(1), None, 10)];
        assert_eq!(pick_file(&files, 1, Some(12), None).unwrap().file_name, "01v2.mkv");
    }

    #[test]
    fn movies_and_single_files_play_as_episode_1() {
        let movie = [file(r"D:\Movie\movie.mkv", None, None, 10)];
        assert!(pick_file(&movie, 1, Some(1), None).is_some());
        assert!(pick_file(&movie, 1, None, None).is_some());
        assert!(pick_file(&movie, 2, None, None).is_none());
        let mut opening = file(r"D:\Movie\op.mkv", None, None, 10);
        opening.extra_kind = Some("opening".into());
        assert_eq!(episode_of(&opening, Some(1)), None);
    }

    #[test]
    fn resolutions() {
        let heights = ["1080p", "1920x1080", "4K", "720", "1280 x 720", "DVD"].map(resolution_height);
        assert_eq!(heights, [1080, 1080, 2160, 720, 720, 0]);
    }
}
