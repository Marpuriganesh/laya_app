//! Reads and validates a stroke file (JSON). Nothing here touches the engine.
//!
//! Format (all keys except `width`, `height`, `strokes` are optional):
//! ```json
//! {
//!   "width": 800, "height": 600,
//!   "color": "#1e2d78",                 // "#RRGGBB" or "#RRGGBBAA"; absent keeps the brush colour
//!   "size": 24.0,                       // absent keeps the brush diameter
//!   "pressure_curve": [[0,0],[1,1]],    // absent means linear; points are in [0,1]
//!   "moving_average": {"enabled": true, "window_ms": 100, "velocity_multiplier": 1.5, "weight": 0},
//!   "pull_string": {"enabled": false},  // stabilizer keys not given take the engine defaults (off)
//!   "strokes": [{"x": 10, "y": 20, "pressure": 0.5, "t": 0.0, "tiltX": 0, "tiltY": 0}]
//! }
//! ```

use serde::Deserialize;
use sketch_core::stroke::{MovingAverageConfig, PullStringConfig};

/// Serde mirror of [`MovingAverageConfig`]. Keys left out take the engine defaults.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields, default)]
struct RawMovingAverage {
    enabled: bool,
    window_ms: f32,
    velocity_multiplier: f32,
    weight: f32,
}

impl Default for RawMovingAverage {
    fn default() -> Self {
        let engine = MovingAverageConfig::default();
        Self { enabled: engine.enabled, window_ms: engine.window_ms, velocity_multiplier: engine.velocity_multiplier, weight: engine.weight }
    }
}

/// Serde mirror of [`PullStringConfig`]. Keys left out take the engine defaults.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields, default)]
struct RawPullString {
    enabled: bool,
    max_string_length: f32,
    velocity_multiplier: f32,
    catch_up_speed: f32,
    base_deadzone: f32,
    connect_to_tip_on_release: bool,
    pressure_smoothing: f32,
    weight: f32,
}

impl Default for RawPullString {
    fn default() -> Self {
        let engine = PullStringConfig::default();
        Self {
            enabled: engine.enabled,
            max_string_length: engine.max_string_length,
            velocity_multiplier: engine.velocity_multiplier,
            catch_up_speed: engine.catch_up_speed,
            base_deadzone: engine.base_deadzone,
            connect_to_tip_on_release: engine.connect_to_tip_on_release,
            pressure_smoothing: engine.pressure_smoothing,
            weight: engine.weight,
        }
    }
}

/// Largest canvas side accepted, in pixels.
pub const MAX_SIDE: u32 = 8192;
/// Largest canvas area accepted, in pixels (4096 x 4096).
pub const MAX_PIXELS: u64 = 4096 * 4096;
/// Largest number of input events accepted in one stroke file.
pub const MAX_EVENTS: usize = 100_000;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawStrokeFile {
    width: u32,
    height: u32,
    /// Seed for fuzzy sensors. Left out means 0, so a stroke file always paints the same way.
    seed: Option<u64>,
    color: Option<String>,
    size: Option<f32>,
    pressure_curve: Option<Vec<[f32; 2]>>,
    moving_average: Option<RawMovingAverage>,
    pull_string: Option<RawPullString>,
    strokes: Vec<RawEvent>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawEvent {
    x: f32,
    y: f32,
    pressure: f32,
    t: f64,
    #[serde(rename = "tiltX", default)]
    tilt_x: f32,
    #[serde(rename = "tiltY", default)]
    tilt_y: f32,
}

/// One validated input sample. `t` is the file's absolute time in seconds.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct InputEvent {
    pub x: f32,
    pub y: f32,
    pub pressure: f32,
    pub t: f64,
    pub tilt_x: f32,
    pub tilt_y: f32,
}

/// A stroke file after validation. `color`, `size` and `pressure_curve` are `None` when the file
/// leaves them out, so the brush keeps its own value. The stabilizers always hold a value.
#[derive(Debug, Clone, PartialEq)]
pub struct StrokeFile {
    pub width: u32,
    pub height: u32,
    pub color: Option<[u8; 4]>,
    pub size: Option<f32>,
    /// Seed for fuzzy sensors (`PixelBrushEngine::set_stroke_seed`). 0 when the file leaves it out.
    pub seed: u64,
    pub pressure_curve: Option<Vec<(f32, f32)>>,
    pub moving_average: MovingAverageConfig,
    pub pull_string: PullStringConfig,
    pub events: Vec<InputEvent>,
}

/// Parses and validates a stroke file. Errors name the first bad field.
pub fn parse_stroke_file(text: &str) -> Result<StrokeFile, String> {
    let raw: RawStrokeFile = serde_json::from_str(text).map_err(|error| format!("invalid stroke JSON: {error}"))?;
    validate_canvas(raw.width, raw.height)?;
    let color = raw.color.as_deref().map(parse_hex_color).transpose()?;
    let size = raw.size.map(validate_size).transpose()?;
    let pressure_curve = raw.pressure_curve.map(validate_curve).transpose()?;
    let moving_average = raw.moving_average.unwrap_or_default().into_engine();
    validate_moving_average(&moving_average)?;
    let pull_string = raw.pull_string.unwrap_or_default().into_engine();
    validate_pull_string(&pull_string)?;
    let events = validate_events(&raw.strokes)?;
    Ok(StrokeFile { width: raw.width, height: raw.height, color, size, seed: raw.seed.unwrap_or(0), pressure_curve, moving_average, pull_string, events })
}

impl RawMovingAverage {
    fn into_engine(self) -> MovingAverageConfig {
        MovingAverageConfig { enabled: self.enabled, window_ms: self.window_ms, velocity_multiplier: self.velocity_multiplier, weight: self.weight }
    }
}

impl RawPullString {
    fn into_engine(self) -> PullStringConfig {
        PullStringConfig {
            enabled: self.enabled,
            max_string_length: self.max_string_length,
            velocity_multiplier: self.velocity_multiplier,
            catch_up_speed: self.catch_up_speed,
            base_deadzone: self.base_deadzone,
            connect_to_tip_on_release: self.connect_to_tip_on_release,
            pressure_smoothing: self.pressure_smoothing,
            weight: self.weight,
        }
    }
}

fn validate_canvas(width: u32, height: u32) -> Result<(), String> {
    if width == 0 || height == 0 {
        return Err("canvas width and height must be at least 1".into());
    }
    if width > MAX_SIDE || height > MAX_SIDE {
        return Err(format!("canvas side must be at most {MAX_SIDE} px"));
    }
    if u64::from(width) * u64::from(height) > MAX_PIXELS {
        return Err(format!("canvas area must be at most {MAX_PIXELS} px"));
    }
    Ok(())
}

/// Accepts `#RRGGBB` or `#RRGGBBAA`. Alpha defaults to 255.
pub fn parse_hex_color(text: &str) -> Result<[u8; 4], String> {
    let digits = text.strip_prefix('#').ok_or_else(|| format!("color '{text}' must start with '#'"))?;
    if digits.len() != 6 && digits.len() != 8 {
        return Err(format!("color '{text}' must be #RRGGBB or #RRGGBBAA"));
    }
    let byte = |index: usize| -> Result<u8, String> {
        u8::from_str_radix(&digits[index..index + 2], 16).map_err(|_| format!("color '{text}' has a non-hex digit"))
    };
    let alpha = if digits.len() == 8 { byte(6)? } else { 255 };
    Ok([byte(0)?, byte(2)?, byte(4)?, alpha])
}

fn validate_size(size: f32) -> Result<f32, String> {
    if !size.is_finite() || size <= 0.0 || size > 4096.0 {
        return Err(format!("size must be a finite number in (0, 4096], got {size}"));
    }
    Ok(size)
}

fn validate_curve(points: Vec<[f32; 2]>) -> Result<Vec<(f32, f32)>, String> {
    let mut out = Vec::with_capacity(points.len());
    for [input, output] in points {
        let in_range = |value: f32| value.is_finite() && (0.0..=1.0).contains(&value);
        if !in_range(input) || !in_range(output) {
            return Err(format!("pressure_curve point [{input}, {output}] must be finite and within [0, 1]"));
        }
        out.push((input, output));
    }
    Ok(out)
}

fn validate_moving_average(config: &MovingAverageConfig) -> Result<(), String> {
    let values = [config.window_ms, config.velocity_multiplier, config.weight];
    if values.iter().any(|value| !value.is_finite() || *value < 0.0) {
        return Err("moving_average values must be finite and >= 0".into());
    }
    Ok(())
}

fn validate_pull_string(config: &PullStringConfig) -> Result<(), String> {
    let values = [
        config.max_string_length,
        config.velocity_multiplier,
        config.catch_up_speed,
        config.base_deadzone,
        config.pressure_smoothing,
        config.weight,
    ];
    if values.iter().any(|value| !value.is_finite() || *value < 0.0) {
        return Err("pull_string values must be finite and >= 0".into());
    }
    Ok(())
}

fn validate_events(raw: &[RawEvent]) -> Result<Vec<InputEvent>, String> {
    if raw.is_empty() {
        return Err("strokes must contain at least one event".into());
    }
    if raw.len() > MAX_EVENTS {
        return Err(format!("strokes may contain at most {MAX_EVENTS} events"));
    }
    let mut events: Vec<InputEvent> = Vec::with_capacity(raw.len());
    for (index, event) in raw.iter().enumerate() {
        let event = validate_event(index, event)?;
        if let Some(previous) = events.last() {
            if event.t < previous.t {
                return Err(format!("event {index} time {} goes backwards", event.t));
            }
        }
        events.push(event);
    }
    Ok(events)
}

fn validate_event(index: usize, event: &RawEvent) -> Result<InputEvent, String> {
    let finite = [event.x, event.y, event.pressure, event.tilt_x, event.tilt_y];
    if finite.iter().any(|value| !value.is_finite()) || !event.t.is_finite() {
        return Err(format!("event {index} has a NaN or infinite value"));
    }
    if !(0.0..=1.0).contains(&event.pressure) {
        return Err(format!("event {index} pressure {} must be within [0, 1]", event.pressure));
    }
    if event.t < 0.0 {
        return Err(format!("event {index} time {} is negative", event.t));
    }
    if [event.tilt_x, event.tilt_y].iter().any(|tilt| !(-1.0..=1.0).contains(tilt)) {
        return Err(format!("event {index} tilt must be within [-1, 1]"));
    }
    Ok(InputEvent { x: event.x, y: event.y, pressure: event.pressure, t: event.t, tilt_x: event.tilt_x, tilt_y: event.tilt_y })
}

#[cfg(test)]
mod tests {
    use super::*;

    const VALID: &str = r#"{"width": 100, "height": 50, "strokes": [
        {"x": 1, "y": 2, "pressure": 0.5, "t": 0.0},
        {"x": 3, "y": 4, "pressure": 0.6, "t": 0.1, "tiltX": 0.2, "tiltY": -0.2}]}"#;

    fn with_strokes(strokes: &str) -> String {
        format!(r#"{{"width": 100, "height": 50, "strokes": [{strokes}]}}"#)
    }

    #[test]
    fn valid_file_parses_with_defaults_for_optional_keys() {
        let file = parse_stroke_file(VALID).unwrap();
        assert_eq!((file.width, file.height), (100, 50));
        assert_eq!(file.events.len(), 2);
        assert_eq!(file.events[1].tilt_x, 0.2);
        assert!(file.color.is_none() && file.size.is_none() && file.pressure_curve.is_none());
        assert_eq!(file.moving_average, MovingAverageConfig::default());
        assert_eq!(file.pull_string, PullStringConfig::default());
    }

    #[test]
    fn empty_strokes_are_rejected() {
        let error = parse_stroke_file(r#"{"width": 10, "height": 10, "strokes": []}"#).unwrap_err();
        assert!(error.contains("at least one event"), "{error}");
    }

    #[test]
    fn zero_or_huge_canvas_is_rejected() {
        let zero = parse_stroke_file(r#"{"width": 0, "height": 10, "strokes": [{"x":0,"y":0,"pressure":0,"t":0}]}"#);
        assert!(zero.unwrap_err().contains("at least 1"));
        let wide = parse_stroke_file(r#"{"width": 9000, "height": 10, "strokes": [{"x":0,"y":0,"pressure":0,"t":0}]}"#);
        assert!(wide.unwrap_err().contains("side"));
        let big_area = parse_stroke_file(r#"{"width": 8000, "height": 8000, "strokes": [{"x":0,"y":0,"pressure":0,"t":0}]}"#);
        assert!(big_area.unwrap_err().contains("area"));
    }

    #[test]
    fn negative_time_is_rejected() {
        let text = with_strokes(r#"{"x":0,"y":0,"pressure":0.5,"t":-0.1}"#);
        assert!(parse_stroke_file(&text).unwrap_err().contains("negative"));
    }

    #[test]
    fn time_going_backwards_is_rejected() {
        let text = with_strokes(r#"{"x":0,"y":0,"pressure":0.5,"t":0.2},{"x":1,"y":1,"pressure":0.5,"t":0.1}"#);
        assert!(parse_stroke_file(&text).unwrap_err().contains("backwards"));
    }

    #[test]
    fn pressure_outside_unit_range_is_rejected() {
        let high = with_strokes(r#"{"x":0,"y":0,"pressure":1.5,"t":0}"#);
        assert!(parse_stroke_file(&high).unwrap_err().contains("pressure"));
        let negative = with_strokes(r#"{"x":0,"y":0,"pressure":-0.1,"t":0}"#);
        assert!(parse_stroke_file(&negative).unwrap_err().contains("pressure"));
    }

    #[test]
    fn tilt_outside_unit_range_is_rejected() {
        let text = with_strokes(r#"{"x":0,"y":0,"pressure":0.5,"t":0,"tiltX":2}"#);
        assert!(parse_stroke_file(&text).unwrap_err().contains("tilt"));
    }

    #[test]
    fn unknown_keys_are_rejected_so_typos_do_not_pass_silently() {
        let text = r##"{"width": 10, "height": 10, "strokes": [{"x":0,"y":0,"pressure":0,"t":0}], "colour": "#000000"}"##;
        assert!(parse_stroke_file(text).unwrap_err().contains("unknown field"));
    }

    #[test]
    fn non_finite_numbers_are_rejected() {
        // JSON has no NaN literal, so NaN must be rejected by the parser or by validation.
        let text = with_strokes(r#"{"x":1e400,"y":0,"pressure":0.5,"t":0}"#);
        assert!(parse_stroke_file(&text).is_err());
    }

    #[test]
    fn hex_colors_parse_with_and_without_alpha() {
        assert_eq!(parse_hex_color("#1e2d78").unwrap(), [0x1e, 0x2d, 0x78, 255]);
        assert_eq!(parse_hex_color("#00000080").unwrap(), [0, 0, 0, 0x80]);
        assert!(parse_hex_color("1e2d78").unwrap_err().contains("#"));
        assert!(parse_hex_color("#12345").unwrap_err().contains("#RRGGBB"));
        assert!(parse_hex_color("#zz0000").unwrap_err().contains("non-hex"));
    }

    #[test]
    fn size_must_be_positive_and_finite() {
        assert!(validate_size(0.0).is_err());
        assert!(validate_size(-3.0).is_err());
        assert!(validate_size(f32::NAN).is_err());
        assert!(validate_size(5000.0).is_err());
        assert_eq!(validate_size(24.0).unwrap(), 24.0);
    }

    #[test]
    fn pressure_curve_points_must_stay_in_unit_square() {
        assert!(validate_curve(vec![[1.5, 0.5]]).is_err());
        assert!(validate_curve(vec![[0.5, -0.1]]).is_err());
        assert!(validate_curve(vec![[f32::NAN, 0.5]]).is_err());
        assert_eq!(validate_curve(vec![]).unwrap(), Vec::<(f32, f32)>::new());
    }

    #[test]
    fn moving_average_and_pull_string_values_must_be_non_negative() {
        let bad_window = MovingAverageConfig { window_ms: -1.0, ..Default::default() };
        assert!(validate_moving_average(&bad_window).is_err());
        let bad_leash = PullStringConfig { max_string_length: f32::INFINITY, ..Default::default() };
        assert!(validate_pull_string(&bad_leash).is_err());
        assert!(validate_pull_string(&PullStringConfig::default()).is_ok());
    }
}
