//! What the anime page works out from its data: columns, sections, voice actor languages, watch-throughs.

use std::collections::{BTreeMap, HashMap, HashSet};

use tora_core::db::TimelineEpisode;
use tora_core::trackers::{CharacterRole, FollowingEntry, MediaRanking, MediaTag};

use super::seasons::Season;

/// Tags shown at the top
const MAX_TAGS: usize = 12;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Section {
    Entry,
    Info,
    Episodes,
    Synopsis,
    Characters,
    Staff,
    Recommendations,
    Following,
    History,
    More,
}

impl Section {
    /// Its name in the preferences
    pub fn id(self) -> &'static str {
        match self {
            Self::Entry => "entry",
            Self::Info => "info",
            Self::Episodes => "episodes",
            Self::Synopsis => "synopsis",
            Self::Characters => "characters",
            Self::Staff => "staff",
            Self::Recommendations => "recommendations",
            Self::Following => "following",
            Self::History => "history",
            Self::More => "more",
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            Self::Entry => "Your entry",
            Self::Info => "Information",
            Self::Episodes => "Episodes",
            Self::Synopsis => "Synopsis",
            Self::Characters => "Characters",
            Self::Staff => "Staff",
            Self::Recommendations => "Recommendations",
            Self::Following => "Following",
            Self::History => "Your history",
            Self::More => "Notes, names and folder",
        }
    }

    /// Only the user's own choices are stored. Staff is long, Recommendations are only fetched once opened.
    pub fn open(self, choices: &BTreeMap<String, bool>) -> bool {
        choices.get(self.id()).copied().unwrap_or(!matches!(self, Self::Staff | Self::Recommendations))
    }
}

/// The page's columns, each with its width (`None`: what is left) and sections.
pub fn columns(width: f32) -> Vec<(Option<f32>, Vec<Section>)> {
    use Section::*;
    if width >= 1300. {
        vec![
            (Some(280.), vec![Entry, Info, More]),
            (None, vec![Episodes, Synopsis, Characters, Staff]),
            (Some(330.), vec![Following, History, Recommendations]),
        ]
    } else if width >= 900. {
        vec![
            (None, vec![Episodes, Synopsis, Characters, Staff, Recommendations]),
            (Some(320.), vec![Entry, Info, Following, History, More]),
        ]
    } else {
        vec![(None, vec![Entry, Episodes, Synopsis, Info, Characters, Staff, Following, History, Recommendations, More])]
    }
}

/// How many cards of at least `min` fit next to each other.
pub fn per_row(width: f32, min: f32, gap: f32) -> usize {
    (((width + gap) / (min + gap)) as usize).max(1)
}

/// The most relevant tags; spoilers only when asked for.
pub fn top_tags(tags: &[MediaTag], spoilers: bool) -> Vec<&MediaTag> {
    let mut tags: Vec<_> = tags.iter().filter(|t| spoilers || !t.is_spoiler).collect();
    tags.sort_by_key(|t| std::cmp::Reverse(t.rank.unwrap_or(0)));
    tags.truncate(MAX_TAGS);
    tags
}

/// The four best rankings, those of a season or year before the all-time ones.
pub fn best_rankings(rankings: &[MediaRanking]) -> Vec<String> {
    let mut rankings: Vec<_> = rankings.iter().collect();
    rankings.sort_by_key(|r| (r.all_time, r.rank));
    rankings.into_iter().take(4).map(ranking_label).collect()
}

/// "#3 Highest Rated Fall 2023"
fn ranking_label(r: &MediaRanking) -> String {
    let words = |text: &str| {
        text.split(' ')
            .map(|w| w.chars().take(1).flat_map(char::to_uppercase).chain(w.chars().skip(1)).collect::<String>())
            .collect::<Vec<_>>()
            .join(" ")
    };
    let mut text = format!("#{} {}", r.rank, words(&r.context));
    if r.all_time {
        // AniList already says "highest rated all time"
        if !r.context.to_lowercase().contains("all time") {
            text += " All Time";
        }
        return text;
    }
    if let Some(season) = r.season.as_deref().and_then(Season::parse) {
        text += &format!(" {}", season.name());
    }
    if let Some(year) = r.year {
        text += &format!(" {year}");
    }
    text
}

/// Languages with voice actors: Japanese first, then by how many characters have one.
pub fn languages(characters: &[CharacterRole]) -> Vec<String> {
    let mut counts: HashMap<&str, usize> = HashMap::new();
    for c in characters {
        for language in c.voice_actors.iter().map(|v| v.language.as_str()).collect::<HashSet<_>>() {
            *counts.entry(language).or_default() += 1;
        }
    }
    let mut all: Vec<_> = counts.into_iter().collect();
    all.sort_by_key(|(name, n)| (*name != "Japanese", std::cmp::Reverse(*n), *name));
    all.into_iter().map(|(name, _)| name.to_string()).collect()
}

/// Pinned people in the order they were pinned, then the others as they came.
pub fn ordered<'a>(entries: &'a [FollowingEntry], pins: &[i64]) -> Vec<&'a FollowingEntry> {
    let pinned = pins.iter().filter_map(|id| entries.iter().find(|e| e.user_id == *id));
    pinned.chain(entries.iter().filter(|e| !pins.contains(&e.user_id))).collect()
}

/// Splits episodes (oldest first) into watch-throughs: a new one starts at an episode the current one
/// already has, so episodes watched out of order don't start a rewatch.
pub fn watch_throughs(episodes: &[TimelineEpisode]) -> Vec<&[TimelineEpisode]> {
    let mut passes = Vec::new();
    let (mut from, mut seen) = (0, HashSet::new());
    for (i, e) in episodes.iter().enumerate() {
        if !seen.insert(e.episode) {
            passes.push(&episodes[from..i]);
            from = i;
            seen = HashSet::from([e.episode]);
        }
    }
    if from < episodes.len() {
        passes.push(&episodes[from..]);
    }
    passes
}

pub fn watch_through_label(index: usize) -> String {
    match index {
        0 => "First watch".into(),
        1 => "Rewatch".into(),
        n => format!("Rewatch {n}"),
    }
}

/// "Ep 1, 3–5"
pub fn episodes_label(episodes: impl IntoIterator<Item = u32>) -> String {
    super::episodes::ranges_text(&episodes.into_iter().collect::<Vec<_>>(), usize::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tora_core::trackers::VoiceActor;

    fn watched(episodes: &[u32]) -> Vec<TimelineEpisode> {
        episodes
            .iter()
            .enumerate()
            .map(|(i, e)| TimelineEpisode {
                episode: *e,
                timestamp_unix: i as i64 * 86_400,
                source: "player",
                player_name: "mpv".into(),
                rewatch: false,
                batch: false,
            })
            .collect()
    }

    #[test]
    fn a_repeated_episode_starts_a_rewatch() {
        let all = watched(&[1, 3, 2, 4, 1, 2, 2]);
        let lengths: Vec<_> = watch_throughs(&all).iter().map(|p| p.len()).collect();
        assert_eq!(lengths, [4, 2, 1]);
        assert!(watch_throughs(&[]).is_empty());
        assert_eq!(watch_through_label(2), "Rewatch 2");
        assert_eq!(episodes_label([5, 1, 3, 4, 3]), "Ep 1, 3–5");
    }

    #[test]
    fn every_width_shows_every_section_once() {
        for width in [600., 1000., 1500.] {
            let all: Vec<_> = columns(width).into_iter().flat_map(|(_, s)| s).collect();
            assert_eq!(all.len(), 10);
            assert_eq!(all.iter().collect::<HashSet<_>>().len(), 10);
        }
        assert_eq!((per_row(700., 230., 8.), per_row(100., 230., 8.)), (2, 1));
    }

    #[test]
    fn sections_follow_the_users_choice() {
        let mut choices = BTreeMap::new();
        assert!(Section::Info.open(&choices) && !Section::Staff.open(&choices));
        choices.insert("staff".into(), true);
        choices.insert("info".into(), false);
        assert!(!Section::Info.open(&choices) && Section::Staff.open(&choices));
    }

    #[test]
    fn languages_start_with_japanese() {
        let role = |languages: &[&str]| CharacterRole {
            voice_actors: languages.iter().map(|l| VoiceActor { language: l.to_string(), ..Default::default() }).collect(),
            ..Default::default()
        };
        let roles = [role(&["English", "Japanese"]), role(&["English", "French"]), role(&["English", "English"])];
        assert_eq!(languages(&roles), ["Japanese", "English", "French"]);
    }

    #[test]
    fn rankings_of_a_season_come_before_all_time() {
        let r = |rank, all_time, context: &str, season: Option<&str>| MediaRanking {
            rank,
            kind: "RATED".into(),
            all_time,
            season: season.map(Into::into),
            year: (!all_time).then_some(2023),
            context: context.into(),
        };
        let best = best_rankings(&[
            r(2, true, "highest rated all time", None),
            r(5, false, "most popular", None),
            r(1, false, "highest rated", Some("FALL")),
        ]);
        assert_eq!(best, ["#1 Highest Rated Fall 2023", "#5 Most Popular 2023", "#2 Highest Rated All Time"]);
    }
}
