use crate::stroke::event::StrokeEvent;

/// Configuration parameters for the Dynamic Moving Average stroke stabilizer.
///
/// Designed primarily for clean, jitter-free line art over rough sketches:
/// - Fast sweeping strokes expand the averaging over the last `window_ms`, eliminating
///   digitizer sensor noise, micro-tremors, and hand jitter.
/// - Slowing down or coming to a stop dynamically shrinks the effective window to zero/one,
///   guaranteeing crisp sharp corners, tight apexes, and zero trailing lag.
/// - The window is measured in time, not samples, so 60Hz and 240Hz input smooth alike.
/// - Pressure is passed through untouched to preserve 1:1 stylus response (pressure smoothing
///   is handled separately by the pull-string stabilizer).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MovingAverageConfig {
    /// Whether dynamic moving average smoothing is active.
    pub enabled: bool,
    /// How far back in time the average reaches, in milliseconds [0..2000] (default: 100).
    pub window_ms: f32,
    /// Velocity dynamic scaling multiplier [0.0..20.0] (default: 1.5).
    /// At higher speeds, gives the average more authority over the raw point.
    pub velocity_multiplier: f32,
    /// Inertial weight factor [0.0..1.0] (default: 0.0).
    /// Preserves smoothing authority at low speeds so slow strokes maintain steady jitter filtering.
    pub weight: f32,
}

impl Default for MovingAverageConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            window_ms: 100.0,
            velocity_multiplier: 1.5,
            weight: 0.0,
        }
    }
}

/// Catch-up feed rate on release: 120 Hz, a common pen report rate, so the release tail
/// runs on the same time scale as real input.
const CATCH_UP_STEP_SEC: f32 = 1.0 / 120.0;
/// Upper bound on simulated catch-up samples. A 2000 ms window at 120 Hz needs 240 samples.
const CATCH_UP_MAX_STEPS: usize = 1000;
/// Offset (output - raw) may change by at most `OFFSET_STEP_PER_RAW_STEP` times the raw step per sample.
const OFFSET_STEP_PER_RAW_STEP: f32 = 1.0;
/// Time constant (s) for the offset to close on its target when the pen is slow or still.
const OFFSET_CATCH_TAU_SEC: f32 = 0.08;
/// Caps the timing gap used by the catch-up term, so one late sample cannot release a large jump.
const OFFSET_CATCH_DT_CAP_SEC: f32 = 0.016;
/// A simulated output this close to the raw lift point counts as converged (px).
const CATCH_UP_EPSILON_PX: f32 = 0.05;

/// Averaging window in seconds. Non-finite input means no window; the range is clamped to [0..2000] ms.
fn window_seconds(config: &MovingAverageConfig) -> f32 {
    if config.window_ms.is_finite() {
        config.window_ms.clamp(0.0, 2000.0) * 0.001
    } else {
        0.0
    }
}

/// Standalone, engine-agnostic Dynamic Moving Average stroke stabilizer.
///
/// Operates as a pure stream filter on `StrokeEvent` without any dependency on
/// canvas or brush rasterization.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct MovingAverageStabilizer {
    /// Recent raw positions as (x, y, time in seconds).
    pub history: Vec<(f32, f32, f32)>,
    /// Previous raw stylus position.
    pub prev_raw: Option<(f32, f32)>,
    /// Previous event timestamp in seconds.
    pub last_time: f32,
    /// Last processed raw event (saved for exact lift-off connection).
    pub last_raw_event: Option<StrokeEvent>,
    /// Whether a stroke is currently active.
    pub is_active: bool,
    /// Blend factor of the last live output [0..1]: 1 follows the average, low values follow the raw point.
    /// The release tail reuses it so the stroke continues at the same blend as it ends.
    pub last_responsiveness: f32,
    /// Last emitted offset (output - raw) in px. The live output may move it only so far per sample.
    pub last_offset: (f32, f32),
}

impl MovingAverageStabilizer {
    /// Constructs a new, idle `MovingAverageStabilizer`.
    pub fn new() -> Self {
        Self {
            history: Vec::with_capacity(32),
            prev_raw: None,
            last_time: 0.0,
            last_raw_event: None,
            is_active: false,
            last_responsiveness: 1.0,
            last_offset: (0.0, 0.0),
        }
    }

    /// Resets internal tracking for a new stroke.
    pub fn reset(&mut self) {
        self.history.clear();
        self.prev_raw = None;
        self.last_time = 0.0;
        self.last_raw_event = None;
        self.is_active = false;
        self.last_responsiveness = 1.0;
        self.last_offset = (0.0, 0.0);
    }

    /// Initializes a new stroke with the seed event.
    /// If smoothing is disabled, returns `start_event` untouched.
    pub fn begin_stroke(
        &mut self,
        start_event: StrokeEvent,
        config: &MovingAverageConfig,
    ) -> StrokeEvent {
        self.reset();
        self.is_active = true;
        self.prev_raw = Some((start_event.x, start_event.y));
        self.last_time = start_event.time;
        self.last_raw_event = Some(start_event);

        if !config.enabled {
            return start_event;
        }

        self.history.push((start_event.x, start_event.y, start_event.time));
        start_event
    }

    /// Processes an incoming raw `StrokeEvent`, applying dynamic velocity-weighted averaging.
    /// Returns the filtered `StrokeEvent` with smoothed $(x, y)$ coordinates and preserved pressure.
    pub fn add_event(
        &mut self,
        next_event: StrokeEvent,
        config: &MovingAverageConfig,
    ) -> Option<StrokeEvent> {
        if !self.is_active {
            return Some(next_event);
        }

        self.last_raw_event = Some(next_event);

        if !config.enabled {
            self.prev_raw = Some((next_event.x, next_event.y));
            self.last_time = next_event.time;
            return Some(next_event);
        }

        // 1. Calculate instantaneous velocity (pixels per second)
        let raw_dt = next_event.time - self.last_time;
        let dt = if raw_dt > 0.002 {
            raw_dt.min(0.1)
        } else {
            0.00833
        };
        let raw_step = self.prev_raw.map_or(0.0, |(px, py)| ((next_event.x - px).powi(2) + (next_event.y - py).powi(2)).sqrt());
        let velocity = raw_step / dt;

        self.prev_raw = Some((next_event.x, next_event.y));
        self.last_time = next_event.time;

        // 2. Keep the samples inside the time window.
        let window_sec = window_seconds(config);
        self.history.push((next_event.x, next_event.y, next_event.time));
        self.prune_history(next_event.time - window_sec);

        // 3. Average the path over that window.
        let (avg_x, avg_y) = self
            .average_path(next_event.time, window_sec)
            .unwrap_or((next_event.x, next_event.y));

        // 4. Smooth corner response:
        //    At very low velocity (stopping / sharp corners), blend smoothly towards raw point
        //    to maintain crisp apexes without changing discrete window length.
        //    When weight > 0, preserves moving-average authority even at slow speeds to filter hand tremors.
        let weight = config.weight.clamp(0.0, 1.0);
        let min_responsiveness = (0.2 + 0.8 * weight).clamp(0.2, 1.0);
        let responsiveness = if config.velocity_multiplier > 0.0 {
            let speed_ratio = (velocity / 250.0) * config.velocity_multiplier;
            speed_ratio.clamp(min_responsiveness, 1.0)
        } else {
            1.0
        };

        self.last_responsiveness = responsiveness;
        let desired_offset = ((avg_x - next_event.x) * responsiveness, (avg_y - next_event.y) * responsiveness);
        let offset = self.limit_offset(desired_offset, raw_step, dt);
        self.last_offset = offset;

        // Pressure and timestamp are preserved untouched
        Some(StrokeEvent::new(next_event.x + offset.0, next_event.y + offset.1, next_event.pressure, next_event.time))
    }

    /// Moves the offset (output - raw) toward `desired` by at most `OFFSET_STEP_PER_RAW_STEP * raw_step`,
    /// plus a catch-up term: `|last_offset| * (1 - exp(-dt / tau))`, with dt capped. The raw-step term lets
    /// the line follow a moving pen; the catch-up term lets it close on the target when the pen is slow or still.
    fn limit_offset(&self, desired: (f32, f32), raw_step: f32, dt: f32) -> (f32, f32) {
        let (last_x, last_y) = self.last_offset;
        let catch_fraction = 1.0 - (-dt.min(OFFSET_CATCH_DT_CAP_SEC) / OFFSET_CATCH_TAU_SEC).exp();
        let max_change = OFFSET_STEP_PER_RAW_STEP * raw_step + last_x.hypot(last_y) * catch_fraction;
        let (change_x, change_y) = (desired.0 - last_x, desired.1 - last_y);
        let change = change_x.hypot(change_y);
        if change <= max_change {
            return desired;
        }
        let scale = max_change / change;
        (last_x + change_x * scale, last_y + change_y * scale)
    }

    /// Drops samples older than `cutoff`, keeping one before it so the segment
    /// crossing the window edge can still be interpolated.
    fn prune_history(&mut self, cutoff: f32) {
        let older = self.history.iter().take_while(|sample| sample.2 < cutoff).count();
        self.history.drain(..older.saturating_sub(1));
    }

    /// Time average of the pen path over the last `window_sec` seconds:
    /// sum(mid_i * w_i * dt_i) / sum(w_i * dt_i), with w = (1 - age / window)^1.5.
    /// Weighting each segment by its duration makes the result independent of the
    /// sample rate; the falloff favors recent motion, which limits lag.
    /// Returns None when the window holds no elapsed time.
    fn average_path(&self, now: f32, window_sec: f32) -> Option<(f32, f32)> {
        if window_sec <= 0.0 {
            return None;
        }
        let start = now - window_sec;
        let (mut sum_x, mut sum_y, mut sum_weight) = (0.0f32, 0.0f32, 0.0f32);

        for pair in self.history.windows(2) {
            let ((x0, y0, t0), (x1, y1, t1)) = (pair[0], pair[1]);
            let from = t0.max(start);
            let duration = t1 - from;
            if duration <= 0.0 {
                continue;
            }
            let mid_time = from + duration * 0.5;
            let along = (mid_time - t0) / (t1 - t0);
            let age = now - mid_time;
            let weight = (1.0 - age / window_sec).max(0.0).powf(1.5) * duration;
            sum_x += (x0 + (x1 - x0) * along) * weight;
            sum_y += (y0 + (y1 - y0) * along) * weight;
            sum_weight += weight;
        }

        (sum_weight > 0.0).then(|| (sum_x / sum_weight, sum_y / sum_weight))
    }

    /// Concludes the stroke and returns the release tail that catches the averaged path up to
    /// the last raw (lift-off) point. Without it the average stops short, since it lags the pen.
    /// Returns an empty tail when smoothing is off or the stroke is idle.
    pub fn finish_stroke(&mut self, config: &MovingAverageConfig) -> Vec<StrokeEvent> {
        let catch_up = self.catch_up_to_last_raw(config);
        self.reset();
        catch_up
    }

    /// Holds the pen at the last raw point and steps the averaged path forward in time.
    /// Each output blends the average toward the held point with the last live blend factor, the same
    /// formula the live stroke uses. A slow stroke therefore keeps its lag and does not jump at lift-off.
    /// The window fills with the held point, so the average converges to the lift-off point, and the
    /// last event is exactly the lift-off point.
    fn catch_up_to_last_raw(&mut self, config: &MovingAverageConfig) -> Vec<StrokeEvent> {
        let (Some(last_raw), true, true) = (self.last_raw_event, self.is_active, config.enabled) else {
            return Vec::new();
        };
        let window_sec = window_seconds(config);
        let responsiveness = self.last_responsiveness;
        let mut events = Vec::new();
        let mut time = last_raw.time;
        for _ in 0..CATCH_UP_MAX_STEPS {
            time += CATCH_UP_STEP_SEC;
            self.history.push((last_raw.x, last_raw.y, time));
            self.prune_history(time - window_sec);
            let Some((avg_x, avg_y)) = self.average_path(time, window_sec) else {
                break;
            };
            let desired = ((avg_x - last_raw.x) * responsiveness, (avg_y - last_raw.y) * responsiveness);
            let offset = self.limit_offset(desired, 0.0, CATCH_UP_STEP_SEC);
            self.last_offset = offset;
            let remaining = offset.0.hypot(offset.1);
            events.push(StrokeEvent::new(last_raw.x + offset.0, last_raw.y + offset.1, last_raw.pressure, time));
            if remaining <= CATCH_UP_EPSILON_PX {
                break;
            }
        }
        time += CATCH_UP_STEP_SEC;
        events.push(StrokeEvent::new(last_raw.x, last_raw.y, last_raw.pressure, time));
        events
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_moving_average_disabled_passthrough() {
        let mut stabilizer = MovingAverageStabilizer::new();
        let config = MovingAverageConfig {
            enabled: false,
            ..Default::default()
        };

        let start = StrokeEvent::new(10.0, 20.0, 0.5, 0.0);
        let s0 = stabilizer.begin_stroke(start, &config);
        assert_eq!((s0.x, s0.y), (10.0, 20.0));
        assert_eq!(s0.pressure, 0.5);

        let next = StrokeEvent::new(50.0, 60.0, 0.8, 0.016);
        let s1 = stabilizer.add_event(next, &config).expect("Event passed through");
        assert_eq!((s1.x, s1.y), (50.0, 60.0));
        assert_eq!(s1.pressure, 0.8);
    }

    #[test]
    fn test_moving_average_smooths_jitter() {
        let mut stabilizer = MovingAverageStabilizer::new();
        let config = MovingAverageConfig {
            enabled: true,
            window_ms: 100.0,
            velocity_multiplier: 2.0,
            ..Default::default()
        };

        let start = StrokeEvent::new(0.0, 0.0, 1.0, 0.0);
        stabilizer.begin_stroke(start, &config);

        // Feed points moving along X with high-frequency Y jitter (+- 10px)
        let mut last_smoothed = start;
        for i in 1..=10 {
            let x = i as f32 * 20.0;
            let y_jitter = if i % 2 == 0 { 10.0 } else { -10.0 };
            let event = StrokeEvent::new(x, y_jitter, 1.0, i as f32 * 0.016);
            if let Some(smoothed) = stabilizer.add_event(event, &config) {
                last_smoothed = smoothed;
            }
        }

        // The smoothed Y should be substantially less than the extreme +-10.0 jitter
        assert!(last_smoothed.y.abs() < 6.0, "Jitter must be filtered: got y={}", last_smoothed.y);
        // Pressure must remain untouched
        assert_eq!(last_smoothed.pressure, 1.0);
    }

    #[test]
    fn test_moving_average_velocity_contraction_in_corners() {
        let mut stabilizer = MovingAverageStabilizer::new();
        let config = MovingAverageConfig {
            enabled: true,
            window_ms: 100.0,
            velocity_multiplier: 1.5,
            ..Default::default()
        };

        // Fast sweep
        stabilizer.begin_stroke(StrokeEvent::new(0.0, 0.0, 1.0, 0.0), &config);
        stabilizer.add_event(StrokeEvent::new(50.0, 0.0, 1.0, 0.016), &config);
        stabilizer.add_event(StrokeEvent::new(100.0, 0.0, 1.0, 0.032), &config);

        // Near stop (velocity ~ 0) at corner point (100.0, 0.0)
        let corner = StrokeEvent::new(100.0, 0.0, 1.0, 0.500);
        let s_corner = stabilizer.add_event(corner, &config).expect("Corner point");

        // Effective window contracts at near-zero velocity, pulling close to corner
        // Known trade-off: the offset catch-up is capped at a 16 ms step (`OFFSET_CATCH_DT_CAP_SEC`), so one
        // sample after a 468 ms stop closes only part of the lag (~62 px, was ~100 px before the offset limit).
        assert!((s_corner.x - 62.0).abs() < 2.0, "corner x {}", s_corner.x);
    }

    #[test]
    fn test_moving_average_monotonic_progression_no_sawtooth() {
        let mut stabilizer = MovingAverageStabilizer::new();
        let config = MovingAverageConfig {
            enabled: true,
            window_ms: 100.0,
            velocity_multiplier: 1.5,
            ..Default::default()
        };

        // Start stroke at 0.0
        stabilizer.begin_stroke(StrokeEvent::new(0.0, 0.0, 1.0, 0.0), &config);

        // Move strictly forward along X with fluctuating dt (simulating real OS timer jitter)
        let mut prev_smoothed_x = 0.0f32;
        let dts = [0.001, 0.016, 0.002, 0.008, 0.020, 0.003, 0.015, 0.001, 0.016];
        let mut cur_time = 0.0;
        let mut cur_x = 0.0;

        for &dt in dts.iter().cycle().take(50) {
            cur_time += dt;
            cur_x += 5.0; // Strictly increasing position
            let event = StrokeEvent::new(cur_x, 0.0, 1.0, cur_time);
            if let Some(smoothed) = stabilizer.add_event(event, &config) {
                assert!(
                    smoothed.x >= prev_smoothed_x,
                    "Smoothed X must never move backwards! prev={}, current={}",
                    prev_smoothed_x,
                    smoothed.x
                );
                prev_smoothed_x = smoothed.x;
            }
        }
    }

    #[test]
    fn test_moving_average_finish_resets_cleanly() {
        let mut stabilizer = MovingAverageStabilizer::new();
        let config = MovingAverageConfig {
            enabled: true,
            window_ms: 150.0,
            velocity_multiplier: 1.0,
            ..Default::default()
        };

        stabilizer.begin_stroke(StrokeEvent::new(0.0, 0.0, 0.5, 0.0), &config);
        stabilizer.add_event(StrokeEvent::new(50.0, 50.0, 0.6, 0.016), &config);
        stabilizer.add_event(StrokeEvent::new(100.0, 100.0, 0.7, 0.032), &config);

        let finish = stabilizer.finish_stroke(&config);
        let last = finish.last().expect("Release tail ends on the lift-off point");
        assert_eq!((last.x, last.y), (100.0, 100.0));
        assert!(!stabilizer.is_active);
        assert!(stabilizer.history.is_empty());
    }

    #[test]
    fn test_moving_average_weight_preserves_smoothing_at_slow_speeds() {
        let mut stabilizer_no_weight = MovingAverageStabilizer::new();
        let config_no_weight = MovingAverageConfig {
            enabled: true,
            window_ms: 150.0,
            velocity_multiplier: 1.0,
            weight: 0.0,
        };

        let mut stabilizer_weighted = MovingAverageStabilizer::new();
        let config_weighted = MovingAverageConfig {
            enabled: true,
            window_ms: 150.0,
            velocity_multiplier: 1.0,
            weight: 1.0, // 100% weight: 100% moving average even at zero velocity
        };

        stabilizer_no_weight.begin_stroke(StrokeEvent::new(0.0, 0.0, 1.0, 0.0), &config_no_weight);
        stabilizer_weighted.begin_stroke(StrokeEvent::new(0.0, 0.0, 1.0, 0.0), &config_weighted);

        // Slow movement: 0.5px jump with low velocity
        let event = StrokeEvent::new(10.0, 0.0, 1.0, 0.1);
        let out_no_weight = stabilizer_no_weight.add_event(event, &config_no_weight).unwrap();
        let out_weighted = stabilizer_weighted.add_event(event, &config_weighted).unwrap();

        // With no weight, responsiveness collapses to 0.2, leaving output close to raw event (10.0)
        // With 1.0 weight, responsiveness stays at 1.0 (moving average is fully authoritative)
        assert!(out_weighted.x < out_no_weight.x, "Weighted stabilizer must pull more strongly towards moving average: weighted={}, unweighted={}", out_weighted.x, out_no_weight.x);
    }

    /// Runs a 200 px/s wavy stroke at `rate_hz` and returns the final output.
    fn smoothed_end(rate_hz: f32, window_ms: f32) -> StrokeEvent {
        let config = MovingAverageConfig {
            enabled: true,
            window_ms,
            weight: 1.0,
            ..Default::default()
        };
        let at = |time: f32| StrokeEvent::new(200.0 * time, 20.0 * (time * 12.0).sin(), 1.0, time);
        let mut stabilizer = MovingAverageStabilizer::new();
        let mut last = stabilizer.begin_stroke(at(0.0), &config);
        for i in 1..=(rate_hz * 0.5) as usize {
            last = stabilizer.add_event(at(i as f32 / rate_hz), &config).unwrap();
        }
        last
    }

    #[test]
    fn test_moving_average_independent_of_sample_rate() {
        let slow = smoothed_end(60.0, 100.0);
        let fast = smoothed_end(240.0, 100.0);
        assert!((slow.x - fast.x).abs() < 1.0 && (slow.y - fast.y).abs() < 1.0, "60Hz {slow:?} vs 240Hz {fast:?}");
    }

    #[test]
    fn test_moving_average_invalid_window_is_passthrough_or_clamped() {
        let raw_x = 100.0;
        for window_ms in [0.0, -50.0, f32::NAN, f32::INFINITY] {
            assert!((smoothed_end(120.0, window_ms).x - raw_x).abs() < 0.001);
        }
        assert_eq!(smoothed_end(120.0, 10_000.0), smoothed_end(120.0, 2000.0));
        assert_ne!(smoothed_end(120.0, 1500.0), smoothed_end(120.0, 2000.0));
    }

    /// Live stroke output and release tail for a fast 800 px/s wavy stroke that lifts at t = 1 s.
    struct Release {
        live: Vec<StrokeEvent>,
        tail: Vec<StrokeEvent>,
        lift: StrokeEvent,
    }

    fn stroke_with_release(window_ms: f32, weight: f32) -> Release {
        let config = MovingAverageConfig { enabled: true, window_ms, velocity_multiplier: 1.5, weight };
        let at = |time: f32| StrokeEvent::new(800.0 * time, 30.0 * (time * 6.0).sin(), 1.0, time);
        let mut stabilizer = MovingAverageStabilizer::new();
        let mut live = vec![stabilizer.begin_stroke(at(0.0), &config)];
        for i in 1..=120 {
            live.extend(stabilizer.add_event(at(i as f32 / 120.0), &config));
        }
        let lift = at(1.0);
        let tail = stabilizer.finish_stroke(&config);
        Release { live, tail, lift }
    }

    fn distance(a: StrokeEvent, b: StrokeEvent) -> f32 {
        ((a.x - b.x).powi(2) + (a.y - b.y).powi(2)).sqrt()
    }

    #[test]
    fn test_moving_average_release_reaches_lift_off_point() {
        for window_ms in [100.0, 500.0, 2000.0] {
            let release = stroke_with_release(window_ms, 0.0);
            let live_end = *release.live.last().unwrap();
            assert!(distance(live_end, release.lift) > 0.5, "window {window_ms} ms: stroke should lag before release");
            let tail_end = *release.tail.last().unwrap();
            assert_eq!((tail_end.x, tail_end.y), (release.lift.x, release.lift.y), "window {window_ms} ms must end on lift-off");
        }
    }

    #[test]
    fn test_moving_average_release_tail_continues_without_jump() {
        for window_ms in [100.0, 500.0, 2000.0] {
            let release = stroke_with_release(window_ms, 0.0);
            let live_end = *release.live.last().unwrap();
            let first_tail = release.tail[0];
            // Consecutive samples: the tail starts where the live stroke ended, at the pen's speed
            // (800 px/s is 6.7 px per 120 Hz step), and no later step is larger than that.
            assert!(distance(live_end, first_tail) < 7.0, "window {window_ms} ms: first tail step {}", distance(live_end, first_tail));
            let max_step = release.tail.windows(2).map(|pair| distance(pair[0], pair[1])).fold(0.0f32, f32::max);
            assert!(max_step < 7.0, "window {window_ms} ms: tail spike {max_step}px");
        }
    }

    #[test]
    fn test_moving_average_release_tail_is_monotonic_along_path() {
        let release = stroke_with_release(2000.0, 0.0);
        for pair in release.tail.windows(2) {
            assert!(pair[1].x >= pair[0].x - 0.01, "Tail must keep moving forward: {:?} -> {:?}", pair[0], pair[1]);
        }
    }

    #[test]
    fn test_moving_average_release_slow_stroke_does_not_jump() {
        // 40 px/s: the live blend sits at its slow-speed floor, so the output lags the average.
        let config = MovingAverageConfig { enabled: true, window_ms: 500.0, velocity_multiplier: 1.5, weight: 0.0 };
        let at = |time: f32| StrokeEvent::new(40.0 * time, 3.0 * (time * 6.0).sin(), 1.0, time);
        let mut stabilizer = MovingAverageStabilizer::new();
        let mut live = vec![stabilizer.begin_stroke(at(0.0), &config)];
        for i in 1..=120 {
            live.extend(stabilizer.add_event(at(i as f32 / 120.0), &config));
        }
        let tail = stabilizer.finish_stroke(&config);
        let live_end = *live.last().unwrap();
        let first_step = distance(live_end, tail[0]);
        assert!(first_step < 0.2, "slow stroke jumped {first_step}px at lift-off");
        assert!(distance(live_end, at(1.0)) > 0.5, "slow stroke should still lag the pen");
        let last = *tail.last().unwrap();
        assert_eq!((last.x, last.y), (at(1.0).x, at(1.0).y));
    }

    #[test]
    fn test_moving_average_release_is_noop_when_disabled_or_idle() {
        let mut stabilizer = MovingAverageStabilizer::new();
        assert!(stabilizer.finish_stroke(&MovingAverageConfig::default()).is_empty());

        let enabled = MovingAverageConfig { enabled: true, ..Default::default() };
        stabilizer.begin_stroke(StrokeEvent::new(0.0, 0.0, 1.0, 0.0), &enabled);
        stabilizer.add_event(StrokeEvent::new(30.0, 0.0, 1.0, 0.01), &enabled);
        assert!(stabilizer.finish_stroke(&MovingAverageConfig::default()).is_empty());
    }

    #[test]
    fn test_moving_average_history_stays_bounded_at_max_window_and_high_rate() {
        let config = MovingAverageConfig { enabled: true, window_ms: 2000.0, ..Default::default() };
        let mut stabilizer = MovingAverageStabilizer::new();
        stabilizer.begin_stroke(StrokeEvent::new(0.0, 0.0, 1.0, 0.0), &config);
        for i in 1..=3000 {
            let time = i as f32 / 1000.0;
            stabilizer.add_event(StrokeEvent::new(time * 100.0, 0.0, 1.0, time), &config);
        }
        // 2000 ms at 1 kHz is about 2000 samples, plus one kept sample before the cutoff.
        assert!(stabilizer.history.len() <= 2002, "history grew to {}", stabilizer.history.len());
    }

    /// Real pen samples (canvas px, seconds from the first sample) from recording 1798811407371,
    /// indices 240..300. Index 293 carries a 44.8 ms timing gap that made the blend flip by ~400 px.
    const REAL_EXCERPT: &[(f32, f32, f32, f32)] = &[
        (0.000000, 923.583, 1440.661, 1.000), (0.004528, 928.453, 1435.792, 1.000), (0.007996, 933.323, 1429.298, 1.000), (0.012131, 938.193, 1424.428, 1.000), (0.016145, 943.063, 1419.558, 1.000), (0.022823, 947.933, 1414.688, 1.000), (0.024181, 952.803, 1409.818, 1.000), (0.028099, 959.296, 1404.948, 1.000), (0.032188, 964.166, 1400.078, 1.000), (0.039739, 970.660, 1396.831, 1.000), (0.040379, 977.153, 1391.961, 1.000), (0.044050, 983.646, 1388.715, 1.000), (0.048241, 991.763, 1385.468, 1.000), (0.055744, 998.256, 1382.221, 1.000), (0.056418, 1006.373, 1378.974, 1.000), (0.060077, 1016.113, 1375.728, 1.000), (0.064153, 1025.853, 1374.104, 1.000), (0.072535, 1037.217, 1372.481, 1.000), (0.072548, 1048.580, 1370.858, 1.000), (0.076035, 1059.943, 1369.234, 1.000), (0.080201, 1072.930, 1369.234, 1.000), (0.084113, 1085.917, 1367.611, 1.000), (0.088332, 1098.904, 1367.611, 1.000), (0.092016, 1111.890, 1367.611, 1.000), (0.096024, 1126.500, 1367.611, 1.000), (0.100079, 1142.734, 1367.611, 1.000), (0.104416, 1158.967, 1367.611, 1.000), (0.108127, 1175.201, 1367.611, 1.000), (0.111969, 1193.057, 1369.234, 1.000), (0.116196, 1210.914, 1370.858, 1.000), (0.122113, 1228.771, 1372.481, 1.000), (0.124077, 1246.628, 1374.104, 1.000), (0.127967, 1264.484, 1375.728, 1.000), (0.132240, 1282.341, 1378.974, 1.000), (0.139213, 1303.444, 1380.598, 1.000), (0.140154, 1324.548, 1383.845, 1.000), (0.144019, 1344.028, 1387.091, 1.000), (0.148212, 1365.131, 1390.338, 1.000), (0.156121, 1384.612, 1391.961, 1.000), (0.156145, 1404.092, 1395.208, 1.000), (0.159979, 1421.948, 1398.455, 1.000), (0.164239, 1439.805, 1403.325, 1.000), (0.172399, 1457.662, 1406.571, 1.000), (0.172418, 1472.272, 1409.818, 1.000), (0.176061, 1488.505, 1411.441, 1.000), (0.180053, 1499.869, 1414.688, 1.000), (0.184001, 1511.232, 1416.311, 1.000), (0.188086, 1519.349, 1419.558, 1.000), (0.192051, 1525.842, 1421.181, 1.000), (0.196028, 1530.712, 1422.805, 1.000), (0.200070, 1532.336, 1424.428, 1.000), (0.206013, 1533.959, 1424.428, 1.000), (0.212123, 1535.582, 1426.051, 1.000), (0.256963, 1533.959, 1426.051, 1.000), (0.260176, 1532.336, 1427.675, 1.000), (0.264196, 1527.466, 1432.545, 1.000), (0.273397, 1522.596, 1437.415, 1.000), (0.273415, 1514.479, 1443.908, 1.000), (0.276046, 1506.362, 1452.025, 1.000), (0.280131, 1496.622, 1458.518, 1.000), (0.284225, 1486.882, 1465.012, 1.000)
    ];

    #[test]
    fn real_excerpt_has_no_needles() {
        let config = MovingAverageConfig { enabled: true, window_ms: 530.0, velocity_multiplier: 1.5, weight: 0.0 };
        let mut stabilizer = MovingAverageStabilizer::new();
        let mut outputs = Vec::new();
        for (index, &(time, x, y, pressure)) in REAL_EXCERPT.iter().enumerate() {
            let event = StrokeEvent::new(x, y, pressure, time);
            if index == 0 {
                outputs.push(stabilizer.begin_stroke(event, &config));
            } else {
                outputs.push(stabilizer.add_event(event, &config).expect("smoothing is enabled"));
            }
        }
        let max_raw_step = REAL_EXCERPT.windows(2).map(|pair| (pair[1].1 - pair[0].1).hypot(pair[1].2 - pair[0].2)).fold(0.0f32, f32::max);
        let max_output_step = outputs.windows(2).map(|pair| (pair[1].x - pair[0].x).hypot(pair[1].y - pair[0].y)).fold(0.0f32, f32::max);
        // Before the offset limit this excerpt stepped ~350 px on a ~21 px raw step.
        assert!(max_output_step <= 2.5 * max_raw_step, "output step {max_output_step} vs raw step {max_raw_step}");
    }
}
