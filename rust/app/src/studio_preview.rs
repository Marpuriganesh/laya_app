//! Studio previews of disk presets, painted by the Rust engine from the edited settings (`edited_load`).
//!
//! Both commands paint on a blocking thread with their own engine and canvas. They read the unsaved edits and never
//! touch the live engine session, so the Studio drawing pad and the preview rows show exactly what a stroke will do.

use crate::preset_store;
use crate::resources;
use crate::studio_edit::edited_load;
use crate::studio_session::StudioState;
use serde::Deserialize;
use sketch_core::brush::preset_load::LoadedBrush;
use sketch_core::brush::preview;
use sketch_core::{BrushConfig, StrokeEvent};
use tauri::ipc::Response;
use tauri::{AppHandle, State};

/// Largest pad side in pixels. Bigger requests are refused.
const MAX_PAD_SIDE: u32 = 4096;
/// Most samples one stroke may send. Longer strokes are refused, so one request stays bounded.
const MAX_STROKE_POINTS: usize = 20_000;
/// Largest strip side in pixels, the same limit as the library previews.
const MAX_STRIP_SIDE: u32 = 1024;

/// One stylus sample of a pad stroke, as the drawing pad sends it. `timeMs` is milliseconds from the stroke start.
#[derive(Deserialize, Clone, Copy)]
#[serde(rename_all = "camelCase")]
pub struct StrokePointDto {
    pub x: f32,
    pub y: f32,
    pub pressure: f32,
    pub tilt_x: f32,
    pub tilt_y: f32,
    pub time_ms: f32,
}

impl StrokePointDto {
    /// The engine sample for this point. Time is converted from milliseconds to seconds.
    fn to_event(self) -> StrokeEvent {
        StrokeEvent::with_tilt(self.x, self.y, self.pressure, self.time_ms / 1000.0, self.tilt_x, self.tilt_y)
    }
}

/// Checks a request before any file is read: a plain `.kpp` id and sides within the given limit.
pub fn check_size(width: u32, height: u32, max_side: u32) -> Result<(), String> {
    let in_range = |side: u32| (1..=max_side).contains(&side);
    if !in_range(width) || !in_range(height) {
        return Err(format!("preview size {width}x{height} is outside 1..={max_side}"));
    }
    Ok(())
}

/// Checks a stroke request: the sample count is within the limit.
pub fn check_stroke_points(count: usize) -> Result<(), String> {
    if count > MAX_STROKE_POINTS {
        return Err(format!("stroke has {count} points; the limit is {MAX_STROKE_POINTS}"));
    }
    Ok(())
}

/// Parses a `#RRGGBB`-free colour triple into an opaque RGBA ink colour.
fn ink_from_rgb(rgb: [u8; 3]) -> [u8; 4] {
    [rgb[0], rgb[1], rgb[2], 255]
}

/// Loads `preset_id` with `edits` applied and the file's own engine settings. Errors when the file cannot be read.
fn load_edited(app: &AppHandle, state: &StudioState, preset_id: &str) -> Result<LoadedBrush, String> {
    preset_store::validate_id(preset_id).map_err(|error| error.to_string())?;
    let (presets_dir, brushes_dir) = crate::preset_commands::preset_dirs(app)?;
    let patterns_dir = resources::get_resources_root(app).join("patterns");
    let edits = state.inner.lock().unwrap().edits_of(preset_id);
    let (_, loaded) = edited_load(&presets_dir, &brushes_dir, &patterns_dir, preset_id, &edits, &BrushConfig::native_app_default())?;
    Ok(loaded)
}

/// `width * height * 4` RGBA8 bytes of one pad stroke of the edited preset `preset_id`, on a transparent pad.
/// `points` are the stroke samples; `ink` is the RGB colour the pad draws with. The live engine is not touched.
#[tauri::command]
pub async fn rust_studio_stroke_preview(
    app: AppHandle,
    state: State<'_, StudioState>,
    preset_id: String,
    width: u32,
    height: u32,
    points: Vec<StrokePointDto>,
    ink: [u8; 3],
) -> Result<Response, String> {
    check_size(width, height, MAX_PAD_SIDE)?;
    check_stroke_points(points.len())?;
    let loaded = load_edited(&app, &state, &preset_id)?;
    let events: Vec<StrokeEvent> = points.into_iter().map(StrokePointDto::to_event).collect();
    let pixels = tauri::async_runtime::spawn_blocking(move || preview::render_stroke(&loaded, width, height, &events, ink_from_rgb(ink)))
        .await
        .map_err(|error| error.to_string())?;
    Ok(Response::new(pixels))
}

/// `width * height * 4` RGBA8 bytes of the standard library preview (S-curve strip) of the edited preset `preset_id`.
#[tauri::command]
pub async fn rust_studio_strip_preview(app: AppHandle, state: State<'_, StudioState>, preset_id: String, width: u32, height: u32) -> Result<Response, String> {
    check_size(width, height, MAX_STRIP_SIDE)?;
    let loaded = load_edited(&app, &state, &preset_id)?;
    if !loaded.engine_supported {
        return Err(format!("{preset_id} uses an engine that is not available yet"));
    }
    let pixels = tauri::async_runtime::spawn_blocking(move || preview::render_preview(&loaded, width, height))
        .await
        .map_err(|error| error.to_string())?;
    Ok(Response::new(pixels))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::studio_session::PresetEdits;
    use std::path::Path;

    #[test]
    fn size_checks_refuse_zero_negative_and_too_large_sides() {
        assert!(check_size(440, 600, MAX_PAD_SIDE).is_ok());
        assert!(check_size(0, 600, MAX_PAD_SIDE).is_err());
        assert!(check_size(440, 0, MAX_PAD_SIDE).is_err());
        assert!(check_size(MAX_PAD_SIDE + 1, 600, MAX_PAD_SIDE).is_err());
        assert!(check_size(240, MAX_STRIP_SIDE + 1, MAX_STRIP_SIDE).is_err());
    }

    #[test]
    fn stroke_point_limit_is_enforced_and_empty_is_allowed() {
        assert!(check_stroke_points(0).is_ok());
        assert!(check_stroke_points(MAX_STROKE_POINTS).is_ok());
        assert!(check_stroke_points(MAX_STROKE_POINTS + 1).is_err());
    }

    #[test]
    fn point_converts_milliseconds_to_seconds_and_keeps_tilt() {
        let point = StrokePointDto { x: 1.0, y: 2.0, pressure: 0.5, tilt_x: 0.25, tilt_y: -0.25, time_ms: 1500.0 };
        let event = point.to_event();
        assert_eq!((event.x, event.y, event.pressure), (1.0, 2.0, 0.5));
        assert!((event.time - 1.5).abs() < 1e-6);
        assert_eq!((event.tilt_x, event.tilt_y), (0.25, -0.25));
    }

    #[test]
    fn ink_is_opaque_rgb() {
        assert_eq!(ink_from_rgb([24, 24, 27]), [24, 24, 27, 255]);
    }

    /// The shipped Studio Pen, loaded the way the commands load it, with `edits` applied.
    fn pen_with_edits(edits: &PresetEdits) -> LoadedBrush {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../resources");
        let (_, loaded) = edited_load(&root.join("presets"), &root.join("brushes"), &root.join("patterns"), "studio_pen.kpp", edits, &BrushConfig::native_app_default()).unwrap();
        loaded
    }

    fn ink_count(pixels: &[u8]) -> usize {
        pixels.chunks_exact(4).filter(|px| px[3] != 0).count()
    }

    fn sweep() -> Vec<StrokeEvent> {
        (0..12).map(|i| StrokeEvent::new(20.0 + i as f32 * 12.0, 60.0, 0.9, i as f32 * 0.02)).collect()
    }

    #[test]
    fn pad_stroke_reflects_an_unsaved_size_edit() {
        let saved = pen_with_edits(&PresetEdits::default());
        let edits = PresetEdits { size: Some(40.0), ..PresetEdits::default() };
        let edited = pen_with_edits(&edits);
        let before = preview::render_stroke(&saved, 240, 120, &sweep(), [0, 0, 0, 255]);
        let after = preview::render_stroke(&edited, 240, 120, &sweep(), [0, 0, 0, 255]);
        assert!(ink_count(&after) > ink_count(&before), "a bigger unsaved size paints more ink");
    }

    #[test]
    fn strip_preview_reflects_an_unsaved_edit_and_is_sized() {
        let edits = PresetEdits { opacity: Some(0.0), ..PresetEdits::default() };
        let faded = preview::render_preview(&pen_with_edits(&edits), 160, 44);
        assert_eq!(faded.len(), 160 * 44 * 4);
        assert_eq!(ink_count(&faded), 0, "zero opacity paints nothing");
        let normal = preview::render_preview(&pen_with_edits(&PresetEdits::default()), 160, 44);
        assert!(ink_count(&normal) > 0);
    }

    #[test]
    fn empty_and_zero_stroke_inputs_give_blank_pixels() {
        let loaded = pen_with_edits(&PresetEdits::default());
        assert!(preview::render_stroke(&loaded, 240, 120, &[], [0, 0, 0, 255]).iter().all(|byte| *byte == 0));
        assert!(preview::render_stroke(&loaded, 0, 120, &sweep(), [0, 0, 0, 255]).is_empty());
    }

    #[test]
    fn nan_points_from_the_engine_side_are_dropped_not_painted() {
        let loaded = pen_with_edits(&PresetEdits::default());
        let poisoned = vec![StrokePointDto { x: f32::NAN, y: 1.0, pressure: 1.0, tilt_x: 0.0, tilt_y: 0.0, time_ms: 0.0 }.to_event()];
        assert_eq!(ink_count(&preview::render_stroke(&loaded, 40, 40, &poisoned, [0, 0, 0, 255])), 0);
    }
}
