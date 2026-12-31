//! Replays a recording folder through the app's engine path. Each recorded stroke (pen-down to pen-up)
//! runs on one shared canvas with its own engine, seed, LUT, settings and dynamics overrides. The
//! output is `render.png`, `replay_report.json`, and a pixel comparison with the app's `app.png`.
//!
//! Usage: `brush_lab --replay <recording-folder> [--out DIR] [--brushes DIR] [--patterns DIR]`.
//! Run from the repo root so the default `resources/` folders resolve.

use std::collections::HashMap;
use std::fs;
use std::io::BufReader;
use std::path::{Path, PathBuf};

use serde::Serialize;
use serde_json::Value;
use sketch_core::brush::preset_files::load_brush_from_files;
use sketch_core::brush::config_json::apply_config_json;
use sketch_core::brush::preset_load::LoadedBrush;
use sketch_core::brush::{DynamicsCalculationMode, DynamicsCurve, SensorType};
use sketch_core::stroke::{MovingAverageConfig, PullStringConfig};
use sketch_core::{BrushConfig, CompositeStack, PixelBrushEngine};

use crate::paint::{DabRow, PaintOutcome, configure, paint_stroke_into};
use crate::recording::{AppCrop, ParsedRecording, RecordedSettings, RecordedStroke, Recording, SnapshotRecording, parse_recording_any};
use crate::report::write_render_png;
use crate::stroke_file::{InputEvent, StrokeFile};

/// Pressure at or below this is treated as "no pressure reported" (a mouse), as the native overlay does.
const MOUSE_PRESSURE_FALLBACK_LIMIT: f32 = 0.001;
/// A recorded canvas point must match window -> canvas mapping within this many canvas pixels.
const MAPPING_TOLERANCE_PX: f32 = 0.05;
/// Mismatches listed in the report. The count is always exact.
const MAX_LISTED_MISMATCHES: usize = 50;

#[derive(Debug)]
struct ReplayArgs {
    recording: PathBuf,
    out: Option<PathBuf>,
    brushes: PathBuf,
    patterns: PathBuf,
}

#[derive(Debug, Serialize)]
pub struct StrokeReport {
    pub index: usize,
    pub preset_path: String,
    pub seed: u64,
    pub input_events: usize,
    pub pressure_raw_min: f32,
    pub pressure_raw_max: f32,
    pub pressure_engine_min: f32,
    pub pressure_engine_max: f32,
    pub dab_count: usize,
    pub dab_diameter_min: f32,
    pub dab_diameter_max: f32,
    pub dab_opacity_min: f32,
    pub dab_opacity_max: f32,
    /// Every dab the engine stamped, in order, for diagnosing single spots.
    pub dabs: Vec<DabRow>,
}

/// One recorded event whose canvas point disagrees with its window point under its recorded view.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Mismatch {
    pub stroke: usize,
    pub event: usize,
    pub reason: String,
    pub recorded_canvas: [f32; 2],
    pub expected_canvas: Option<[f32; 2]>,
}

/// Window point -> canvas point checks. Legacy takes have no views, so they report `checked: 0`.
#[derive(Debug, Default, Serialize)]
pub struct MappingReport {
    pub checked: usize,
    pub mismatch_count: usize,
    pub max_error_px: f32,
    pub mismatches: Vec<Mismatch>,
}

#[derive(Debug, Serialize, PartialEq)]
pub struct PixelDiff {
    pub total_pixels: usize,
    pub differing_pixels: usize,
    pub mean_abs_channel_diff: f64,
    pub max_abs_channel_diff: u8,
}

/// Entry point for `--replay`. `args` is everything after the flag.
pub fn run(args: &[String]) -> Result<String, String> {
    let parsed = parse_replay_args(args)?;
    let text = fs::read_to_string(parsed.recording.join("strokes.json"))
        .map_err(|error| format!("cannot read {}: {error}", parsed.recording.display()))?;
    // Version 2 replays from its own snapshot; legacy takes still use the library preset they name.
    let (replay, width, height, app_crop) = match parse_recording_any(&text)? {
        ParsedRecording::Snapshot(recording) => {
            let replay = replay_snapshot(&parsed.recording, &recording)?;
            (replay, recording.width, recording.height, recording.app_crop)
        }
        ParsedRecording::Legacy(recording) => {
            let replay = replay_recording(&recording, &parsed.brushes, &parsed.patterns)?;
            (replay, recording.width, recording.height, None)
        }
    };
    let out = parsed.out.unwrap_or_else(|| parsed.recording.join("replay"));
    fs::create_dir_all(&out).map_err(|error| format!("cannot create {}: {error}", out.display()))?;
    let render_path = out.join("render.png");
    let render = PaintOutcome { width, height, pixels: replay.pixels.clone(), events: Vec::new(), dabs: Vec::new(), total_ms: 0.0 };
    write_render_png(&render_path, &render).map_err(|error| format!("cannot write {}: {error}", render_path.display()))?;
    let comparison = compare_with_app(&parsed.recording.join("app.png"), (width, height), app_crop, &replay.pixels)?;
    let report = serde_json::json!({ "strokes": replay.strokes, "mapping": replay.mapping, "comparison": comparison });
    let json = serde_json::to_string_pretty(&report).map_err(|error| error.to_string())?;
    fs::write(out.join("replay_report.json"), json).map_err(|error| error.to_string())?;
    Ok(summary(&replay.strokes, &replay.mapping, comparison.as_ref(), &out))
}

/// Window point -> canvas point, the same arithmetic as `canvasPointFromWindowPoint` in `native_overlay.m`:
/// x grows with the artboard scale, and y is flipped because window y grows upward and canvas y downward.
pub fn window_to_canvas(window: [f32; 2], artboard: [f32; 4], canvas_width: u32, canvas_height: u32) -> [f32; 2] {
    let [left, bottom, width, height] = artboard;
    let scale_x = canvas_width as f32 / width;
    let scale_y = canvas_height as f32 / height;
    [(window[0] - left) * scale_x, (height - (window[1] - bottom)) * scale_y]
}

fn parse_replay_args(args: &[String]) -> Result<ReplayArgs, String> {
    let recording = PathBuf::from(args.first().ok_or("--replay needs a recording folder")?);
    let mut out = None;
    let mut brushes = PathBuf::from("resources/brushes");
    let mut patterns = PathBuf::from("resources/patterns");
    let mut iter = args[1..].iter();
    while let Some(flag) = iter.next() {
        let value = iter.next().ok_or_else(|| format!("{flag} needs a value"))?;
        match flag.as_str() {
            "--out" => out = Some(PathBuf::from(value)),
            "--brushes" => brushes = PathBuf::from(value),
            "--patterns" => patterns = PathBuf::from(value),
            other => return Err(format!("unknown argument {other}")),
        }
    }
    Ok(ReplayArgs { recording, out, brushes, patterns })
}

struct Replay {
    pixels: Vec<u8>,
    strokes: Vec<StrokeReport>,
    mapping: MappingReport,
}

/// Paints every stroke in order on one canvas, the way the app keeps one canvas across strokes.
fn replay_recording(recording: &Recording, brushes: &Path, patterns: &Path) -> Result<Replay, String> {
    let mut stack = CompositeStack::with_background(recording.width, recording.height, [255, 255, 255, 255], true);
    let base = BrushConfig::native_app_default();
    let mut brush_cache: HashMap<String, LoadedBrush> = HashMap::new();
    let mut reports = Vec::with_capacity(recording.strokes.len());
    for (index, stroke) in recording.strokes.iter().enumerate() {
        let preset = stroke.settings.preset_path.clone().ok_or_else(|| format!("stroke {index} has no brush preset recorded"))?;
        if !brush_cache.contains_key(&preset) {
            let loaded = load_brush_from_files(Path::new(&preset), brushes, patterns, &base).map_err(|error| format!("cannot load {preset}: {error}"))?;
            brush_cache.insert(preset.clone(), loaded);
        }
        let loaded = &brush_cache[&preset];
        if !loaded.engine_supported {
            return Err(format!("stroke {index}: brush {preset} is not supported by the engine"));
        }
        let stroke_file = to_stroke_file(recording, stroke);
        let config = stroke_config(loaded.config.clone(), &stroke.settings)?;
        let mut engine = PixelBrushEngine::new(configure(config, &stroke_file));
        let lut = stroke.settings.pressure_lut.as_ref().map(|values| lut_array(values));
        let mut outcome = PaintOutcome { width: recording.width, height: recording.height, pixels: Vec::new(), events: Vec::new(), dabs: Vec::new(), total_ms: 0.0 };
        paint_stroke_into(&mut engine, &mut stack, lut, &stroke_file, &mut outcome);
        let raw = stroke.events.iter().filter(|sample| sample.phase != "up").map(|sample| sample.pressure_raw);
        reports.push(stroke_report(index, &preset, stroke.seed, raw, stroke.events.len(), &outcome));
    }
    Ok(Replay { pixels: stack.get_display_pixels().to_vec(), strokes: reports, mapping: MappingReport::default() })
}

/// Replays a version 2 take from its own copies in `folder`. The library is never read.
fn replay_snapshot(folder: &Path, recording: &SnapshotRecording) -> Result<Replay, String> {
    let mut stack = CompositeStack::with_background(recording.width, recording.height, [255, 255, 255, 255], true);
    let base = BrushConfig::native_app_default();
    let mut brush_cache: HashMap<usize, (bool, BrushConfig)> = HashMap::new();
    let mut reports = Vec::with_capacity(recording.strokes.len());
    let mut mapping = MappingReport::default();
    for (index, stroke) in recording.strokes.iter().enumerate() {
        let preset_id = stroke.preset.ok_or_else(|| format!("stroke {index} has no brush preset"))?;
        if !brush_cache.contains_key(&preset_id) {
            brush_cache.insert(preset_id, load_snapshot_brush(folder, recording, preset_id, &base)?);
        }
        let (supported, loaded_config) = &brush_cache[&preset_id];
        if !supported {
            return Err(format!("stroke {index}: brush {preset_id} is not supported by the engine"));
        }
        let config_index = stroke.config.ok_or_else(|| format!("stroke {index} has no brush config"))?;
        let mut config = loaded_config.clone();
        apply_config_json(&mut config, &recording.configs[config_index]).map_err(|error| format!("stroke {index} config: {error}"))?;
        let stroke_file = snapshot_stroke_file(recording, stroke, &config);
        let lut = config.pressure_lut.as_ref().map(|values| **values);
        let mut engine = PixelBrushEngine::new(configure(config, &stroke_file));
        engine.set_canvas_px_per_point(stroke_canvas_px_per_point(recording, stroke));
        let mut outcome = PaintOutcome { width: recording.width, height: recording.height, pixels: Vec::new(), events: Vec::new(), dabs: Vec::new(), total_ms: 0.0 };
        paint_stroke_into(&mut engine, &mut stack, lut, &stroke_file, &mut outcome);
        let preset_file = recording.presets.iter().find(|preset| preset.id == preset_id).map(|preset| preset.file.clone()).unwrap_or_default();
        let raw = stroke.events.iter().filter(|event| event.phase != "up").map(|event| event.pressure_raw);
        reports.push(stroke_report(index, &preset_file, stroke.seed, raw, stroke.events.len(), &outcome));
        check_mapping(recording, index, stroke, &mut mapping);
    }
    Ok(Replay { pixels: stack.get_display_pixels().to_vec(), strokes: reports, mapping })
}

/// The zoom the app had for a stroke: canvas pixels per window point, from the stroke's first recorded view.
/// A stroke with no view, or a view with no width, uses 1.0, as the engine does by default.
fn stroke_canvas_px_per_point(recording: &SnapshotRecording, stroke: &crate::recording::SnapshotStroke) -> f32 {
    let view = stroke.events.first().and_then(|event| event.view).and_then(|position| recording.views.get(position));
    match view {
        Some(view) if view.artboard[2] > 0.0 => recording.width as f32 / view.artboard[2],
        _ => 1.0,
    }
}

/// Loads a preset from its snapshot folder `snapshot/<id>/`. Returns whether the engine supports it and its config.
fn load_snapshot_brush(folder: &Path, recording: &SnapshotRecording, preset_id: usize, base: &BrushConfig) -> Result<(bool, BrushConfig), String> {
    let preset = recording.presets.iter().find(|preset| preset.id == preset_id).ok_or_else(|| format!("preset {preset_id} is not in the recording"))?;
    let kpp = folder.join(&preset.file);
    let dir = folder.join("snapshot").join(preset_id.to_string());
    let loaded = load_brush_from_files(&kpp, &dir.join("brushes"), &dir.join("patterns"), base).map_err(|error| format!("cannot load {}: {error}", kpp.display()))?;
    Ok((loaded.engine_supported, loaded.config))
}

/// The engine input for a snapshot stroke: canvas points, with the stabilizers the config holds.
fn snapshot_stroke_file(recording: &SnapshotRecording, stroke: &crate::recording::SnapshotStroke, config: &BrushConfig) -> StrokeFile {
    let events = stroke
        .events
        .iter()
        .filter(|event| event.phase != "up")
        .map(|event| InputEvent {
            x: event.canvas[0],
            y: event.canvas[1],
            pressure: if event.pressure_raw <= MOUSE_PRESSURE_FALLBACK_LIMIT { 1.0 } else { event.pressure_raw },
            t: event.t,
            tilt_x: event.tilt[0],
            tilt_y: event.tilt[1],
        })
        .collect();
    StrokeFile {
        width: recording.width,
        height: recording.height,
        color: None,
        size: None,
        seed: stroke.seed,
        pressure_curve: None,
        moving_average: config.moving_average,
        pull_string: config.pull_string.clone(),
        events,
    }
}

/// Checks every event's canvas point against its window point under the event's recorded view.
fn check_mapping(recording: &SnapshotRecording, stroke_index: usize, stroke: &crate::recording::SnapshotStroke, mapping: &mut MappingReport) {
    for (event_index, event) in stroke.events.iter().enumerate() {
        mapping.checked += 1;
        let view = event.view.and_then(|position| recording.views.get(position));
        let (reason, expected) = match view {
            None => ("no view recorded for this event".to_string(), None),
            Some(view) => {
                let expected = window_to_canvas(event.window, view.artboard, recording.width, recording.height);
                let error = (expected[0] - event.canvas[0]).abs().max((expected[1] - event.canvas[1]).abs());
                mapping.max_error_px = mapping.max_error_px.max(error);
                if error <= MAPPING_TOLERANCE_PX {
                    continue;
                }
                (format!("canvas point is {error:.3} px away from the window point under its view"), Some(expected))
            }
        };
        mapping.mismatch_count += 1;
        if mapping.mismatches.len() < MAX_LISTED_MISMATCHES {
            mapping.mismatches.push(Mismatch { stroke: stroke_index, event: event_index, reason, recorded_canvas: event.canvas, expected_canvas: expected });
        }
    }
}

/// Puts a cropped RGBA image at `offset` on a paper-coloured canvas. Out-of-bounds placement is an error.
pub fn place_on_paper(crop: &[u8], crop_size: [u32; 2], offset: [u32; 2], canvas: (u32, u32)) -> Result<Vec<u8>, String> {
    let [crop_w, crop_h] = crop_size;
    let (canvas_w, canvas_h) = canvas;
    if offset[0] + crop_w > canvas_w || offset[1] + crop_h > canvas_h {
        return Err(format!("app.png crop {crop_w}x{crop_h} at {},{} does not fit the {canvas_w}x{canvas_h} canvas", offset[0], offset[1]));
    }
    if crop.len() != crop_w as usize * crop_h as usize * 4 {
        return Err("app.png crop size does not match its pixels".into());
    }
    let mut full = [255u8, 255, 255, 255].repeat(canvas_w as usize * canvas_h as usize);
    for row in 0..crop_h as usize {
        let source = row * crop_w as usize * 4;
        let target = ((offset[1] as usize + row) * canvas_w as usize + offset[0] as usize) * 4;
        full[target..target + crop_w as usize * 4].copy_from_slice(&crop[source..source + crop_w as usize * 4]);
    }
    Ok(full)
}

/// Builds the stroke input: down and move events only. The up event ends the stroke, as `handleMouseUp` does.
fn to_stroke_file(recording: &Recording, stroke: &RecordedStroke) -> StrokeFile {
    let settings = &stroke.settings;
    let events = stroke
        .events
        .iter()
        .filter(|sample| sample.phase != "up")
        .map(|sample| InputEvent {
            x: sample.x,
            y: sample.y,
            pressure: if sample.pressure_raw <= MOUSE_PRESSURE_FALLBACK_LIMIT { 1.0 } else { sample.pressure_raw },
            t: sample.t,
            tilt_x: sample.tilt_x,
            tilt_y: sample.tilt_y,
        })
        .collect();
    let pull = &settings.pull_string;
    let moving = &settings.moving_average;
    StrokeFile {
        width: recording.width,
        height: recording.height,
        color: None,
        size: None,
        seed: stroke.seed,
        pressure_curve: None,
        moving_average: MovingAverageConfig { enabled: moving.enabled, window_ms: moving.window_ms, velocity_multiplier: moving.velocity_multiplier, weight: moving.weight },
        pull_string: PullStringConfig {
            enabled: pull.enabled,
            max_string_length: pull.max_string_length,
            velocity_multiplier: pull.velocity_multiplier,
            catch_up_speed: pull.catch_up_speed,
            base_deadzone: pull.base_deadzone,
            connect_to_tip_on_release: pull.connect_to_tip_on_release,
            pressure_smoothing: pull.pressure_smoothing,
            weight: pull.weight,
        },
        events,
    }
}

/// Applies the recorded size, opacity, flow, LUT and dynamics overrides on top of the loaded preset.
fn stroke_config(mut config: BrushConfig, settings: &RecordedSettings) -> Result<BrushConfig, String> {
    config.diameter = settings.diameter;
    config.opacity = settings.opacity;
    config.flow = settings.flow;
    config.pressure_lut = settings.pressure_lut.as_ref().map(|values| Box::new(lut_array(values)));
    for op in &settings.dynamics_ops {
        apply_dynamics_op(&mut config, op)?;
    }
    Ok(config)
}

/// Mirrors the Tauri dynamics commands: `mapping` uses the LUT only when enabled with 256 values.
fn apply_dynamics_op(config: &mut BrushConfig, op: &Value) -> Result<(), String> {
    let text = |key: &str| op.get(key).and_then(Value::as_str).unwrap_or_default().to_string();
    match op.get("op").and_then(Value::as_str) {
        Some("mapping") => {
            let enabled = op.get("enabled").and_then(Value::as_bool).unwrap_or(false);
            let lut: Vec<f32> = op.get("lut").and_then(Value::as_array).map(|values| values.iter().filter_map(|v| v.as_f64().map(|f| f as f32)).collect()).unwrap_or_default();
            let min_output = op.get("min_output").and_then(Value::as_f64).unwrap_or(0.0) as f32;
            let max_output = op.get("max_output").and_then(Value::as_f64).unwrap_or(1.0) as f32;
            let (active, curve) = if enabled && lut.len() == 256 { (true, DynamicsCurve::from_lut(lut_array(&lut))) } else { (false, DynamicsCurve::linear()) };
            config.dynamics.set_sensor_mapping(&text("param"), SensorType::from_str(&text("sensor")), active, min_output, max_output, curve);
            Ok(())
        }
        Some("calc_mode") => {
            config.dynamics.set_calculation_mode(&text("param"), DynamicsCalculationMode::from_str(&text("mode")));
            Ok(())
        }
        Some("clear") => {
            config.dynamics.clear();
            Ok(())
        }
        other => Err(format!("unknown dynamics op {other:?}")),
    }
}

fn lut_array(values: &[f32]) -> [f32; 256] {
    let mut lut = [0.0f32; 256];
    lut.copy_from_slice(&values[..256]);
    lut
}

fn stroke_report(index: usize, preset: &str, seed: u64, raw_pressures: impl Iterator<Item = f32>, input_events: usize, outcome: &PaintOutcome) -> StrokeReport {
    let (raw_min, raw_max) = min_max(raw_pressures);
    let (engine_min, engine_max) = min_max(outcome.events.iter().map(|row| row.pressure_engine));
    let (diameter_min, diameter_max) = min_max(outcome.dabs.iter().map(|dab| dab.diameter));
    let (opacity_min, opacity_max) = min_max(outcome.dabs.iter().map(|dab| dab.opacity));
    StrokeReport {
        index,
        preset_path: preset.to_string(),
        seed,
        input_events,
        pressure_raw_min: raw_min,
        pressure_raw_max: raw_max,
        pressure_engine_min: engine_min,
        pressure_engine_max: engine_max,
        dab_count: outcome.dabs.len(),
        dab_diameter_min: diameter_min,
        dab_diameter_max: diameter_max,
        dab_opacity_min: opacity_min,
        dab_opacity_max: opacity_max,
        dabs: outcome.dabs.clone(),
    }
}

/// Smallest and largest value; `(0, 0)` when empty.
pub fn min_max(values: impl Iterator<Item = f32>) -> (f32, f32) {
    values.fold(None, |range: Option<(f32, f32)>, value| match range {
        None => Some((value, value)),
        Some((low, high)) => Some((low.min(value), high.max(value))),
    })
    .unwrap_or((0.0, 0.0))
}

/// Compares two RGBA8 buffers of equal length. Mean is over all channel values.
pub fn compare_pixels(replay: &[u8], app: &[u8]) -> Result<PixelDiff, String> {
    if replay.len() != app.len() || replay.len() % 4 != 0 {
        return Err(format!("pixel buffers differ in size: {} vs {} bytes", replay.len(), app.len()));
    }
    let mut differing = 0usize;
    let mut total_diff = 0u64;
    let mut max_diff = 0u8;
    for (pixel_a, pixel_b) in replay.chunks_exact(4).zip(app.chunks_exact(4)) {
        if pixel_a != pixel_b {
            differing += 1;
        }
        for (a, b) in pixel_a.iter().zip(pixel_b) {
            let diff = a.abs_diff(*b);
            total_diff += u64::from(diff);
            max_diff = max_diff.max(diff);
        }
    }
    let channels = replay.len().max(1);
    Ok(PixelDiff { total_pixels: replay.len() / 4, differing_pixels: differing, mean_abs_channel_diff: total_diff as f64 / channels as f64, max_abs_channel_diff: max_diff })
}

/// Reads the app's RGBA8 PNG and compares it with the replay. A cropped `app.png` is placed back at its
/// offset on a paper canvas first. `None` when the recording has no app.png.
fn compare_with_app(app_path: &Path, canvas: (u32, u32), crop: Option<AppCrop>, replay_pixels: &[u8]) -> Result<Option<PixelDiff>, String> {
    if !app_path.exists() {
        return Ok(None);
    }
    let file = fs::File::open(app_path).map_err(|error| format!("cannot open {}: {error}", app_path.display()))?;
    let mut reader = png::Decoder::new(BufReader::new(file)).read_info().map_err(|error| format!("{}: {error}", app_path.display()))?;
    let buffer_len = reader.output_buffer_size().ok_or("app.png is too large to read")?;
    let mut buffer = vec![0u8; buffer_len];
    let info = reader.next_frame(&mut buffer).map_err(|error| format!("{}: {error}", app_path.display()))?;
    if info.color_type != png::ColorType::Rgba || info.bit_depth != png::BitDepth::Eight {
        return Err(format!("{} must be 8-bit RGBA", app_path.display()));
    }
    let pixels = &buffer[..info.buffer_size()];
    let app_canvas = match crop {
        Some(crop) => {
            if crop.size != [info.width, info.height] {
                return Err(format!("app.png is {}x{}, recording says the crop is {}x{}", info.width, info.height, crop.size[0], crop.size[1]));
            }
            place_on_paper(pixels, crop.size, crop.offset, canvas)?
        }
        None => {
            if (info.width, info.height) != canvas {
                return Err(format!("app.png is {}x{}, recording canvas is {}x{}", info.width, info.height, canvas.0, canvas.1));
            }
            pixels.to_vec()
        }
    };
    compare_pixels(replay_pixels, &app_canvas).map(Some)
}

fn summary(strokes: &[StrokeReport], mapping: &MappingReport, comparison: Option<&PixelDiff>, out: &Path) -> String {
    let mut lines: Vec<String> = strokes
        .iter()
        .map(|s| {
            format!(
                "stroke {}: {} events, raw pressure {:.3}..{:.3}, {} dabs, diameter {:.2}..{:.2}, opacity {:.3}..{:.3}",
                s.index, s.input_events, s.pressure_raw_min, s.pressure_raw_max, s.dab_count, s.dab_diameter_min, s.dab_diameter_max, s.dab_opacity_min, s.dab_opacity_max
            )
        })
        .collect();
    lines.push(format!("window -> canvas: {} events checked, {} mismatches, max error {:.3} px", mapping.checked, mapping.mismatch_count, mapping.max_error_px));
    lines.push(match comparison {
        Some(diff) => format!(
            "vs app.png: {} of {} pixels differ, mean channel diff {:.3}, max {}",
            diff.differing_pixels, diff.total_pixels, diff.mean_abs_channel_diff, diff.max_abs_channel_diff
        ),
        None => "vs app.png: no app.png in recording".to_string(),
    });
    lines.push(format!("wrote {}", out.display()));
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn min_max_of_empty_and_values() {
        assert_eq!(min_max(std::iter::empty()), (0.0, 0.0));
        assert_eq!(min_max([0.3f32, -1.0, 2.5].into_iter()), (-1.0, 2.5));
    }

    #[test]
    fn identical_buffers_have_no_difference() {
        let pixels = [1u8, 2, 3, 255, 4, 5, 6, 255];
        let diff = compare_pixels(&pixels, &pixels).unwrap();
        assert_eq!(diff, PixelDiff { total_pixels: 2, differing_pixels: 0, mean_abs_channel_diff: 0.0, max_abs_channel_diff: 0 });
    }

    #[test]
    fn differences_are_counted_per_pixel_and_per_channel() {
        let replay = [0u8, 0, 0, 0, 0, 0, 0, 0];
        let app = [10u8, 0, 0, 0, 0, 0, 0, 0];
        let diff = compare_pixels(&replay, &app).unwrap();
        assert_eq!(diff.differing_pixels, 1);
        assert_eq!(diff.max_abs_channel_diff, 10);
        assert!((diff.mean_abs_channel_diff - 1.25).abs() < 1e-9);
    }

    #[test]
    fn mismatched_or_partial_pixel_buffers_are_errors() {
        assert!(compare_pixels(&[0u8; 8], &[0u8; 4]).is_err());
        assert!(compare_pixels(&[0u8; 3], &[0u8; 3]).is_err());
    }

    #[test]
    fn dynamics_ops_mirror_tauri_commands() {
        let mut config = BrushConfig::native_app_default();
        apply_dynamics_op(&mut config, &serde_json::json!({"op": "clear"})).unwrap();
        apply_dynamics_op(&mut config, &serde_json::json!({"op": "calc_mode", "param": "size", "mode": "multiply"})).unwrap();
        // Enabled without a 256-value LUT falls back to linear, disabled, as the Tauri command does.
        apply_dynamics_op(&mut config, &serde_json::json!({"op": "mapping", "param": "size", "enabled": true, "sensor": "pressure", "min_output": 0.0, "max_output": 1.0, "lut": [0.5]})).unwrap();
        assert!(apply_dynamics_op(&mut config, &serde_json::json!({"op": "bogus"})).is_err());
    }

    #[test]
    fn replay_args_need_a_folder_and_known_flags() {
        assert!(parse_replay_args(&[]).is_err());
        let args = parse_replay_args(&["rec".into(), "--out".into(), "o".into()]).unwrap();
        assert_eq!(args.out, Some(PathBuf::from("o")));
        assert!(parse_replay_args(&["rec".into(), "--colour".into(), "x".into()]).unwrap_err().contains("unknown argument"));
    }

    fn library_preset() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../resources/presets/studio_pen.kpp")
    }

    /// Builds a version 2 take for one stroke of three events, with the given window point for the middle event.
    fn snapshot_json(config: &Value, middle_window: [f32; 2]) -> String {
        serde_json::json!({
            "version": 2, "started_ms": 1, "width": 200, "height": 100,
            "event_fields": crate::recording::EVENT_FIELDS,
            "views": [[[0.0, 0.0, 200.0, 100.0], 2.0]],
            "presets": [{"id": 0, "name": "studio_pen.kpp", "file": "snapshot/0/preset.kpp"}],
            "configs": [config],
            "strokes": [{"seed": 7, "preset": 0, "config": 0, "events": [
                ["down", 0.0, 20.0, 30.0, 20.0, 70.0, 0.8, 0.0, 0.0, 0],
                ["move", 0.05, middle_window[0], middle_window[1], 60.0, 70.0, 0.9, 0.0, 0.0, 0],
                ["move", 0.1, 150.0, 40.0, 150.0, 60.0, 0.7, 0.0, 0.0, 0],
                ["up", 0.12, 150.0, 40.0, 150.0, 60.0, 0.0, 0.0, 0.0, 0]
            ]}]
        })
        .to_string()
    }

    fn edit_json(text: &str, edit: impl FnOnce(&mut Value)) -> String {
        let mut value: Value = serde_json::from_str(text).unwrap();
        edit(&mut value);
        value.to_string()
    }

    /// Copies the library preset into a fresh take folder. Returns the folder and the config JSON of the brush.
    fn make_take(name: &str) -> (PathBuf, Value) {
        let folder = std::env::temp_dir().join(format!("brush_lab_take_{name}_{}", std::process::id()));
        let _ = fs::remove_dir_all(&folder);
        fs::create_dir_all(folder.join("snapshot/0")).unwrap();
        let library = std::env::temp_dir().join(format!("brush_lab_library_{name}_{}.kpp", std::process::id()));
        fs::copy(library_preset(), &library).unwrap();
        let loaded = load_brush_from_files(&library, &PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../resources/brushes"), &PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../resources/patterns"), &BrushConfig::native_app_default()).unwrap();
        let config = sketch_core::brush::config_json::config_to_json(&loaded.config);
        fs::copy(&library, folder.join("snapshot/0/preset.kpp")).unwrap();
        // The library preset is deleted after the copy, as if the user removed it during the take.
        fs::remove_file(&library).unwrap();
        (folder, config)
    }

    #[test]
    fn window_point_maps_to_canvas_corners_like_the_native_overlay() {
        let artboard = [10.0, 20.0, 200.0, 100.0];
        assert_eq!(window_to_canvas([10.0, 120.0], artboard, 400, 200), [0.0, 0.0]);
        assert_eq!(window_to_canvas([210.0, 20.0], artboard, 400, 200), [400.0, 200.0]);
        assert_eq!(window_to_canvas([110.0, 70.0], artboard, 400, 200), [200.0, 100.0]);
    }

    #[test]
    fn cropped_app_png_is_placed_at_its_offset_on_paper() {
        let crop = [9u8, 9, 9, 255];
        let full = place_on_paper(&crop, [1, 1], [2, 1], (4, 3)).unwrap();
        assert_eq!(full.len(), 4 * 3 * 4);
        assert_eq!(&full[(4 + 2) * 4..(4 + 2) * 4 + 4], &crop);
        assert_eq!(&full[0..4], &[255, 255, 255, 255]);
        assert!(place_on_paper(&crop, [1, 1], [4, 0], (4, 3)).is_err());
        assert!(place_on_paper(&[0u8; 3], [1, 1], [0, 0], (4, 3)).is_err());
    }

    #[test]
    fn snapshot_replays_after_the_library_preset_is_deleted() {
        let (folder, config) = make_take("deleted");
        let text = snapshot_json(&config, [60.0, 30.0]);
        let ParsedRecording::Snapshot(recording) = parse_recording_any(&text).unwrap() else { panic!("expected version 2") };
        let replay = replay_snapshot(&folder, &recording).unwrap();
        assert!(replay.pixels.chunks_exact(4).any(|pixel| pixel != [255, 255, 255, 255]));
        assert_eq!(replay.mapping.checked, 4);
        assert_eq!(replay.mapping.mismatch_count, 0);
        let _ = fs::remove_dir_all(&folder);
    }

    #[test]
    fn window_and_canvas_disagreement_is_reported() {
        let (folder, config) = make_take("mismatch");
        // The middle canvas point is (60, 70); this window point maps to (100, 90) under the view.
        let text = snapshot_json(&config, [100.0, 10.0]);
        let ParsedRecording::Snapshot(recording) = parse_recording_any(&text).unwrap() else { panic!("expected version 2") };
        let replay = replay_snapshot(&folder, &recording).unwrap();
        assert_eq!(replay.mapping.mismatch_count, 1);
        let listed = &replay.mapping.mismatches[0];
        assert_eq!((listed.stroke, listed.event), (0, 1));
        assert!(listed.expected_canvas.is_some());
        let _ = fs::remove_dir_all(&folder);
    }

    #[test]
    fn event_without_a_view_is_a_mismatch_not_a_crash() {
        let (folder, config) = make_take("noview");
        let text = edit_json(&snapshot_json(&config, [60.0, 30.0]), |value| value["strokes"][0]["events"][1][9] = Value::Null);
        let ParsedRecording::Snapshot(recording) = parse_recording_any(&text).unwrap() else { panic!("expected version 2") };
        let replay = replay_snapshot(&folder, &recording).unwrap();
        assert_eq!(replay.mapping.mismatch_count, 1);
        assert!(replay.mapping.mismatches[0].reason.contains("no view"));
        let _ = fs::remove_dir_all(&folder);
    }

    #[test]
    fn out_of_range_table_indices_are_rejected_at_parse_time() {
        let (_folder, config) = make_take("badindex");
        let text = edit_json(&snapshot_json(&config, [60.0, 30.0]), |value| value["strokes"][0]["config"] = Value::from(3));
        assert!(parse_recording_any(&text).unwrap_err().contains("out of range"));
    }
}
