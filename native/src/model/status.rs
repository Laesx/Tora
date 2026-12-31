//! List statuses: labels and orders (port of `src/lib/status.ts`; colors are in `ui::theme`).

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "UPPERCASE")]
pub enum Status {
    Current,
    Planning,
    Completed,
    Paused,
    Dropped,
    Repeating,
}

impl Status {
    /// Menu order
    pub const ALL: [Self; 6] =
        [Self::Current, Self::Planning, Self::Completed, Self::Paused, Self::Dropped, Self::Repeating];
    /// Sections of a list grouped by status
    pub const GROUPS: [Self; 6] =
        [Self::Current, Self::Repeating, Self::Planning, Self::Completed, Self::Paused, Self::Dropped];

    pub fn id(self) -> &'static str {
        match self {
            Self::Current => "CURRENT",
            Self::Planning => "PLANNING",
            Self::Completed => "COMPLETED",
            Self::Paused => "PAUSED",
            Self::Dropped => "DROPPED",
            Self::Repeating => "REPEATING",
        }
    }

    pub fn parse(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|s| s.id() == id)
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Current => "Watching",
            Self::Planning => "Plan to Watch",
            Self::Completed => "Completed",
            Self::Paused => "Paused",
            Self::Dropped => "Dropped",
            Self::Repeating => "Rewatching",
        }
    }

    /// The tab that lists it: Rewatching shows under Watching.
    pub fn tab(self) -> Self {
        if self == Self::Repeating { Self::Current } else { self }
    }
}

pub fn status_label(id: &str) -> &str {
    Status::parse(id).map_or(id, |s| s.label())
}
