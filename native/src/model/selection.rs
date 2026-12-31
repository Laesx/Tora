//! Selected anime of a list, with clicks and arrow keys (port of `useClickSelection.ts` and the arrow
//! navigation of `VirtualWatchlist.tsx`).

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Selection {
    /// In the order they were selected
    ids: Vec<i64>,
    /// Where a Shift range starts
    anchor: Option<i64>,
    /// The one the arrow keys move from
    cursor: Option<i64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Move {
    Left,
    Right,
    Up,
    Down,
}

impl Selection {
    pub fn ids(&self) -> &[i64] {
        &self.ids
    }

    pub fn contains(&self, id: i64) -> bool {
        self.ids.contains(&id)
    }

    pub fn is_empty(&self) -> bool {
        self.ids.is_empty()
    }

    /// The one that opens on Enter
    pub fn cursor(&self) -> Option<i64> {
        self.cursor.filter(|id| self.contains(*id)).or(self.ids.last().copied())
    }

    pub fn clear(&mut self) {
        *self = Self::default();
    }

    pub fn only(&mut self, id: i64) {
        *self = Self { ids: vec![id], anchor: Some(id), cursor: Some(id) };
    }

    pub fn all(&mut self, items: &[i64]) {
        self.ids = items.to_vec();
        self.cursor = self.cursor.filter(|c| items.contains(c)).or(items.first().copied());
    }

    /// Forgets anime that are gone.
    pub fn retain(&mut self, keep: impl Fn(i64) -> bool) {
        self.ids.retain(|id| keep(*id));
        self.anchor = self.anchor.filter(|id| keep(*id));
        self.cursor = self.cursor.filter(|id| keep(*id));
    }

    /// A click on `id`: selects it alone; with `toggle` (Ctrl / Cmd) adds or removes it; with `range` (Shift)
    /// selects everything from the last click, in addition when both.
    pub fn click(&mut self, items: &[i64], id: i64, toggle: bool, range: bool) {
        let at = |id: i64| items.iter().position(|i| *i == id);
        if let (true, Some(from), Some(to)) = (range, self.anchor.and_then(at), at(id)) {
            let run = &items[from.min(to)..=from.max(to)];
            if !toggle {
                self.ids.clear();
            }
            for id in run {
                if !self.contains(*id) {
                    self.ids.push(*id);
                }
            }
            self.cursor = Some(id);
            return;
        }
        if !toggle {
            return self.only(id);
        }
        match self.ids.iter().position(|i| *i == id) {
            Some(i) => {
                self.ids.remove(i);
            }
            None => self.ids.push(id),
        }
        self.anchor = Some(id);
        self.cursor = Some(id);
    }

    /// An arrow key over `rows` (the ids of each row, headings left out). With `extend` (Shift) the range
    /// from the anchor is selected. Returns the anime to scroll to.
    pub fn step(&mut self, rows: &[Vec<i64>], to: Move, extend: bool) -> Option<i64> {
        let items: Vec<i64> = rows.concat();
        let here = self.cursor().and_then(|id| {
            rows.iter().enumerate().find_map(|(r, row)| Some((r, row.iter().position(|i| *i == id)?)))
        });
        let next = match here {
            None => *items.first()?,
            Some((r, c)) => {
                let i = rows[..r].iter().map(Vec::len).sum::<usize>() + c;
                match to {
                    Move::Left => items[i.saturating_sub(1)],
                    Move::Right => items[(i + 1).min(items.len() - 1)],
                    Move::Up | Move::Down => {
                        let row = if to == Move::Up { r.checked_sub(1) } else { Some(r + 1) };
                        match row.and_then(|r| rows.get(r)) {
                            // A shorter row: its last one
                            Some(row) => *row.get(c).or(row.last())?,
                            None => rows[r][c],
                        }
                    }
                }
            }
        };
        self.click(&items, next, false, extend);
        Some(next)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ITEMS: [i64; 5] = [1, 2, 3, 4, 5];

    #[test]
    fn clicks() {
        let mut s = Selection::default();
        s.click(&ITEMS, 2, false, false);
        s.click(&ITEMS, 4, false, true);
        assert_eq!(s.ids(), [2, 3, 4]);
        // The range always starts at the last plain click
        s.click(&ITEMS, 1, false, true);
        assert_eq!(s.ids(), [1, 2]);
        s.click(&ITEMS, 5, true, false);
        assert_eq!(s.ids(), [1, 2, 5]);
        s.click(&ITEMS, 1, true, false);
        assert_eq!(s.ids(), [2, 5]);
        s.click(&ITEMS, 3, false, false);
        assert_eq!(s.ids(), [3]);
    }

    #[test]
    fn a_range_without_its_start_is_a_click() {
        let mut s = Selection::default();
        s.click(&ITEMS, 3, false, true);
        assert_eq!(s.ids(), [3]);
        s.click(&[4, 5], 5, false, true);
        assert_eq!(s.ids(), [5]);
    }

    #[test]
    fn arrows_move_over_rows_of_any_length() {
        let rows = [vec![1, 2, 3], vec![4], vec![5, 6, 7]];
        let mut s = Selection::default();
        assert_eq!(s.step(&rows, Move::Down, false), Some(1), "the first press selects the first");
        assert_eq!(s.step(&rows, Move::Right, false), Some(2));
        assert_eq!(s.step(&rows, Move::Down, false), Some(4), "a shorter row");
        assert_eq!(s.step(&rows, Move::Down, false), Some(5));
        assert_eq!(s.step(&rows, Move::Down, false), Some(5), "the end");
        assert_eq!(s.step(&rows, Move::Left, false), Some(4));
        assert_eq!(s.step(&rows, Move::Up, false), Some(1));
        assert_eq!(s.step(&[], Move::Up, false), None);
    }

    #[test]
    fn shift_and_arrows_grow_the_range() {
        let rows = [vec![1, 2, 3], vec![4, 5, 6]];
        let mut s = Selection::default();
        s.only(2);
        s.step(&rows, Move::Down, true);
        assert_eq!(s.ids(), [2, 3, 4, 5]);
        s.step(&rows, Move::Left, true);
        assert_eq!(s.ids(), [2, 3, 4]);
    }

    #[test]
    fn deleted_anime_leave_the_selection() {
        let mut s = Selection::default();
        s.all(&ITEMS);
        s.retain(|id| id > 3);
        assert_eq!((s.ids(), s.cursor()), (&[4, 5][..], Some(5)));
    }
}
