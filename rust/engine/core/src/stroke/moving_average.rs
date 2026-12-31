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

        // 1. Keep the samples inside the time window.
        let window_sec = window_seconds(config);
        self.history.push((next_event.x, next_event.y, next_event.time));
        self.prune_history(next_event.time - window_sec);

        // 2. Average the path over that window.
        let (avg_x, avg_y) = self
            .average_path(next_event.time, window_sec)
            .unwrap_or((next_event.x, next_event.y));

        // 3. Speed over the same window. A per-sample speed jumps with irregular timestamps,
        //    which swings the blend below and steps the output backwards along the path.
        let velocity = self.window_speed(next_event.time, window_sec, self.sample_speed(next_event));
        self.prev_raw = Some((next_event.x, next_event.y));
        self.last_time = next_event.time;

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
        let smoothed_x = next_event.x + (avg_x - next_event.x) * responsiveness;
        let smoothed_y = next_event.y + (avg_y - next_event.y) * responsiveness;

        // Pressure and timestamp are preserved untouched
        Some(StrokeEvent::new(smoothed_x, smoothed_y, next_event.pressure, next_event.time))
    }

    /// Speed of the single segment ending at `next_event`, in px/s. Timestamps at or below 2 ms
    /// use a fixed 1/120 s step, and long gaps are capped at 0.1 s, so a stall does not read as a flick.
    fn sample_speed(&self, next_event: StrokeEvent) -> f32 {
        let Some((px, py)) = self.prev_raw else {
            return 0.0;
        };
        let raw_dt = next_event.time - self.last_time;
        let dt = if raw_dt > 0.002 { raw_dt.min(0.1) } else { 0.00833 };
        let (dx, dy) = (next_event.x - px, next_event.y - py);
        (dx * dx + dy * dy).sqrt() / dt
    }

    /// Path length per second over the last `window_sec` seconds, in px/s. Each segment counts only
    /// the part that falls inside the window, so the speed is the same at any sample rate.
    /// Falls back to `fallback` when the window holds no elapsed time.
    fn window_speed(&self, now: f32, window_sec: f32, fallback: f32) -> f32 {
        let Some(first) = self.history.first() else {
            return fallback;
        };
        let start = (now - window_sec).max(first.2);
        let elapsed = now - start;
        if elapsed <= 0.0 {
            return fallback;
        }
        let mut length = 0.0f32;
        for pair in self.history.windows(2) {
            let ((x0, y0, t0), (x1, y1, t1)) = (pair[0], pair[1]);
            let segment_time = t1 - t0;
            if segment_time <= 0.0 || t1 <= start {
                continue;
            }
            let inside = (t1 - t0.max(start)) / segment_time;
            length += ((x1 - x0).powi(2) + (y1 - y0).powi(2)).sqrt() * inside;
        }
        length / elapsed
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
            let smoothed_x = last_raw.x + (avg_x - last_raw.x) * responsiveness;
            let smoothed_y = last_raw.y + (avg_y - last_raw.y) * responsiveness;
            let remaining = ((smoothed_x - last_raw.x).powi(2) + (smoothed_y - last_raw.y).powi(2)).sqrt();
            events.push(StrokeEvent::new(smoothed_x, smoothed_y, last_raw.pressure, time));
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
        assert!((s_corner.x - 100.0).abs() < 15.0);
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

    /// Counts how often the output moves backwards along x on a forward S-curve sampled at
    /// irregular timestamps (jittered 240 Hz). Returns (reversals, largest backward step in px).
    fn count_backward_steps(window_ms: f32) -> (usize, f32) {
        let config = MovingAverageConfig { enabled: true, window_ms, velocity_multiplier: 1.5, weight: 0.0 };
        let mut seed = 7u64;
        let mut next_unit = || {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            ((seed >> 33) as f32) / (1u64 << 31) as f32
        };
        let mut time = 0.0f32;
        let mut stabilizer = MovingAverageStabilizer::new();
        let mut prev = stabilizer.begin_stroke(StrokeEvent::new(0.0, 0.0, 1.0, 0.0), &config);
        let (mut reversals, mut largest_back) = (0usize, 0.0f32);
        for _ in 0..480 {
            time += (1.0 / 240.0) * (1.0 + 1.8 * (next_unit() - 0.5));
            let (x, y) = (600.0 * time, 40.0 * (time * 6.0).sin() + 15.0 * (time * 37.0).sin());
            let out = stabilizer.add_event(StrokeEvent::new(x, y, 1.0, time), &config).unwrap();
            if out.x < prev.x - 1e-3 {
                reversals += 1;
                largest_back = largest_back.max(prev.x - out.x);
            }
            prev = out;
        }
        (reversals, largest_back)
    }

    #[test]
    fn test_moving_average_irregular_timestamps_do_not_step_backwards() {
        let (reversals, largest_back) = count_backward_steps(100.0);
        assert_eq!(reversals, 0, "output stepped backwards {reversals} times, largest {largest_back}px");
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
}
