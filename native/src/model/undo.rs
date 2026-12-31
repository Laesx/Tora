//! Undo for list edits: what the entries looked like before each one. New in the native app.

use tora_core::db::AnimeEntry;

use super::watchlist::Membership;

const MAX_ENTRIES: usize = 30;

#[derive(Clone, Debug)]
pub struct Undo {
    /// "Moved 3 anime to Completed"
    pub label: String,
    pub before: Vec<AnimeEntry>,
    /// Custom lists of the entries whose lists changed (a deletion takes an anime out of its lists)
    pub lists: Vec<(i64, Membership)>,
}

#[derive(Default)]
pub struct UndoStack(Vec<Undo>);

fn same_state(a: &AnimeEntry, b: &AnimeEntry) -> bool {
    let state = |a: &AnimeEntry| {
        let user = (a.user_status.clone(), a.user_progress, a.user_repeats, a.user_notes.clone());
        (user, a.user_score, a.user_started_at.clone(), a.user_completed_at.clone(), a.custom_synonyms.clone())
    };
    state(a) == state(b) && a.custom_folder == b.custom_folder
}

impl UndoStack {
    /// Remembers an edit; `after` are the stored entries. An edit that changed nothing
    /// is not kept.
    pub fn push(&mut self, label: String, mut before: Vec<AnimeEntry>, after: &[AnimeEntry]) -> bool {
        before.retain(|b| !after.iter().any(|a| a.id == b.id && same_state(a, b)));
        !before.is_empty() && self.add(Undo { label, before, lists: Vec::new() })
    }

    /// Remembers an edit of custom lists.
    pub fn push_lists(&mut self, label: String, lists: Vec<(i64, Membership)>) -> bool {
        !lists.is_empty() && self.add(Undo { label, before: Vec::new(), lists })
    }

    /// Remembers a deletion with the custom lists the anime were in.
    pub fn push_deletion(&mut self, label: String, before: Vec<AnimeEntry>, lists: Vec<(i64, Membership)>) -> bool {
        !before.is_empty() && self.add(Undo { label, before, lists })
    }

    fn add(&mut self, undo: Undo) -> bool {
        self.0.push(undo);
        if self.0.len() > MAX_ENTRIES {
            self.0.remove(0);
        }
        true
    }

    pub fn pop(&mut self) -> Option<Undo> {
        self.0.pop()
    }

    /// Another account's list: nothing here belongs to it
    pub fn clear(&mut self) {
        self.0.clear();
    }

    pub fn last(&self) -> Option<&Undo> {
        self.0.last()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::test_entries::entry;

    #[test]
    fn only_real_changes_are_kept() {
        let before = vec![entry(1, "A"), entry(2, "B")];
        let mut after = before.clone();
        let mut undo = UndoStack::default();
        assert!(!undo.push("Nothing".into(), before.clone(), &after));
        after[1].user_progress = 4;
        assert!(undo.push("Edit".into(), before.clone(), &after));
        assert_eq!(undo.pop().unwrap().before.iter().map(|a| a.id).collect::<Vec<_>>(), [2]);
        assert!(undo.push_deletion("Deleted".into(), before, Vec::new()));
        assert!(!undo.push_lists("Same lists".into(), Vec::new()));
        assert_eq!(undo.last().unwrap().before.len(), 2);
    }

    #[test]
    fn the_stack_is_short() {
        let mut undo = UndoStack::default();
        for i in 0..40 {
            undo.push_deletion(i.to_string(), vec![entry(1, "A")], Vec::new());
        }
        assert_eq!((undo.0.len(), undo.last().unwrap().label.as_str()), (MAX_ENTRIES, "39"));
    }
}
