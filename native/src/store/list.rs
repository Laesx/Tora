//! The user's list: the entries, what the view shows of them, the selection, and every edit with its undo.
//!
//! Edits are written by the engine (which derives dates and statuses and pushes to the tracker) and come back
//! as the stored entries. Only +1 / −1 show at once: quick clicks are saved together once they stop, and the
//! anime keeps its place in the list until then.

use std::collections::{HashMap, HashSet};
use std::time::Duration;

use gpui::{App, Context, Task};
use tora_core::db::{
    AnimeEntry, BatchAnimeUpdatePatch, CustomListChange, CustomListToggle, CustomListsState,
};
use tora_core::sync::{ChangeSource, UserStateChange};

use super::{core, list_entity, nav, prefs, run, session, toast, toast_with, Tone};
use crate::model::dates::now_unix;
use crate::model::edits;
use crate::model::format::plural;
use crate::model::fuzzy::Record;
use crate::model::selection::Selection;
use crate::model::status::status_label;
use crate::model::undo::UndoStack;
use crate::model::watchlist::{list_counts, Group, Inputs, Membership, Scope, Snapshot, View};

const SAVE_STEPS_AFTER: Duration = Duration::from_millis(1400);

struct Step {
    before: AnimeEntry,
    _timer: Task<()>,
}

#[derive(Default)]
pub struct ListStore {
    pub loaded: bool,
    entries: Vec<AnimeEntry>,
    index: HashMap<i64, usize>,
    records: Vec<Record>,
    snapshots: HashMap<i64, Snapshot>,
    steps: HashMap<i64, Step>,
    /// Typed in the details and not saved yet
    draft: Option<UserStateChange>,
    /// The tracker's custom lists, in its order
    pub list_names: Vec<String>,
    membership: HashMap<i64, Membership>,
    /// Pinned releases: anime id → release key
    pub pins: HashMap<i64, String>,
    undo: UndoStack,
    pub selection: Selection,
    pub view: View,
    /// What the view shows (indexes into the entries)
    pub groups: Vec<Group>,
    pub counts: [usize; 6],
    pub list_counts: HashMap<String, usize>,
    /// Changes whenever `groups` or an entry does
    pub revision: u64,
    /// Anime that aren't on the list, as the tracker last described them
    found: HashMap<i64, AnimeEntry>,
    /// Goes up with every account switch: ids from before mean other anime
    pub account: u64,
    /// An anime the list should scroll to, taken by it
    pub reveal: Option<i64>,
}

impl ListStore {
    pub fn all(&self) -> &[AnimeEntry] {
        &self.entries
    }

    /// What the list and its search take in RAM: measured on a copy.
    pub fn cost(&self) -> usize {
        crate::app::alloc::cost(|| (self.entries.clone(), self.records.clone(), self.index.clone(), self.membership.clone()))
    }

    /// Also an anime that isn't on the list, if the tracker told about it.
    pub fn known(&self, id: i64) -> Option<&AnimeEntry> {
        self.get(id).or_else(|| self.found.get(&id))
    }

    pub fn at(&self, index: usize) -> &AnimeEntry {
        &self.entries[index]
    }

    pub fn get(&self, id: i64) -> Option<&AnimeEntry> {
        self.index.get(&id).map(|i| &self.entries[*i])
    }

    pub fn index_of(&self, id: i64) -> Option<usize> {
        self.index.get(&id).copied()
    }

    pub fn records(&self) -> &[Record] {
        &self.records
    }

    pub fn membership(&self, id: i64) -> Membership {
        self.membership.get(&id).cloned().unwrap_or_default()
    }

    /// The shown anime in order.
    pub fn shown(&self) -> impl Iterator<Item = &AnimeEntry> {
        self.groups.iter().flat_map(|g| &g.items).map(|i| &self.entries[*i])
    }

    pub fn shown_ids(&self) -> Vec<i64> {
        self.shown().map(|a| a.id).collect()
    }

    pub fn shown_count(&self) -> usize {
        self.groups.iter().map(|g| g.items.len()).sum()
    }

    pub fn last_undo(&self) -> Option<&str> {
        self.undo.last().map(|u| u.label.as_str())
    }

    fn reindex(&mut self) {
        self.index = self.entries.iter().enumerate().map(|(i, a)| (a.id, i)).collect();
    }

    /// Works out again what the view shows; call after any change.
    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        let session = session(cx);
        let inputs = Inputs {
            list: &self.entries,
            records: &self.records,
            snapshots: &self.snapshots,
            membership: &self.membership,
            language: session.titles(),
            skip_op_ed: session.settings.skip_op_ed,
            now: now_unix(),
        };
        self.groups = inputs.select(&self.view, &prefs(cx).sort);
        self.counts = inputs.counts();
        let present: HashSet<i64> = self.index.keys().copied().collect();
        self.list_counts = list_counts(&self.membership, &present);
        self.selection.retain(|id| present.contains(&id));
        self.revision += 1;
        cx.notify();
    }

    /// Stored entries over the ones shown. One with unsaved steps keeps them.
    fn put(&mut self, changed: Vec<AnimeEntry>) {
        for mut entry in changed {
            if let Some(&i) = self.index.get(&entry.id) {
                let now = &self.entries[i];
                if self.steps.contains_key(&entry.id) {
                    entry.user_status.clone_from(&now.user_status);
                    entry.user_progress = now.user_progress;
                }
                self.records[i] = Record::anime(&entry);
                self.entries[i] = entry;
            } else {
                self.index.insert(entry.id, self.entries.len());
                self.records.push(Record::anime(&entry));
                self.entries.push(entry);
            }
        }
    }

    fn remove(&mut self, ids: &[i64]) {
        let gone = |id: i64| ids.contains(&id);
        let mut keep = self.entries.iter().map(|a| !gone(a.id));
        self.records.retain(|_| keep.next().unwrap_or(true));
        self.entries.retain(|a| !gone(a.id));
        for id in ids {
            self.snapshots.remove(id);
            self.steps.remove(id);
            self.membership.remove(id);
        }
        self.reindex();
    }

    fn set_lists(&mut self, state: CustomListsState) {
        self.list_names = state.names;
        self.membership = state
            .members
            .into_iter()
            .map(|m| (m.anime_id, Membership { lists: m.lists, hidden: m.hidden_from_status_lists }))
            .collect();
        // A list that is gone can't stay open
        if matches!(&self.view.scope, Scope::Custom(name) if !self.list_names.contains(name)) {
            self.view.scope = Scope::default();
        }
    }

    pub fn set_view(&mut self, view: View, cx: &mut Context<Self>) {
        if self.view != view {
            self.view = view;
            self.refresh(cx);
        }
    }
}

fn update<R>(cx: &mut App, f: impl FnOnce(&mut ListStore, &mut Context<ListStore>) -> R) -> R {
    list_entity(cx).update(cx, f)
}

fn title(id: i64, cx: &App) -> String {
    super::list(cx).get(id).map(|a| session(cx).titles().title(a).to_string()).unwrap_or_default()
}

/// "Frieren", or "3 anime".
fn subject(ids: &[i64], cx: &App) -> String {
    match ids {
        [id] => title(*id, cx),
        _ => format!("{} anime", ids.len()),
    }
}

// ---------------------------------------------------------------------------------------------------
// Loading and the engine's changes

/// With the library turned off no anime has files, so nothing about them shows anywhere.
fn known_files(mut entries: Vec<AnimeEntry>, cx: &App) -> Vec<AnimeEntry> {
    if !super::prefs(cx).library {
        for a in &mut entries {
            a.available_episodes.clear();
            a.offline_episodes.clear();
            a.local_episode_count = 0;
        }
    }
    entries
}

pub fn load(cx: &mut App) {
    run(
        cx,
        |core| async move {
            core.blocking(|db| Ok((db.list_anime_entries()?, db.get_custom_lists()?, db.release_preferences()?))).await
        },
        |loaded, cx| match loaded {
            Ok((entries, lists, pins)) => {
                let entries = known_files(entries, cx);
                update(cx, |l, cx| {
                // Unsaved steps stay on top of what was stored
                let waiting: Vec<AnimeEntry> =
                    l.steps.keys().filter_map(|id| l.get(*id).cloned()).collect();
                l.records = entries.iter().map(Record::anime).collect();
                l.entries = entries;
                l.reindex();
                for a in waiting {
                    if let Some(&i) = l.index.get(&a.id) {
                        l.entries[i].user_status = a.user_status;
                        l.entries[i].user_progress = a.user_progress;
                    }
                }
                l.pins = pins;
                l.set_lists(lists);
                l.loaded = true;
                l.refresh(cx);
                })
            }
            Err(e) => toast(cx, Tone::Error, format!("Couldn't load the list: {e}")),
        },
    );
}

pub fn apply(changed: Vec<AnimeEntry>, removed: &[i64], cx: &mut App) {
    if changed.is_empty() && removed.is_empty() {
        return;
    }
    let changed = known_files(changed, cx);
    update(cx, |l, cx| {
        l.put(changed);
        if !removed.is_empty() {
            l.remove(removed);
        }
        l.refresh(cx);
    });
    if super::nav(cx).drawer.is_some_and(|id| removed.contains(&id)) {
        nav::close_drawer(cx);
    }
}

/// Reads these entries again (their files changed).
pub fn reload(ids: Vec<i64>, cx: &mut App) {
    reload_then(ids, |_| {}, cx);
}

pub fn reload_then(ids: Vec<i64>, done: impl FnOnce(&mut App) + 'static, cx: &mut App) {
    if ids.is_empty() {
        return;
    }
    run(cx, |core| async move { core.blocking(move |db| db.get_anime_entries_by_ids(&ids)).await }, move |entries, cx| {
        if let Ok(entries) = entries {
            // Only those on the list: an anime deleted meanwhile doesn't come back
            let known = entries.into_iter().filter(|a| super::list(cx).get(a.id).is_some()).collect();
            apply(known, &[], cx);
            done(cx);
        }
    });
}

pub fn reload_lists(cx: &mut App) {
    run(cx, |core| async move { core.blocking(|db| db.get_custom_lists()).await }, |lists, cx| {
        if let Ok(lists) = lists {
            update(cx, |l, cx| {
                l.set_lists(lists);
                l.refresh(cx);
            });
        }
    });
}

/// Another account's list takes the place of this one.
pub fn switched(cx: &mut App) {
    update(cx, |l, cx| {
        *l = ListStore { view: View { scope: l.view.scope.clone(), ..View::default() }, revision: l.revision, account: l.account + 1, ..Default::default() };
        l.refresh(cx);
    });
    prefs::edit(cx, |p| p.recent.clear());
    load(cx);
}

// ---------------------------------------------------------------------------------------------------
// The view

/// The user changed what is shown: from the top, nothing selected.
pub fn show(cx: &mut App, change: impl FnOnce(&mut View)) {
    let changed = update(cx, |l, cx| {
        let mut view = l.view.clone();
        change(&mut view);
        let changed = view != l.view;
        if changed {
            l.selection.clear();
        }
        l.set_view(view, cx);
        changed
    });
    if changed {
        nav::note(cx);
        super::nav_entity(cx).update(cx, |n, cx| {
            n.scroll_to = Some(0.);
            cx.notify();
        });
    }
}

pub fn select(cx: &mut App, change: impl FnOnce(&mut Selection)) {
    update(cx, |l, cx| {
        change(&mut l.selection);
        cx.notify();
    });
}

/// Shows an anime in the list (its own tab when the current one doesn't have it), selected.
pub fn reveal(id: i64, cx: &mut App) {
    let l = super::list(cx);
    let Some(a) = l.get(id) else { return };
    if !l.shown().any(|s| s.id == id) {
        let scope = if l.membership(id).hidden { Scope::All } else { home(a) };
        show(cx, |v| *v = View { scope, ..View::default() });
    }
    update(cx, |l, cx| {
        l.selection.only(id);
        l.reveal = Some(id);
        cx.notify();
    });
}

fn home(a: &AnimeEntry) -> Scope {
    use crate::model::status::Status;
    Status::parse(&a.user_status).map_or(Scope::All, |s| Scope::Status(s.tab()))
}

// ---------------------------------------------------------------------------------------------------
// Edits

pub fn step(id: i64, delta: i32, cx: &mut App) {
    let timer = cx.spawn(async move |cx| {
        cx.background_executor().timer(SAVE_STEPS_AFTER).await;
        cx.update(|cx| save_step(id, cx));
    });
    update(cx, |l, cx| {
        let Some(&i) = l.index.get(&id) else { return };
        let a = &mut l.entries[i];
        let Some((status, progress)) = edits::step(a, delta) else { return };
        let snapshot =
            Snapshot { status: a.user_status.clone(), progress: a.user_progress, updated_at: a.updated_at };
        l.snapshots.entry(id).or_insert(snapshot);
        let before = l.steps.remove(&id).map_or_else(|| a.clone(), |s| s.before);
        (a.user_status, a.user_progress) = (status, progress);
        l.steps.insert(id, Step { before, _timer: timer });
        l.refresh(cx);
    });
}

fn save_step(id: i64, cx: &mut App) {
    let Some((before, progress)) = update(cx, |l, _| {
        let step = l.steps.remove(&id)?;
        Some((step.before, l.get(id)?.user_progress))
    }) else {
        return;
    };
    if progress == before.user_progress {
        return settle(id, Some(before), cx);
    }
    let change = UserStateChange { progress: Some(progress), ..UserStateChange::new(id, ChangeSource::Step) };
    run(cx, |core| async move { core.sync.apply_local_update(change).await }, move |saved, cx| match saved {
        Ok(entry) => {
            let label = format!("{} → Episode {}", title(id, cx), entry.user_progress);
            edited(label, vec![before], vec![entry.clone()], cx);
            settle(id, None, cx);
        }
        Err(e) => {
            settle(id, Some(before), cx);
            toast(cx, Tone::Error, format!("Couldn't save the episode: {e}"));
        }
    });
}

/// The anime goes to its place again, unless it was stepped once more meanwhile.
fn settle(id: i64, back_to: Option<AnimeEntry>, cx: &mut App) {
    update(cx, |l, cx| {
        if l.steps.contains_key(&id) {
            return;
        }
        l.snapshots.remove(&id);
        if let (Some(before), Some(&i)) = (back_to, l.index.get(&id)) {
            l.entries[i].user_status = before.user_status;
            l.entries[i].user_progress = before.user_progress;
        }
        l.refresh(cx);
    });
}

/// Saves waiting steps now (the drawer closes, the account is switched).
pub fn save_steps(cx: &mut App) {
    let waiting: Vec<i64> = super::list(cx).steps.keys().copied().collect();
    for id in waiting {
        save_step(id, cx);
    }
}

/// Before the app ends: waits for the writes, not for the tracker (they stay queued).
pub fn save_steps_blocking(cx: &mut App) {
    let core = core(cx);
    let waiting: Vec<(i64, u32)> = update(cx, |l, _| {
        let steps: Vec<i64> = l.steps.drain().map(|(id, _)| id).collect();
        steps.into_iter().filter_map(|id| Some((id, l.get(id)?.user_progress))).collect()
    });
    let draft = update(cx, |l, _| l.draft.take());
    let sync = core.sync.clone();
    core.runtime().block_on(async move {
        for (id, progress) in waiting {
            let change = UserStateChange { progress: Some(progress), ..UserStateChange::new(id, ChangeSource::Step) };
            if let Err(e) = sync.apply_local_update(change).await {
                log::warn!(target: "sync", "a step could not be saved on exit: {e}");
            }
        }
        if let Some(draft) = draft {
            if let Err(e) = sync.apply_local_update(draft).await {
                log::warn!(target: "sync", "an edit could not be saved on exit: {e}");
            }
        }
    });
}

/// Entries the user edited, as stored: shown, undoable, and told.
fn edited(label: String, before: Vec<AnimeEntry>, after: Vec<AnimeEntry>, cx: &mut App) {
    let kept = update(cx, |l, cx| {
        let kept = l.undo.push(label.clone(), before, &after);
        l.put(after);
        l.refresh(cx);
        kept
    });
    if kept {
        toast_with(cx, label, "Undo", undo);
    }
}

fn before(ids: &[i64], cx: &App) -> Vec<AnimeEntry> {
    ids.iter().filter_map(|id| super::list(cx).get(*id).cloned()).collect()
}

/// One entry's change from the drawer, the palette or a menu.
pub fn change(change: UserStateChange, label: String, cx: &mut App) {
    save_steps(cx);
    let before = before(&[change.anime_id], cx);
    run(cx, |core| async move { core.sync.apply_local_update(change).await }, move |saved, cx| match saved {
        Ok(entry) => edited(label, before, vec![entry], cx),
        Err(e) => toast(cx, Tone::Error, format!("Couldn't save the change: {e}")),
    });
}

/// Something is being typed and isn't saved: if Tora is closed now, it still is.
pub fn set_draft(change: Option<UserStateChange>, cx: &mut App) {
    list_entity(cx).update(cx, |l, _| l.draft = change);
}

/// Puts an anime that isn't on the list on it.
pub fn add(id: i64, status: crate::model::status::Status, cx: &mut App) {
    add_many(vec![id], status, cx)
}

/// Full anime the tracker told about (a season, a search): adding one needs no other request.
pub fn found(entries: impl IntoIterator<Item = AnimeEntry>, cx: &mut App) {
    super::list_entity(cx).update(cx, |l, _| {
        if l.found.len() > 4000 {
            l.found.clear();
        }
        l.found.extend(entries.into_iter().map(|e| (e.id, e)));
    });
}

/// Adds anime that aren't on the list yet; the others are left as they are.
pub fn add_many(ids: Vec<i64>, status: crate::model::status::Status, cx: &mut App) {
    let l = super::list(cx);
    let ids: Vec<_> = ids.into_iter().filter(|id| l.get(*id).is_none()).map(|id| (id, l.found.get(&id).cloned())).collect();
    if ids.is_empty() {
        return;
    }
    run(
        cx,
        move |core| async move {
            let mut added = Vec::new();
            for (id, entry) in ids {
                let found = match entry {
                    Some(entry) => Ok(entry),
                    None => match core.sync.media_metadata(id).await {
                        Ok(found) => found.map(|f| f.entry).ok_or_else(|| "the tracker doesn't know it".to_string()),
                        Err(e) => Err(e),
                    },
                };
                let result = match found {
                    Ok(mut entry) => {
                        entry.user_status = status.id().into();
                        core.sync.add_entry(entry).await
                    }
                    Err(e) => Err(e),
                };
                match result {
                    Ok(entry) => added.push(entry),
                    // What was added before it stays
                    Err(e) => return Ok((added, Some(e))),
                }
            }
            Ok((added, None))
        },
        move |done, cx| {
            let (added, error) = done.unwrap_or_else(|e| (Vec::new(), Some(e)));
            let ids: Vec<i64> = added.iter().map(|a| a.id).collect();
            apply(added, &[], cx);
            match ids[..] {
                [] => {}
                [id] => toast(cx, Tone::Success, format!("{} added to {}", title(id, cx), status.label())),
                _ => toast(cx, Tone::Success, format!("{} anime added to {}", ids.len(), status.label())),
            }
            if let Some(e) = error {
                toast(cx, Tone::Error, format!("Couldn't add the anime: {e}"));
            }
        },
    );
}

pub fn patch(ids: Vec<i64>) -> BatchAnimeUpdatePatch {
    BatchAnimeUpdatePatch {
        anime_ids: ids,
        user_status: None,
        user_progress: None,
        progress_delta: None,
        mark_completed_progress: None,
        user_score: None,
        user_repeats: None,
        user_notes: None,
        notes_mode: None,
        user_started_at: None,
        user_completed_at: None,
    }
}

/// `label`: what was done, as in "Moved to Paused"; the anime's title or their number is put in front.
pub fn batch(patch: BatchAnimeUpdatePatch, label: &str, cx: &mut App) {
    if patch.anime_ids.is_empty() {
        return;
    }
    save_steps(cx);
    let label = format!("{}: {label}", subject(&patch.anime_ids, cx));
    let before = before(&patch.anime_ids, cx);
    run(cx, |core| async move { core.sync.apply_batch(patch).await }, move |saved, cx| match saved {
        Ok(entries) => edited(label, before, entries, cx),
        Err(e) => toast(cx, Tone::Error, format!("Couldn't save the changes: {e}")),
    });
}

pub fn set_status(ids: Vec<i64>, status: &str, cx: &mut App) {
    let label = format!("moved to {}", status_label(status));
    batch(BatchAnimeUpdatePatch { user_status: Some(status.into()), ..patch(ids) }, &label, cx);
}

pub fn set_score(ids: Vec<i64>, score: f64, cx: &mut App) {
    let format = session(cx).score_format;
    let label = if score > 0. { format!("scored {}", format.label_of(score)) } else { "score cleared".into() };
    batch(BatchAnimeUpdatePatch { user_score: Some(score), ..patch(ids) }, &label, cx);
}

pub fn delete(ids: Vec<i64>, cx: &mut App) {
    if ids.is_empty() {
        return;
    }
    save_steps(cx);
    let label = format!("Deleted {}", subject(&ids, cx));
    let before = before(&ids, cx);
    let lists: Vec<(i64, Membership)> = {
        let l = super::list(cx);
        ids.iter().map(|id| (*id, l.membership(*id))).filter(|(_, m)| *m != Membership::default()).collect()
    };
    let gone = ids.clone();
    run(cx, |core| async move { core.sync.delete_entries(ids).await }, move |deleted, cx| match deleted {
        Ok(()) => {
            apply(Vec::new(), &gone, cx);
            update(cx, |l, _| l.undo.push_deletion(label.clone(), before, lists));
            toast_with(cx, label, "Undo", undo);
        }
        Err(e) => toast(cx, Tone::Error, format!("Couldn't delete it: {e}")),
    });
}

/// Takes back the newest edit.
pub fn undo(cx: &mut App) {
    save_steps(cx);
    let Some(undo) = update(cx, |l, _| l.undo.pop()) else {
        return toast(cx, Tone::Info, "Nothing to undo");
    };
    let done = format!("Undone: {}", undo.label);
    let (entries, lists) = (undo.before, undo.lists);
    let names = super::list(cx).list_names.clone();
    run(
        cx,
        |core| async move {
            let restored = if entries.is_empty() { Vec::new() } else { core.sync.restore_entries(entries).await? };
            for (id, membership) in lists {
                let toggles = names
                    .iter()
                    .map(|name| CustomListToggle { name: name.clone(), enabled: membership.lists.contains(name) })
                    .collect();
                let hidden_from_status_lists = Some(membership.hidden);
                core.sync.set_custom_lists(CustomListChange { anime_ids: vec![id], toggles, hidden_from_status_lists }).await?;
            }
            let lists = core.blocking(|db| db.get_custom_lists()).await?;
            Ok((restored, lists))
        },
        move |result, cx| match result {
            Ok((restored, lists)) => {
                update(cx, |l, cx| {
                    l.put(restored);
                    l.set_lists(lists);
                    l.refresh(cx);
                });
                toast(cx, Tone::Success, done);
            }
            Err(e) => toast(cx, Tone::Error, format!("Couldn't undo it: {e}")),
        },
    );
}

// ---------------------------------------------------------------------------------------------------
// Custom lists

/// Adds the anime to a list or takes them out; only those it changes are sent.
pub fn toggle_list(ids: &[i64], name: &str, enabled: bool, cx: &mut App) {
    let l = super::list(cx);
    let ids: Vec<i64> =
        ids.iter().copied().filter(|id| l.membership(*id).lists.iter().any(|n| n == name) != enabled).collect();
    let label = if enabled { format!("added to {name}") } else { format!("removed from {name}") };
    let toggles = vec![CustomListToggle { name: name.to_string(), enabled }];
    set_lists(CustomListChange { anime_ids: ids, toggles, hidden_from_status_lists: None }, &label, cx);
}

pub fn set_hidden(ids: &[i64], hidden: bool, cx: &mut App) {
    let l = super::list(cx);
    let ids: Vec<i64> = ids.iter().copied().filter(|id| l.membership(*id).hidden != hidden).collect();
    let label = if hidden { "hidden from status lists" } else { "shown in status lists" };
    set_lists(CustomListChange { anime_ids: ids, toggles: Vec::new(), hidden_from_status_lists: Some(hidden) }, label, cx);
}

fn set_lists(change: CustomListChange, label: &str, cx: &mut App) {
    if change.anime_ids.is_empty() {
        return;
    }
    let label = format!("{}: {label}", subject(&change.anime_ids, cx));
    let before: Vec<(i64, Membership)> = {
        let l = super::list(cx);
        change.anime_ids.iter().map(|id| (*id, l.membership(*id))).collect()
    };
    run(cx, |core| async move { core.sync.set_custom_lists(change).await }, move |state, cx| match state {
        Ok(state) => {
            update(cx, |l, cx| {
                l.undo.push_lists(label.clone(), before);
                l.set_lists(state);
                l.refresh(cx);
            });
            toast_with(cx, label, "Undo", undo);
        }
        Err(e) => toast(cx, Tone::Error, format!("Couldn't change the lists: {e}")),
    });
}

/// How a list itself is changed. On the tracker at once: these can't be undone.
pub enum ListEdit {
    Create(String),
    Rename(String, String),
    Delete(String),
}

pub fn edit_list(edit: ListEdit, cx: &mut App) {
    let done = match &edit {
        ListEdit::Create(name) => format!("Created the list {name}"),
        ListEdit::Rename(old, new) => format!("Renamed {old} to {new}"),
        ListEdit::Delete(name) => format!("Deleted the list {name}"),
    };
    let renamed = if let ListEdit::Rename(old, new) = &edit { Some((old.clone(), new.clone())) } else { None };
    run(
        cx,
        |core| async move {
            match edit {
                ListEdit::Create(name) => core.sync.create_custom_list(name).await,
                ListEdit::Rename(old, new) => core.sync.rename_custom_list(old, new).await,
                ListEdit::Delete(name) => core.sync.delete_custom_list(name).await,
            }
        },
        move |state, cx| match state {
            Ok(state) => {
                update(cx, |l, cx| {
                    if let (Scope::Custom(shown), Some((old, new))) = (&mut l.view.scope, renamed) {
                        if *shown == old {
                            *shown = new.trim().to_string();
                        }
                    }
                    l.set_lists(state);
                    l.refresh(cx);
                });
                toast(cx, Tone::Success, done);
            }
            Err(e) => toast(cx, Tone::Error, e),
        },
    );
}

/// Pins a release of an anime (`None`: the default choice again).
pub fn pin_release(id: i64, release: Option<String>, cx: &mut App) {
    update(cx, |l, cx| {
        match &release {
            Some(key) => l.pins.insert(id, key.clone()),
            None => l.pins.remove(&id),
        };
        cx.notify();
    });
    run(cx, |core| async move { core.blocking(move |db| db.set_release_preference(id, release.as_deref())).await }, |r, cx| {
        if let Err(e) = r {
            toast(cx, Tone::Error, format!("Couldn't pin the release: {e}"));
        }
    });
}

/// "Selected 12 anime · 30 episodes on disk"
pub fn selection_summary(ids: &[i64], cx: &App) -> String {
    let l = super::list(cx);
    let on_disk: usize = ids.iter().filter_map(|id| l.get(*id)).map(|a| a.available_episodes.len()).sum();
    let count = format!("{} anime selected", ids.len());
    if on_disk == 0 { count } else { format!("{count} · {} on disk", plural(on_disk, "episode")) }
}
