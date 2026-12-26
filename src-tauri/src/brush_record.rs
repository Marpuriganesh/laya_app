//! Dev-only pen recorder. While recording it keeps every RAW pen event (pressure as the OS reports it,
//! before the pressure LUT, curve or stabilizers) and the settings in force at each stroke's pen-down.
//! Events stay in memory and are written only on Stop, so capture does not slow drawing.
//! Start is refused in release builds. Stop writes `strokes.json` and `app.png` into
//! `<repo>/test-brushes/_recordings/<unix-ms>/` (git-ignored).

use std::fs;
use std::io::BufWriter;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use serde_json::{Value, json};

use crate::brush_commands::GLOBAL_SESSION;

/// Set only while recording. Idle pen events cost one atomic load.
static ACTIVE: AtomicBool = AtomicBool::new(false);
static STATE: Mutex<Option<Recording>> = Mutex::new(None);
/// Preset folder of the brush loaded last. Kept even while idle, so a recording started later still knows it.
static LOADED_PRESET_PATH: Mutex<Option<String>> = Mutex::new(None);

/// Pen phase codes sent from `native_overlay.m`.
const PHASE_DOWN: i32 = 0;
const PHASE_MOVE: i32 = 1;
const PHASE_UP: i32 = 2;

struct Recording {
    started_ms: u128,
    width: u32,
    height: u32,
    /// Preset folder of the brush in effect. Set by `rust_brush_load_preset`.
    preset_path: Option<String>,
    /// Dynamics overrides sent since the last preset load, in order. Replayed in order.
    dynamics_ops: Vec<Value>,
    strokes: Vec<Value>,
    open: Option<OpenStroke>,
    /// Folder id of the take this one replaces. Deleted only after the new folder is written.
    replace_id: Option<String>,
}

/// A stroke between pen-down and pen-up. The settings are fixed at pen-down.
struct OpenStroke {
    seed: u64,
    settings: Value,
    events: Vec<Value>,
}

/// Maps the native phase code to its name in strokes.json.
pub fn phase_name(code: i32) -> Option<&'static str> {
    match code {
        PHASE_DOWN => Some("down"),
        PHASE_MOVE => Some("move"),
        PHASE_UP => Some("up"),
        _ => None,
    }
}

/// Starts recording on the current document. Debug builds only.
pub fn start(replace_id: Option<String>) -> Result<(), String> {
    if !cfg!(debug_assertions) {
        return Err("recording is only available in debug builds".into());
    }
    if let Some(id) = &replace_id {
        validate_id(id)?;
    }
    let (width, height) = canvas_size()?;
    let mut state = STATE.lock().unwrap();
    if state.is_some() {
        return Err("already recording".into());
    }
    *state = Some(Recording {
        started_ms: unix_millis(),
        width,
        height,
        preset_path: LOADED_PRESET_PATH.lock().unwrap().clone(),
        dynamics_ops: Vec::new(),
        strokes: Vec::new(),
        open: None,
        replace_id,
    });
    ACTIVE.store(true, Ordering::Release);
    Ok(())
}

/// Stops recording and writes the folder. Returns the folder path.
pub fn stop() -> Result<String, String> {
    ACTIVE.store(false, Ordering::Release);
    let recording = STATE.lock().unwrap().take().ok_or("not recording")?;
    let replace_id = recording.replace_id.clone();
    let root = recordings_root();
    let id = recording.started_ms.to_string();
    let folder = root.join(&id);
    fs::create_dir_all(&folder).map_err(|error| format!("cannot create {}: {error}", folder.display()))?;
    let document = finish_document(recording);
    let json = serde_json::to_string_pretty(&document.json).map_err(|error| error.to_string())?;
    fs::write(folder.join("strokes.json"), json).map_err(|error| error.to_string())?;
    write_png(&folder.join("app.png"), document.width, document.height, &document.pixels)?;
    // The old take goes only after the new one is complete.
    if let Some(old) = replace_id.filter(|old| *old != id) {
        delete_in(&root, &old)?;
    }
    Ok(folder.display().to_string())
}

pub fn is_recording() -> bool {
    ACTIVE.load(Ordering::Acquire)
}

/// Records one raw pen event. Called from the native pen handlers before any LUT or fallback.
pub fn record_pen(phase: i32, x: f32, y: f32, pressure_raw: f32, tilt_x: f32, tilt_y: f32, timestamp: f64) {
    if !is_recording() {
        return;
    }
    let Some(name) = phase_name(phase) else { return };
    // Settings are read before taking the recorder lock: the session lock is never held inside it.
    let settings = if phase == PHASE_DOWN { current_settings() } else { None };
    let event = json!({
        "phase": name, "t": timestamp, "x": x, "y": y,
        "pressure_raw": pressure_raw, "tilt_x": tilt_x, "tilt_y": tilt_y,
    });
    let mut guard = STATE.lock().unwrap();
    let Some(recording) = guard.as_mut() else { return };
    match phase {
        PHASE_DOWN => {
            close_open(recording);
            let settings = settings.unwrap_or(Value::Null);
            let settings = with_stroke_context(settings, recording);
            recording.open = Some(OpenStroke { seed: timestamp.to_bits(), settings, events: vec![event] });
        }
        PHASE_UP => {
            if let Some(open) = recording.open.as_mut() {
                open.events.push(event);
            }
            close_open(recording);
        }
        _ => {
            if let Some(open) = recording.open.as_mut() {
                open.events.push(event);
            }
        }
    }
}

/// Remembers the preset folder of the loaded brush. Strokes record it at pen-down, and a recording that is
/// already running resets its dynamics overrides (a preset load replaces them).
pub fn note_preset(preset_path: String) {
    *LOADED_PRESET_PATH.lock().unwrap() = Some(preset_path.clone());
    if !is_recording() {
        return;
    }
    if let Some(recording) = STATE.lock().unwrap().as_mut() {
        recording.preset_path = Some(preset_path);
        recording.dynamics_ops.clear();
    }
}

/// Remembers one dynamics override command (`mapping`, `calc_mode` or `clear`) for later strokes.
pub fn note_dynamics(op: Value) {
    if !is_recording() {
        return;
    }
    if let Some(recording) = STATE.lock().unwrap().as_mut() {
        recording.dynamics_ops.push(op);
    }
}

fn close_open(recording: &mut Recording) {
    if let Some(open) = recording.open.take() {
        recording.strokes.push(json!({
            "seed": open.seed,
            "settings": open.settings,
            "events": open.events,
        }));
    }
}

/// Adds the per-stroke context that lives in the recorder: preset folder and dynamics overrides so far.
fn with_stroke_context(mut settings: Value, recording: &Recording) -> Value {
    if let Some(map) = settings.as_object_mut() {
        // The brush loaded now, not the one a stroke began with: a recording never sees a stale folder.
        let loaded = LOADED_PRESET_PATH.lock().unwrap().clone();
        map.insert("preset_path".into(), json!(loaded.or_else(|| recording.preset_path.clone())));
        map.insert("dynamics_ops".into(), Value::Array(recording.dynamics_ops.clone()));
    }
    settings
}

/// Brush settings in force now, as the engine holds them. `None` when no document is open.
fn current_settings() -> Option<Value> {
    let guard = GLOBAL_SESSION.lock().unwrap();
    let session = guard.as_ref()?;
    let config = &session.engine.config;
    Some(json!({
        "diameter": config.diameter,
        "opacity": config.opacity,
        "flow": config.flow,
        "moving_average": {
            "enabled": config.moving_average.enabled,
            "window_ms": config.moving_average.window_ms,
            "velocity_multiplier": config.moving_average.velocity_multiplier,
            "weight": config.moving_average.weight,
        },
        "pull_string": {
            "enabled": config.pull_string.enabled,
            "max_string_length": config.pull_string.max_string_length,
            "velocity_multiplier": config.pull_string.velocity_multiplier,
            "catch_up_speed": config.pull_string.catch_up_speed,
            "base_deadzone": config.pull_string.base_deadzone,
            "connect_to_tip_on_release": config.pull_string.connect_to_tip_on_release,
            "pressure_smoothing": config.pull_string.pressure_smoothing,
            "weight": config.pull_string.weight,
        },
        "pressure_lut": config.pressure_lut.as_ref().map(|lut| lut.to_vec()),
    }))
}

fn canvas_size() -> Result<(u32, u32), String> {
    let guard = GLOBAL_SESSION.lock().unwrap();
    let session = guard.as_ref().ok_or("open a document before recording")?;
    Ok((session.stack.width, session.stack.height))
}

struct FinishedDocument {
    json: Value,
    width: u32,
    height: u32,
    pixels: Vec<u8>,
}

fn finish_document(mut recording: Recording) -> FinishedDocument {
    close_open(&mut recording);
    let (pixels, width, height) = match GLOBAL_SESSION.lock().unwrap().as_ref() {
        Some(session) => (session.stack.get_display_pixels().to_vec(), session.stack.width, session.stack.height),
        None => (Vec::new(), recording.width, recording.height),
    };
    let json = json!({
        "started_ms": recording.started_ms,
        "width": recording.width,
        "height": recording.height,
        "strokes": recording.strokes,
    });
    FinishedDocument { json, width, height, pixels }
}

/// `<repo>/test-brushes/_recordings`. The repo root is one level above `src-tauri`.
fn recordings_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../test-brushes/_recordings")
}

/// A folder id is the start time in unix milliseconds: digits only, so it is always one path component.
pub fn validate_id(id: &str) -> Result<(), String> {
    if id.is_empty() || id.len() > 20 || !id.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err(format!("invalid recording id '{id}'"));
    }
    Ok(())
}

/// Removes one recording folder under `root`. The id is validated and the resolved path must stay inside `root`.
pub fn delete_in(root: &Path, id: &str) -> Result<(), String> {
    validate_id(id)?;
    let root = root.canonicalize().map_err(|error| format!("recordings folder: {error}"))?;
    let folder = root.join(id);
    let resolved = folder.canonicalize().map_err(|error| format!("recording {id}: {error}"))?;
    if resolved.parent() != Some(root.as_path()) {
        return Err(format!("recording {id} is outside the recordings folder"));
    }
    fs::remove_dir_all(&resolved).map_err(|error| error.to_string())
}

#[derive(serde::Serialize, Debug, PartialEq)]
pub struct RecordingSummary {
    pub id: String,
    pub started_ms: u64,
    pub brush: String,
    pub stroke_count: usize,
}

/// Lists recordings under `root`, newest first. Folders without a readable strokes.json are skipped.
pub fn list_in(root: &Path) -> Vec<RecordingSummary> {
    let Ok(entries) = fs::read_dir(root) else { return Vec::new() };
    let mut list: Vec<RecordingSummary> = entries
        .filter_map(|entry| entry.ok())
        .filter_map(|entry| summarize(&entry.path()))
        .collect();
    list.sort_by(|a, b| b.started_ms.cmp(&a.started_ms));
    list
}

fn summarize(folder: &Path) -> Option<RecordingSummary> {
    let id = folder.file_name()?.to_str()?.to_string();
    validate_id(&id).ok()?;
    let text = fs::read_to_string(folder.join("strokes.json")).ok()?;
    let document: Value = serde_json::from_str(&text).ok()?;
    let strokes = document.get("strokes")?.as_array()?;
    let brush = strokes
        .iter()
        .find_map(|stroke| stroke.pointer("/settings/preset_path").and_then(Value::as_str))
        .and_then(|path| Path::new(path).file_name())
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    Some(RecordingSummary { id, started_ms: document.get("started_ms")?.as_u64()?, brush, stroke_count: strokes.len() })
}

fn unix_millis() -> u128 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0)
}

fn write_png(path: &Path, width: u32, height: u32, rgba: &[u8]) -> Result<(), String> {
    let expected = width as usize * height as usize * 4;
    if rgba.len() != expected {
        return Err(format!("canvas pixels: expected {expected} bytes, got {}", rgba.len()));
    }
    let file = fs::File::create(path).map_err(|error| error.to_string())?;
    let mut encoder = png::Encoder::new(BufWriter::new(file), width, height);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header().map_err(|error| error.to_string())?;
    writer.write_image_data(rgba).map_err(|error| error.to_string())
}

#[tauri::command]
pub async fn rust_record_start(replace_id: Option<String>) -> Result<(), String> {
    start(replace_id)
}

#[tauri::command]
pub async fn rust_record_list() -> Vec<RecordingSummary> {
    list_in(&recordings_root())
}

#[tauri::command]
pub async fn rust_record_delete(id: String) -> Result<(), String> {
    if !cfg!(debug_assertions) {
        return Err("recordings are only managed in debug builds".into());
    }
    delete_in(&recordings_root(), &id)
}

#[tauri::command]
pub async fn rust_record_stop() -> Result<String, String> {
    stop()
}

#[tauri::command]
pub async fn rust_record_status() -> bool {
    is_recording()
}

/// Called by `native_overlay.m` with the pen's raw pressure, before any LUT or mouse fallback.
#[unsafe(no_mangle)]
pub extern "C" fn rust_record_pen_event(phase: i32, x: f32, y: f32, pressure_raw: f32, tilt_x: f32, tilt_y: f32, timestamp: f64) {
    record_pen(phase, x, y, pressure_raw, tilt_x, tilt_y, timestamp);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn phase_codes_map_to_names_and_reject_unknown() {
        assert_eq!(phase_name(0), Some("down"));
        assert_eq!(phase_name(1), Some("move"));
        assert_eq!(phase_name(2), Some("up"));
        assert_eq!(phase_name(-1), None);
        assert_eq!(phase_name(3), None);
    }

    #[test]
    fn ids_must_be_plain_digits() {
        assert!(validate_id("1716000000123").is_ok());
        for bad in ["", "../x", "1/2", "..", "12a", " 12", "123456789012345678901"] {
            assert!(validate_id(bad).is_err(), "{bad} should be rejected");
        }
    }

    fn temp_root(name: &str) -> PathBuf {
        let root = std::env::temp_dir().join(format!("brush_record_{name}_{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("_recordings/100")).unwrap();
        fs::create_dir_all(root.join("outside")).unwrap();
        fs::write(root.join("outside/keep.txt"), "x").unwrap();
        root
    }

    #[test]
    fn delete_removes_only_the_named_recording() {
        let base = temp_root("delete_ok");
        let recordings = base.join("_recordings");
        delete_in(&recordings, "100").unwrap();
        assert!(!recordings.join("100").exists());
        assert!(base.join("outside/keep.txt").exists());
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn delete_rejects_traversal_and_keeps_outside_files() {
        let base = temp_root("delete_traversal");
        let recordings = base.join("_recordings");
        for bad in ["../outside", "..", "/", "100/../../outside"] {
            assert!(delete_in(&recordings, bad).is_err(), "{bad} should be rejected");
        }
        assert!(base.join("outside/keep.txt").exists());
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn list_reads_summaries_and_skips_broken_folders() {
        let base = temp_root("list");
        let recordings = base.join("_recordings");
        fs::write(
            recordings.join("100/strokes.json"),
            r#"{"started_ms":100,"width":1,"height":1,"strokes":[{"settings":{"preset_path":"/a/Brush X"}},{"settings":{}}]}"#,
        )
        .unwrap();
        fs::create_dir_all(recordings.join("200")).unwrap();
        fs::write(recordings.join("200/strokes.json"), "not json").unwrap();
        let list = list_in(&recordings);
        assert_eq!(list, vec![RecordingSummary { id: "100".into(), started_ms: 100, brush: "Brush X".into(), stroke_count: 2 }]);
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn png_rejects_wrong_pixel_count() {
        let path = std::env::temp_dir().join("brush_record_test_bad.png");
        assert!(write_png(&path, 2, 2, &[0; 3]).unwrap_err().contains("expected 16"));
    }

    #[test]
    fn start_rejects_bad_replace_id_before_touching_state() {
        assert!(start(Some("../x".into())).unwrap_err().contains("invalid"));
        assert!(STATE.lock().unwrap().is_none());
    }

    #[test]
    fn idle_recorder_ignores_pen_events() {
        // Not recording: no state is created and stop reports it.
        record_pen(PHASE_DOWN, 1.0, 2.0, 0.5, 0.0, 0.0, 1.0);
        assert!(STATE.lock().unwrap().is_none());
        assert!(stop().unwrap_err().contains("not recording"));
    }

    #[test]
    fn stroke_records_the_loaded_preset_folder_even_when_loaded_before_recording() {
        note_preset("/presets/Ink-1_Precision.kpp".into());
        let recording = Recording {
            started_ms: 0,
            width: 1,
            height: 1,
            preset_path: None,
            dynamics_ops: Vec::new(),
            strokes: Vec::new(),
            open: None,
            replace_id: None,
        };
        let settings = with_stroke_context(json!({"diameter": 3}), &recording);
        assert_eq!(settings["preset_path"], json!("/presets/Ink-1_Precision.kpp"));
        *LOADED_PRESET_PATH.lock().unwrap() = None;
    }
}
