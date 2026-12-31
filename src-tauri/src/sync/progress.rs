//! What the running pull is doing, sent as `tracker-sync-progress`. It ends with the pull's
//! `tracker-list-synced` / `tracker-sync-failed`: there is no final progress event.

use super::SyncEmitter;
use serde::Serialize;
use serde_json::Value;
use std::sync::Mutex;

/// Payload: [`SyncProgress`].
pub const EVENT_SYNC_PROGRESS: &str = "tracker-sync-progress";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SyncStep {
    /// Waiting for queued work, then checking whose token it is
    Connecting,
    /// Queued changes and deletions (skipped when there are none)
    Sending,
    Fetching,
    Merging,
    /// Metadata of new entries (skipped when the list carries it, or nothing is new)
    Details,
}

#[derive(Debug, Clone, Serialize)]
pub struct SyncProgress {
    pub reason: String,
    pub step: SyncStep,
    pub started_at_ms: i64,
    /// Changes sent, list entries received or details fetched so far
    pub done: usize,
    /// Of how many, when known
    pub total: Option<usize>,
    /// The tracker asked to wait (rate limit): unix ms the next try goes out
    pub waiting_until_ms: Option<i64>,
}

pub(super) struct PullProgress {
    emit: SyncEmitter,
    running: Mutex<Option<SyncProgress>>,
}

impl PullProgress {
    pub(super) fn new(emit: SyncEmitter) -> Self {
        Self {
            emit,
            running: Mutex::new(None),
        }
    }

    pub(super) fn running(&self) -> Option<SyncProgress> {
        self.running.lock().ok().and_then(|p| p.clone())
    }

    pub(super) fn start(&self, reason: &str) {
        if let Ok(mut running) = self.running.lock() {
            *running = Some(SyncProgress {
                reason: reason.to_string(),
                step: SyncStep::Connecting,
                started_at_ms: chrono::Utc::now().timestamp_millis(),
                done: 0,
                total: None,
                waiting_until_ms: None,
            });
        }
        self.change(|_| true);
    }

    pub(super) fn end(&self) {
        if let Ok(mut running) = self.running.lock() {
            *running = None;
        }
    }

    pub(super) fn step(&self, step: SyncStep, total: Option<usize>) {
        self.change(|p| {
            p.step = step;
            p.done = 0;
            p.total = total;
            true
        });
    }

    /// `done` items of `step` so far.
    pub(super) fn count(&self, step: SyncStep, done: usize) {
        self.change(|p| {
            let current = p.step == step;
            if current {
                p.done = done;
            }
            current
        });
    }

    /// One more queued change was sent (or failed). Does nothing for a flush outside a pull.
    pub(super) fn sent_one(&self) {
        self.change(|p| {
            let sending = p.step == SyncStep::Sending;
            p.done += sending as usize;
            sending
        });
    }

    pub(super) fn waiting(&self, until_ms: Option<i64>) {
        self.change(|p| {
            p.waiting_until_ms = until_ms;
            true
        });
    }

    /// Applies a change and sends it when it returns true. Does nothing while no pull runs.
    fn change(&self, apply: impl FnOnce(&mut SyncProgress) -> bool) {
        let Ok(mut running) = self.running.lock() else { return };
        let Some(progress) = running.as_mut() else { return };
        if apply(progress) {
            (self.emit)(EVENT_SYNC_PROGRESS, serde_json::to_value(&*progress).unwrap_or(Value::Null));
        }
    }
}
