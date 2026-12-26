//! Input conversions shared by the native app and the `brush_lab` CLI.
//!
//! The app's Objective-C layer (`native_overlay.m`) keeps its own copy of the pressure LUT index
//! because it cannot call Rust helpers directly. It must use the same formula as
//! [`pressure_lut_index`]; a test below pins the formula.

/// Converts an event timestamp into stroke-relative seconds.
/// The subtraction runs in f64 before the f32 cast, so large uptime values
/// keep their sub-millisecond precision. Events earlier than the stroke start,
/// and non-finite inputs, map to 0.0.
pub fn stroke_event_time_seconds(event_timestamp: f64, stroke_start_timestamp: f64) -> f32 {
    let elapsed = event_timestamp - stroke_start_timestamp;
    if !elapsed.is_finite() || elapsed < 0.0 {
        return 0.0;
    }
    elapsed as f32
}

/// Index into a 256-entry pressure LUT for a normalized pressure.
/// `round(p * 255)` rounds to the nearest entry (not truncation), and out-of-range or NaN
/// pressure clamps to the ends of the table (NaN maps to 0).
pub fn pressure_lut_index(pressure: f32) -> usize {
    let scaled = (pressure.clamp(0.0, 1.0) * 255.0).round();
    (scaled as usize).min(255)
}

/// Maps a normalized pressure through a 256-entry LUT using [`pressure_lut_index`].
pub fn apply_pressure_lut(lut: &[f32; 256], pressure: f32) -> f32 {
    lut[pressure_lut_index(pressure)]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn time_is_zero_at_stroke_start() {
        assert_eq!(stroke_event_time_seconds(500.0, 500.0), 0.0);
    }

    #[test]
    fn time_before_start_clamps_to_zero() {
        assert_eq!(stroke_event_time_seconds(9.0, 10.0), 0.0);
    }

    #[test]
    fn time_non_finite_inputs_are_zero() {
        assert_eq!(stroke_event_time_seconds(f64::NAN, 10.0), 0.0);
        assert_eq!(stroke_event_time_seconds(f64::INFINITY, 10.0), 0.0);
        assert_eq!(stroke_event_time_seconds(10.5, f64::NAN), 0.0);
        assert_eq!(stroke_event_time_seconds(10.5, f64::NEG_INFINITY), 0.0);
    }

    #[test]
    fn time_normal_delta() {
        assert!((stroke_event_time_seconds(10.25, 10.0) - 0.25).abs() < 1e-6);
    }

    #[test]
    fn time_large_uptime_keeps_precision() {
        // ~11 days of uptime: f32 alone would only resolve ~0.001s here.
        let start = 1_000_000.123_456_f64;
        let event = start + 0.016_5;
        assert!((stroke_event_time_seconds(event, start) - 0.0165).abs() < 1e-5);
    }

    #[test]
    fn lut_index_rounds_to_nearest() {
        assert_eq!(pressure_lut_index(0.0), 0);
        assert_eq!(pressure_lut_index(0.5), 128); // 127.5 rounds up
        assert_eq!(pressure_lut_index(1.0), 255);
        assert_eq!(pressure_lut_index(1.0 / 510.0 + 0.0001), 1); // just above half a step
    }

    #[test]
    fn lut_index_clamps_out_of_range_and_nan() {
        assert_eq!(pressure_lut_index(-3.0), 0);
        assert_eq!(pressure_lut_index(7.0), 255);
        assert_eq!(pressure_lut_index(f32::NAN), 0);
        assert_eq!(pressure_lut_index(f32::INFINITY), 255);
    }

    #[test]
    fn apply_lut_reads_the_rounded_entry() {
        let mut lut = [0.0f32; 256];
        for (i, slot) in lut.iter_mut().enumerate() {
            *slot = i as f32 / 255.0;
        }
        lut[128] = 0.9;
        assert_eq!(apply_pressure_lut(&lut, 0.5), 0.9);
        assert_eq!(apply_pressure_lut(&lut, -1.0), 0.0);
        assert_eq!(apply_pressure_lut(&lut, 2.0), 1.0);
    }
}
