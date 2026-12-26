//! Reads a recording folder's `strokes.json` (written by the app's dev recorder, `src-tauri/src/brush_record.rs`).
//! Each recorded stroke runs from pen-down to pen-up, so pen lifts are already separate strokes.

use serde::Deserialize;
use serde_json::Value;

/// One raw pen sample as the OS delivered it, before the LUT, fallback or stabilizers.
#[derive(Debug, Clone, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct RawSample {
    pub phase: String,
    pub t: f64,
    pub x: f32,
    pub y: f32,
    pub pressure_raw: f32,
    pub tilt_x: f32,
    pub tilt_y: f32,
}

#[derive(Debug, Clone, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct RecordedMovingAverage {
    pub enabled: bool,
    pub window_ms: f32,
    pub velocity_multiplier: f32,
    pub weight: f32,
}

#[derive(Debug, Clone, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct RecordedPullString {
    pub enabled: bool,
    pub max_string_length: f32,
    pub velocity_multiplier: f32,
    pub catch_up_speed: f32,
    pub base_deadzone: f32,
    pub connect_to_tip_on_release: bool,
    pub pressure_smoothing: f32,
    pub weight: f32,
}

/// Settings in force at pen-down. `dynamics_ops` are the override commands sent so far, in order.
#[derive(Debug, Clone, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct RecordedSettings {
    pub diameter: f32,
    pub opacity: f32,
    pub flow: f32,
    pub moving_average: RecordedMovingAverage,
    pub pull_string: RecordedPullString,
    pub pressure_lut: Option<Vec<f32>>,
    pub preset_path: Option<String>,
    pub dynamics_ops: Vec<Value>,
}

#[derive(Debug, Clone, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct RecordedStroke {
    pub seed: u64,
    pub settings: RecordedSettings,
    pub events: Vec<RawSample>,
}

#[derive(Debug, Clone, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Recording {
    pub started_ms: u64,
    pub width: u32,
    pub height: u32,
    pub strokes: Vec<RecordedStroke>,
}

/// Parses and validates `strokes.json`. Errors name the stroke and the bad field.
pub fn parse_recording(text: &str) -> Result<Recording, String> {
    let recording: Recording = serde_json::from_str(text).map_err(|error| format!("invalid recording JSON: {error}"))?;
    if recording.width == 0 || recording.height == 0 {
        return Err("recording canvas must be at least 1x1".into());
    }
    for (index, stroke) in recording.strokes.iter().enumerate() {
        validate_stroke(index, stroke)?;
    }
    Ok(recording)
}

fn validate_stroke(index: usize, stroke: &RecordedStroke) -> Result<(), String> {
    let fail = |message: String| format!("stroke {index}: {message}");
    let first = stroke.events.first().ok_or_else(|| fail("has no events".into()))?;
    if first.phase != "down" {
        return Err(fail("must start with a down event".into()));
    }
    let mut previous_t = f64::NEG_INFINITY;
    for (event_index, sample) in stroke.events.iter().enumerate() {
        let phase_ok = match sample.phase.as_str() {
            "down" => event_index == 0,
            "move" => event_index > 0,
            "up" => event_index == stroke.events.len() - 1 && event_index > 0,
            _ => false,
        };
        if !phase_ok {
            return Err(fail(format!("event {event_index} has phase '{}' out of order", sample.phase)));
        }
        if !sample.t.is_finite() || sample.t < previous_t {
            return Err(fail(format!("event {event_index} time goes backwards or is not finite")));
        }
        if !(0.0..=1.0).contains(&sample.pressure_raw) || !sample.pressure_raw.is_finite() {
            return Err(fail(format!("event {event_index} pressure {} must be within [0, 1]", sample.pressure_raw)));
        }
        previous_t = sample.t;
    }
    if let Some(lut) = &stroke.settings.pressure_lut {
        if lut.len() != 256 {
            return Err(fail(format!("pressure_lut must have 256 values, got {}", lut.len())));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settings() -> &'static str {
        r#""settings": {"diameter": 20, "opacity": 1, "flow": 1,
          "moving_average": {"enabled": false, "window_ms": 100, "velocity_multiplier": 1, "weight": 0},
          "pull_string": {"enabled": false, "max_string_length": 1, "velocity_multiplier": 1, "catch_up_speed": 1,
            "base_deadzone": 0, "connect_to_tip_on_release": false, "pressure_smoothing": 0, "weight": 0},
          "pressure_lut": null, "preset_path": "/p/Brush", "dynamics_ops": []}"#
    }

    fn document(events: &str) -> String {
        format!(r#"{{"started_ms": 5, "width": 10, "height": 10, "strokes": [{{"seed": 1, {}, "events": [{events}]}}]}}"#, settings())
    }

    fn sample(phase: &str, t: f64, pressure: f32) -> String {
        format!(r#"{{"phase": "{phase}", "t": {t}, "x": 1, "y": 2, "pressure_raw": {pressure}, "tilt_x": 0, "tilt_y": 0}}"#)
    }

    #[test]
    fn valid_recording_parses_with_separate_strokes() {
        let text = document(&format!("{},{},{}", sample("down", 0.0, 0.2), sample("move", 0.1, 0.4), sample("up", 0.2, 0.0)));
        let recording = parse_recording(&text).unwrap();
        assert_eq!(recording.strokes.len(), 1);
        assert_eq!(recording.strokes[0].events.len(), 3);
        assert_eq!(recording.strokes[0].settings.preset_path.as_deref(), Some("/p/Brush"));
    }

    #[test]
    fn stroke_must_start_with_down_and_end_with_up_only() {
        let no_down = document(&sample("move", 0.0, 0.2));
        assert!(parse_recording(&no_down).unwrap_err().contains("must start with a down"));
        let up_mid = document(&format!("{},{},{}", sample("down", 0.0, 0.2), sample("up", 0.1, 0.2), sample("move", 0.2, 0.2)));
        assert!(parse_recording(&up_mid).unwrap_err().contains("out of order"));
    }

    #[test]
    fn empty_strokes_and_backwards_time_are_rejected() {
        let empty = document("");
        assert!(parse_recording(&empty).unwrap_err().contains("no events"));
        let backwards = document(&format!("{},{}", sample("down", 0.5, 0.2), sample("move", 0.1, 0.2)));
        assert!(parse_recording(&backwards).unwrap_err().contains("backwards"));
    }

    #[test]
    fn pressure_outside_unit_range_is_rejected() {
        let high = document(&format!("{},{}", sample("down", 0.0, 1.5), sample("up", 0.1, 0.0)));
        assert!(parse_recording(&high).unwrap_err().contains("pressure"));
    }

    #[test]
    fn lut_must_have_256_values() {
        let text = document(&sample("down", 0.0, 0.5)).replace(r#""pressure_lut": null"#, r#""pressure_lut": [0.1, 0.2]"#);
        assert!(parse_recording(&text).unwrap_err().contains("256"));
    }

    #[test]
    fn unknown_fields_and_zero_canvas_are_rejected() {
        assert!(parse_recording(r#"{"started_ms":1,"width":0,"height":1,"strokes":[]}"#).unwrap_err().contains("at least 1x1"));
        let typo = document(&sample("down", 0.0, 0.5)).replace("\"seed\": 1", "\"seed\": 1, \"colour\": 1");
        assert!(parse_recording(&typo).unwrap_err().contains("unknown field"));
    }
}
