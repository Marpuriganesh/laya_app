//! Writes `render.png` and `report.json`, and builds the stdout summary.

use std::fs;
use std::io;
use std::path::Path;

use serde::Serialize;
use serde_json::{json, Value};
use sketch_core::brush::preset_load::LoadedBrush;
use sketch_core::brush::tip::BrushTipType;
use sketch_core::stroke::{MovingAverageConfig, PullStringConfig};
use sketch_core::BrushConfig;

use crate::paint::{DabRow, EventRow, PaintOutcome};
use crate::stroke_file::StrokeFile;

#[derive(Debug, Serialize)]
pub struct Report {
    pub brush_file: String,
    pub brush_name: String,
    pub engine: String,
    pub engine_supported: bool,
    pub ignored_settings: Vec<String>,
    pub resolved_config: Value,
    pub stroke: Value,
    pub timing: Value,
    pub dab_count: usize,
    pub events: Vec<EventRow>,
    pub dabs: Vec<DabRow>,
}

/// Builds the report from the loaded brush, the stroke and the run's outcome.
pub fn build_report(brush_file: &Path, brush: &LoadedBrush, stroke: &StrokeFile, outcome: &PaintOutcome) -> Report {
    let config = configured(brush, stroke);
    Report {
        brush_file: brush_file.display().to_string(),
        brush_name: brush_file.file_stem().map(|stem| stem.to_string_lossy().into_owned()).unwrap_or_default(),
        engine: brush.paintop_id.clone(),
        engine_supported: brush.engine_supported,
        ignored_settings: brush.ignored.clone(),
        resolved_config: resolved_config_json(&config),
        stroke: stroke_json(stroke, outcome),
        timing: timing_json(outcome),
        dab_count: outcome.dabs.len(),
        events: outcome.events.clone(),
        dabs: outcome.dabs.clone(),
    }
}

/// The config the engine actually ran with (the brush plus the stroke file's overrides).
fn configured(brush: &LoadedBrush, stroke: &StrokeFile) -> BrushConfig {
    crate::paint::configure(brush.config.clone(), stroke)
}

fn stroke_json(stroke: &StrokeFile, outcome: &PaintOutcome) -> Value {
    json!({
        "canvas": { "width": stroke.width, "height": stroke.height },
        "input_event_count": stroke.events.len(),
        "color_override": stroke.color.map(hex_rgba),
        "size_override": stroke.size,
        "pressure_curve_points": stroke.pressure_curve.as_ref().map(|points| points.len()),
        "pressure_curve_applied_once": "as native_overlay.m does; engine config.pressure_lut is left unset",
        "moving_average": moving_average_json(&stroke.moving_average),
        "pull_string": pull_string_json(&stroke.pull_string),
        "painted": !outcome.events.is_empty(),
    })
}

fn moving_average_json(config: &MovingAverageConfig) -> Value {
    json!({
        "enabled": config.enabled,
        "window_ms": config.window_ms,
        "velocity_multiplier": config.velocity_multiplier,
        "weight": config.weight,
    })
}

fn pull_string_json(config: &PullStringConfig) -> Value {
    json!({
        "enabled": config.enabled,
        "max_string_length": config.max_string_length,
        "velocity_multiplier": config.velocity_multiplier,
        "catch_up_speed": config.catch_up_speed,
        "base_deadzone": config.base_deadzone,
        "connect_to_tip_on_release": config.connect_to_tip_on_release,
        "pressure_smoothing": config.pressure_smoothing,
        "weight": config.weight,
    })
}

fn timing_json(outcome: &PaintOutcome) -> Value {
    let max_event_ms = outcome.events.iter().map(|row| row.ms).fold(0.0_f64, f64::max);
    let mean_event_ms = if outcome.events.is_empty() { 0.0 } else { outcome.total_ms / outcome.events.len() as f64 };
    json!({
        "total_ms": outcome.total_ms,
        "call_count": outcome.events.len(),
        "mean_call_ms": mean_event_ms,
        "max_call_ms": max_event_ms,
    })
}

fn resolved_config_json(config: &BrushConfig) -> Value {
    json!({
        "diameter": config.diameter,
        "spacing": config.spacing,
        "softness": config.softness,
        "color": hex_rgba(config.color),
        "opacity": config.opacity,
        "flow": config.flow,
        "size_by_pressure": config.size_by_pressure,
        "opacity_by_pressure": config.opacity_by_pressure,
        "is_erase": config.is_erase,
        "antialias": config.antialias,
        "blend_mode": format!("{:?}", config.blend_mode),
        "tip": tip_json(&config.tip_type),
        "texture": config.texture.is_some(),
        "texture_by_pressure": config.texture_by_pressure,
        "active_dynamics": active_dynamics(config),
    })
}

fn tip_json(tip: &BrushTipType) -> Value {
    match tip {
        BrushTipType::Auto { aspect_ratio, angle_radians } => {
            json!({ "kind": "auto", "aspect_ratio": aspect_ratio, "angle_radians": angle_radians })
        }
        BrushTipType::Predefined { scale, angle_radians, .. } => {
            json!({ "kind": "predefined", "scale": scale, "angle_radians": angle_radians })
        }
    }
}

fn active_dynamics(config: &BrushConfig) -> Vec<&'static str> {
    let dynamics = &config.dynamics;
    let named = [
        ("size", &dynamics.size),
        ("opacity", &dynamics.opacity),
        ("flow", &dynamics.flow),
        ("angle", &dynamics.angle),
        ("jitter", &dynamics.jitter),
        ("softness", &dynamics.softness),
        ("ratio", &dynamics.ratio),
        ("spacing", &dynamics.spacing),
    ];
    named.iter().filter(|(_, property)| property.is_active()).map(|(name, _)| *name).collect()
}

fn hex_rgba(color: [u8; 4]) -> String {
    format!("#{:02x}{:02x}{:02x}{:02x}", color[0], color[1], color[2], color[3])
}

/// Writes `render.png` (RGBA, the composite over white) into `out_dir`.
pub fn write_render_png(path: &Path, outcome: &PaintOutcome) -> io::Result<()> {
    write_rgba_png(path, outcome.width, outcome.height, &outcome.pixels)
}

/// Writes an 8-bit RGBA PNG. `pixels` must hold `width * height * 4` bytes.
pub fn write_rgba_png(path: &Path, width: u32, height: u32, pixels: &[u8]) -> io::Result<()> {
    let file = fs::File::create(path)?;
    let mut encoder = png::Encoder::new(io::BufWriter::new(file), width, height);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header().map_err(to_io)?;
    writer.write_image_data(pixels).map_err(to_io)?;
    writer.finish().map_err(to_io)?;
    Ok(())
}

fn to_io(error: png::EncodingError) -> io::Error {
    io::Error::other(error.to_string())
}

/// Writes `report.json` (pretty-printed) into `path`.
pub fn write_report_json(path: &Path, report: &Report) -> Result<(), String> {
    let text = serde_json::to_string_pretty(report).map_err(|error| error.to_string())?;
    fs::write(path, text).map_err(|error| format!("cannot write {}: {error}", path.display()))
}

/// Short human summary printed to stdout.
pub fn summary(report: &Report, outcome: &PaintOutcome) -> String {
    let engine_line = if report.engine_supported {
        format!("engine: {} (supported)", report.engine)
    } else {
        format!("engine: {} (NOT supported, nothing painted)", report.engine)
    };
    let timing = &report.timing;
    format!(
        "brush: {}\n{engine_line}\nignored settings: {}\ndabs: {}  calls: {}\ntiming: total {:.3} ms, mean {:.3} ms, max {:.3} ms per call\ncanvas: {}x{}",
        report.brush_name,
        report.ignored_settings.len(),
        outcome.dabs.len(),
        outcome.events.len(),
        timing["total_ms"].as_f64().unwrap_or(0.0),
        timing["mean_call_ms"].as_f64().unwrap_or(0.0),
        timing["max_call_ms"].as_f64().unwrap_or(0.0),
        outcome.width,
        outcome.height,
    )
}
