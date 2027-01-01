//! Dev-only replay of a pen recording through the live app, for reproducing bugs in the real window.
//! `SKETCH_REPLAY=<folder or id>` (debug builds only): after startup, the recording's canvas is opened, its preset
//! and config are installed, and each stroke is fed through the same `rust_overlay_*` calls the native pen handlers
//! make, with the recorded timestamps, pressure and tilt, slept for in real time. It never writes to the recording or
//! to any saved brush. Unset: nothing runs.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde_json::Value;
use sketch_core::brush::config_json::apply_config_json;
use sketch_core::brush::preset_files::load_brush_from_files;
use sketch_core::BrushConfig;

use crate::brush_commands::{install_engine_config, rust_overlay_begin_stroke_tilt_dirty, rust_overlay_end_stroke_dirty, rust_overlay_init, rust_overlay_paint_event_tilt_dirty, GLOBAL_SESSION};

/// Delay after setup, so the window, overlay and GPU surface exist before the first stroke.
const START_DELAY: Duration = Duration::from_secs(5);

/// The replay folder named by `SKETCH_REPLAY`, or `None`. A bare id resolves under the recorder's folder.
pub fn requested() -> Option<PathBuf> {
    if !cfg!(debug_assertions) {
        return None;
    }
    let value = std::env::var("SKETCH_REPLAY").ok().filter(|value| !value.is_empty())?;
    let path = PathBuf::from(&value);
    if path.is_absolute() || value.contains('/') {
        return Some(path);
    }
    Some(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../test-brushes/_recordings").join(value))
}

/// Starts the replay on its own thread. Called once from setup.
pub fn spawn_from_env() {
    let Some(folder) = requested() else { return };
    eprintln!("[replay] SKETCH_REPLAY: will replay {} in {:?}", folder.display(), START_DELAY);
    std::thread::spawn(move || {
        std::thread::sleep(START_DELAY);
        match replay_folder(&folder) {
            Ok(()) => eprintln!("[replay] finished"),
            Err(error) => eprintln!("[replay] failed: {error}"),
        }
    });
}

/// One painted row of a recording: time (absolute seconds), canvas point, raw pressure and tilt.
struct Row {
    time: f64,
    canvas: (f32, f32),
    pressure: f32,
    tilt: (f32, f32),
}

/// One stroke ready to feed: its config, zoom, and rows (the up event is left to `end`).
struct StrokeReplay {
    preset_id: String,
    config: BrushConfig,
    canvas_px_per_point: f32,
    rows: Vec<Row>,
}

fn number(value: &Value, what: &str) -> Result<f64, String> {
    value.as_f64().ok_or_else(|| format!("{what} is not a number"))
}

fn row_from(event: &Value) -> Result<Row, String> {
    Ok(Row {
        time: number(&event[1], "time")?,
        canvas: (number(&event[4], "canvas x")? as f32, number(&event[5], "canvas y")? as f32),
        pressure: number(&event[6], "pressure")? as f32,
        tilt: (number(&event[7], "tilt x")? as f32, number(&event[8], "tilt y")? as f32),
    })
}

/// Loads one stroke's preset from the snapshot and applies the recorded config JSON, as the recorder saw it.
fn load_stroke(folder: &Path, json: &Value, stroke: &Value, base: &BrushConfig) -> Result<StrokeReplay, String> {
    let preset_id = stroke["preset"].as_u64().ok_or("stroke has no preset")?;
    let config_index = stroke["config"].as_u64().ok_or("stroke has no config")? as usize;
    let preset = json["presets"].as_array().ok_or("presets missing")?.iter().find(|preset| preset["id"].as_u64() == Some(preset_id)).ok_or("preset not in recording")?;
    let file = preset["file"].as_str().ok_or("preset has no file")?;
    let dir = folder.join("snapshot").join(preset_id.to_string());
    let loaded = load_brush_from_files(&folder.join(file), &dir.join("brushes"), &dir.join("patterns"), base).map_err(|error| format!("cannot load preset {preset_id}: {error}"))?;
    let mut config = loaded.config;
    let configs = json["configs"].as_array().ok_or("configs missing")?;
    apply_config_json(&mut config, configs.get(config_index).ok_or("config index out of range")?)?;
    let events = stroke["events"].as_array().ok_or("events missing")?;
    let rows = events.iter().filter(|event| event[0] != "up").map(row_from).collect::<Result<Vec<_>, _>>()?;
    let views = json["views"].as_array().ok_or("views missing")?;
    let first_view = events.first().and_then(|event| event[9].as_u64());
    let canvas_px_per_point = zoom_for(number(&json["width"], "width")? as f32, views, first_view);
    Ok(StrokeReplay { preset_id: preset_id.to_string(), config, canvas_px_per_point, rows })
}

/// Canvas pixels per window point for a recorded view: canvas width over artboard width, or 1.0 without a view.
fn zoom_for(canvas_width: f32, views: &[Value], view_index: Option<u64>) -> f32 {
    let artboard_width = view_index.and_then(|index| views.get(index as usize)).and_then(|view| view[0][2].as_f64());
    match artboard_width {
        Some(width) if width > 0.0 => canvas_width / width as f32,
        _ => 1.0,
    }
}

fn replay_folder(folder: &Path) -> Result<(), String> {
    let text = std::fs::read_to_string(folder.join("strokes.json")).map_err(|error| format!("cannot read {}: {error}", folder.display()))?;
    let json: Value = serde_json::from_str(&text).map_err(|error| format!("strokes.json: {error}"))?;
    let width = number(&json["width"], "width")? as u32;
    let height = number(&json["height"], "height")? as u32;
    let base = {
        let guard = GLOBAL_SESSION.lock().unwrap();
        guard.as_ref().map(|session| session.engine.config.clone()).ok_or("native brush engine is not running")?
    };
    let strokes = json["strokes"].as_array().ok_or("strokes missing")?;
    let replays = strokes.iter().map(|stroke| load_stroke(folder, &json, stroke, &base)).collect::<Result<Vec<_>, _>>()?;
    rust_overlay_init(width, height);
    #[cfg(target_os = "macos")]
    crate::gpu_stroke::warm_up();
    for replay in &replays {
        play_stroke(replay)?;
    }
    Ok(())
}

/// Feeds one stroke with the recorded timing. Sleeps until each row's time, relative to the stroke's first row.
fn play_stroke(replay: &StrokeReplay) -> Result<(), String> {
    install_engine_config(replay.config.clone(), &replay.preset_id)?;
    {
        let mut guard = GLOBAL_SESSION.lock().unwrap();
        let session = guard.as_mut().ok_or("native brush engine is not running")?;
        session.engine.set_canvas_px_per_point(replay.canvas_px_per_point);
    }
    let start = replay.rows.first().ok_or("stroke has no rows")?.time;
    let began = Instant::now();
    for (index, row) in replay.rows.iter().enumerate() {
        let due = Duration::from_secs_f64((row.time - start).max(0.0));
        if let Some(wait) = due.checked_sub(began.elapsed()) {
            std::thread::sleep(wait);
        }
        let (x, y) = row.canvas;
        let (tilt_x, tilt_y) = row.tilt;
        let null = std::ptr::null_mut();
        if index == 0 {
            rust_overlay_begin_stroke_tilt_dirty(x, y, row.pressure, row.time, tilt_x, tilt_y, null, null, null, null);
        } else {
            rust_overlay_paint_event_tilt_dirty(x, y, row.pressure, row.time, tilt_x, tilt_y, null, null, null, null);
        }
    }
    rust_overlay_end_stroke_dirty(std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut());
    Ok(())
}
