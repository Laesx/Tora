//! Columns of the list's Table view: order, widths and visibility (port of `tableColumns.ts`).

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use super::sort::SortKey;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Column {
    Title,
    Format,
    Progress,
    Score,
    AverageScore,
    Season,
    Started,
    Completed,
    NextAiring,
    Ready,
    TimeLeft,
    Notes,
    Updated,
}

struct Spec {
    label: &'static str,
    sort: SortKey,
    width: f32,
    min: f32,
    hidden: bool,
}

pub const MAX_WIDTH: f32 = 600.;

impl Column {
    /// Default order
    pub const ALL: [Self; 13] = [
        Self::Title,
        Self::Format,
        Self::Progress,
        Self::Score,
        Self::AverageScore,
        Self::Season,
        Self::Started,
        Self::Completed,
        Self::NextAiring,
        Self::Ready,
        Self::TimeLeft,
        Self::Notes,
        Self::Updated,
    ];

    fn spec(self) -> Spec {
        let (label, sort, width, min, hidden) = match self {
            Self::Title => ("Anime Title", SortKey::Title, 0., 180., false),
            Self::Format => ("Type", SortKey::Format, 84., 56., false),
            Self::Progress => ("Progress", SortKey::Progress, 210., 140., false),
            Self::Score => ("Score", SortKey::Score, 72., 56., false),
            Self::AverageScore => ("Avg", SortKey::AverageScore, 72., 52., false),
            Self::Season => ("Season", SortKey::Season, 116., 64., false),
            Self::Started => ("Started", SortKey::Started, 104., 72., true),
            Self::Completed => ("Completed", SortKey::Completed, 104., 72., true),
            Self::NextAiring => ("Next ep", SortKey::NextAiring, 132., 80., true),
            Self::Ready => ("On disk", SortKey::Ready, 84., 56., true),
            Self::TimeLeft => ("Time left", SortKey::TimeLeft, 88., 60., true),
            Self::Notes => ("Notes", SortKey::Notes, 180., 80., true),
            Self::Updated => ("Updated", SortKey::Updated, 124., 72., false),
        };
        Spec { label, sort, width, min, hidden }
    }

    pub fn label(self) -> &'static str {
        self.spec().label
    }

    pub fn sort(self) -> SortKey {
        self.spec().sort
    }
}

/// The user's table. The title takes the width the others leave, so columns after it stick to the right
/// edge and those before it to the left.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Columns {
    order: Vec<Column>,
    /// Widths and visibility the user changed
    widths: BTreeMap<Column, f32>,
    shown: BTreeMap<Column, bool>,
}

impl Columns {
    /// Every column in display order. One a stored order lacks goes after its default predecessor.
    pub fn ordered(&self) -> Vec<Column> {
        let mut order: Vec<Column> = Vec::new();
        for c in &self.order {
            if !order.contains(c) {
                order.push(*c);
            }
        }
        for (i, c) in Column::ALL.into_iter().enumerate() {
            if !order.contains(&c) {
                let at = i.checked_sub(1).and_then(|p| order.iter().position(|o| *o == Column::ALL[p]));
                order.insert(at.map_or(0, |p| p + 1), c);
            }
        }
        order
    }

    pub fn is_shown(&self, c: Column) -> bool {
        c == Column::Title || self.shown.get(&c).copied().unwrap_or(!c.spec().hidden)
    }

    pub fn visible(&self) -> Vec<Column> {
        self.ordered().into_iter().filter(|c| self.is_shown(*c)).collect()
    }

    pub fn set_shown(&mut self, c: Column, shown: bool) {
        self.shown.insert(c, shown);
    }

    fn width(&self, c: Column) -> f32 {
        self.widths.get(&c).copied().unwrap_or(c.spec().width)
    }

    /// Shown columns with their widths in a table `total` wide. When it is too narrow for the title's
    /// minimum the table is wider than `total`.
    pub fn layout(&self, total: f32) -> Vec<(Column, f32)> {
        let visible = self.visible();
        let others: f32 = visible.iter().filter(|c| **c != Column::Title).map(|c| self.width(*c)).sum();
        let title = (total - others).max(Column::Title.spec().min);
        visible.into_iter().map(|c| (c, if c == Column::Title { title } else { self.width(c) })).collect()
    }

    /// The column that the boundary right of `visible()[i]` resizes, and whether dragging right widens it:
    /// the one on its side away from the title.
    pub fn resized_at(&self, i: usize) -> Option<(Column, bool)> {
        let visible = self.visible();
        let title = visible.iter().position(|c| *c == Column::Title)?;
        if i < title { Some((visible[i], true)) } else { visible.get(i + 1).map(|c| (*c, false)) }
    }

    /// Sets a width, leaving the title its minimum in a table `total` wide.
    pub fn resize(&mut self, c: Column, width: f32, total: f32) {
        if c == Column::Title || !width.is_finite() {
            return;
        }
        let others: f32 = self.visible().iter().filter(|o| **o != c && **o != Column::Title).map(|o| self.width(*o)).sum();
        let room = total - others - Column::Title.spec().min;
        self.widths.insert(c, width.min(room).clamp(c.spec().min, MAX_WIDTH).round());
    }

    pub fn reset_width(&mut self, c: Column) {
        self.widths.remove(&c);
    }

    /// Drops a dragged column in front of `visible()[to]` (or at the end).
    pub fn move_to(&mut self, c: Column, to: usize) {
        let before = self.visible().get(to).copied();
        if before == Some(c) {
            return;
        }
        let mut order = self.ordered();
        order.retain(|o| *o != c);
        let at = match before {
            Some(b) => order.iter().position(|o| *o == b),
            // After the last shown one, not after the hidden ones behind it
            None => order.iter().rposition(|o| self.is_shown(*o)).map(|p| p + 1),
        };
        order.insert(at.unwrap_or(order.len()), c);
        self.order = order;
    }

    pub fn reset(&mut self) {
        *self = Self::default();
    }
}

#[cfg(test)]
mod tests {
    use super::Column::*;
    use super::*;

    #[test]
    fn the_title_fills_what_is_left() {
        let columns = Columns::default();
        let layout = columns.layout(1000.);
        assert_eq!(layout.iter().map(|c| c.1).sum::<f32>(), 1000.);
        assert_eq!(layout[0].0, Title);
        assert!(!columns.is_shown(Notes));
        assert_eq!(columns.layout(300.)[0].1, 180.);
    }

    #[test]
    fn a_resize_leaves_the_title_its_minimum() {
        let mut columns = Columns::default();
        columns.resize(Progress, 5000., 1000.);
        assert_eq!(columns.layout(1000.)[0].1, 180.);
        columns.resize(Progress, 1., 1000.);
        assert_eq!(columns.width(Progress), 140.);
        columns.reset_width(Progress);
        assert_eq!(columns.width(Progress), 210.);
    }

    #[test]
    fn boundaries_resize_away_from_the_title() {
        let mut columns = Columns::default();
        // Title | Format: Format, dragged left to widen
        assert_eq!(columns.resized_at(0), Some((Format, false)));
        columns.move_to(Format, 0);
        assert_eq!(columns.visible()[..2], [Format, Title]);
        assert_eq!(columns.resized_at(0), Some((Format, true)));
        assert_eq!(columns.resized_at(columns.visible().len() - 1), None);
    }

    #[test]
    fn columns_move_among_the_shown_ones() {
        let mut columns = Columns::default();
        let last = columns.visible().len();
        columns.move_to(Format, last);
        assert_eq!(columns.visible().last(), Some(&Format));
        columns.move_to(Format, 1);
        assert_eq!(columns.visible(), Columns::default().visible());
    }

    #[test]
    fn stored_columns_may_be_old() {
        let old: Columns = serde_json::from_str(r#"{"order":["updated","title","updated"],"shown":{"title":false}}"#).unwrap();
        assert_eq!(old.ordered()[..3], [Updated, Title, Format]);
        assert_eq!(old.ordered().len(), 13);
        assert!(old.is_shown(Title));
    }
}
