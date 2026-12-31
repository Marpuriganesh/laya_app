//! Loads a version 2 recording (`strokes.json` + `snapshot/`) the way the lab's snapshot replay does:
//! each stroke gets its own preset from the snapshot, the recorded config JSON, its seed, the zoom it had,
//! and the pressure curve. Only down and move events are painted; up ends the stroke.

use std::path::Path;

use serde_json::Value;
use sketch_core::brush::config_json::apply_config_json;
use sketch_core::brush::preset_files::load_brush_from_files;
use sketch_core::brush::preset_load::LoadedBrush;
use sketch_core::stroke::{apply_pressure_lut, stroke_event_time_seconds};
use sketch_core::{BrushConfig, StrokeEvent};

/// Same floor the lab and the app use: a pressure at or below this means "no pressure" (a mouse).
const MOUSE_PRESSURE_FALLBACK_LIMIT: f32 = 0.001;

/// One stroke, ready for the engine.
pub struct StrokeInput {
    pub config: BrushConfig,
    pub seed: u64,
    /// Canvas pixels per window point, from the stroke's first view. 1.0 when none.
    pub canvas_px_per_point: f32,
    pub events: Vec<StrokeEvent>,
}

/// A whole recording: canvas size and its strokes in order.
pub struct Take {
    pub width: u32,
    pub height: u32,
    pub strokes: Vec<StrokeInput>,
}

fn number(value: &Value, what: &str) -> Result<f64, String> {
    value.as_f64().ok_or_else(|| format!("{what} is not a number"))
}

/// Loads every stroke in `folder`. Brush presets are read from the snapshot, never the library.
pub fn load_take(folder: &Path) -> Result<Take, String> {
    let text = std::fs::read_to_string(folder.join("strokes.json")).map_err(|error| format!("cannot read {}: {error}", folder.display()))?;
    let json: Value = serde_json::from_str(&text).map_err(|error| format!("strokes.json: {error}"))?;
    let width = number(&json["width"], "width")? as u32;
    let height = number(&json["height"], "height")? as u32;
    let configs = json["configs"].as_array().ok_or("configs missing")?;
    let views = json["views"].as_array().ok_or("views missing")?;
    let base = BrushConfig::native_app_default();
    let mut strokes = Vec::new();
    for stroke in json["strokes"].as_array().ok_or("strokes missing")? {
        let preset_id = stroke["preset"].as_u64().ok_or("stroke has no preset")?;
        let config_index = stroke["config"].as_u64().ok_or("stroke has no config")? as usize;
        let loaded = load_snapshot_brush(folder, &json, preset_id, &base)?;
        let mut config = loaded.config.clone();
        apply_config_json(&mut config, configs.get(config_index).ok_or("config index out of range")?)?;
        let seed = stroke["seed"].as_u64().ok_or("stroke has no seed")?;
        let painted: Vec<&Value> = stroke["events"].as_array().ok_or("events missing")?.iter().filter(|event| event[0] != "up").collect();
        let first = painted.first().ok_or("stroke has no down event")?;
        let canvas_px_per_point = zoom_for(width, views, first[9].as_u64());
        let events = to_events(&painted, &config);
        strokes.push(StrokeInput { config, seed, canvas_px_per_point, events });
    }
    Ok(Take { width, height, strokes })
}

/// Loads `snapshot/<id>/` brushes and patterns for the preset `id`, and its `.kpp`.
fn load_snapshot_brush(folder: &Path, json: &Value, preset_id: u64, base: &BrushConfig) -> Result<LoadedBrush, String> {
    let preset = json["presets"].as_array().ok_or("presets missing")?.iter().find(|preset| preset["id"].as_u64() == Some(preset_id)).ok_or("preset not in recording")?;
    let file = preset["file"].as_str().ok_or("preset has no file")?;
    let dir = folder.join("snapshot").join(preset_id.to_string());
    load_brush_from_files(&folder.join(file), &dir.join("brushes"), &dir.join("patterns"), base).map_err(|error| format!("cannot load preset {preset_id}: {error}"))
}

/// Canvas pixels per window point for a view: canvas width over the artboard width, or 1.0 without a view.
fn zoom_for(canvas_width: u32, views: &[Value], view_index: Option<u64>) -> f32 {
    let artboard_width = view_index.and_then(|index| views.get(index as usize)).and_then(|view| view[0][2].as_f64());
    match artboard_width {
        Some(width) if width > 0.0 => canvas_width as f32 / width as f32,
        _ => 1.0,
    }
}

/// Recorded rows to engine events. Time is stroke-relative; the pressure curve is applied by the caller.
fn to_events(rows: &[&Value], config: &BrushConfig) -> Vec<StrokeEvent> {
    let start = rows[0][1].as_f64().unwrap_or(0.0);
    rows.iter()
        .map(|row| {
            let raw = row[6].as_f64().unwrap_or(0.0) as f32;
            let pressure = if raw <= MOUSE_PRESSURE_FALLBACK_LIMIT { 1.0 } else { raw };
            let pressure = config.pressure_lut.as_ref().map_or(pressure, |lut| apply_pressure_lut(lut, pressure));
            let time = stroke_event_time_seconds(row[1].as_f64().unwrap_or(start), start);
            StrokeEvent::with_tilt(row[4].as_f64().unwrap_or(0.0) as f32, row[5].as_f64().unwrap_or(0.0) as f32, pressure, time, row[7].as_f64().unwrap_or(0.0) as f32, row[8].as_f64().unwrap_or(0.0) as f32)
        })
        .collect()
}
