//! The fields of the details panel: how an entry's values are written in them, and what a typed text means.

use tora_core::db::AnimeEntry;
use tora_core::sync::UserStateChange;
use tora_core::trackers::MediaRelation;

use super::anime::enum_label;
use super::dates::DateStyle;
use super::scores::ScoreFormat;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Field {
    Progress,
    Score,
    Rewatches,
    Started,
    Completed,
    Aliases,
    Folder,
    Notes,
}

/// How values are written.
#[derive(Clone)]
pub struct Forms {
    pub scores: ScoreFormat,
    pub dates: DateStyle,
}

/// "a, b , ,c" → a, b, c
fn names(text: &str) -> Vec<String> {
    text.split(',').map(str::trim).filter(|n| !n.is_empty()).map(str::to_string).collect()
}

impl Field {
    pub const ALL: [Self; 8] = [
        Self::Progress, Self::Score, Self::Rewatches, Self::Started, Self::Completed, Self::Aliases, Self::Folder,
        Self::Notes,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Progress => "Episode",
            Self::Score => "Score",
            Self::Rewatches => "Rewatches",
            Self::Started => "Started",
            Self::Completed => "Completed",
            Self::Aliases => "Other names",
            Self::Folder => "Folder",
            Self::Notes => "Notes",
        }
    }

    /// The entry's value, as it is typed.
    pub fn text(self, a: &AnimeEntry, forms: &Forms) -> String {
        let date = |d: &Option<String>| d.as_deref().filter(|d| !d.is_empty()).map(|d| forms.dates.iso(d)).unwrap_or_default();
        match self {
            Self::Progress => a.user_progress.to_string(),
            Self::Score if forms.scores.scale().numeric => forms.scores.label(a.user_score),
            Self::Score => String::new(),
            Self::Rewatches => a.user_repeats.to_string(),
            Self::Started => date(&a.user_started_at),
            Self::Completed => date(&a.user_completed_at),
            Self::Aliases => a.custom_synonyms.join(", "),
            Self::Folder => a.custom_folder.clone().unwrap_or_default(),
            Self::Notes => a.user_notes.clone(),
        }
    }

    /// Puts what was typed into `change`; `Err`: why it can't be that.
    pub fn read(self, text: &str, a: &AnimeEntry, forms: &Forms, change: &mut UserStateChange) -> Result<(), String> {
        let trimmed = text.trim();
        let whole = |max: u32| match trimmed {
            "" => Ok(0),
            n => n.parse::<u32>().ok().filter(|n| *n <= max).ok_or_else(|| format!("A number up to {max}")),
        };
        let date = || match trimmed {
            "" => Ok(String::new()),
            _ => forms.dates.parse_field(trimmed).ok_or_else(|| format!("A date like {}", forms.dates.placeholder())),
        };
        match self {
            Self::Progress => change.progress = Some(whole(a.episodes.filter(|n| *n > 0).unwrap_or(9_999))?),
            Self::Rewatches => change.repeats = Some(whole(999)?),
            Self::Score => {
                let max = forms.scores.scale().max;
                let value = if trimmed.is_empty() { Some(0.) } else { trimmed.replace(',', ".").parse::<f64>().ok() };
                let value = value.filter(|v| (0. ..=max).contains(v)).ok_or_else(|| format!("A number up to {max}"))?;
                change.score = Some(forms.scores.stored(value));
            }
            Self::Started => change.started_at = Some(date()?),
            Self::Completed => change.completed_at = Some(date()?),
            Self::Aliases => change.synonyms = Some(names(text)),
            Self::Folder => change.custom_folder = Some((!trimmed.is_empty()).then(|| trimmed.to_string())),
            Self::Notes => change.notes = Some(text.trim_end().to_string()),
        }
        Ok(())
    }
}

/// Episodes shown at once in the grid; longer series are split into pages.
pub const EPISODE_PAGE: u32 = 100;

/// The pages of a series' episodes, as first and last episode; one when they fit without paging.
pub fn episode_pages(count: u32) -> Vec<(u32, u32)> {
    if count <= EPISODE_PAGE + 30 {
        return vec![(1, count)];
    }
    (0..count.div_ceil(EPISODE_PAGE)).map(|i| (i * EPISODE_PAGE + 1, ((i + 1) * EPISODE_PAGE).min(count))).collect()
}

/// Relation types in the order they are shown, with their names
const RELATIONS: [(&str, &str); 13] = [
    ("PREQUEL", "Prequel"),
    ("SEQUEL", "Sequel"),
    ("PARENT", "Parent story"),
    ("SIDE_STORY", "Side story"),
    ("SPIN_OFF", "Spin-off"),
    ("ALTERNATIVE", "Alternative"),
    ("SUMMARY", "Summary"),
    ("COMPILATION", "Compilation"),
    ("CONTAINS", "Contains"),
    ("CHARACTER", "Same characters"),
    ("ADAPTATION", "Adaptation"),
    ("SOURCE", "Source"),
    ("OTHER", "Other"),
];

pub fn relation_label(kind: &str) -> String {
    RELATIONS.iter().find(|(id, _)| *id == kind).map_or_else(|| enum_label(kind), |(_, label)| label.to_string())
}

/// Related anime in reading order, and what the anime was adapted from.
pub fn split_relations(relations: Vec<MediaRelation>) -> (Vec<MediaRelation>, Vec<MediaRelation>) {
    let place = |r: &MediaRelation| RELATIONS.iter().position(|(id, _)| *id == r.relation_type).unwrap_or(RELATIONS.len());
    let (mut anime, others): (Vec<_>, Vec<_>) = relations.into_iter().partition(|r| r.media_type == "ANIME");
    anime.sort_by_key(|r| (place(r), r.year.unwrap_or(9999)));
    let sources = others.into_iter().filter(|r| matches!(r.relation_type.as_str(), "SOURCE" | "ADAPTATION")).collect();
    (anime, sources)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::test_entries::entry;
    use tora_core::sync::ChangeSource;

    fn forms() -> Forms {
        Forms { scores: ScoreFormat::Point10Decimal, dates: DateStyle::new("en-GB", "", "24h") }
    }

    fn read(field: Field, text: &str, a: &AnimeEntry) -> Result<UserStateChange, String> {
        let mut change = UserStateChange::new(a.id, ChangeSource::Manual);
        field.read(text, a, &forms(), &mut change).map(|()| change)
    }

    #[test]
    fn what_a_field_shows_reads_back_as_the_same_value() {
        let mut a = entry(1, "Houseki no Kuni");
        a.episodes = Some(12);
        a.user_progress = 5;
        a.user_score = 85.;
        a.user_started_at = Some("2026-02-01".into());
        a.custom_synonyms = vec!["HnK".into(), "Houseki".into()];
        a.custom_folder = Some("/Anime/Houseki".into());
        let text = |f: Field| f.text(&a, &forms());
        assert_eq!(read(Field::Progress, &text(Field::Progress), &a).unwrap().progress, Some(5));
        assert_eq!((text(Field::Score).as_str(), read(Field::Score, "8,5", &a).unwrap().score), ("8.5", Some(85.)));
        assert_eq!(read(Field::Started, &text(Field::Started), &a).unwrap().started_at.as_deref(), Some("2026-02-01"));
        assert_eq!(read(Field::Aliases, &text(Field::Aliases), &a).unwrap().synonyms, Some(a.custom_synonyms.clone()));
        assert_eq!(read(Field::Folder, &text(Field::Folder), &a).unwrap().custom_folder, Some(a.custom_folder.clone()));
    }

    #[test]
    fn an_empty_field_clears_and_nonsense_is_refused() {
        let mut a = entry(1, "Houseki no Kuni");
        a.episodes = Some(12);
        assert_eq!(read(Field::Score, " ", &a).unwrap().score, Some(0.));
        assert_eq!(read(Field::Completed, "", &a).unwrap().completed_at.as_deref(), Some(""));
        assert_eq!(read(Field::Folder, "", &a).unwrap().custom_folder, Some(None));
        assert_eq!(read(Field::Aliases, " , ", &a).unwrap().synonyms, Some(vec![]));
        for (field, text) in [(Field::Progress, "13"), (Field::Score, "11"), (Field::Started, "soon"), (Field::Rewatches, "-1")] {
            assert!(read(field, text, &a).is_err(), "{field:?} {text}");
        }
    }

    #[test]
    fn long_series_are_split_into_pages() {
        assert_eq!(episode_pages(24), [(1, 24)]);
        assert_eq!(episode_pages(130), [(1, 130)]);
        assert_eq!(episode_pages(220), [(1, 100), (101, 200), (201, 220)]);
    }

    #[test]
    fn related_anime_come_in_reading_order() {
        let r = |id, kind: &str, media: &str, year| MediaRelation {
            id,
            relation_type: kind.into(),
            media_type: media.into(),
            title_romaji: String::new(),
            title_english: None,
            title_native: None,
            format: None,
            status: None,
            episodes: None,
            year,
            cover_image: None,
        };
        let (anime, sources) = split_relations(vec![
            r(1, "OTHER", "ANIME", None),
            r(2, "SEQUEL", "ANIME", Some(2020)),
            r(3, "SOURCE", "MANGA", None),
            r(4, "PREQUEL", "ANIME", Some(2010)),
            r(5, "CHARACTER", "MANGA", None),
        ]);
        assert_eq!(anime.iter().map(|r| r.id).collect::<Vec<_>>(), [4, 2, 1]);
        assert_eq!(sources.iter().map(|r| r.id).collect::<Vec<_>>(), [3]);
    }
}
