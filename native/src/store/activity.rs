//! Library scans and tracker pulls while they run: which of them the activity cards show, and when
//! (port of `src/app/activityStore.ts`).

use std::time::Duration;

use gpui::{App, Context, Task};
use tora_core::library::progress::{ScanKind, ScanProgress};
use tora_core::sync::{SyncProgress, SyncStep};

use super::activity_entity;

/// Work shorter than this never shows (a quick startup scan or sync); a rescan shows at once
const REVEAL_AFTER: Duration = Duration::from_millis(1500);
/// How long finished work shows its result
const LINGER: Duration = Duration::from_millis(4000);

/// One running or just ended piece of work.
pub struct Card<P> {
    pub progress: P,
    /// On screen, unless `hidden`
    revealed: bool,
    /// The user closed it; its result still arrives as a toast
    hidden: bool,
    /// Failed: stays until dismissed
    pub error: Option<String>,
}

impl<P> Card<P> {
    pub fn visible(&self) -> bool {
        self.revealed && !self.hidden
    }
}

pub struct SyncDone {
    /// "3 added · 1 removed"
    pub text: String,
    pub elapsed_ms: i64,
}

pub struct SyncCard {
    pub card: Card<SyncProgress>,
    /// Size of the tracker's list, once it was downloaded
    pub entries: Option<usize>,
    pub done: Option<SyncDone>,
}

/// How an activity ended for the user. `Held`: its card shows the result itself. `Shown`: they saw it
/// running, so a toast tells the result.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum End {
    Unseen,
    Shown,
    Held,
}

#[derive(Default)]
pub struct Activity {
    pub scan: Option<Card<ScanProgress>>,
    pub sync: Option<SyncCard>,
    /// The scan's drives are shown. While open, a finished scan stays
    pub details: bool,
    scan_next: Option<Next>,
    sync_next: Option<Next>,
    timers: [Option<Task<()>>; 2],
}

/// What happens by itself after a while, unless something else happens before.
#[derive(Clone, Copy)]
struct Next {
    wait: Duration,
    then: fn(&mut Activity),
}

fn after(wait: Duration, then: fn(&mut Activity)) -> Option<Next> {
    Some(Next { wait, then })
}

/// Changes the activity, then starts the timers the change asked for.
fn change<R>(cx: &mut App, f: impl FnOnce(&mut Activity) -> R) -> R {
    activity_entity(cx).update(cx, |this, cx| {
        let result = f(this);
        this.arm(cx);
        cx.notify();
        result
    })
}

fn entries_of(progress: &SyncProgress) -> Option<usize> {
    progress.total.filter(|_| progress.step == SyncStep::Merging)
}

impl Activity {
    /// A scan of the whole library is running (the watcher's own small ones don't count).
    pub fn scanning(&self) -> bool {
        self.scan.as_ref().is_some_and(|s| s.progress.result.is_none() && s.progress.kind != tora_core::library::progress::ScanKind::Folders)
    }

    /// Starts what is due later. A new timer replaces the work's last one.
    fn arm(&mut self, cx: &mut Context<Self>) {
        for (i, next) in [self.scan_next.take(), self.sync_next.take()].into_iter().enumerate() {
            let Some(Next { wait, then }) = next else { continue };
            self.timers[i] = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(wait).await;
                let _ = this.update(cx, |this, cx| {
                    then(this);
                    cx.notify();
                });
            }));
        }
    }

    fn stop_scan_timer(&mut self) {
        (self.scan_next, self.timers[0]) = (None, None);
    }

    fn stop_sync_timer(&mut self) {
        (self.sync_next, self.timers[1]) = (None, None);
    }

    fn on_scan(&mut self, progress: ScanProgress) -> Option<End> {
        // The watcher's rescans run now and then on their own: only the library settings show them
        let quiet = progress.kind == ScanKind::Folders;
        let same = self.scan.as_ref().is_some_and(|s| s.progress.id == progress.id);
        let visible = self.scan.as_ref().is_some_and(Card::visible);
        if let Some(result) = &progress.result {
            self.stop_scan_timer();
            let shown = same && self.scan.as_ref().is_some_and(|s| s.revealed);
            if same && visible {
                let error = result.error.clone();
                if error.is_none() && !self.details {
                    self.scan_next = after(LINGER, Self::close_scan);
                }
                if let Some(scan) = &mut self.scan {
                    (scan.progress, scan.error) = (progress, error);
                }
                return Some(End::Held);
            }
            // Another scan's last event never closes what is on screen
            if same || self.scan.is_none() {
                self.scan = None;
            }
            return Some(if shown { End::Shown } else { End::Unseen });
        }
        if let Some(scan) = self.scan.as_mut().filter(|_| same) {
            scan.progress = progress;
            return None;
        }
        // A finished scan still on screen gives way to the next one, but not to a quiet rescan
        if quiet && visible {
            return None;
        }
        let revealed = progress.kind == ScanKind::Full;
        self.stop_scan_timer();
        self.scan_next = if revealed || quiet { None } else { after(REVEAL_AFTER, Self::reveal) };
        self.scan = Some(Card { progress, revealed, hidden: false, error: None });
        None
    }

    fn reveal(&mut self) {
        if let Some(scan) = &mut self.scan {
            scan.revealed = true;
        }
    }

    fn on_sync(&mut self, progress: SyncProgress) {
        let running = self.sync.as_mut().filter(|s| {
            s.done.is_none() && s.card.error.is_none() && s.card.progress.started_at_ms == progress.started_at_ms
        });
        if let Some(sync) = running {
            sync.entries = entries_of(&progress).or(sync.entries);
            sync.card.progress = progress;
            return;
        }
        let entries = entries_of(&progress);
        let card = Card { progress, revealed: false, hidden: false, error: None };
        self.sync = Some(SyncCard { card, entries, done: None });
        let reveal = |this: &mut Self| {
            if let Some(sync) = &mut this.sync {
                sync.card.revealed = true;
            }
        };
        self.sync_next = after(REVEAL_AFTER, reveal);
    }

    /// `Ok(None)`: it ended, but a toast tells how.
    fn on_sync_end(&mut self, end: Result<Option<String>, String>, now_ms: i64) -> End {
        self.stop_sync_timer();
        let Some(sync) = &mut self.sync else { return End::Unseen };
        if sync.card.visible() && end != Ok(None) {
            match end {
                Ok(text) => {
                    let elapsed_ms = now_ms - sync.card.progress.started_at_ms;
                    sync.done = text.map(|text| SyncDone { text, elapsed_ms });
                    self.sync_next = after(LINGER, Self::close_sync);
                }
                Err(e) => sync.card.error = Some(e),
            }
            return End::Held;
        }
        let shown = sync.card.revealed;
        self.sync = None;
        if shown { End::Shown } else { End::Unseen }
    }

    /// Hides running work (it goes on), or dismisses work that ended.
    pub fn close_scan(&mut self) {
        self.details = false;
        if self.scan.as_ref().is_some_and(|s| s.progress.result.is_some()) {
            self.scan = None;
        } else if let Some(scan) = &mut self.scan {
            scan.hidden = true;
        }
    }

    pub fn close_sync(&mut self) {
        if self.sync.as_ref().is_some_and(|s| s.done.is_some() || s.card.error.is_some()) {
            self.sync = None;
        } else if let Some(sync) = &mut self.sync {
            sync.card.hidden = true;
        }
    }

    pub fn toggle_details(&mut self) {
        let finished = self.scan.as_ref().is_some_and(|s| s.progress.result.is_some() && s.error.is_none());
        if finished {
            // They are all that keeps a finished scan open
            if self.details {
                return self.close_scan();
            }
            self.stop_scan_timer();
        }
        self.details = !self.details;
    }
}

pub fn scan_progress(progress: ScanProgress, cx: &mut App) -> Option<End> {
    change(cx, |a| a.on_scan(progress))
}

pub fn sync_progress(progress: SyncProgress, cx: &mut App) {
    change(cx, |a| a.on_sync(progress));
}

pub fn sync_end(end: Result<Option<String>, String>, cx: &mut App) -> End {
    let now = chrono::Utc::now().timestamp_millis();
    change(cx, |a| a.on_sync_end(end, now))
}

/// Shows the running scan now (a rescan asked for while the startup scan runs waits for it).
pub fn reveal_scan(cx: &mut App) {
    change(cx, Activity::reveal);
}

#[cfg(test)]
mod tests {
    use super::*;
    use tora_core::library::progress::{ScanResult, ScanStep};

    fn scan(id: u64, kind: ScanKind) -> ScanProgress {
        ScanProgress { id, kind, step: ScanStep::Reading, started_at_ms: 0, done: 0, total: None, folders: vec![], result: None }
    }

    fn ended(id: u64, kind: ScanKind, error: Option<&str>) -> ScanProgress {
        let error = error.map(String::from);
        let result = ScanResult { files: 1, new_files: 0, removed_files: 0, elapsed_ms: 1, error };
        ScanProgress { result: Some(result), ..scan(id, kind) }
    }

    fn pull() -> SyncProgress {
        SyncProgress {
            reason: "manual".into(),
            step: SyncStep::Connecting,
            started_at_ms: 5,
            done: 0,
            total: None,
            waiting_until_ms: None,
        }
    }

    fn visible(a: &Activity) -> bool {
        a.scan.as_ref().is_some_and(Card::visible)
    }

    /// Lets time pass until what is due happened.
    fn wait(a: &mut Activity) {
        for next in [a.scan_next.take(), a.sync_next.take()].into_iter().flatten() {
            (next.then)(a);
        }
    }

    #[test]
    fn a_rescan_shows_at_once_and_lingers() {
        let mut a = Activity::default();
        a.on_scan(scan(1, ScanKind::Full));
        assert!(visible(&a));
        assert_eq!(a.on_scan(ended(1, ScanKind::Full, None)), Some(End::Held));
        assert!(visible(&a));
        wait(&mut a);
        assert!(a.scan.is_none());
    }

    #[test]
    fn a_short_startup_scan_is_never_seen() {
        let mut a = Activity::default();
        a.on_scan(scan(1, ScanKind::Quick));
        assert!(!visible(&a));
        assert_eq!(a.on_scan(ended(1, ScanKind::Quick, None)), Some(End::Unseen));
        a.on_scan(scan(2, ScanKind::Quick));
        wait(&mut a);
        assert!(visible(&a));
    }

    #[test]
    fn a_closed_card_leaves_the_result_to_a_toast() {
        let mut a = Activity::default();
        a.on_scan(scan(1, ScanKind::Full));
        a.close_scan();
        assert!(!visible(&a));
        assert_eq!(a.on_scan(ended(1, ScanKind::Full, None)), Some(End::Shown));
    }

    #[test]
    fn failures_and_open_details_stay() {
        let mut a = Activity::default();
        a.on_scan(scan(1, ScanKind::Full));
        a.on_scan(ended(1, ScanKind::Full, Some("disk")));
        wait(&mut a);
        assert!(visible(&a));

        a.on_scan(scan(2, ScanKind::Full));
        a.toggle_details();
        a.on_scan(ended(2, ScanKind::Full, None));
        wait(&mut a);
        assert!(visible(&a));
        a.toggle_details();
        assert!(!visible(&a));
    }

    #[test]
    fn the_watchers_rescans_stay_out_of_the_way() {
        let mut a = Activity::default();
        a.on_scan(scan(1, ScanKind::Folders));
        wait(&mut a);
        assert!(!visible(&a));
    }

    #[test]
    fn a_pull_that_failed_unseen_is_told_by_a_toast() {
        let mut a = Activity::default();
        a.on_sync(pull());
        assert_eq!(a.on_sync_end(Err("offline".into()), 9), End::Unseen);
        a.on_sync(pull());
        wait(&mut a);
        assert_eq!(a.on_sync_end(Ok(Some("1 added".into())), 9), End::Held);
    }
}
