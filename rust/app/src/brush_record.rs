//! Dev-only pen recorder. While recording it keeps every pen event (window point, canvas point, raw pressure)
//! and, per stroke, the brush as the engine held it at pen-down. Everything is kept in memory and written only
//! on Stop, so capture does not slow drawing. Stop writes `<repo>/test-brushes/_recordings/<unix-ms>/`
//! (git-ignored): `strokes.json` (compact), `app.png` (cropped to the painted area) and `snapshot/<n>/`
//! (each preset and its tip/pattern images, copied once per recording). Recordings stop by themselves at
//! 5 minutes or about 20 MB and say so in `strokes.json` under `notice`.

use std::fs;
use std::io::BufWriter;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

use serde_json::{Value, json};
use sketch_core::brush::config_json::config_to_json;
use sketch_core::brush::preset_files::preset_asset_names;

use crate::brush_commands::GLOBAL_SESSION;

/// Set only while recording. Idle pen events cost one atomic load.
static ACTIVE: AtomicBool = AtomicBool::new(false);
static STATE: Mutex<Option<Recording>> = Mutex::new(None);
/// Preset loaded last, with its files. Kept while idle, so a recording started later still has it.
static LOADED_PRESET: Mutex<Option<PresetCopy>> = Mutex::new(None);
/// Latest artboard rect and backing scale, kept while idle so a recording starts with the current view.
static VIEW: Mutex<Option<ViewState>> = Mutex::new(None);

/// Pen phase codes sent from `native_overlay.m`.
const PHASE_DOWN: i32 = 0;
const PHASE_MOVE: i32 = 1;
const PHASE_UP: i32 = 2;

/// A take stops itself at these limits. Events are about 110 bytes each in JSON.
pub const MAX_RECORDING_MS: u128 = 5 * 60 * 1000;
pub const MAX_RECORDING_BYTES: usize = 20 * 1024 * 1024;
const EVENT_BYTES_ESTIMATE: usize = 110;
/// Order of the values in each event array of `strokes.json`. Listed in the file too.
const EVENT_FIELDS: [&str; 10] = ["phase", "t", "window_x", "window_y", "canvas_x", "canvas_y", "pressure_raw", "tilt_x", "tilt_y", "view"];

/// Paper colour of the app canvas. Pixels of this colour are unpainted and cropped away from `app.png`.
const PAPER_RGBA: [u8; 4] = [255, 255, 255, 255];

/// One preset as loaded: its `.kpp` bytes and the tip and pattern files it names. Read when loaded, so the
/// copy survives the library preset being edited or deleted during the take.
#[derive(Debug, Clone, PartialEq)]
pub struct PresetCopy {
    pub kpp_name: String,
    pub kpp: Vec<u8>,
    pub tip: Option<(String, Vec<u8>)>,
    pub pattern: Option<(String, Vec<u8>)>,
}

/// Artboard rect in window points, and the window's backing scale.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ViewState {
    pub artboard: [f32; 4],
    pub backing_scale: f32,
}

struct Recording {
    started_ms: u128,
    started: Instant,
    width: u32,
    height: u32,
    bytes_estimate: usize,
    /// Distinct presets in use, each stored once.
    presets: Vec<PresetCopy>,
    /// Distinct effective brush configs, each stored once. Strokes refer to them by index.
    configs: Vec<Value>,
    /// Distinct views. A new entry is added only when the view changes.
    views: Vec<ViewState>,
    strokes: Vec<Value>,
    open: Option<OpenStroke>,
    /// Folder id of the take this one replaces. Deleted only after the new folder is written.
    replace_id: Option<String>,
    notice: Option<String>,
}

/// A stroke between pen-down and pen-up. Its brush is fixed at pen-down.
struct OpenStroke {
    seed: u64,
    preset: Option<usize>,
    config: Option<usize>,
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

/// Why a take must stop now, if it must. `None` while both limits hold.
pub fn limit_reached(elapsed_ms: u128, bytes: usize) -> Option<&'static str> {
    if elapsed_ms >= MAX_RECORDING_MS {
        return Some("stopped automatically: reached the 5 minute limit");
    }
    if bytes >= MAX_RECORDING_BYTES {
        return Some("stopped automatically: reached the 20 MB limit");
    }
    None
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
    let mut recording = Recording {
        started_ms: unix_millis(),
        started: Instant::now(),
        width,
        height,
        bytes_estimate: 0,
        presets: Vec::new(),
        configs: Vec::new(),
        views: Vec::new(),
        strokes: Vec::new(),
        open: None,
        replace_id,
        notice: None,
    };
    record_view(&mut recording);
    *state = Some(recording);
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
    let finished = finish_document(recording);
    write_snapshot(&folder, &finished.presets)?;
    let json = serde_json::to_string(&finished.json).map_err(|error| error.to_string())?;
    fs::write(folder.join("strokes.json"), json).map_err(|error| error.to_string())?;
    write_cropped_png(&folder.join("app.png"), &finished)?;
    // The old take goes only after the new one is complete.
    if let Some(old) = replace_id.filter(|old| *old != id) {
        delete_in(&root, &old)?;
    }
    Ok(folder.display().to_string())
}

pub fn is_recording() -> bool {
    ACTIVE.load(Ordering::Acquire)
}

/// Records one pen event. Called from the native pen handlers before any LUT or fallback.
/// `window_x/y` are the event's window point; `canvas_x/y` the mapped canvas point the engine received.
pub fn record_pen(phase: i32, window: (f32, f32), canvas: (f32, f32), pressure_raw: f32, tilt: (f32, f32), timestamp: f64, backing_scale: f32) {
    if !is_recording() {
        return;
    }
    let Some(name) = phase_name(phase) else { return };
    // The engine config is read before taking the recorder lock: the session lock is never held inside it.
    let config = if phase == PHASE_DOWN { current_config() } else { None };
    let mut guard = STATE.lock().unwrap();
    let Some(recording) = guard.as_mut() else { return };
    set_backing(backing_scale);
    record_view(recording);
    let view = recording.views.len().checked_sub(1).map(Value::from).unwrap_or(Value::Null);
    let event = json!([name, timestamp, window.0, window.1, canvas.0, canvas.1, pressure_raw, tilt.0, tilt.1, view]);
    match phase {
        PHASE_DOWN => {
            close_open(recording);
            let config = config.map(|config| store_config(recording, config));
            let preset = current_preset_index(recording);
            recording.open = Some(OpenStroke { seed: timestamp.to_bits(), preset, config, events: vec![event] });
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
    recording.bytes_estimate += EVENT_BYTES_ESTIMATE;
    if let Some(notice) = limit_reached(recording.started.elapsed().as_millis(), recording.bytes_estimate) {
        close_open(recording);
        recording.notice = Some(notice.to_string());
        ACTIVE.store(false, Ordering::Release);
    }
}

/// Remembers the preset loaded by `rust_brush_load_preset`. A running take stores it at the next pen-down.
pub fn note_preset(preset: PresetCopy) {
    *LOADED_PRESET.lock().unwrap() = Some(preset);
}

/// Remembers the artboard rect from the webview. A change during a take is stored as a new view.
pub fn note_artboard(x: f32, y: f32, width: f32, height: f32) {
    let backing = VIEW.lock().unwrap().as_ref().map(|view| view.backing_scale).unwrap_or(1.0);
    *VIEW.lock().unwrap() = Some(ViewState { artboard: [x, y, width, height], backing_scale: backing });
    if !is_recording() {
        return;
    }
    if let Some(recording) = STATE.lock().unwrap().as_mut() {
        record_view(recording);
    }
}

/// Stores the backing scale in the latest view and returns it to the caller for the event.
fn set_backing(backing_scale: f32) {
    let mut guard = VIEW.lock().unwrap();
    let artboard = guard.as_ref().map(|view| view.artboard).unwrap_or([0.0; 4]);
    *guard = Some(ViewState { artboard, backing_scale });
}

/// Appends the latest view to the take when it differs from the last stored view.
fn record_view(recording: &mut Recording) {
    let Some(view) = *VIEW.lock().unwrap() else { return };
    if recording.views.last() != Some(&view) {
        recording.views.push(view);
    }
}

fn close_open(recording: &mut Recording) {
    if let Some(open) = recording.open.take() {
        recording.strokes.push(json!({
            "seed": open.seed,
            "preset": open.preset,
            "config": open.config,
            "events": open.events,
        }));
    }
}

/// Index of the loaded preset in the take, adding it on first use. `None` when no preset is loaded.
fn current_preset_index(recording: &mut Recording) -> Option<usize> {
    let loaded = LOADED_PRESET.lock().unwrap().clone()?;
    match recording.presets.iter().position(|known| *known == loaded) {
        Some(index) => Some(index),
        None => {
            recording.presets.push(loaded);
            Some(recording.presets.len() - 1)
        }
    }
}

/// Index of the config in the take, adding it on first use. Equal configs share one entry.
fn store_config(recording: &mut Recording, config: Value) -> usize {
    match recording.configs.iter().position(|known| *known == config) {
        Some(index) => index,
        None => {
            recording.configs.push(config);
            recording.configs.len() - 1
        }
    }
}

/// Brush config in force now, as JSON. `None` when no document is open.
fn current_config() -> Option<Value> {
    let guard = GLOBAL_SESSION.lock().unwrap();
    let session = guard.as_ref()?;
    Some(config_to_json(&session.engine.config))
}

fn canvas_size() -> Result<(u32, u32), String> {
    let guard = GLOBAL_SESSION.lock().unwrap();
    let session = guard.as_ref().ok_or("open a document before recording")?;
    Ok((session.stack.width, session.stack.height))
}

/// A take ready to write: its JSON, the presets to copy, and the canvas pixels.
struct FinishedDocument {
    json: Value,
    presets: Vec<PresetCopy>,
    width: u32,
    pixels: Vec<u8>,
    /// Crop of `app.png` as `(x, y, w, h)` in canvas pixels. Also written to `strokes.json`.
    crop: (u32, u32, u32, u32),
}

fn finish_document(mut recording: Recording) -> FinishedDocument {
    close_open(&mut recording);
    let mut guard = GLOBAL_SESSION.lock().unwrap();
    // Recording reads the CPU display, so a GPU readback still in flight is applied first.
    #[cfg(target_os = "macos")]
    if let Some(session) = guard.as_mut() {
        crate::gpu_stroke::settle_session(session);
    }
    let (pixels, width, height) = match guard.as_ref() {
        Some(session) => (session.stack.get_display_pixels().to_vec(), session.stack.width, session.stack.height),
        None => (Vec::new(), recording.width, recording.height),
    };
    let presets: Vec<Value> = recording
        .presets
        .iter()
        .enumerate()
        .map(|(index, preset)| json!({"id": index, "name": preset.kpp_name, "file": format!("snapshot/{index}/preset.kpp")}))
        .collect();
    let views: Vec<Value> = recording.views.iter().map(|view| json!([view.artboard, view.backing_scale])).collect();
    let crop = painted_bounds(&pixels, width, height).unwrap_or((0, 0, 1, 1));
    let (x, y, w, h) = crop;
    let json = json!({
        "version": 2,
        "started_ms": recording.started_ms,
        "width": recording.width,
        "height": recording.height,
        "event_fields": EVENT_FIELDS,
        "views": views,
        "presets": presets,
        "configs": recording.configs,
        "strokes": recording.strokes,
        "notice": recording.notice,
        "app_offset": [x, y],
        "app_size": [w, h],
    });
    FinishedDocument { json, presets: recording.presets, width, pixels, crop }
}

/// Writes each preset and its tip/pattern files to `snapshot/<n>/`, laid out as `load_brush_from_files` expects.
fn write_snapshot(folder: &Path, presets: &[PresetCopy]) -> Result<(), String> {
    for (index, preset) in presets.iter().enumerate() {
        let dir = folder.join("snapshot").join(index.to_string());
        fs::create_dir_all(dir.join("brushes")).map_err(|error| error.to_string())?;
        fs::create_dir_all(dir.join("patterns")).map_err(|error| error.to_string())?;
        fs::write(dir.join("preset.kpp"), &preset.kpp).map_err(|error| error.to_string())?;
        if let Some((name, bytes)) = &preset.tip {
            fs::write(dir.join("brushes").join(name), bytes).map_err(|error| error.to_string())?;
        }
        if let Some((name, bytes)) = &preset.pattern {
            fs::write(dir.join("patterns").join(name), bytes).map_err(|error| error.to_string())?;
        }
    }
    Ok(())
}

/// Bounding box `(x, y, width, height)` of the pixels that differ from paper. `None` when nothing is painted.
pub fn painted_bounds(pixels: &[u8], width: u32, height: u32) -> Option<(u32, u32, u32, u32)> {
    let (w, h) = (width as usize, height as usize);
    if pixels.len() != w * h * 4 {
        return None;
    }
    let (mut min_x, mut min_y, mut max_x, mut max_y) = (usize::MAX, usize::MAX, 0usize, 0usize);
    for (index, pixel) in pixels.chunks_exact(4).enumerate() {
        if pixel == PAPER_RGBA {
            continue;
        }
        let (x, y) = (index % w, index / w);
        min_x = min_x.min(x);
        min_y = min_y.min(y);
        max_x = max_x.max(x);
        max_y = max_y.max(y);
    }
    (min_x != usize::MAX).then(|| (min_x as u32, min_y as u32, (max_x - min_x + 1) as u32, (max_y - min_y + 1) as u32))
}

/// Writes `app.png` cropped to the painted area. The crop offset and size go into `strokes.json` as
/// `app_offset` and `app_size`. A blank canvas writes a 1x1 paper pixel at offset (0, 0).
fn write_cropped_png(path: &Path, finished: &FinishedDocument) -> Result<(), String> {
    let (_, _, w, h) = finished.crop;
    let cropped = crop_rgba(&finished.pixels, finished.width, finished.crop);
    write_png(path, w, h, &cropped)
}

/// Copies the rectangle `(x, y, w, h)` out of an RGBA buffer. Blank canvases give one paper pixel.
pub fn crop_rgba(pixels: &[u8], width: u32, (x, y, w, h): (u32, u32, u32, u32)) -> Vec<u8> {
    if pixels.is_empty() {
        return PAPER_RGBA.repeat(1);
    }
    let row_bytes = w as usize * 4;
    let mut out = Vec::with_capacity(row_bytes * h as usize);
    for row in y..y + h {
        let start = (row as usize * width as usize + x as usize) * 4;
        out.extend_from_slice(&pixels[start..start + row_bytes]);
    }
    out
}

/// `<repo>/test-brushes/_recordings`. The repo root is one level above `app`.
fn recordings_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../test-brushes/_recordings")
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
    /// Total size of the folder in bytes.
    pub bytes: u64,
    /// Set when the take stopped itself at a limit.
    pub notice: Option<String>,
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
    let brush = document
        .pointer("/presets/0/name")
        .and_then(Value::as_str)
        .or_else(|| strokes.iter().find_map(|stroke| stroke.pointer("/settings/preset_path").and_then(Value::as_str)).and_then(|path| Path::new(path).file_name()?.to_str()))
        .unwrap_or_default()
        .to_string();
    let notice = document.get("notice").and_then(Value::as_str).map(str::to_string);
    Some(RecordingSummary { id, started_ms: document.get("started_ms")?.as_u64()?, brush, stroke_count: strokes.len(), bytes: folder_bytes(folder), notice })
}

/// Sum of file sizes under `folder`, recursively. Unreadable entries count as zero.
fn folder_bytes(folder: &Path) -> u64 {
    let Ok(entries) = fs::read_dir(folder) else { return 0 };
    entries
        .filter_map(|entry| entry.ok())
        .map(|entry| {
            let path = entry.path();
            if path.is_dir() { folder_bytes(&path) } else { entry.metadata().map(|meta| meta.len()).unwrap_or(0) }
        })
        .sum()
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

/// Reads a preset and its image assets from the library. Only debug builds call this, on preset load.
/// A missing or unreadable asset is left out; the replay then reports the preset as incomplete.
pub fn capture_preset(kpp_path: &Path, brushes_dir: &Path, patterns_dir: &Path) -> Result<PresetCopy, String> {
    let kpp = fs::read(kpp_path).map_err(|error| format!("{}: {error}", kpp_path.display()))?;
    let names = preset_asset_names(&kpp).map_err(|error| error.to_string())?;
    let tip = names.tip.and_then(|name| fs::read(brushes_dir.join(&name)).ok().map(|bytes| (name, bytes)));
    let pattern = names.pattern.and_then(|name| fs::read(patterns_dir.join(&name)).ok().map(|bytes| (name, bytes)));
    let kpp_name = kpp_path.file_name().and_then(|name| name.to_str()).unwrap_or("preset.kpp").to_string();
    Ok(PresetCopy { kpp_name, kpp, tip, pattern })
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

/// Called by `native_overlay.m` for each pen event. `window` is the event point in window coordinates,
/// `canvas` the same point mapped to canvas pixels, `pressure_raw` is before any LUT or mouse fallback.
#[unsafe(no_mangle)]
pub extern "C" fn rust_record_pen_event(phase: i32, window_x: f32, window_y: f32, canvas_x: f32, canvas_y: f32, pressure_raw: f32, tilt_x: f32, tilt_y: f32, timestamp: f64, backing_scale: f32) {
    record_pen(phase, (window_x, window_y), (canvas_x, canvas_y), pressure_raw, (tilt_x, tilt_y), timestamp, backing_scale);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_root(name: &str) -> PathBuf {
        let root = std::env::temp_dir().join(format!("brush_record_{name}_{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("_recordings/100")).unwrap();
        fs::create_dir_all(root.join("outside")).unwrap();
        fs::write(root.join("outside/keep.txt"), "x").unwrap();
        root
    }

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
    fn list_reads_summaries_sizes_and_skips_broken_folders() {
        let base = temp_root("list");
        let recordings = base.join("_recordings");
        let body = r#"{"version":2,"started_ms":100,"presets":[{"id":0,"name":"Ink.kpp","file":"snapshot/0/preset.kpp"}],"strokes":[{},{}],"notice":"stopped automatically: reached the 5 minute limit"}"#;
        fs::write(recordings.join("100/strokes.json"), body).unwrap();
        fs::create_dir_all(recordings.join("100/snapshot/0")).unwrap();
        fs::write(recordings.join("100/snapshot/0/preset.kpp"), [0u8; 40]).unwrap();
        fs::create_dir_all(recordings.join("200")).unwrap();
        fs::write(recordings.join("200/strokes.json"), "not json").unwrap();
        let list = list_in(&recordings);
        assert_eq!(
            list,
            vec![RecordingSummary {
                id: "100".into(),
                started_ms: 100,
                brush: "Ink.kpp".into(),
                stroke_count: 2,
                bytes: body.len() as u64 + 40,
                notice: Some("stopped automatically: reached the 5 minute limit".into()),
            }]
        );
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn limits_stop_a_take_at_five_minutes_or_twenty_megabytes() {
        assert_eq!(limit_reached(MAX_RECORDING_MS - 1, MAX_RECORDING_BYTES - 1), None);
        assert!(limit_reached(MAX_RECORDING_MS, 0).unwrap().contains("5 minute"));
        assert!(limit_reached(0, MAX_RECORDING_BYTES).unwrap().contains("20 MB"));
    }

    #[test]
    fn painted_bounds_ignore_paper_and_crop_exactly() {
        // 4x3 canvas, paper everywhere except (1,1) and (2,2).
        let mut pixels = PAPER_RGBA.repeat(12);
        for (x, y) in [(1usize, 1usize), (2, 2)] {
            let start = (y * 4 + x) * 4;
            pixels[start..start + 4].copy_from_slice(&[9, 8, 7, 255]);
        }
        assert_eq!(painted_bounds(&pixels, 4, 3), Some((1, 1, 2, 2)));
        let cropped = crop_rgba(&pixels, 4, (1, 1, 2, 2));
        assert_eq!(cropped.len(), 2 * 2 * 4);
        assert_eq!(&cropped[0..4], &[9, 8, 7, 255]);
        assert_eq!(&cropped[4..8], &PAPER_RGBA);
    }

    #[test]
    fn blank_and_malformed_canvases_have_no_bounds() {
        assert_eq!(painted_bounds(&PAPER_RGBA.repeat(4), 2, 2), None);
        assert_eq!(painted_bounds(&[0u8; 3], 1, 1), None);
        assert_eq!(crop_rgba(&[], 0, (0, 0, 1, 1)), PAPER_RGBA.to_vec());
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
        record_pen(PHASE_DOWN, (1.0, 2.0), (1.0, 2.0), 0.5, (0.0, 0.0), 1.0, 2.0);
        assert!(STATE.lock().unwrap().is_none());
        assert!(stop().unwrap_err().contains("not recording"));
    }

    #[test]
    fn equal_presets_and_configs_are_stored_once() {
        let preset = PresetCopy { kpp_name: "Ink.kpp".into(), kpp: vec![1, 2], tip: None, pattern: None };
        let mut recording = empty_recording();
        *LOADED_PRESET.lock().unwrap() = Some(preset.clone());
        assert_eq!(current_preset_index(&mut recording), Some(0));
        assert_eq!(current_preset_index(&mut recording), Some(0));
        assert_eq!(recording.presets.len(), 1);
        *LOADED_PRESET.lock().unwrap() = None;
        assert_eq!(current_preset_index(&mut recording), None);
        assert_eq!(store_config(&mut recording, json!({"diameter": 3})), 0);
        assert_eq!(store_config(&mut recording, json!({"diameter": 3})), 0);
        assert_eq!(store_config(&mut recording, json!({"diameter": 4})), 1);
    }

    #[test]
    fn view_is_stored_only_when_it_changes() {
        let mut recording = empty_recording();
        *VIEW.lock().unwrap() = Some(ViewState { artboard: [1.0, 2.0, 300.0, 200.0], backing_scale: 2.0 });
        record_view(&mut recording);
        record_view(&mut recording);
        assert_eq!(recording.views.len(), 1);
        *VIEW.lock().unwrap() = Some(ViewState { artboard: [1.0, 2.0, 600.0, 400.0], backing_scale: 2.0 });
        record_view(&mut recording);
        assert_eq!(recording.views.len(), 2);
        *VIEW.lock().unwrap() = None;
    }

    #[test]
    fn capture_reads_the_preset_and_its_assets_at_load_time() {
        let base = std::env::temp_dir().join(format!("brush_record_capture_{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(&base).unwrap();
        let kpp = base.join("Ink.kpp");
        fs::write(&kpp, b"not a real preset").unwrap();
        // An unparsable preset is refused, so nothing half-copied is stored.
        assert!(capture_preset(&kpp, &base, &base).is_err());
        assert!(capture_preset(&base.join("missing.kpp"), &base, &base).is_err());
        let _ = fs::remove_dir_all(&base);
    }

    fn empty_recording() -> Recording {
        Recording {
            started_ms: 0,
            started: Instant::now(),
            width: 1,
            height: 1,
            bytes_estimate: 0,
            presets: Vec::new(),
            configs: Vec::new(),
            views: Vec::new(),
            strokes: Vec::new(),
            open: None,
            replace_id: None,
            notice: None,
        }
    }
}
