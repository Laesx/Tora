//! Memory and frames over time, for the performance window.

use std::collections::VecDeque;

/// What was measured at one moment: `at` in seconds since the first.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Sample {
    pub at: f32,
    pub memory: Option<u64>,
    /// Milliseconds from each frame to the next, since the last sample. Empty while nothing moves.
    pub gaps: Vec<f32>,
}

impl Sample {
    /// Frames a second. A frame or two (a click, a hover) have no rate.
    pub fn fps(&self) -> Option<f32> {
        (self.gaps.len() >= 3).then(|| rate(&self.gaps))
    }
}

fn rate(gaps: &[f32]) -> f32 {
    gaps.len() as f32 * 1000. / gaps.iter().sum::<f32>().max(0.001)
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Memory {
    pub now: u64,
    pub average: u64,
    pub min: u64,
    pub max: u64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Frames {
    /// `None`: nothing moves
    pub now: Option<f32>,
    pub average: f32,
    /// What the slowest hundredth of the frames ran at, at best
    pub low: f32,
    /// The longest wait for a frame, in milliseconds
    pub longest: f32,
}

#[derive(Default)]
pub struct Log {
    samples: VecDeque<Sample>,
}

impl Log {
    /// Adds a sample and drops those more than `keep` seconds older.
    pub fn push(&mut self, sample: Sample, keep: f32) {
        let from = sample.at - keep;
        self.samples.push_back(sample);
        while self.samples.front().is_some_and(|s| s.at < from) {
            self.samples.pop_front();
        }
    }

    /// Starts over; the clock goes on.
    pub fn clear(&mut self) {
        self.samples.clear();
    }

    /// The samples of the last `seconds`.
    pub fn last(&self, seconds: f32) -> impl Iterator<Item = &Sample> + Clone {
        let from = self.end() - seconds;
        self.samples.iter().filter(move |s| s.at >= from)
    }

    /// When the newest was taken.
    pub fn end(&self) -> f32 {
        self.samples.back().map_or(0., |s| s.at)
    }

    pub fn memory(&self, seconds: f32) -> Option<Memory> {
        let all: Vec<u64> = self.last(seconds).filter_map(|s| s.memory).collect();
        Some(Memory {
            now: *all.last()?,
            average: all.iter().sum::<u64>() / all.len() as u64,
            min: *all.iter().min()?,
            max: *all.iter().max()?,
        })
    }

    pub fn frames(&self, seconds: f32) -> Option<Frames> {
        let moving = self.last(seconds).filter(|s| s.fps().is_some());
        let mut gaps: Vec<f32> = moving.flat_map(|s| s.gaps.iter().copied()).collect();
        if gaps.is_empty() {
            return None;
        }
        let average = rate(&gaps);
        gaps.sort_by(f32::total_cmp);
        let slow = gaps[((gaps.len() - 1) as f32 * 0.99) as usize];
        Some(Frames {
            now: self.samples.back().and_then(Sample::fps),
            average,
            low: 1000. / slow.max(0.001),
            longest: gaps[gaps.len() - 1],
        })
    }
}

/// A round value the axis ends at: `max` and some room over it.
pub fn axis_end(max: f32) -> f32 {
    if max <= 0. {
        return 1.;
    }
    let wanted = max * 1.08;
    let unit = 10f32.powf(wanted.log10().floor());
    [1., 1.5, 2., 3., 4., 5., 6., 8., 10.].into_iter().map(|n| n * unit).find(|n| *n >= wanted).unwrap_or(wanted)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(at: f32, memory: u64, gaps: &[f32]) -> Sample {
        Sample { at, memory: Some(memory), gaps: gaps.to_vec() }
    }

    #[test]
    fn only_the_last_seconds_count() {
        let mut log = Log::default();
        for (at, memory) in [(0., 900), (1., 100), (2., 300), (3., 200)] {
            log.push(sample(at, memory, &[]), 2.5);
        }
        assert_eq!(log.last(60.).count(), 3);
        assert_eq!(log.memory(60.), Some(Memory { now: 200, average: 200, min: 100, max: 300 }));
        assert_eq!(log.memory(1.), Some(Memory { now: 200, average: 250, min: 200, max: 300 }));
        assert_eq!(Log::default().memory(9.), None);
    }

    #[test]
    fn standing_still_is_no_slow_frame() {
        let mut log = Log::default();
        log.push(sample(0., 1, &[10.; 50]), 60.);
        assert_eq!(log.frames(60.).unwrap().now, Some(100.));
        log.push(sample(1., 1, &[90.]), 60.);
        let frames = log.frames(60.).unwrap();
        assert_eq!((frames.now, frames.average, frames.longest), (None, 100., 10.));
        let mut gaps = [10.; 50];
        gaps[20] = 50.;
        log.push(sample(2., 1, &gaps), 60.);
        let frames = log.frames(60.).unwrap();
        assert_eq!(frames.longest, 50.);
        assert!(frames.average < 100. && frames.low <= 100.);
    }

    #[test]
    fn the_axis_ends_at_a_round_value_over_the_highest() {
        assert_eq!([0., 60., 144., 131., 380., 99.].map(axis_end), [1., 80., 200., 150., 500., 150.]);
    }
}
