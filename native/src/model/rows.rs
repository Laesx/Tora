//! Where everything of the list is, in pixels from its top: headings and rows of posters, compact cards or
//! table rows. Only what is on screen gets built, so nothing here may depend on drawing.

use std::ops::Range;

use super::watchlist::Group;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Mode {
    #[default]
    Grid,
    Compact,
    Table,
}

impl Mode {
    pub const ALL: [Self; 3] = [Self::Grid, Self::Compact, Self::Table];

    /// As stored in the settings
    pub fn id(self) -> &'static str {
        match self {
            Self::Grid => "grid",
            Self::Compact => "compact",
            Self::Table => "table",
        }
    }

    pub fn parse(id: &str) -> Self {
        Self::ALL.into_iter().find(|m| m.id() == id).unwrap_or_default()
    }
}

pub const GAP: f32 = 16.;
pub const PAD: f32 = 24.;
const HEADING: f32 = 40.;
const TABLE_ROW: f32 = 56.;
const COMPACT_CARD: f32 = 144.;
/// What a poster card has under its cover: the bar, the title, the line below
const POSTER_TEXT: f32 = 70.;

/// The size of the cards in a list `width` wide.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Layout {
    pub mode: Mode,
    pub cols: usize,
    pub card_w: f32,
    pub card_h: f32,
    /// The cover's part of a poster card
    pub cover_h: f32,
    pub gap: f32,
}

impl Layout {
    /// `poster`: the widest a poster may get; there are as many columns as that takes.
    pub fn new(mode: Mode, width: f32, poster: f32) -> Self {
        let w = (width - PAD * 2.).max(200.);
        let fit = |cols: usize| ((w - (cols as f32 - 1.) * GAP) / cols as f32).floor();
        match mode {
            Mode::Grid => {
                let cols = (((w + GAP) / (poster + GAP)).ceil() as usize).max(2);
                let card_w = fit(cols);
                let cover_h = (card_w * 4. / 3.).round();
                Self { mode, cols, card_w, card_h: cover_h + POSTER_TEXT, cover_h, gap: GAP }
            }
            Mode::Compact => {
                // One more column whenever cards would get wider than they can use
                let cols = ((w / 760.).ceil() as usize).max(if w >= 760. { 2 } else { 1 });
                Self { mode, cols, card_w: fit(cols), card_h: COMPACT_CARD, cover_h: 112., gap: GAP }
            }
            Mode::Table => Self { mode, cols: 1, card_w: w, card_h: TABLE_ROW, cover_h: 40., gap: 0. },
        }
    }

    /// Cards of one height, as many next to each other as are at least `min` wide.
    pub fn cards(width: f32, min: f32, card_h: f32) -> Self {
        let w = (width - PAD * 2.).max(200.);
        let cols = (((w + GAP) / (min + GAP)) as usize).max(1);
        let card_w = ((w - (cols as f32 - 1.) * GAP) / cols as f32).floor();
        Self { mode: Mode::Compact, cols, card_w, card_h, cover_h: card_h, gap: GAP }
    }

    pub fn x(&self, col: usize) -> f32 {
        PAD + col as f32 * (self.card_w + self.gap)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Kind {
    Heading,
    /// These items of the group
    Cards(Range<usize>),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Line {
    pub top: f32,
    pub height: f32,
    pub group: usize,
    pub kind: Kind,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Rows {
    pub lines: Vec<Line>,
    /// With the space around
    pub height: f32,
}

impl Rows {
    pub fn new(groups: &[Group], layout: &Layout) -> Self {
        Self::parts(groups.iter().map(|g| (g.status.is_some() && !g.items.is_empty(), g.items.len())), layout)
    }

    /// Groups given as (whether it has a heading, how many cards are under it).
    pub fn parts(groups: impl IntoIterator<Item = (bool, usize)>, layout: &Layout) -> Self {
        let mut lines = Vec::new();
        // The table's header sits right on its first row
        let mut top = if layout.mode == Mode::Table { 0. } else { GAP };
        for (group, (heading, items)) in groups.into_iter().enumerate() {
            if heading {
                lines.push(Line { top, height: HEADING, group, kind: Kind::Heading });
                top += HEADING;
            }
            for from in (0..items).step_by(layout.cols) {
                let to = (from + layout.cols).min(items);
                lines.push(Line { top, height: layout.card_h, group, kind: Kind::Cards(from..to) });
                top += layout.card_h + layout.gap;
            }
        }
        Self { lines, height: top + if layout.mode == Mode::Table { GAP } else { 0. } }
    }

    /// The lines that touch `top..bottom`, and one more on each side.
    pub fn visible(&self, top: f32, bottom: f32) -> Range<usize> {
        let first = self.lines.partition_point(|l| l.top + l.height < top);
        let last = self.lines.partition_point(|l| l.top <= bottom);
        first.saturating_sub(1)..(last + 1).min(self.lines.len()).max(first)
    }

    /// The items of each row of cards, for the arrow keys.
    pub fn cards<'a, T: Clone>(&'a self, item: impl Fn(usize, usize) -> T + 'a) -> Vec<Vec<T>> {
        self.lines
            .iter()
            .filter_map(|l| match &l.kind {
                Kind::Cards(items) => Some(items.clone().map(|i| item(l.group, i)).collect()),
                Kind::Heading => None,
            })
            .collect()
    }

    /// The line that holds an item.
    pub fn line_of(&self, found: impl Fn(usize, usize) -> bool) -> Option<&Line> {
        self.lines.iter().find(|l| match &l.kind {
            Kind::Cards(items) => items.clone().any(|i| found(l.group, i)),
            Kind::Heading => false,
        })
    }
}

/// How far to scroll so that `line` is on screen, when it isn't.
pub fn scroll_into(line: &Line, top: f32, view: f32) -> Option<f32> {
    if line.top - GAP < top {
        Some((line.top - GAP).max(0.))
    } else if line.top + line.height + GAP > top + view {
        Some(line.top + line.height + GAP - view)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::status::Status;

    fn group(status: Option<Status>, n: usize) -> Group {
        Group { status, items: (0..n).collect() }
    }

    #[test]
    fn posters_never_pass_their_size() {
        for width in [500., 900., 1088., 1800., 3400.] {
            for poster in [130., 220., 340.] {
                let l = Layout::new(Mode::Grid, width, poster);
                assert!(l.card_w <= poster.max((width - PAD * 2. - GAP) / 2.), "{width} {poster} {l:?}");
                // They fill the width
                let used = l.x(l.cols - 1) + l.card_w + PAD;
                assert!((width - used).abs() <= l.cols as f32, "{width} {used}");
            }
        }
        assert_eq!(Layout::new(Mode::Compact, 1088., 220.).cols, 2);
        assert_eq!(Layout::new(Mode::Compact, 700., 220.).cols, 1);
        assert_eq!(Layout::new(Mode::Table, 1088., 220.).card_w, 1040.);
    }

    #[test]
    fn rows_stack_without_overlap() {
        let layout = Layout { mode: Mode::Grid, cols: 3, card_w: 100., card_h: 200., cover_h: 130., gap: GAP };
        let rows = Rows::new(&[group(Some(Status::Current), 4), group(Some(Status::Paused), 0), group(Some(Status::Dropped), 2)], &layout);
        // Heading, 3, 1, heading, 2: an empty group shows nothing
        assert_eq!(rows.lines.len(), 5);
        for pair in rows.lines.windows(2) {
            assert!(pair[0].top + pair[0].height <= pair[1].top);
        }
        let last = rows.lines.last().unwrap();
        assert_eq!(rows.height, last.top + last.height + GAP);
        assert_eq!(rows.cards(|g, i| (g, i)), [vec![(0, 0), (0, 1), (0, 2)], vec![(0, 3)], vec![(2, 0), (2, 1)]]);
        assert_eq!(rows.line_of(|g, i| g == 2 && i == 1), Some(last));
    }

    #[test]
    fn visible_lines() {
        let layout = Layout { mode: Mode::Table, cols: 1, card_w: 100., card_h: 50., cover_h: 40., gap: 0. };
        let rows = Rows::new(&[group(None, 100)], &layout);
        assert_eq!(rows.visible(0., 200.), 0..6);
        assert_eq!(rows.visible(1010., 1100.), 19..24);
        // Scrolled past the end while the list got shorter
        assert_eq!(rows.visible(9000., 9200.), 99..100);
        assert_eq!(Rows::default().visible(0., 100.), 0..0);
    }

    #[test]
    fn scrolls_only_when_needed() {
        let line = Line { top: 500., height: 100., group: 0, kind: Kind::Heading };
        assert_eq!(scroll_into(&line, 400., 300.), None);
        assert_eq!(scroll_into(&line, 550., 300.), Some(500. - GAP));
        assert_eq!(scroll_into(&line, 100., 300.), Some(600. + GAP - 300.));
    }
}
