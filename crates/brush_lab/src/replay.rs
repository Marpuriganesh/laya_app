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
use sketch_core::brush::preset_load::LoadedBrush;
use sketch_core::brush::{DynamicsCalculationMode, DynamicsCurve, SensorType};
use sketch_core::stroke::{MovingAverageConfig, PullStringConfig};
use sketch_core::{BrushConfig, CompositeStack, PixelBrushEngine};

use crate::paint::{DabRow, PaintOutcome, configure, paint_stroke_into};
use crate::recording::{RecordedSettings, RecordedStroke, Recording, parse_recording};
use crate::report::write_render_png;
use crate::stroke_file::{InputEvent, StrokeFile};

/// Pressure at or below this is treated as "no pressure reported" (a mouse), as the native overlay does.
const MOUSE_PRESSURE_FALLBACK_LIMIT: f32 = 0.001;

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
    let recording = parse_recording(&text)?;
    let replay = replay_recording(&recording, &parsed.brushes, &parsed.patterns)?;
    let out = parsed.out.unwrap_or_else(|| parsed.recording.join("replay"));
    fs::create_dir_all(&out).map_err(|error| format!("cannot create {}: {error}", out.display()))?;
    let render_path = out.join("render.png");
    let render = PaintOutcome { width: recording.width, height: recording.height, pixels: replay.pixels.clone(), events: Vec::new(), dabs: Vec::new(), total_ms: 0.0 };
    write_render_png(&render_path, &render).map_err(|error| format!("cannot write {}: {error}", render_path.display()))?;
    let comparison = compare_with_app(&parsed.recording.join("app.png"), &recording, &replay.pixels)?;
    let report = serde_json::json!({ "strokes": replay.strokes, "comparison": comparison });
    let json = serde_json::to_string_pretty(&report).map_err(|error| error.to_string())?;
    fs::write(out.join("replay_report.json"), json).map_err(|error| error.to_string())?;
    Ok(summary(&replay.strokes, comparison.as_ref(), &out))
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
        reports.push(stroke_report(index, &preset, stroke, &outcome));
    }
    Ok(Replay { pixels: stack.get_display_pixels().to_vec(), strokes: reports })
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

fn stroke_report(index: usize, preset: &str, stroke: &RecordedStroke, outcome: &PaintOutcome) -> StrokeReport {
    let (raw_min, raw_max) = min_max(stroke.events.iter().filter(|sample| sample.phase != "up").map(|sample| sample.pressure_raw));
    let (engine_min, engine_max) = min_max(outcome.events.iter().map(|row| row.pressure_engine));
    let (diameter_min, diameter_max) = min_max(outcome.dabs.iter().map(|dab| dab.diameter));
    let (opacity_min, opacity_max) = min_max(outcome.dabs.iter().map(|dab| dab.opacity));
    StrokeReport {
        index,
        preset_path: preset.to_string(),
        seed: stroke.seed,
        input_events: stroke.events.len(),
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

/// Reads the app's RGBA8 PNG and compares it with the replay. `None` when the recording has no app.png.
fn compare_with_app(app_path: &Path, recording: &Recording, replay_pixels: &[u8]) -> Result<Option<PixelDiff>, String> {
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
    if info.width != recording.width || info.height != recording.height {
        return Err(format!("app.png is {}x{}, recording canvas is {}x{}", info.width, info.height, recording.width, recording.height));
    }
    compare_pixels(replay_pixels, &buffer[..info.buffer_size()]).map(Some)
}

fn summary(strokes: &[StrokeReport], comparison: Option<&PixelDiff>, out: &Path) -> String {
    let mut lines: Vec<String> = strokes
        .iter()
        .map(|s| {
            format!(
                "stroke {}: {} events, raw pressure {:.3}..{:.3}, {} dabs, diameter {:.2}..{:.2}, opacity {:.3}..{:.3}",
                s.index, s.input_events, s.pressure_raw_min, s.pressure_raw_max, s.dab_count, s.dab_diameter_min, s.dab_diameter_max, s.dab_opacity_min, s.dab_opacity_max
            )
        })
        .collect();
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
}
