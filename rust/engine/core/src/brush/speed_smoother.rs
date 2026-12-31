//! Port of Krita's `KisSpeedSmoother` (`libs/ui/tool/kis_speed_smoother.cpp`) and its
//! `KisFilteredRollingMean` (`libs/global/KisFilteredRollingMean.cpp`).
//!
//! Krita estimates pen speed from the last few samples, not from one raw event gap. Each sample adds
//! its distance; the speed is the summed distance over the summed *average* sample interval, so a
//! single jittery timestamp cannot spike it.
//!
//! Units here: positions are window points (the caller divides canvas points by the view zoom),
//! times are seconds, and the result is window points per second. Krita works in view px and ms;
//! its `speed / maxAllowedSpeedValue` with px/ms equals ours with px/s over 1000 × that max.

use std::collections::VecDeque;

/// Krita keeps 512 past samples (`MAX_SMOOTH_HISTORY`, kis_speed_smoother.cpp:17).
const MAX_SMOOTH_HISTORY: usize = 512;
/// Krita default `speedValueSmoothing` (kis_speed_smoother.cpp:104, `NUM_SMOOTHING_SAMPLES`, :19).
const NUM_SMOOTHING_SAMPLES: usize = 3;
/// Minimum summed distance before a speed is accepted (`MIN_TRACKING_DISTANCE`, kis_speed_smoother.cpp:20).
const MIN_TRACKING_DISTANCE: f64 = 5.0;
/// Interval estimator: window of 200 samples, keeping 80% after trimming (kis_speed_smoother.cpp:29).
const TIME_DIFF_WINDOW: usize = 200;
const TIME_DIFF_PORTION: f64 = 0.8;

/// Trimmed rolling mean (`KisFilteredRollingMean`): drops the lowest and highest values, then averages the rest.
#[derive(Debug, Clone)]
struct FilteredRollingMean {
    values: VecDeque<f64>,
    capacity: usize,
    rolling_sum: f64,
    portion: f64,
}

impl FilteredRollingMean {
    fn new(capacity: usize, portion: f64) -> Self {
        Self { values: VecDeque::with_capacity(capacity), capacity, rolling_sum: 0.0, portion }
    }

    fn add(&mut self, value: f64) {
        if self.values.len() == self.capacity {
            if let Some(oldest) = self.values.pop_front() {
                self.rolling_sum -= oldest;
            }
        }
        self.values.push_back(value);
        self.rolling_sum += value;
    }

    /// Krita: keep `round(portion * n)` values (at least 1), cutting `round(cut/2)` from the low end and the rest from the high end.
    fn filtered_mean(&self) -> f64 {
        let count = self.values.len();
        if count == 0 {
            return 0.0;
        }
        let useful = ((self.portion * count as f64).round() as usize).max(1);
        let cut_total = count - useful;
        if cut_total == 0 {
            return self.rolling_sum / count as f64;
        }
        let cut_min = (0.5 * cut_total as f64).round() as usize;
        let cut_max = cut_total - cut_min;
        let mut sorted: Vec<f64> = self.values.iter().copied().collect();
        sorted.sort_by(|a, b| a.total_cmp(b));
        let kept: f64 = sorted[cut_min..count - cut_max].iter().sum();
        kept / useful as f64
    }
}

/// Speed estimator for one pen. Feed it every raw event with `next_speed`.
#[derive(Debug, Clone)]
pub struct KritaSpeedSmoother {
    /// Distance of each recent segment, newest last (Krita also stores a time per sample, but never reads it).
    distances: VecDeque<f64>,
    /// Kept across strokes, as in Krita (`clear()` does not reset it).
    time_diffs: FilteredRollingMean,
    last_point: Option<(f64, f64)>,
    last_time: f64,
    last_speed: f64,
}

impl Default for KritaSpeedSmoother {
    fn default() -> Self {
        Self::new()
    }
}

impl KritaSpeedSmoother {
    pub fn new() -> Self {
        Self {
            distances: VecDeque::with_capacity(MAX_SMOOTH_HISTORY),
            time_diffs: FilteredRollingMean::new(TIME_DIFF_WINDOW, TIME_DIFF_PORTION),
            last_point: None,
            last_time: 0.0,
            last_speed: 0.0,
        }
    }

    /// Starts a new stroke: the next point becomes the anchor and reports speed 0.
    pub fn clear(&mut self) {
        self.distances.clear();
        self.distances.push_back(0.0);
        self.last_point = None;
        self.last_speed = 0.0;
    }

    /// Speed in window points per second at `point` (window points) and `time` (seconds).
    /// A repeated position returns the previous speed and does not count as a sample.
    pub fn next_speed(&mut self, point: (f64, f64), time: f64) -> f64 {
        let Some(last_point) = self.last_point else {
            self.last_point = Some(point);
            self.last_time = time;
            self.last_speed = 0.0;
            return 0.0;
        };
        let distance = (point.0 - last_point.0).hypot(point.1 - last_point.1);
        if distance == 0.0 {
            return self.last_speed;
        }
        self.time_diffs.add(time - self.last_time);
        let average_interval = self.time_diffs.filtered_mean();
        self.last_point = Some(point);
        self.last_time = time;
        self.push_distance(distance);
        let (total_distance, total_time) = self.trailing_totals(average_interval);
        if total_time > 0.0 && total_distance > MIN_TRACKING_DISTANCE {
            self.last_speed = total_distance / total_time;
        }
        self.last_speed
    }

    fn push_distance(&mut self, distance: f64) {
        if self.distances.len() == MAX_SMOOTH_HISTORY {
            self.distances.pop_front();
        }
        self.distances.push_back(distance);
    }

    /// Walks back from the newest sample until more than `NUM_SMOOTHING_SAMPLES` samples and
    /// enough distance are summed. Each sample counts as the average interval, not its own time.
    fn trailing_totals(&self, average_interval: f64) -> (f64, f64) {
        let mut total_distance = 0.0;
        let mut total_time = 0.0;
        for (searched, distance) in self.distances.iter().rev().enumerate() {
            total_distance += distance;
            total_time += average_interval;
            if searched + 1 > NUM_SMOOTHING_SAMPLES && total_distance > MIN_TRACKING_DISTANCE {
                break;
            }
        }
        (total_distance, total_time)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Feeds points on a straight line at `px_per_sec`, sampled every `interval` seconds.
    fn feed_line(smoother: &mut KritaSpeedSmoother, px_per_sec: f64, interval: f64, count: usize) -> f64 {
        smoother.clear();
        let mut last = 0.0;
        for index in 0..count {
            let time = index as f64 * interval;
            last = smoother.next_speed((time * px_per_sec, 0.0), time);
        }
        last
    }

    #[test]
    fn first_point_reports_zero() {
        let mut smoother = KritaSpeedSmoother::new();
        smoother.clear();
        assert_eq!(smoother.next_speed((10.0, 10.0), 1.0), 0.0);
    }

    #[test]
    fn steady_line_reports_its_true_speed() {
        let mut smoother = KritaSpeedSmoother::new();
        // 1000 window pt/s sampled every 10 ms.
        let speed = feed_line(&mut smoother, 1000.0, 0.01, 30);
        assert!((speed - 1000.0).abs() < 1e-6, "speed {speed}");
    }

    #[test]
    fn repeated_position_keeps_previous_speed() {
        let mut smoother = KritaSpeedSmoother::new();
        let before = feed_line(&mut smoother, 500.0, 0.01, 20);
        let repeated = smoother.next_speed((19.0 * 5.0, 0.0), 0.5);
        assert_eq!(repeated, before);
    }

    #[test]
    fn zero_or_negative_time_gaps_do_not_produce_infinity() {
        let mut smoother = KritaSpeedSmoother::new();
        smoother.clear();
        smoother.next_speed((0.0, 0.0), 1.0);
        // Same timestamp twice: average interval is 0, so the speed must stay finite.
        let speed = smoother.next_speed((50.0, 0.0), 1.0);
        assert!(speed.is_finite());
        assert_eq!(speed, 0.0);
    }

    #[test]
    fn tiny_moves_below_tracking_distance_are_ignored() {
        let mut smoother = KritaSpeedSmoother::new();
        smoother.clear();
        smoother.next_speed((0.0, 0.0), 0.0);
        let speed = smoother.next_speed((1.0, 0.0), 0.01);
        assert_eq!(speed, 0.0, "1 pt total is below MIN_TRACKING_DISTANCE");
    }

    #[test]
    fn one_late_event_does_not_spike_speed() {
        let mut smoother = KritaSpeedSmoother::new();
        smoother.clear();
        let mut x = 0.0;
        let mut time = 0.0;
        for _ in 0..20 {
            x += 5.0;
            time += 0.01;
            smoother.next_speed((x, 0.0), time);
        }
        // One sample arrives 200 ms late. Raw distance/gap would read 25 pt / 0.2 s = 125 pt/s.
        time += 0.2;
        x += 5.0;
        let spiked = smoother.next_speed((x, 0.0), time);
        assert!(spiked < 600.0, "late sample inflated speed to {spiked}");
        assert!(spiked > 0.0);
    }

    #[test]
    fn negative_inputs_are_accepted_as_positions() {
        let mut smoother = KritaSpeedSmoother::new();
        smoother.clear();
        smoother.next_speed((-100.0, -100.0), 0.0);
        let speed = smoother.next_speed((-100.0, -50.0), 0.01);
        assert!(speed.is_finite() && speed > 0.0);
    }

    #[test]
    fn trimmed_mean_drops_extremes() {
        let mut mean = FilteredRollingMean::new(10, 0.8);
        for value in [0.01, 0.01, 0.01, 0.01, 0.01, 0.01, 0.01, 0.01, 5.0, 0.0] {
            mean.add(value);
        }
        // 10 values, keep round(8) = 8, cut 2: one lowest (0.0), one highest (5.0).
        assert!((mean.filtered_mean() - 0.01).abs() < 1e-12);
    }

    #[test]
    fn trimmed_mean_empty_and_single_value() {
        let mut mean = FilteredRollingMean::new(5, 0.8);
        assert_eq!(mean.filtered_mean(), 0.0);
        mean.add(0.25);
        assert_eq!(mean.filtered_mean(), 0.25);
    }

    #[test]
    fn rolling_window_forgets_old_intervals() {
        let mut mean = FilteredRollingMean::new(3, 1.0);
        for value in [1.0, 1.0, 1.0, 2.0, 2.0, 2.0] {
            mean.add(value);
        }
        assert!((mean.filtered_mean() - 2.0).abs() < 1e-12);
    }
}
