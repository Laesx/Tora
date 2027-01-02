//! Frame probe (`TORA_FRAME_PROBE=1`): CPU time of each frame the window draws, from the
//! start of the root view's render to the paint of the last element (a `canvas` placed last), so render
//! + layout + prepaint + paint, without the GPU's present.
//!
//! By hand: every 2 s with frames it prints count, p50, p95, max and how many times the grid / drawer
//! views rendered, so a hover sweep or a scroll reads as one line. In a tour, each phase prints one line.

//!
//! The performance window ([`watch`]) reads the same frames.

use std::cell::RefCell;
use std::time::{Duration, Instant};

use gpui::{canvas, AnyElement, IntoElement, Styled};

#[derive(Default)]
struct Probe {
    enabled: bool,
    /// A tour reports per phase instead of every 2 s.
    tour: bool,
    frame_start: Option<Instant>,
    samples: Vec<Duration>,
    window_start: Option<Instant>,
    grid_renders: u32,
    drawer_renders: u32,
    saga_renders: u32,
    /// Time between two frames in a row (a longer gap is a pause, not a frame)
    intervals: Vec<Duration>,
    last_end: Option<Instant>,
    /// The performance window is open: its frames since it last asked
    watched: Option<Vec<Duration>>,
}

impl Probe {
    fn measures(&self) -> bool {
        self.enabled || self.watched.is_some()
    }
}

thread_local! {
    static PROBE: RefCell<Probe> = RefCell::new(Probe {
        enabled: std::env::var("TORA_FRAME_PROBE").is_ok_and(|v| v == "1"),
        ..Default::default()
    });
}

pub fn enabled() -> bool {
    PROBE.with(|p| p.borrow().enabled)
}

/// Whether frames are measured at all.
pub fn measures() -> bool {
    PROBE.with(|p| p.borrow().measures())
}

/// Starts or stops collecting for the performance window.
pub fn watch(on: bool) {
    PROBE.with(|p| p.borrow_mut().watched = on.then(Vec::new));
}

/// The time between each two frames in a row since the last call.
pub fn take_gaps() -> Vec<Duration> {
    PROBE.with(|p| p.borrow_mut().watched.as_mut().map(std::mem::take).unwrap_or_default())
}

/// For `tour.rs` (phase 4)
#[allow(dead_code)]
pub fn start_tour() {
    PROBE.with(|p| {
        let mut p = p.borrow_mut();
        p.enabled = true;
        p.tour = true;
    });
}

pub fn frame_start() {
    PROBE.with(|p| {
        let mut p = p.borrow_mut();
        if p.measures() {
            p.frame_start = Some(Instant::now());
        }
    });
}

pub fn grid_rendered() {
    PROBE.with(|p| p.borrow_mut().grid_renders += 1);
}

pub fn drawer_rendered() {
    PROBE.with(|p| p.borrow_mut().drawer_renders += 1);
}

/// For the saga (phase 4)
#[allow(dead_code)]
pub fn saga_rendered() {
    PROBE.with(|p| p.borrow_mut().saga_renders += 1);
}

/// Prints the frames since the last report under `label` and starts over.
pub fn report(label: &str) {
    PROBE.with(|p| {
        let mut p = p.borrow_mut();
        let mut s = std::mem::take(&mut p.samples);
        let mut gaps = std::mem::take(&mut p.intervals);
        let (grid, drawer, saga) = (p.grid_renders, p.drawer_renders, p.saga_renders);
        p.saga_renders = 0;
        p.grid_renders = 0;
        p.drawer_renders = 0;
        p.window_start = None;
        if s.is_empty() {
            eprintln!("[probe] {label:<10} no frames");
            return;
        }
        s.sort();
        gaps.sort();
        let of = |s: &[Duration], q: f64| s[((s.len() as f64 - 1.0) * q).round() as usize].as_secs_f64() * 1e3;
        let at = |q: f64| of(&s, q);
        let over = s.iter().filter(|d| d.as_secs_f64() > 1. / 120.).count();
        eprintln!(
            "[probe] {label:<10} {:>4} frames  p50 {:>5.2} ms  p95 {:>5.2} ms  max {:>6.2} ms  over 8.3 ms: {over}  (renders: grid {grid}, drawer {drawer}, saga {saga})",
            s.len(),
            at(0.5),
            at(0.95),
            s.last().unwrap().as_secs_f64() * 1e3,
        );
        if gaps.len() > 10 {
            let median = of(&gaps, 0.5);
            let late = gaps.iter().filter(|d| d.as_secs_f64() * 1e3 > median * 1.5).count();
            eprintln!(
                "[probe] {:<10} frame to frame: p50 {median:>5.2} ms  p95 {:>5.2} ms  max {:>6.2} ms  late {late} of {}",
                "",
                of(&gaps, 0.95),
                of(&gaps, 1.),
                gaps.len(),
            );
        }
    });
}

fn frame_end() {
    let due = PROBE.with(|p| {
        let mut p = p.borrow_mut();
        let Some(start) = p.frame_start.take() else { return false };
        let now = Instant::now();
        let gap = p.last_end.replace(now).map(|last| now - last).filter(|gap| *gap < Duration::from_millis(100));
        if let Some(watched) = &mut p.watched {
            watched.extend(gap);
        }
        if !p.enabled {
            return false;
        }
        p.samples.push(now - start);
        p.intervals.extend(gap);
        let window_start = *p.window_start.get_or_insert(now);
        !p.tour && now - window_start >= Duration::from_secs(2)
    });
    if due {
        report("2 s");
    }
}

/// The last child of the root: its paint closes the frame's measurement.
pub fn frame_end_marker() -> AnyElement {
    canvas(|_, _, _| (), |_, _, _, _| frame_end()).absolute().size_0().into_any_element()
}
