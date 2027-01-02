//! Downloads of covers: a few at a time, those a view waits for first. One that was scrolled past is never
//! cancelled (that would close its connection and waste what has arrived): it waits behind the others and is only
//! kept on disk, so the next time it is there at once.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex, MutexGuard};

use bytes::Bytes;
use futures::channel::oneshot::{channel, Receiver, Sender};
use futures::future::BoxFuture;

use super::covers::Files;

/// Each one is a connection of its own, and takes around 0.3 s: a screenful is there in about a second.
const AT_ONCE: usize = 12;

/// Nobody waits for the others: they leave room for those.
const IN_BACKGROUND: usize = 4;

/// The status and what came with it
pub type Answer = Result<(u16, Bytes), String>;

type Fetch = Box<dyn Fn(String) -> BoxFuture<'static, Answer> + Send + Sync>;

struct Job {
    url: String,
    asking: Vec<Sender<Answer>>,
}

impl Job {
    /// Whoever asked still waits; a cover scrolled past lets go of its receiver
    fn wanted(&self) -> bool {
        self.asking.iter().any(|a| !a.is_canceled())
    }
}

#[derive(Default)]
struct Queue {
    waiting: VecDeque<Job>,
    running: Vec<Job>,
}

impl Queue {
    fn ask(&mut self, url: &str) -> Receiver<Answer> {
        let (tell, told) = channel();
        match self.running.iter_mut().chain(&mut self.waiting).find(|j| j.url == url) {
            Some(job) => job.asking.push(tell),
            None => self.waiting.push_back(Job { url: url.into(), asking: vec![tell] }),
        }
        told
    }

    /// The next to download: the first one wanted, else the first of the rest while few are running.
    fn next(&mut self) -> Option<String> {
        if self.running.len() >= AT_ONCE {
            return None;
        }
        let at = match self.waiting.iter().position(Job::wanted) {
            Some(at) => at,
            None if self.running.len() < IN_BACKGROUND => 0,
            None => return None,
        };
        let job = self.waiting.remove(at)?;
        let url = job.url.clone();
        self.running.push(job);
        Some(url)
    }

    fn done(&mut self, url: &str) -> Vec<Sender<Answer>> {
        let at = self.running.iter().position(|j| j.url == url);
        at.map(|at| self.running.swap_remove(at).asking).unwrap_or_default()
    }

    fn only_wanted(&mut self) {
        self.waiting.retain(Job::wanted);
    }
}

pub struct Downloads {
    queue: Mutex<Queue>,
    fetch: Fetch,
    /// Without it (the folder can't be written) only what is wanted is downloaded
    files: Option<Arc<Files>>,
    runtime: tokio::runtime::Handle,
}

impl Downloads {
    pub fn new(files: Option<Arc<Files>>, runtime: tokio::runtime::Handle, fetch: Fetch) -> Arc<Self> {
        Arc::new(Self { queue: Mutex::default(), fetch, files, runtime })
    }

    fn queue(&self) -> MutexGuard<'_, Queue> {
        self.queue.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Downloads `url`, or joins the download of it that is on its way.
    pub fn ask(self: &Arc<Self>, url: &str) -> Receiver<Answer> {
        let (told, room) = {
            let mut queue = self.queue();
            let told = queue.ask(url);
            (told, queue.running.len() < AT_ONCE)
        };
        if room {
            self.runtime.spawn(self.clone().work());
        }
        told
    }

    /// One download after the other until none is left.
    async fn work(self: Arc<Self>) {
        loop {
            let next = {
                let mut queue = self.queue();
                if self.files.is_none() {
                    queue.only_wanted();
                }
                queue.next()
            };
            let Some(url) = next else { return };
            let answer = (self.fetch)(url.clone()).await;
            if let (Ok((200..=299, data)), Some(files)) = (&answer, &self.files) {
                // Before it is done, or asking again in between would download it twice
                let (files, url, data) = (files.clone(), url.clone(), data.clone());
                let kept = tokio::task::spawn_blocking(move || files.put(&url, &data)).await;
                if let Ok(Err(e)) = kept {
                    log::debug!(target: "app", "a cover could not be kept: {e}");
                }
            }
            let asking = {
                let mut queue = self.queue();
                // No network, or a server that has had enough: nobody waits for the rest
                if !matches!(answer, Ok((200..=299 | 404, _))) {
                    queue.only_wanted();
                }
                queue.done(&url)
            };
            for tell in asking {
                let _ = tell.send(answer.clone());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};
    use std::time::Duration;

    #[test]
    fn what_is_waited_for_goes_first_and_once() {
        let mut q = Queue::default();
        let passed = q.ask("a");
        let _b = q.ask("b");
        let _c = q.ask("c");
        let _again = q.ask("c");
        drop(passed);
        assert_eq!(q.next().as_deref(), Some("b"));
        assert_eq!(q.next().as_deref(), Some("c"));
        assert_eq!(q.next().as_deref(), Some("a"));
        assert_eq!(q.next(), None);
        // One that is being downloaded is joined, not started again
        let _joined = q.ask("a");
        assert!(q.waiting.is_empty());
        assert_eq!((q.done("a").len(), q.done("c").len()), (2, 2));
        // Scrolled back to: wanted again
        let passed = ["d", "e"].map(|u| q.ask(u));
        drop(passed);
        let _e = q.ask("e");
        assert_eq!(q.next().as_deref(), Some("e"));
        q.only_wanted();
        assert_eq!(q.next(), None);
    }

    #[test]
    fn covers_scrolled_past_leave_room() {
        let mut q = Queue::default();
        for i in 0..30 {
            drop(q.ask(&format!("passed-{i}")));
        }
        assert_eq!(std::iter::from_fn(|| q.next()).count(), IN_BACKGROUND);
        let _shown: Vec<_> = (0..30).map(|i| q.ask(&format!("shown-{i}"))).collect();
        let next: Vec<_> = std::iter::from_fn(|| q.next()).collect();
        assert_eq!(next.len(), AT_ONCE - IN_BACKGROUND);
        assert!(next.iter().all(|u| u.starts_with("shown")));
    }

    fn slow(running: Arc<AtomicUsize>, most: Arc<AtomicUsize>, count: Arc<AtomicUsize>, status: u16) -> Fetch {
        Box::new(move |url| {
            let (running, most, count) = (running.clone(), most.clone(), count.clone());
            Box::pin(async move {
                most.fetch_max(running.fetch_add(1, SeqCst) + 1, SeqCst);
                count.fetch_add(1, SeqCst);
                tokio::time::sleep(Duration::from_millis(5)).await;
                running.fetch_sub(1, SeqCst);
                Ok((status, url.into_bytes().into()))
            })
        })
    }

    #[test]
    fn covers_scrolled_past_still_reach_the_disk_a_few_at_a_time() {
        let dir = std::env::temp_dir().join(format!("tora-downloads-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let files = Arc::new(Files::open(dir.clone()).unwrap());
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let [running, most, count] = std::array::from_fn(|_| Arc::new(AtomicUsize::new(0)));
        let fetch = slow(running.clone(), most.clone(), count.clone(), 200);
        let downloads = Downloads::new(Some(files.clone()), runtime.handle().clone(), fetch);
        for i in 0..60 {
            drop(downloads.ask(&format!("passed-{i}")));
        }
        let shown = runtime.block_on(downloads.ask("shown")).unwrap().unwrap();
        assert_eq!(shown.1.as_ref(), b"shown");
        assert!(count.load(SeqCst) < 50, "it waited behind the others");
        for _ in 0..500 {
            if files.get("passed-59").is_some() && downloads.queue().running.is_empty() {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!((0..60).all(|i| files.get(&format!("passed-{i}")).is_some()));
        assert_eq!(count.load(SeqCst), 61);
        assert!(most.load(SeqCst) <= AT_ONCE);
        drop(runtime);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_refusal_ends_what_nobody_waits_for() {
        let dir = std::env::temp_dir().join(format!("tora-refused-{}", std::process::id()));
        let files = Arc::new(Files::open(dir.clone()).unwrap());
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let [running, most, count] = std::array::from_fn(|_| Arc::new(AtomicUsize::new(0)));
        let downloads = Downloads::new(Some(files), runtime.handle().clone(), slow(running, most, count.clone(), 429));
        for i in 0..60 {
            drop(downloads.ask(&format!("passed-{i}")));
        }
        assert_eq!(runtime.block_on(downloads.ask("shown")).unwrap().unwrap().0, 429);
        std::thread::sleep(Duration::from_millis(100));
        assert!(count.load(SeqCst) <= 2 * AT_ONCE + 1);
        assert!(downloads.queue().waiting.is_empty());
        drop(runtime);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
