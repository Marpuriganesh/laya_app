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

/// A recording as read from `strokes.json`: version 2 is self-contained, anything else is a legacy take.
#[derive(Debug)]
pub enum ParsedRecording {
    Snapshot(SnapshotRecording),
    Legacy(Recording),
}

/// Parses `strokes.json`. Version 2 carries its own presets, configs and view log; other files are legacy.
pub fn parse_recording_any(text: &str) -> Result<ParsedRecording, String> {
    let value: Value = serde_json::from_str(text).map_err(|error| format!("invalid recording JSON: {error}"))?;
    if value.get("version").and_then(Value::as_u64) == Some(2) {
        return parse_snapshot(&value).map(ParsedRecording::Snapshot);
    }
    parse_recording(text).map(ParsedRecording::Legacy)
}

/// Pen event fields in the order `brush_record.rs` writes them (`event_fields` in the file).
pub const EVENT_FIELDS: [&str; 10] = ["phase", "t", "window_x", "window_y", "canvas_x", "canvas_y", "pressure_raw", "tilt_x", "tilt_y", "view"];

/// Artboard rect (window points) and backing scale in force from one event on.
#[derive(Debug, Clone, PartialEq)]
pub struct RecordedView {
    pub artboard: [f32; 4],
    pub backing_scale: f32,
}

/// One preset copied into the recording folder at `file`, e.g. `snapshot/0/preset.kpp`.
#[derive(Debug, Clone, PartialEq)]
pub struct PresetRef {
    pub id: usize,
    pub name: String,
    pub file: String,
}

/// One pen sample with both points: the window point as the OS gave it, and the canvas point the engine got.
#[derive(Debug, Clone, PartialEq)]
pub struct SnapshotEvent {
    pub phase: String,
    pub t: f64,
    pub window: [f32; 2],
    pub canvas: [f32; 2],
    pub pressure_raw: f32,
    pub tilt: [f32; 2],
    /// Index into `SnapshotRecording::views`, or `None` when no view was known.
    pub view: Option<usize>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SnapshotStroke {
    pub seed: u64,
    pub preset: Option<usize>,
    pub config: Option<usize>,
    pub events: Vec<SnapshotEvent>,
}

/// Where the cropped `app.png` sits on the full canvas.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AppCrop {
    pub offset: [u32; 2],
    pub size: [u32; 2],
}

/// A self-contained take: presets, brush configs and views are stored once and referenced from strokes.
#[derive(Debug, Clone, PartialEq)]
pub struct SnapshotRecording {
    pub width: u32,
    pub height: u32,
    pub views: Vec<RecordedView>,
    pub presets: Vec<PresetRef>,
    pub configs: Vec<Value>,
    pub strokes: Vec<SnapshotStroke>,
    pub app_crop: Option<AppCrop>,
    pub notice: Option<String>,
}

/// Parses and validates a version 2 document. Errors name the stroke, event or field at fault.
pub fn parse_snapshot(value: &Value) -> Result<SnapshotRecording, String> {
    let fields = value.get("event_fields").and_then(Value::as_array).ok_or("version 2 needs event_fields")?;
    if fields.iter().map(Value::as_str).ne(EVENT_FIELDS.iter().map(|name| Some(*name))) {
        return Err("event_fields do not match this brush_lab version".into());
    }
    let width = dimension(value, "width")?;
    let height = dimension(value, "height")?;
    let views = array(value, "views")?.iter().map(parse_view).collect::<Result<Vec<_>, _>>()?;
    let presets = array(value, "presets")?.iter().map(parse_preset).collect::<Result<Vec<_>, _>>()?;
    let configs = array(value, "configs")?.to_vec();
    let strokes = array(value, "strokes")?
        .iter()
        .enumerate()
        .map(|(index, stroke)| parse_snapshot_stroke(index, stroke, views.len(), presets.len(), configs.len()))
        .collect::<Result<Vec<_>, _>>()?;
    let app_crop = match (value.get("app_offset"), value.get("app_size")) {
        (Some(offset), Some(size)) => Some(AppCrop { offset: pair_u32(offset)?, size: pair_u32(size)? }),
        _ => None,
    };
    let notice = value.get("notice").and_then(Value::as_str).map(str::to_string);
    Ok(SnapshotRecording { width, height, views, presets, configs, strokes, app_crop, notice })
}

fn dimension(value: &Value, key: &str) -> Result<u32, String> {
    match value.get(key).and_then(Value::as_u64) {
        Some(size) if size >= 1 => Ok(size as u32),
        _ => Err(format!("{key} must be a whole number of at least 1")),
    }
}

fn array<'a>(value: &'a Value, key: &str) -> Result<&'a Vec<Value>, String> {
    value.get(key).and_then(Value::as_array).ok_or_else(|| format!("{key} must be an array"))
}

fn pair_u32(value: &Value) -> Result<[u32; 2], String> {
    let items = value.as_array().filter(|items| items.len() == 2).ok_or("expected a pair of numbers")?;
    let first = items[0].as_u64().ok_or("expected a whole number")? as u32;
    let second = items[1].as_u64().ok_or("expected a whole number")? as u32;
    Ok([first, second])
}

fn float_of(value: &Value, what: &str) -> Result<f32, String> {
    value.as_f64().filter(|number| number.is_finite()).map(|number| number as f32).ok_or_else(|| format!("{what} must be a finite number"))
}

fn parse_view(value: &Value) -> Result<RecordedView, String> {
    let parts = value.as_array().filter(|parts| parts.len() == 2).ok_or("view must be [artboard, backing_scale]")?;
    let rect = parts[0].as_array().filter(|rect| rect.len() == 4).ok_or("artboard must be [x, y, width, height]")?;
    let mut artboard = [0.0f32; 4];
    for (slot, item) in artboard.iter_mut().zip(rect) {
        *slot = float_of(item, "artboard value")?;
    }
    if artboard[2] <= 0.0 || artboard[3] <= 0.0 {
        return Err("artboard width and height must be positive".into());
    }
    Ok(RecordedView { artboard, backing_scale: float_of(&parts[1], "backing scale")? })
}

fn parse_preset(value: &Value) -> Result<PresetRef, String> {
    let id = value.get("id").and_then(Value::as_u64).ok_or("preset id must be a whole number")? as usize;
    let name = value.get("name").and_then(Value::as_str).ok_or("preset name must be a string")?.to_string();
    let file = value.get("file").and_then(Value::as_str).ok_or("preset file must be a string")?.to_string();
    Ok(PresetRef { id, name, file })
}

fn parse_snapshot_stroke(index: usize, value: &Value, view_count: usize, preset_count: usize, config_count: usize) -> Result<SnapshotStroke, String> {
    let fail = |message: String| format!("stroke {index}: {message}");
    let preset = optional_index(value, "preset", preset_count).map_err(fail)?;
    let config = optional_index(value, "config", config_count).map_err(fail)?;
    let seed = value.get("seed").and_then(Value::as_u64).ok_or_else(|| fail("seed must be a whole number".into()))?;
    let rows = value.get("events").and_then(Value::as_array).ok_or_else(|| fail("events must be an array".into()))?;
    let events = rows.iter().enumerate().map(|(event, row)| parse_event(row, view_count).map_err(|e| fail(format!("event {event}: {e}")))).collect::<Result<Vec<_>, _>>()?;
    validate_event_order(&events).map_err(fail)?;
    Ok(SnapshotStroke { seed, preset, config, events })
}

/// An index into a table of `count` entries. `null` is `None`, a stroke with no preset or config.
fn optional_index(value: &Value, key: &str, count: usize) -> Result<Option<usize>, String> {
    match value.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(item) => {
            let position = item.as_u64().ok_or_else(|| format!("{key} must be an index or null"))? as usize;
            if position >= count {
                return Err(format!("{key} {position} is out of range (table has {count})"));
            }
            Ok(Some(position))
        }
    }
}

fn parse_event(row: &Value, view_count: usize) -> Result<SnapshotEvent, String> {
    let items = row.as_array().filter(|items| items.len() == EVENT_FIELDS.len()).ok_or("event must have 10 fields")?;
    let phase = items[0].as_str().ok_or("phase must be a string")?.to_string();
    let view = match &items[9] {
        Value::Null => None,
        item => {
            let position = item.as_u64().ok_or("view must be an index or null")? as usize;
            if position >= view_count {
                return Err(format!("view {position} is out of range (table has {view_count})"));
            }
            Some(position)
        }
    };
    let pressure = float_of(&items[6], "pressure_raw")?;
    if !(0.0..=1.0).contains(&pressure) {
        return Err(format!("pressure {pressure} must be within [0, 1]"));
    }
    Ok(SnapshotEvent {
        phase,
        t: items[1].as_f64().ok_or("time must be a number")?,
        window: [float_of(&items[2], "window_x")?, float_of(&items[3], "window_y")?],
        canvas: [float_of(&items[4], "canvas_x")?, float_of(&items[5], "canvas_y")?],
        pressure_raw: pressure,
        tilt: [float_of(&items[7], "tilt_x")?, float_of(&items[8], "tilt_y")?],
        view,
    })
}

/// A stroke starts with `down`, has `move`s, and ends with `up`. Time never goes backwards.
fn validate_event_order(events: &[SnapshotEvent]) -> Result<(), String> {
    let Some(first) = events.first() else { return Err("has no events".into()) };
    if first.phase != "down" {
        return Err("must start with a down event".into());
    }
    if events.windows(2).any(|pair| pair[1].t < pair[0].t) {
        return Err("time goes backwards".into());
    }
    for (event, sample) in events.iter().enumerate().skip(1) {
        let last = event == events.len() - 1;
        let ok = match sample.phase.as_str() {
            "move" => true,
            "up" => last,
            _ => false,
        };
        if !ok {
            return Err(format!("event {event} phase '{}' is out of order", sample.phase));
        }
    }
    Ok(())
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
