//! Edits of list entries: the +1 / −1 buttons and edits typed in the command palette.

use tora_core::db::AnimeEntry;

use super::scores::ScoreFormat;
use super::status::Status;

/// Status and progress after stepping `delta` episodes; `None` when nothing changes. The engine derives the
/// same when it saves; this is what shows at once.
pub fn step(a: &AnimeEntry, delta: i32) -> Option<(String, u32)> {
    let total = a.episodes.filter(|n| *n > 0);
    let progress = a.user_progress.saturating_add_signed(delta).min(total.unwrap_or(9_999));
    if progress == a.user_progress {
        return None;
    }
    let status = if total == Some(progress) {
        Status::Completed.id()
    } else if a.user_status == Status::Planning.id() && progress > 0 {
        Status::Current.id()
    } else {
        &a.user_status
    };
    Some((status.to_string(), progress))
}

#[derive(Clone, Debug, PartialEq)]
pub enum Edit {
    /// Stored score (0–100); 0 clears it
    Score(f64),
    Progress(u32),
    Status(Status),
}

impl Edit {
    pub fn label(&self, format: ScoreFormat) -> String {
        match self {
            Self::Score(0.) => "Clear score".into(),
            Self::Score(s) => format!("Set score to {}", format.label_of(*s)),
            Self::Progress(n) => format!("Set progress to episode {n}"),
            Self::Status(s) => format!("Move to {}", s.label()),
        }
    }
}

/// An edit typed for `a`: "score 8", "s 8.5", "episode 5", "ep 5", "+2", "completed", "drop".
pub fn parse(text: &str, a: &AnimeEntry, format: ScoreFormat) -> Option<Edit> {
    let text = text.trim().to_lowercase();
    if let Some(delta) = text.strip_prefix('+').and_then(|n| n.trim().parse::<i32>().ok()) {
        return step(a, delta).map(|(_, progress)| Edit::Progress(progress));
    }
    if let Some((word, value)) = text.rsplit_once(' ') {
        match word.trim() {
            "score" | "s" | "rate" | "rating" => {
                let value: f64 = match value {
                    "none" | "clear" => 0.,
                    _ => value.replace(',', ".").parse().ok()?,
                };
                return (0. ..=format.scale().max).contains(&value).then(|| Edit::Score(format.stored(value)));
            }
            "episode" | "ep" | "e" | "progress" => {
                let n: u32 = value.parse().ok()?;
                let total = a.episodes.filter(|n| *n > 0).unwrap_or(9_999);
                return (n <= total).then_some(Edit::Progress(n));
            }
            _ => {}
        }
    }
    let name = text.strip_prefix("move to ").unwrap_or(&text);
    let status = match name {
        "watching" | "watch" | "current" => Status::Current,
        "plan" | "planning" | "plan to watch" => Status::Planning,
        "completed" | "complete" | "finished" | "done" => Status::Completed,
        "paused" | "pause" | "on hold" | "hold" => Status::Paused,
        "dropped" | "drop" => Status::Dropped,
        "rewatching" | "rewatch" => Status::Repeating,
        _ => return None,
    };
    Some(Edit::Status(status))
}

/// Where a text may split into an anime's name and an edit: "frieren score 8" → ("frieren", "score 8"). The
/// longest edit first ("plan to watch").
pub fn splits(text: &str) -> Vec<(&str, &str)> {
    let mut spaces: Vec<usize> = text.char_indices().rev().filter(|(_, c)| *c == ' ').map(|(i, _)| i).take(3).collect();
    spaces.reverse();
    spaces.into_iter().map(|i| (text[..i].trim(), text[i..].trim())).filter(|(a, b)| !a.is_empty() && !b.is_empty()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::test_entries::entry;

    #[test]
    fn stepping_moves_between_lists() {
        let mut a = entry(1, "Show");
        a.user_status = "PLANNING".into();
        assert_eq!(step(&a, 1), Some(("CURRENT".into(), 1)));
        assert_eq!(step(&a, -1), None);
        a.user_progress = 11;
        assert_eq!(step(&a, 3), Some(("COMPLETED".into(), 12)));
        a.user_status = "REPEATING".into();
        a.user_progress = 5;
        assert_eq!(step(&a, -1), Some(("REPEATING".into(), 4)));
        a.episodes = None;
        assert_eq!(step(&a, 100), Some(("REPEATING".into(), 105)));
    }

    #[test]
    fn typed_edits() {
        let a = AnimeEntry { user_progress: 3, ..entry(1, "Show") };
        let ten = |text: &str| parse(text, &a, ScoreFormat::Point10);
        assert_eq!(ten("score 8"), Some(Edit::Score(80.)));
        assert_eq!(ten("Score 0"), Some(Edit::Score(0.)));
        assert_eq!(ten("score 11"), None);
        assert_eq!(parse("s 7,5", &a, ScoreFormat::Point10Decimal), Some(Edit::Score(75.)));
        assert_eq!(ten("episode 5"), Some(Edit::Progress(5)));
        assert_eq!(ten("ep 13"), None);
        assert_eq!(ten("+2"), Some(Edit::Progress(5)));
        assert_eq!(ten("drop"), Some(Edit::Status(Status::Dropped)));
        assert_eq!(ten("move to plan to watch"), Some(Edit::Status(Status::Planning)));
        assert_eq!(ten("score"), None);
        assert_eq!(ten("play"), None);
        assert_eq!(Edit::Score(80.).label(ScoreFormat::Point10), "Set score to 8/10");
    }

    #[test]
    fn an_edit_after_a_name() {
        let a = entry(1, "Show");
        let found = |text: &str| splits(text).into_iter().find_map(|(name, edit)| Some((name.to_string(), parse(edit, &a, ScoreFormat::Point10)?)));
        assert_eq!(found("frieren score 8"), Some(("frieren".into(), Edit::Score(80.))));
        assert_eq!(found("sora no oto plan to watch"), Some(("sora no oto".into(), Edit::Status(Status::Planning))));
        assert_eq!(found("frieren +1"), Some(("frieren".into(), Edit::Progress(1))));
        assert_eq!(found("score 8"), None);
        assert_eq!(found("sora no oto"), None);
    }
}
