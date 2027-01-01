use serde::{Deserialize, Serialize};
use sketch_core::{
    parse_gbr, parse_pat, BrushConfig, BrushTipType, ColorBlendMode, CompositeStack,
    PatternData, PatternRegistry, PixelBrushEngine, PredefinedTipData, SensorType, StrokeEvent,
    TailPreview, TextureBlendMode, TextureConfig, TipRegistry,
};
use sketch_core::brush::preset_load::SensorCurve;
use crate::preset_dto::{curve_point_dto, CurvePointDto};
use crate::studio_edit::edited_load;
use crate::studio_session::{PresetEdits, StudioState};
use crate::{preset_store, resources};
use tauri::State;

/// Default artwork size: A4 portrait at 300 DPI. Mirrors DEFAULT_ARTWORK_* in ui/types/document.ts.
const DEFAULT_ARTWORK_WIDTH: u32 = 2480;
const DEFAULT_ARTWORK_HEIGHT: u32 = 3508;
use sketch_core::brush::kpp::SpacingPair;
use std::sync::Mutex;

/// Shared application state managing the active Rust composite canvas stack and brush engine.
pub struct BrushEngineState {
    pub inner: Mutex<BrushSession>,
}

pub struct BrushSession {
    pub stack: CompositeStack,
    pub engine: PixelBrushEngine,
    pub tip_registry: TipRegistry,
    pub pattern_registry: PatternRegistry,
    /// NSEvent timestamp (seconds since boot) of the stroke's first event.
    pub stroke_start_timestamp: f64,
    /// Set while the active brush uses an engine Laya cannot paint with. Native strokes are ignored.
    pub paint_blocked: bool,
    /// Id of the preset whose settings are in `engine.config`, if one was loaded. Studio edits go live only for it.
    pub loaded_preset_id: Option<String>,
}

impl Default for BrushEngineState {
    fn default() -> Self {
        Self {
            inner: Mutex::new(BrushSession {
                stack: CompositeStack::with_background(DEFAULT_ARTWORK_WIDTH, DEFAULT_ARTWORK_HEIGHT, [255, 255, 255, 255], true),
                engine: PixelBrushEngine::new(BrushConfig::native_app_default()),
                tip_registry: TipRegistry::new(),
                pattern_registry: PatternRegistry::new(),
                stroke_start_timestamp: 0.0,
                paint_blocked: false,
                loaded_preset_id: None,
            }),
        }
    }
}

// Global reference for native Cocoa C FFI callbacks
pub(crate) static GLOBAL_SESSION: Mutex<Option<BrushSession>> = Mutex::new(None);

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct StrokeTelemetryDto {
    pub is_drawing: bool,
    pub x: f32,
    pub y: f32,
    pub pressure: f32,
    pub tilt_x: f32,
    pub tilt_y: f32,
    pub tilt_elevation: f32,
    pub tilt_azimuth: f32,
    pub velocity: f32,
    pub total_distance: f32,
    pub stroke_direction: f32,
    pub initial_direction: f32,
    pub event_count: u64,
}

static LAST_TELEMETRY: Mutex<Option<StrokeTelemetryDto>> = Mutex::new(None);
static NATIVE_EVENT_COUNT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

#[unsafe(no_mangle)]
pub extern "C" fn rust_overlay_init(width: u32, height: u32) {
    let mut guard = GLOBAL_SESSION.lock().unwrap();
    let config = guard.as_ref().map(|s| s.engine.config.clone()).unwrap_or_else(crate::initial_brush::startup_brush_config);
    // A new canvas keeps the zoom the artboard last reported, so velocity does not jump back to 1.0.
    let canvas_px_per_point = guard.as_ref().map_or(1.0, |s| s.engine.canvas_px_per_point);

    let (tips, patterns) = if let Some(s) = guard.as_ref() {
        (s.tip_registry.clone(), s.pattern_registry.clone())
    } else {
        (TipRegistry::new(), PatternRegistry::new())
    };

    let paint_blocked = guard.as_ref().is_some_and(|s| s.paint_blocked);
    let loaded_preset_id = guard.as_ref().and_then(|s| s.loaded_preset_id.clone());
    let mut engine = PixelBrushEngine::new(config);
    engine.set_canvas_px_per_point(canvas_px_per_point);
    *guard = Some(BrushSession {
        stack: CompositeStack::with_background(width, height, [255, 255, 255, 255], true),
        engine,
        tip_registry: tips,
        pattern_registry: patterns,
        stroke_start_timestamp: 0.0,
        paint_blocked,
        loaded_preset_id,
    });
    drop(guard);
    // A new canvas is white, so the GPU mirror must take all of it. Flag off: skipped entirely.
    #[cfg(target_os = "macos")]
    if crate::gpu_canvas::requested() {
        crate::gpu_stroke::reset_for_new_canvas();
        crate::gpu_stroke::warm_up();
        let _ = rust_overlay_gpu_upload(0, 0, 0, 0);
    }
}

/// Copies a dirty rect of a finished CPU display into the GPU mirror, or the whole display when `rect` is None.
/// Caller holds the session lock. Returns false when the GPU path failed.
#[cfg(target_os = "macos")]
fn upload_display_locked(session: &BrushSession, rect: Option<[i32; 4]>) -> bool {
    let stack = &session.stack;
    crate::gpu_canvas::upload_display(stack.get_display_pixels(), stack.display_framebuffer.stride, stack.width as u32, stack.height as u32, rect)
}

/// Lands any GPU readback in flight before a CPU pixel read or write, so the CPU layer is whole. Flag off: no-op.
/// Blocks on the GPU when a readback is pending, so only the flows that read or change CPU pixels call it.
fn settle_cpu_pixels(session: &mut BrushSession) {
    #[cfg(target_os = "macos")]
    crate::gpu_stroke::settle_session(session);
    #[cfg(not(target_os = "macos"))]
    let _ = session;
}

/// Tells the GPU display that a layer edit changed what is shown (no stroke is involved). Flag off: no-op.
fn layers_changed(session: &mut BrushSession) {
    crate::layer_thumbnails::note_layers_changed();
    #[cfg(target_os = "macos")]
    crate::gpu_stroke::layers_changed_session(session);
    #[cfg(not(target_os = "macos"))]
    let _ = session;
}

/// Writes a dirty rect into the caller's out-parameters, if they are set. Returns true (the stroke painted something).
fn write_dirty_out(rect: [i32; 4], out_x: *mut i32, out_y: *mut i32, out_w: *mut i32, out_h: *mut i32) -> bool {
    if !out_x.is_null() && !out_y.is_null() && !out_w.is_null() && !out_h.is_null() {
        unsafe {
            *out_x = rect[0];
            *out_y = rect[1];
            *out_w = rect[2];
            *out_h = rect[3];
        }
    }
    true
}

/// Mirrors a dirty rect of the CPU display framebuffer into the GPU canvas. `w` or `h` <= 0 uploads the whole canvas.
/// Returns false when the GPU path failed and the caller must fall back to CPU paint. Returns true when the GPU path is
/// off. Called on the main thread after each paint, end-of-stroke, and display refresh.
#[cfg(target_os = "macos")]
#[unsafe(no_mangle)]
pub extern "C" fn rust_overlay_gpu_upload(x: i32, y: i32, w: i32, h: i32) -> bool {
    let guard = GLOBAL_SESSION.lock().unwrap();
    let Some(session) = guard.as_ref() else {
        return true;
    };
    // A GPU stroke or an unapplied readback owns the pixels. The GPU frame copies its own display rect.
    if crate::gpu_stroke::gpu_owns_pixels() {
        return true;
    }
    let stack = &session.stack;
    let rect = if w <= 0 || h <= 0 { None } else { Some([x, y, w, h]) };
    crate::gpu_canvas::upload_display(
        stack.get_display_pixels(),
        stack.display_framebuffer.stride,
        stack.width as u32,
        stack.height as u32,
        rect,
    )
}

/// Opens a frame-timing window for this stroke (`SKETCH_TIMING=1`). Labels: display path and active stabilisers.
fn frame_timing_stroke_begin(session: &BrushSession) {
    #[cfg(target_os = "macos")]
    let canvas = if crate::gpu_canvas::requested() { "gpu" } else { "cpu" };
    #[cfg(not(target_os = "macos"))]
    let canvas = "cpu";
    let config = &session.engine.config;
    let smoothing = crate::frame_timing::smoothing_label(config.moving_average.enabled, config.pull_string.enabled);
    crate::frame_timing::stroke_begin(canvas, smoothing);
}

#[unsafe(no_mangle)]
pub extern "C" fn rust_overlay_begin_stroke(x: f32, y: f32, pressure: f32, timestamp: f64) {
    let _ = rust_overlay_begin_stroke_dirty(x, y, pressure, timestamp, std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut());
}

/// The Studio pressure curve, applied once to raw input before the engine sees it. The engine does not apply it again.
fn curve_mapped_pressure(config: &BrushConfig, pressure: f32) -> f32 {
    config.pressure_lut.as_ref().map_or(pressure, |lut| sketch_core::stroke::apply_pressure_lut(lut, pressure))
}

#[unsafe(no_mangle)]
pub extern "C" fn rust_overlay_begin_stroke_dirty(
    x: f32,
    y: f32,
    pressure: f32,
    timestamp: f64,
    out_x: *mut i32,
    out_y: *mut i32,
    out_w: *mut i32,
    out_h: *mut i32,
) -> bool {
    rust_overlay_begin_stroke_tilt_dirty(x, y, pressure, timestamp, 0.0, 0.0, out_x, out_y, out_w, out_h)
}

#[unsafe(no_mangle)]
pub extern "C" fn rust_overlay_begin_stroke_tilt_dirty(
    x: f32,
    y: f32,
    pressure: f32,
    timestamp: f64,
    tilt_x: f32,
    tilt_y: f32,
    out_x: *mut i32,
    out_y: *mut i32,
    out_w: *mut i32,
    out_h: *mut i32,
) -> bool {
    let mut guard = GLOBAL_SESSION.lock().unwrap();
    if let Some(session) = guard.as_mut().filter(|s| !s.paint_blocked) {
        session.stroke_start_timestamp = timestamp;
        // Fuzzy sensors draw from this seed, so each stroke gets its own pattern (brush/fuzzy.rs).
        session.engine.set_stroke_seed(timestamp.to_bits());
        frame_timing_stroke_begin(session);
        let event = StrokeEvent::with_tilt(x, y, curve_mapped_pressure(&session.engine.config, pressure), 0.0, tilt_x, tilt_y);
        let count = NATIVE_EVENT_COUNT.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;
        if let Ok(mut telem_guard) = LAST_TELEMETRY.lock() {
            *telem_guard = Some(StrokeTelemetryDto {
                is_drawing: true,
                x,
                y,
                pressure,
                tilt_x,
                tilt_y,
                tilt_elevation: event.tilt_elevation(),
                tilt_azimuth: event.tilt_azimuth(),
                velocity: 0.0,
                total_distance: 0.0,
                stroke_direction: 0.0,
                initial_direction: 0.0,
                event_count: count,
            });
        }
        #[cfg(target_os = "macos")]
        if let Some(gpu_dirty) = crate::gpu_stroke::begin_stroke(session, event, timestamp.to_bits()) {
            crate::frame_timing::note_gpu_engine();
            return gpu_dirty.is_some_and(|r| write_dirty_out([r.x as i32, r.y as i32, r.w as i32, r.h as i32], out_x, out_y, out_w, out_h));
        }
        if let Some(r) = session.engine.begin_stroke_on_stack(event, &mut session.stack) {
            if !out_x.is_null() && !out_y.is_null() && !out_w.is_null() && !out_h.is_null() {
                unsafe {
                    *out_x = r.x;
                    *out_y = r.y;
                    *out_w = r.w;
                    *out_h = r.h;
                }
            }
            return true;
        }
    }
    false
}

#[unsafe(no_mangle)]
pub extern "C" fn rust_overlay_paint_event(x: f32, y: f32, pressure: f32, timestamp: f64) {
    let _ = rust_overlay_paint_event_dirty(x, y, pressure, timestamp, std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut());
}

#[unsafe(no_mangle)]
pub extern "C" fn rust_overlay_paint_event_dirty(
    x: f32,
    y: f32,
    pressure: f32,
    timestamp: f64,
    out_x: *mut i32,
    out_y: *mut i32,
    out_w: *mut i32,
    out_h: *mut i32,
) -> bool {
    rust_overlay_paint_event_tilt_dirty(x, y, pressure, timestamp, 0.0, 0.0, out_x, out_y, out_w, out_h)
}

#[unsafe(no_mangle)]
pub extern "C" fn rust_overlay_paint_event_tilt_dirty(
    x: f32,
    y: f32,
    pressure: f32,
    timestamp: f64,
    tilt_x: f32,
    tilt_y: f32,
    out_x: *mut i32,
    out_y: *mut i32,
    out_w: *mut i32,
    out_h: *mut i32,
) -> bool {
    let mut guard = GLOBAL_SESSION.lock().unwrap();
    if let Some(session) = guard.as_mut().filter(|s| !s.paint_blocked) {
        let time_sec = sketch_core::stroke::stroke_event_time_seconds(timestamp, session.stroke_start_timestamp);
        let event = StrokeEvent::with_tilt(x, y, curve_mapped_pressure(&session.engine.config, pressure), time_sec, tilt_x, tilt_y);
        let count = NATIVE_EVENT_COUNT.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;
        let vel = session.engine.current_velocity;
        let dist = session.engine.total_distance;
        let dir = session.engine.current_stroke_direction;
        let init_dir = session.engine.initial_stroke_direction;
        if let Ok(mut telem_guard) = LAST_TELEMETRY.lock() {
            *telem_guard = Some(StrokeTelemetryDto {
                is_drawing: true,
                x,
                y,
                pressure,
                tilt_x,
                tilt_y,
                tilt_elevation: event.tilt_elevation(),
                tilt_azimuth: event.tilt_azimuth(),
                velocity: vel,
                total_distance: dist,
                stroke_direction: dir,
                initial_direction: init_dir,
                event_count: count,
            });
        }
        #[cfg(target_os = "macos")]
        if let Some(gpu_dirty) = crate::gpu_stroke::paint_event(session, event) {
            return gpu_dirty.is_some_and(|r| write_dirty_out([r.x as i32, r.y as i32, r.w as i32, r.h as i32], out_x, out_y, out_w, out_h));
        }
        if let Some(r) = session.engine.paint_to_stack(event, &mut session.stack) {
            if !out_x.is_null() && !out_y.is_null() && !out_w.is_null() && !out_h.is_null() {
                unsafe {
                    *out_x = r.x;
                    *out_y = r.y;
                    *out_w = r.w;
                    *out_h = r.h;
                }
            }
            return true;
        }
    }
    false
}

#[unsafe(no_mangle)]
pub extern "C" fn rust_overlay_end_stroke() {
    let _ = rust_overlay_end_stroke_dirty(std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut());
}

#[unsafe(no_mangle)]
pub extern "C" fn rust_overlay_end_stroke_dirty(
    out_x: *mut i32,
    out_y: *mut i32,
    out_w: *mut i32,
    out_h: *mut i32,
) -> bool {
    crate::frame_timing::stroke_end();
    if let Ok(mut telem_guard) = LAST_TELEMETRY.lock() {
        if let Some(t) = telem_guard.as_mut() {
            t.is_drawing = false;
        }
    }
    let mut guard = GLOBAL_SESSION.lock().unwrap();
    if let Some(session) = guard.as_mut() {
        #[cfg(target_os = "macos")]
        if let Some(gpu_dirty) = crate::gpu_stroke::end_stroke(session) {
            // The readback may still be in flight; the thumbnail fetch refuses until it lands, so noting now is safe.
            crate::layer_thumbnails::note_layer_changed(&session.stack.active_layer_id);
            return gpu_dirty.is_some_and(|r| write_dirty_out([r.x as i32, r.y as i32, r.w as i32, r.h as i32], out_x, out_y, out_w, out_h));
        }
        let dirty = session.engine.finish_stroke_on_stack(&mut session.stack);
        session.engine.end_stroke();
        crate::layer_thumbnails::note_layer_changed(&session.stack.active_layer_id);
        if let Some(r) = dirty {
            if !out_x.is_null() && !out_y.is_null() && !out_w.is_null() && !out_h.is_null() {
                unsafe {
                    *out_x = r.x;
                    *out_y = r.y;
                    *out_w = r.w;
                    *out_h = r.h;
                }
            }
            return true;
        }
    }
    false
}

#[unsafe(no_mangle)]
pub extern "C" fn rust_overlay_get_pixels(out_width: *mut i32, out_height: *mut i32) -> *const u8 {
    let mut guard = GLOBAL_SESSION.lock().unwrap();
    if let Some(session) = guard.as_mut() {
        settle_cpu_pixels(session);
        if !out_width.is_null() {
            unsafe { *out_width = session.stack.width as i32 };
        }
        if !out_height.is_null() {
            unsafe { *out_height = session.stack.height as i32 };
        }
        session.stack.get_display_pixels().as_ptr()
    } else {
        std::ptr::null()
    }
}

/// Canvas size in px, read without settling pending GPU readbacks. Per-event code on the GPU path uses this in place of
/// `rust_overlay_get_pixels`, which can block. Writes nothing when no session exists or a pointer is null.
#[unsafe(no_mangle)]
pub extern "C" fn rust_overlay_get_canvas_size(out_width: *mut i32, out_height: *mut i32) {
    let guard = GLOBAL_SESSION.lock().unwrap();
    if let Some(session) = guard.as_ref() {
        if !out_width.is_null() {
            unsafe { *out_width = session.stack.width as i32 };
        }
        if !out_height.is_null() {
            unsafe { *out_height = session.stack.height as i32 };
        }
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn rust_overlay_get_diameter() -> f32 {
    let guard = GLOBAL_SESSION.lock().unwrap();
    guard.as_ref().map(|s| s.engine.config.diameter).unwrap_or(32.0)
}

#[unsafe(no_mangle)]
pub extern "C" fn rust_overlay_get_size_dynamics() -> bool {
    let guard = GLOBAL_SESSION.lock().unwrap();
    guard.as_ref().map(|s| s.engine.config.size_by_pressure).unwrap_or(true)
}

/// Release-tail preview of the live stroke, kept alive until the next call so the native side can read it.
static LAST_TAIL_PREVIEW: Mutex<Option<TailPreview>> = Mutex::new(None);

/// Writes the release-tail preview rect and returns its RGBA8 pixels, or null when there is nothing to draw.
/// Null while paint is blocked, so no preview appears for a stroke that will not paint.
/// Recomputes the preview (copies the active layer), so call it once per redraw, not once per pen event.
#[unsafe(no_mangle)]
pub extern "C" fn rust_overlay_get_tail_preview(
    out_x: *mut i32,
    out_y: *mut i32,
    out_w: *mut i32,
    out_h: *mut i32,
) -> *const u8 {
    let preview = {
        let guard = GLOBAL_SESSION.lock().unwrap();
        match guard.as_ref().filter(|s| !s.paint_blocked) {
            Some(session) => session.engine.preview_release_tail(&session.stack),
            None => None,
        }
    };
    let mut last = LAST_TAIL_PREVIEW.lock().unwrap();
    *last = preview;
    write_tail_preview_out(last.as_ref(), out_x, out_y, out_w, out_h)
}

/// Same output as `rust_overlay_get_tail_preview`, but returns the preview computed by the last call without
/// recomputing it. Only valid while the stroke state has not changed since that call.
#[unsafe(no_mangle)]
pub extern "C" fn rust_overlay_get_last_tail_preview(
    out_x: *mut i32,
    out_y: *mut i32,
    out_w: *mut i32,
    out_h: *mut i32,
) -> *const u8 {
    let last = LAST_TAIL_PREVIEW.lock().unwrap();
    write_tail_preview_out(last.as_ref(), out_x, out_y, out_w, out_h)
}

/// Writes the rect of `preview` to the out pointers and returns its pixels, or null when there is no preview.
fn write_tail_preview_out(
    preview: Option<&TailPreview>,
    out_x: *mut i32,
    out_y: *mut i32,
    out_w: *mut i32,
    out_h: *mut i32,
) -> *const u8 {
    let Some(preview) = preview else {
        return std::ptr::null();
    };
    if !out_x.is_null() && !out_y.is_null() && !out_w.is_null() && !out_h.is_null() {
        unsafe {
            *out_x = preview.rect.x;
            *out_y = preview.rect.y;
            *out_w = preview.rect.w;
            *out_h = preview.rect.h;
        }
    }
    preview.pixels.as_ptr()
}

#[unsafe(no_mangle)]
pub extern "C" fn rust_overlay_get_smoothed_tip(out_x: *mut f32, out_y: *mut f32) -> bool {
    let guard = GLOBAL_SESSION.lock().unwrap();
    if let Some(ref session) = *guard {
        if session.engine.config.pull_string.enabled {
            if let Some((x, y)) = session.engine.pull_string.smoothed_tip {
                if !out_x.is_null() && !out_y.is_null() {
                    unsafe {
                        *out_x = x;
                        *out_y = y;
                    }
                    return true;
                }
            }
        }
        if let Some(m) = session.engine.trajectory.prev_midpoint {
            if !out_x.is_null() && !out_y.is_null() {
                unsafe {
                    *out_x = m.x;
                    *out_y = m.y;
                }
                return true;
            }
        }
        if let Some(e) = session.engine.trajectory.prev_event {
            if !out_x.is_null() && !out_y.is_null() {
                unsafe {
                    *out_x = e.x;
                    *out_y = e.y;
                }
                return true;
            }
        }
    }
    false
}

#[unsafe(no_mangle)]
pub extern "C" fn rust_overlay_get_brush_color(out_rgba: *mut u8) {
    let guard = GLOBAL_SESSION.lock().unwrap();
    if let Some(ref session) = *guard {
        if !out_rgba.is_null() {
            let color = session.engine.config.color;
            unsafe {
                *out_rgba.add(0) = color[0];
                *out_rgba.add(1) = color[1];
                *out_rgba.add(2) = color[2];
                *out_rgba.add(3) = color[3];
            }
        }
    }
}

#[cfg(target_os = "macos")]
unsafe extern "C" {
    pub fn setup_native_canvas_overlay(ns_window_ptr: *mut std::ffi::c_void, ns_view_ptr: *mut std::ffi::c_void);
    pub fn attach_gpu_canvas_spike();
    pub fn set_native_overlay_modal_open(is_open: bool);
    pub fn set_native_overlay_pan_active(is_panning: bool);
    pub fn update_canvas_artboard_rect(x: f32, y: f32, width: f32, height: f32);
    pub fn trigger_native_overlay_repaint();
    pub fn set_ui_blocking_rects(rects: *const f32, count: u32);
    pub fn set_workspace_theme(is_dark: bool);
    pub fn set_native_app_dock_icon(bytes: *const u8, length: u32);
}

#[tauri::command]
pub async fn rust_set_workspace_theme(is_dark: bool) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    unsafe {
        set_workspace_theme(is_dark);
    }
    #[cfg(not(target_os = "macos"))]
    let _ = is_dark;
    Ok(())
}

#[tauri::command]
pub async fn rust_set_ui_blocking_rects(rects: Vec<[f32; 4]>) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    unsafe {
        let flattened: Vec<f32> = rects.iter().flat_map(|r| r.iter().copied()).collect();
        set_ui_blocking_rects(flattened.as_ptr(), rects.len() as u32);
    }
    #[cfg(not(target_os = "macos"))]
    let _ = rects;
    Ok(())
}

#[tauri::command]
pub async fn rust_update_artboard_rect(x: f32, y: f32, width: f32, height: f32) -> Result<(), String> {
    crate::brush_record::note_artboard(x, y, width, height);
    // Zoom changes how many canvas pixels one window point covers. Velocity must follow it.
    if let Some(session) = GLOBAL_SESSION.lock().unwrap().as_mut() {
        session.engine.set_canvas_px_per_point(session.stack.width as f32 / width);
    }
    #[cfg(target_os = "macos")]
    unsafe {
        update_canvas_artboard_rect(x, y, width, height);
    }
    #[cfg(not(target_os = "macos"))]
    let _ = (x, y, width, height);
    Ok(())
}

#[tauri::command]
pub async fn rust_brush_set_pan_active(is_panning: bool) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    unsafe {
        set_native_overlay_pan_active(is_panning);
    }
    #[cfg(not(target_os = "macos"))]
    let _ = is_panning;
    Ok(())
}

#[tauri::command]
pub async fn rust_set_document_size(width: u32, height: u32) -> Result<(), String> {
    rust_overlay_init(width, height);
    crate::layer_thumbnails::note_layers_changed();
    // The renderer is sized to the canvas, so rebuild it now, before the next stroke. Flag off: no-op.
    #[cfg(target_os = "macos")]
    crate::gpu_stroke::warm_up();
    #[cfg(target_os = "macos")]
    unsafe {
        trigger_native_overlay_repaint();
    }
    Ok(())
}

// ============================================================================
// Layer Management Tauri IPC Commands
// ============================================================================

#[tauri::command]
pub async fn rust_layer_add(id: String, name: String) -> Result<(), String> {
    let mut guard = GLOBAL_SESSION.lock().unwrap();
    if let Some(session) = guard.as_mut() {
        session.stack.add_layer(id, name)?;
        layers_changed(session);
    }
    #[cfg(target_os = "macos")]
    unsafe {
        trigger_native_overlay_repaint();
    }
    Ok(())
}

#[tauri::command]
pub async fn rust_layer_add_vector(id: String, name: String) -> Result<(), String> {
    let mut guard = GLOBAL_SESSION.lock().unwrap();
    if let Some(session) = guard.as_mut() {
        session.stack.add_vector_layer(id, name)?;
    }
    #[cfg(target_os = "macos")]
    unsafe {
        trigger_native_overlay_repaint();
    }
    Ok(())
}

#[tauri::command]
pub async fn rust_layer_vector_erase_at(
    id: String,
    x: f32,
    y: f32,
    radius: f32,
    erase_to_intersection: bool,
) -> Result<Option<[i32; 4]>, String> {
    let mut guard = GLOBAL_SESSION.lock().unwrap();
    let dirty = if let Some(session) = guard.as_mut() {
        let dirty = session.stack.vector_erase_at(&id, x, y, radius, erase_to_intersection);
        crate::layer_thumbnails::note_layer_changed(&id);
        dirty
    } else {
        None
    };
    #[cfg(target_os = "macos")]
    unsafe {
        trigger_native_overlay_repaint();
    }
    Ok(dirty.map(|r| [r.x, r.y, r.w, r.h]))
}

#[tauri::command]
pub async fn rust_layer_adjust_vector_line_width(
    id: String,
    factor: f32,
) -> Result<Option<[i32; 4]>, String> {
    let mut guard = GLOBAL_SESSION.lock().unwrap();
    let dirty = if let Some(session) = guard.as_mut() {
        let dirty = session.stack.adjust_vector_line_width(&id, factor);
        crate::layer_thumbnails::note_layer_changed(&id);
        dirty
    } else {
        None
    };
    #[cfg(target_os = "macos")]
    unsafe {
        trigger_native_overlay_repaint();
    }
    Ok(dirty.map(|r| [r.x, r.y, r.w, r.h]))
}

#[tauri::command]
pub async fn rust_layer_delete(id: String) -> Result<(), String> {
    let mut guard = GLOBAL_SESSION.lock().unwrap();
    if let Some(session) = guard.as_mut() {
        session.stack.remove_layer(&id)?;
        layers_changed(session);
    }
    #[cfg(target_os = "macos")]
    unsafe {
        trigger_native_overlay_repaint();
    }
    Ok(())
}

#[tauri::command]
pub async fn rust_layer_duplicate(
    source_id: String,
    new_id: String,
    new_name: String,
) -> Result<(), String> {
    let mut guard = GLOBAL_SESSION.lock().unwrap();
    if let Some(session) = guard.as_mut() {
        session.stack.duplicate_layer(&source_id, new_id, new_name)?;
        layers_changed(session);
    }
    #[cfg(target_os = "macos")]
    unsafe {
        trigger_native_overlay_repaint();
    }
    Ok(())
}

#[tauri::command]
pub async fn rust_layer_set_active(id: String) -> Result<(), String> {
    let mut guard = GLOBAL_SESSION.lock().unwrap();
    if let Some(session) = guard.as_mut() {
        if !session.stack.set_active_layer(&id) {
            return Err(format!("Layer '{}' not found", id));
        }
        layers_changed(session);
    }
    Ok(())
}

#[tauri::command]
pub async fn rust_layer_set_opacity(id: String, opacity: f32) -> Result<(), String> {
    let mut guard = GLOBAL_SESSION.lock().unwrap();
    if let Some(session) = guard.as_mut() {
        session.stack.set_layer_opacity(&id, opacity);
        layers_changed(session);
    }
    #[cfg(target_os = "macos")]
    unsafe {
        trigger_native_overlay_repaint();
    }
    Ok(())
}

#[tauri::command]
pub async fn rust_layer_set_blend_mode(id: String, blend_mode: String) -> Result<(), String> {
    let mode = ColorBlendMode::from_str(&blend_mode);
    let mut guard = GLOBAL_SESSION.lock().unwrap();
    if let Some(session) = guard.as_mut() {
        session.stack.set_layer_blend_mode(&id, mode);
        layers_changed(session);
    }
    #[cfg(target_os = "macos")]
    unsafe {
        trigger_native_overlay_repaint();
    }
    Ok(())
}

#[tauri::command]
pub async fn rust_layer_set_visibility(id: String, visible: bool) -> Result<(), String> {
    let mut guard = GLOBAL_SESSION.lock().unwrap();
    if let Some(session) = guard.as_mut() {
        session.stack.set_layer_visibility(&id, visible);
        layers_changed(session);
    }
    #[cfg(target_os = "macos")]
    unsafe {
        trigger_native_overlay_repaint();
    }
    Ok(())
}

#[tauri::command]
pub async fn rust_layer_set_alpha_lock(id: String, locked: bool) -> Result<(), String> {
    let mut guard = GLOBAL_SESSION.lock().unwrap();
    if let Some(session) = guard.as_mut() {
        session.stack.set_layer_alpha_lock(&id, locked);
    }
    Ok(())
}

#[tauri::command]
pub async fn rust_layer_set_clipped(id: String, clipped: bool) -> Result<(), String> {
    let mut guard = GLOBAL_SESSION.lock().unwrap();
    if let Some(session) = guard.as_mut() {
        session.stack.set_layer_clipped(&id, clipped);
        layers_changed(session);
    }
    #[cfg(target_os = "macos")]
    unsafe {
        trigger_native_overlay_repaint();
    }
    Ok(())
}

#[tauri::command]
pub async fn rust_layer_add_mask(id: String) -> Result<(), String> {
    let mut guard = GLOBAL_SESSION.lock().unwrap();
    if let Some(session) = guard.as_mut() {
        session.stack.add_layer_mask(&id);
        layers_changed(session);
    }
    #[cfg(target_os = "macos")]
    unsafe {
        trigger_native_overlay_repaint();
    }
    Ok(())
}

#[tauri::command]
pub async fn rust_layer_delete_mask(id: String) -> Result<(), String> {
    let mut guard = GLOBAL_SESSION.lock().unwrap();
    if let Some(session) = guard.as_mut() {
        session.stack.remove_layer_mask(&id);
        layers_changed(session);
    }
    #[cfg(target_os = "macos")]
    unsafe {
        trigger_native_overlay_repaint();
    }
    Ok(())
}

#[tauri::command]
pub async fn rust_layer_set_mask_enabled(id: String, enabled: bool) -> Result<(), String> {
    let mut guard = GLOBAL_SESSION.lock().unwrap();
    if let Some(session) = guard.as_mut() {
        session.stack.set_layer_mask_enabled(&id, enabled);
        layers_changed(session);
    }
    #[cfg(target_os = "macos")]
    unsafe {
        trigger_native_overlay_repaint();
    }
    Ok(())
}

#[tauri::command]
pub async fn rust_layer_set_mask_inverted(id: String, inverted: bool) -> Result<(), String> {
    let mut guard = GLOBAL_SESSION.lock().unwrap();
    if let Some(session) = guard.as_mut() {
        session.stack.set_layer_mask_inverted(&id, inverted);
        layers_changed(session);
    }
    #[cfg(target_os = "macos")]
    unsafe {
        trigger_native_overlay_repaint();
    }
    Ok(())
}

#[tauri::command]
pub async fn rust_layer_set_edit_target(id: String, target: String) -> Result<(), String> {
    let edit_target = if target.eq_ignore_ascii_case("mask") {
        sketch_core::composite::EditTarget::Mask
    } else {
        sketch_core::composite::EditTarget::Pixels
    };
    let mut guard = GLOBAL_SESSION.lock().unwrap();
    if let Some(session) = guard.as_mut() {
        session.stack.set_layer_edit_target(&id, edit_target);
    }
    Ok(())
}

#[tauri::command]
pub async fn rust_layer_reorder(ordered_ids: Vec<String>) -> Result<(), String> {
    let mut guard = GLOBAL_SESSION.lock().unwrap();
    if let Some(session) = guard.as_mut() {
        session.stack.reorder_layers(&ordered_ids)?;
        layers_changed(session);
    }
    #[cfg(target_os = "macos")]
    unsafe {
        trigger_native_overlay_repaint();
    }
    Ok(())
}

#[tauri::command]
pub async fn rust_layer_clear_active() -> Result<(), String> {
    let mut guard = GLOBAL_SESSION.lock().unwrap();
    if let Some(session) = guard.as_mut() {
        // A GPU stroke ends and its readback lands before the CPU layer is cleared, so the clear is the last write.
        #[cfg(target_os = "macos")]
        {
            let _ = crate::gpu_stroke::end_stroke(session);
            crate::gpu_stroke::settle_session(session);
        }
        // Refused (no-op) for locked, hidden, alpha-locked, or non-raster active layers.
        session.stack.clear_active_layer_if_editable();
        session.engine.end_stroke();
        crate::layer_thumbnails::note_layer_changed(&session.stack.active_layer_id);
        #[cfg(target_os = "macos")]
        if crate::gpu_canvas::requested() {
            let _ = upload_display_locked(session, None);
        }
    }
    #[cfg(target_os = "macos")]
    unsafe {
        trigger_native_overlay_repaint();
    }
    Ok(())
}

#[tauri::command]
pub async fn rust_set_background_color(r: u8, g: u8, b: u8, a: u8) -> Result<(), String> {
    let mut guard = GLOBAL_SESSION.lock().unwrap();
    if let Some(session) = guard.as_mut() {
        session.stack.set_background_color([r, g, b, a]);
    }
    #[cfg(target_os = "macos")]
    unsafe {
        trigger_native_overlay_repaint();
    }
    Ok(())
}

#[tauri::command]
pub async fn rust_set_background_visible(visible: bool) -> Result<(), String> {
    let mut guard = GLOBAL_SESSION.lock().unwrap();
    if let Some(session) = guard.as_mut() {
        session.stack.set_background_visible(visible);
    }
    #[cfg(target_os = "macos")]
    unsafe {
        trigger_native_overlay_repaint();
    }
    Ok(())
}

// ============================================================================
// Resource Management Tauri IPC Commands
// ============================================================================

#[tauri::command]
pub async fn rust_resource_register_tip_gbr(id: String, bytes: Vec<u8>) -> Result<String, String> {
    let (tip, name) = parse_gbr(&bytes)?;
    let mut guard = GLOBAL_SESSION.lock().unwrap();
    if let Some(session) = guard.as_mut() {
        session.tip_registry.register(id, name.clone(), tip);
    }
    Ok(name)
}

#[tauri::command]
pub async fn rust_resource_register_tip_mask(
    id: String,
    name: String,
    width: u32,
    height: u32,
    mask: Vec<u8>,
    invert: bool,
) -> Result<(), String> {
    let tip = if mask.len() == (width * height * 4) as usize {
        PredefinedTipData::from_rgba(width, height, &mask)
    } else {
        PredefinedTipData::from_gbr_grayscale(width, height, &mask, invert)
    };
    let mut guard = GLOBAL_SESSION.lock().unwrap();
    if let Some(session) = guard.as_mut() {
        session.tip_registry.register(id, name, tip);
    }
    Ok(())
}

#[tauri::command]
pub async fn rust_resource_set_active_tip(
    tip_id: Option<String>,
    scale: f32,
    angle_radians: f32,
) -> Result<(), String> {
    let mut guard = GLOBAL_SESSION.lock().unwrap();
    if let Some(session) = guard.as_mut() {
        if let Some(ref id) = tip_id {
            if let Some(tip_data) = session.tip_registry.get(id) {
                session.engine.config.tip_type = BrushTipType::Predefined {
                    tip_data,
                    scale: scale.max(0.01),
                    angle_radians,
                };
            } else {
                return Err(format!("Tip '{}' not found in registry", id));
            }
        } else {
            session.engine.config.tip_type = tip_after_clear(session.engine.config.tip_type.clone());
        }
    }
    Ok(())
}

/// Tip after `rust_resource_set_active_tip(None)`. Only an image tip is cleared to round. A generated
/// tip keeps its shape, because the TS sync sends the generated shape in the same burst and the two
/// calls can land in either order.
fn tip_after_clear(current: BrushTipType) -> BrushTipType {
    match current {
        BrushTipType::Predefined { .. } => BrushTipType::default(),
        generated => generated,
    }
}

#[tauri::command]
pub async fn rust_resource_register_pattern_pat(
    id: String,
    bytes: Vec<u8>,
) -> Result<String, String> {
    let (pat, name) = parse_pat(&bytes)?;
    let mut guard = GLOBAL_SESSION.lock().unwrap();
    if let Some(session) = guard.as_mut() {
        session.pattern_registry.register(id, name.clone(), pat);
    }
    Ok(name)
}

#[tauri::command]
pub async fn rust_resource_register_pattern_grayscale(
    id: String,
    name: String,
    width: u32,
    height: u32,
    bytes: Vec<u8>,
) -> Result<(), String> {
    let pat = PatternData::from_grayscale(width, height, bytes);
    let mut guard = GLOBAL_SESSION.lock().unwrap();
    if let Some(session) = guard.as_mut() {
        session.pattern_registry.register(id, name, pat);
    }
    Ok(())
}

#[tauri::command]
pub async fn rust_resource_register_pattern_rgba(
    id: String,
    name: String,
    width: u32,
    height: u32,
    rgba_bytes: Vec<u8>,
) -> Result<(), String> {
    let pat = PatternData::from_rgba(width, height, &rgba_bytes);
    let mut guard = GLOBAL_SESSION.lock().unwrap();
    if let Some(session) = guard.as_mut() {
        session.pattern_registry.register(id, name, pat);
    }
    Ok(())
}

#[tauri::command]
pub async fn rust_resource_set_active_pattern(
    pattern_id: Option<String>,
    scale: f32,
    mode: String,
    strength: f32,
    invert: bool,
    brightness: f32,
    contrast: f32,
    by_pressure: bool,
) -> Result<(), String> {
    let mut guard = GLOBAL_SESSION.lock().unwrap();
    if let Some(session) = guard.as_mut() {
        if let Some(ref id) = pattern_id {
            if let Some(pattern) = session.pattern_registry.get(id) {
                let blend_mode = TextureBlendMode::from_str(&mode);
                session.engine.config.texture = Some(TextureConfig {
                    pattern,
                    scale: scale.max(0.01),
                    offset_x: 0,
                    offset_y: 0,
                    brightness,
                    contrast,
                    cutoff_left: 0.0,
                    cutoff_right: 1.0,
                    invert,
                    mode: blend_mode,
                    strength: strength.clamp(0.0, 1.0),
                    ..Default::default()
                });
                session.engine.config.texture_by_pressure = by_pressure;
            } else {
                return Err(format!("Pattern '{}' not found in registry", id));
            }
        } else {
            session.engine.config.texture = None;
            session.engine.config.texture_by_pressure = false;
        }
    }
    Ok(())
}

// ============================================================================
// Brush Configuration DTO & Handlers
// ============================================================================

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BrushConfigDto {
    /// `None` keeps the engine's current size. A loaded preset owns it, so a config write must not overwrite it.
    #[serde(default)]
    pub diameter: Option<f32>,
    /// `None` keeps the engine's current spacing (see `diameter`).
    #[serde(default)]
    pub spacing: Option<f32>,
    pub softness: f32,
    pub color: [u8; 4],
    /// `None` keeps the engine's current opacity (see `diameter`).
    #[serde(default)]
    pub opacity: Option<f32>,
    /// `None` keeps the engine's current flow (see `diameter`).
    #[serde(default)]
    pub flow: Option<f32>,
    #[serde(default)]
    pub is_erase: bool,
    #[serde(default = "default_true")]
    pub antialias: bool,
    #[serde(default)]
    pub blend_mode: Option<String>,
    #[serde(default)]
    pub aspect_ratio: Option<f32>,
    #[serde(default)]
    pub angle_radians: Option<f32>,
    #[serde(default)]
    pub texture_by_pressure: Option<bool>,
    /// `None` keeps the engine's current value. A preset loaded from disk owns this flag.
    #[serde(default)]
    pub size_by_pressure: Option<bool>,
    /// `None` keeps the engine's current value.
    #[serde(default)]
    pub opacity_by_pressure: Option<bool>,
}

fn default_true() -> bool {
    true
}

impl From<BrushConfigDto> for BrushConfig {
    fn from(dto: BrushConfigDto) -> Self {
        let blend_mode = if dto.is_erase {
            ColorBlendMode::Erase
        } else if let Some(ref m) = dto.blend_mode {
            ColorBlendMode::from_str(m)
        } else {
            ColorBlendMode::Normal
        };

        let tip_type = if let (Some(ar), Some(ang)) = (dto.aspect_ratio, dto.angle_radians) {
            BrushTipType::Auto {
                aspect_ratio: ar,
                angle_radians: ang,
            }
        } else {
            BrushTipType::default()
        };

        Self {
            // Placeholders: `rust_brush_set_config` replaces them with the engine's values when the DTO omits them.
            diameter: dto.diameter.unwrap_or_default(),
            spacing: dto.spacing.unwrap_or_default(),
            // The DTO has no auto flag. The write in `rust_brush_set_config` keeps the preset's value.
            auto_spacing: false,
            softness: dto.softness,
            color: dto.color,
            opacity: dto.opacity.unwrap_or_default(),
            flow: dto.flow.unwrap_or_default(),
            size_by_pressure: dto.size_by_pressure.unwrap_or(false),
            opacity_by_pressure: dto.opacity_by_pressure.unwrap_or(false),
            is_erase: dto.is_erase,
            antialias: dto.antialias,
            // The DTO has no mask id. The merge in the command keeps the loaded preset's mask.
            auto_mask: Default::default(),
            blend_mode,
            tip_type,
            texture: None,
            texture_by_pressure: dto.texture_by_pressure.unwrap_or(false),
            pressure_lut: None,
            moving_average: sketch_core::stroke::MovingAverageConfig::default(),
            pull_string: sketch_core::stroke::PullStringConfig::default(),
            dynamics: sketch_core::brush::BrushDynamicsConfig::default(),
            // The DTO has no painting mode. The write path keeps the preset's value, like dynamics.
            painting_mode: sketch_core::brush::PaintingMode::default(),
            scatter: Default::default(),
        }
    }
}

/// Size, spacing, opacity and flow of a config write. A value the DTO omits keeps the engine's current one.
fn kept_levels(dto: &BrushConfigDto, current: &BrushConfig) -> (f32, f32, f32, f32) {
    (
        dto.diameter.unwrap_or(current.diameter),
        dto.spacing.unwrap_or(current.spacing),
        dto.opacity.unwrap_or(current.opacity),
        dto.flow.unwrap_or(current.flow),
    )
}

/// Picks the tip for a config write. A write that carries no tip fields keeps the current tip,
/// so a caller that only sends size/opacity cannot reset an oval or predefined tip to round.
/// A predefined tip also survives a write whose tip fields are the round default.
fn merge_tip_type(existing: BrushTipType, incoming: BrushTipType, carries_tip: bool) -> BrushTipType {
    if !carries_tip {
        return existing;
    }
    if matches!(existing, BrushTipType::Predefined { .. }) && incoming == BrushTipType::default() {
        return existing;
    }
    incoming
}

#[tauri::command]
pub async fn rust_brush_set_config(config: BrushConfigDto) -> Result<(), String> {
    let mut guard = GLOBAL_SESSION.lock().unwrap();
    if let Some(session) = guard.as_mut() {
        let existing_lut = session.engine.config.pressure_lut.take();
        let existing_moving_average = session.engine.config.moving_average;
        let existing_pull_string = session.engine.config.pull_string;
        let existing_texture = session.engine.config.texture.clone();
        let existing_texture_by_pressure = session.engine.config.texture_by_pressure;
        let existing_tip_type = session.engine.config.tip_type.clone();
        let existing_blend_mode = session.engine.config.blend_mode;
        let existing_dynamics = session.engine.config.dynamics.clone();
        let existing_painting_mode = session.engine.config.painting_mode;
        let existing_scatter = session.engine.config.scatter.clone();
        let existing_auto_mask = session.engine.config.auto_mask;
        // The DTO's `spacing` is the coefficient when the loaded tip uses auto spacing; the flag comes from the preset.
        let existing_auto_spacing = session.engine.config.auto_spacing;
        let preserve_blend_mode = config.blend_mode.is_none() && !config.is_erase;
        let existing_size_by_pressure = session.engine.config.size_by_pressure;
        let existing_opacity_by_pressure = session.engine.config.opacity_by_pressure;

        let carries_tip = config.aspect_ratio.is_some() || config.angle_radians.is_some();
        let size_by_pressure = config.size_by_pressure;
        let opacity_by_pressure = config.opacity_by_pressure;
        let (diameter, spacing, opacity, flow) = kept_levels(&config, &session.engine.config);
        let mut new_config: BrushConfig = config.into();
        new_config.diameter = diameter;
        new_config.spacing = spacing;
        new_config.opacity = opacity;
        new_config.flow = flow;
        new_config.pressure_lut = existing_lut;
        new_config.moving_average = existing_moving_average;
        new_config.pull_string = existing_pull_string;
        new_config.texture = existing_texture;
        new_config.texture_by_pressure = existing_texture_by_pressure;
        new_config.dynamics = existing_dynamics;
        new_config.painting_mode = existing_painting_mode;
        // Scatter comes from the loaded preset, so a DTO-driven config update keeps it.
        new_config.scatter = existing_scatter;
        new_config.auto_mask = existing_auto_mask;
        new_config.auto_spacing = existing_auto_spacing;
        new_config.size_by_pressure = size_by_pressure.unwrap_or(existing_size_by_pressure);
        new_config.opacity_by_pressure = opacity_by_pressure.unwrap_or(existing_opacity_by_pressure);

        if preserve_blend_mode {
            new_config.blend_mode = existing_blend_mode;
        }

        new_config.tip_type = merge_tip_type(existing_tip_type, new_config.tip_type, carries_tip);

        session.engine.config = new_config;
    }
    #[cfg(target_os = "macos")]
    unsafe {
        trigger_native_overlay_repaint();
    }
    Ok(())
}

/// Blocks native painting while the active brush is unsupported. The TS engine sets it on every brush and tool change.
#[tauri::command]
pub async fn rust_brush_set_paint_blocked(blocked: bool) -> Result<(), String> {
    let mut guard = GLOBAL_SESSION.lock().unwrap();
    if let Some(session) = guard.as_mut() {
        session.paint_blocked = blocked;
    }
    Ok(())
}

#[tauri::command]
pub async fn rust_brush_set_blend_mode(mode: String) -> Result<(), String> {
    let mut guard = GLOBAL_SESSION.lock().unwrap();
    if let Some(session) = guard.as_mut() {
        session.engine.config.blend_mode = ColorBlendMode::from_str(&mode);
    }
    Ok(())
}

#[tauri::command]
pub async fn rust_brush_set_moving_average_config(
    enabled: bool,
    window_ms: f32,
    velocity_multiplier: f32,
    weight: Option<f32>,
) -> Result<(), String> {
    let mut guard = GLOBAL_SESSION.lock().unwrap();
    if let Some(session) = guard.as_mut() {
        session.engine.config.moving_average = sketch_core::stroke::MovingAverageConfig {
            enabled,
            window_ms,
            velocity_multiplier,
            weight: weight.unwrap_or(0.0),
        };
    }
    Ok(())
}

#[tauri::command]
pub async fn rust_brush_set_pull_string_config(
    enabled: bool,
    max_string_length: f32,
    velocity_multiplier: f32,
    catch_up_speed: f32,
    base_deadzone: f32,
    connect_to_tip_on_release: bool,
    pressure_smoothing: Option<f32>,
    weight: Option<f32>,
) -> Result<(), String> {
    let mut guard = GLOBAL_SESSION.lock().unwrap();
    if let Some(session) = guard.as_mut() {
        session.engine.config.pull_string = sketch_core::stroke::PullStringConfig {
            enabled,
            max_string_length,
            velocity_multiplier,
            catch_up_speed,
            base_deadzone,
            connect_to_tip_on_release,
            pressure_smoothing: pressure_smoothing.unwrap_or(0.0),
            weight: weight.unwrap_or(0.0),
        };
    }
    Ok(())
}

#[tauri::command]
pub async fn rust_brush_set_pressure_lut(lut: Vec<f32>) -> Result<(), String> {
    {
        let mut guard = GLOBAL_SESSION.lock().unwrap();
        if let Some(session) = guard.as_mut() {
            if lut.len() == 256 {
                let mut arr = [0.0f32; 256];
                arr.copy_from_slice(&lut);
                session.engine.config.pressure_lut = Some(Box::new(arr));
            } else {
                session.engine.config.pressure_lut = None;
            }
        }
    }
    Ok(())
}

#[tauri::command]
pub async fn rust_brush_set_dynamics_mapping(
    param: String,
    enabled: bool,
    sensor: String,
    min_output: f32,
    max_output: f32,
    lut: Vec<f32>,
) -> Result<(), String> {
    let mut guard = GLOBAL_SESSION.lock().unwrap();
    if let Some(session) = guard.as_mut() {
        let sensor_type = sketch_core::brush::SensorType::from_str(&sensor);
        if enabled && lut.len() == 256 {
            let mut arr = [0.0f32; 256];
            arr.copy_from_slice(&lut);
            let curve = sketch_core::brush::DynamicsCurve::from_lut(arr);
            session.engine.config.dynamics.set_sensor_mapping(
                &param,
                sensor_type,
                true,
                min_output,
                max_output,
                curve,
            );
        } else {
            let curve = sketch_core::brush::DynamicsCurve::linear();
            session.engine.config.dynamics.set_sensor_mapping(
                &param,
                sensor_type,
                false,
                min_output,
                max_output,
                curve,
            );
        }
    }
    Ok(())
}

#[tauri::command]
pub async fn rust_brush_set_dynamics_calculation_mode(
    param: String,
    mode: String,
) -> Result<(), String> {
    let mut guard = GLOBAL_SESSION.lock().unwrap();
    if let Some(session) = guard.as_mut() {
        let calc_mode = sketch_core::brush::DynamicsCalculationMode::from_str(&mode);
        session.engine.config.dynamics.set_calculation_mode(&param, calc_mode);
    }
    Ok(())
}

#[tauri::command]
pub async fn rust_brush_clear_dynamics() -> Result<(), String> {
    let mut guard = GLOBAL_SESSION.lock().unwrap();
    if let Some(session) = guard.as_mut() {
        session.engine.config.dynamics.clear();
    }
    Ok(())
}

#[tauri::command]
pub async fn rust_brush_set_modal_open(is_open: bool) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    unsafe {
        set_native_overlay_modal_open(is_open);
    }
    #[cfg(not(target_os = "macos"))]
    let _ = is_open;
    Ok(())
}

#[tauri::command]
pub async fn rust_brush_clear(
    _fill_color: Option<[u8; 4]>,
) -> Result<(), String> {
    let mut guard = GLOBAL_SESSION.lock().unwrap();
    if let Some(session) = guard.as_mut() {
        // A GPU stroke ends and its readback lands before the clear, so the clear is the last write to the CPU layer.
        #[cfg(target_os = "macos")]
        let _ = crate::gpu_stroke::end_stroke(session);
        settle_cpu_pixels(session);
        session.stack.clear_active_layer();
        session.engine.end_stroke();
        crate::layer_thumbnails::note_layer_changed(&session.stack.active_layer_id);
    }
    #[cfg(target_os = "macos")]
    unsafe {
        trigger_native_overlay_repaint();
    }
    Ok(())
}

/// Result of loading a `.kpp` from the presets folder into the native engine.
/// `size`, `opacity`, `flow`, `softness` and `spacing` are the values now in the engine, so the UI can show them.
#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct BrushPresetLoadDto {
    pub engine_supported: bool,
    pub ignored: Vec<String>,
    pub size: f32,
    pub opacity: f32,
    pub flow: f32,
    pub softness: f32,
    pub spacing: f32,
    /// The preset's Krita sensor curves, so the Studio shows what the engine holds.
    pub dynamics_curves: Vec<PresetCurveDto>,
    /// Whether `spacing` is Krita's auto coefficient (`useAutoSpacing`).
    pub auto_spacing: bool,
    /// The fixed `spacing` the file stores, whether or not it is in use.
    pub fixed_spacing: f32,
    /// The `autoSpacingCoeff` the file stores, whether or not it is in use.
    pub auto_spacing_coeff: f32,
    /// Unsaved Studio edits applied to the values above. Empty when the file is the whole truth.
    pub unsaved: PresetEdits,
}

/// One Krita sensor curve for the Studio. `param` is the engine parameter (`size`, `opacity`, ...), and
/// `sensor` is the Studio's sensor id. `points` is empty when the curve is linear.
#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct PresetCurveDto {
    pub param: String,
    pub calculation_mode: String,
    pub sensor: String,
    pub points: Vec<CurvePointDto>,
}

/// The Studio's sensor id for an engine sensor. Sensors the Studio does not list return `None` and are not
/// sent, so the Studio never writes them back and they stay as the engine loaded them.
fn studio_sensor_id(sensor: SensorType) -> Option<&'static str> {
    match sensor {
        SensorType::Pressure => Some("pressure"),
        SensorType::TiltElevation => Some("tilt_elevation"),
        SensorType::TiltAzimuth => Some("tilt_azimuth"),
        SensorType::Velocity => Some("velocity"),
        SensorType::Distance => Some("distance"),
        SensorType::StrokeDirection => Some("stroke_direction"),
        SensorType::XTilt | SensorType::YTilt => None,
        SensorType::Random | SensorType::InitialStrokeDirection | SensorType::Fuzzy | SensorType::FuzzyStroke => None,
    }
}

fn studio_curves(curves: &[SensorCurve]) -> Vec<PresetCurveDto> {
    curves
        .iter()
        .filter_map(|curve| {
            Some(PresetCurveDto {
                param: curve.param.to_string(),
                calculation_mode: curve.calculation_mode.as_str().to_string(),
                sensor: studio_sensor_id(curve.sensor)?.to_string(),
                points: curve.points.iter().map(curve_point_dto).collect(),
            })
        })
        .collect()
}

/// Loads preset `preset_id` from the presets folder. Its tip, dynamics and texture come from the file.
/// Shared app settings (color, LUT, smoothing, erase, antialias) are kept from the current engine config.
/// An unsupported engine leaves the engine unchanged and reports `engineSupported: false`.
#[tauri::command]
pub async fn rust_brush_load_preset(app: tauri::AppHandle, state: State<'_, StudioState>, preset_id: String) -> Result<BrushPresetLoadDto, String> {
    preset_store::validate_id(&preset_id).map_err(|error| error.to_string())?;
    let (presets_dir, brushes_dir) = crate::preset_commands::preset_dirs(&app)?;
    let patterns_dir = resources::get_resources_root(&app).join("patterns");
    let base = current_engine_config()?;
    let unsaved = state.inner.lock().unwrap().edits_of(&preset_id);
    let (_, mut loaded) = edited_load(&presets_dir, &brushes_dir, &patterns_dir, &preset_id, &unsaved, &base)?;
    if loaded.config.is_erase {
        loaded.config.blend_mode = ColorBlendMode::Erase;
    }
    if cfg!(debug_assertions) {
        match crate::brush_record::capture_preset(&presets_dir.join(&preset_id), &brushes_dir, &patterns_dir) {
            Ok(copy) => crate::brush_record::note_preset(copy),
            Err(error) => eprintln!("brush recorder: preset not captured: {error}"),
        }
    }
    let dto = BrushPresetLoadDto {
        unsaved,
        ..load_result_dto(&loaded.config, loaded.engine_supported, loaded.ignored, &loaded.dynamics_curves, loaded.spacing_pair)
    };
    if loaded.engine_supported {
        install_engine_config(loaded.config, &preset_id)?;
    }
    Ok(dto)
}

fn current_engine_config() -> Result<BrushConfig, String> {
    let guard = GLOBAL_SESSION.lock().unwrap();
    let session = guard.as_ref().ok_or("native brush engine is not running")?;
    Ok(session.engine.config.clone())
}

pub(crate) fn install_engine_config(config: BrushConfig, preset_id: &str) -> Result<(), String> {
    let mut guard = GLOBAL_SESSION.lock().unwrap();
    let session = guard.as_mut().ok_or("native brush engine is not running")?;
    session.engine.config = config;
    session.loaded_preset_id = Some(preset_id.to_string());
    #[cfg(target_os = "macos")]
    unsafe {
        trigger_native_overlay_repaint();
    }
    Ok(())
}

fn load_result_dto(config: &BrushConfig, engine_supported: bool, ignored: Vec<String>, curves: &[SensorCurve], spacing_pair: SpacingPair) -> BrushPresetLoadDto {
    BrushPresetLoadDto {
        engine_supported,
        ignored,
        size: config.diameter,
        opacity: config.opacity,
        flow: config.flow,
        softness: config.softness,
        spacing: config.spacing,
        dynamics_curves: studio_curves(curves),
        auto_spacing: config.auto_spacing,
        fixed_spacing: spacing_pair.fixed,
        auto_spacing_coeff: spacing_pair.auto_coeff,
        unsaved: PresetEdits::default(),
    }
}

/// The live engine config, but only when `preset_id` is the preset loaded in the engine. `None` for any other preset.
pub(crate) fn live_config_of_loaded(preset_id: &str) -> Option<BrushConfig> {
    let guard = GLOBAL_SESSION.lock().unwrap();
    guard
        .as_ref()
        .filter(|session| session.loaded_preset_id.as_deref() == Some(preset_id))
        .map(|session| session.engine.config.clone())
}

/// Krita's range for both spacing values (`KisSpacingSelectionWidget`): 0.01 to 10.
pub const KRITA_SPACING_RANGE: (f32, f32) = (0.01, 10.0);

/// Sets the step the engine uses: `spacing`, or the auto coefficient when `auto_spacing` is on.
/// Only these two fields change. A value that is not finite keeps the current spacing.
fn apply_spacing(config: &mut BrushConfig, spacing: f32, auto_spacing: bool) {
    if spacing.is_finite() {
        config.spacing = spacing.clamp(KRITA_SPACING_RANGE.0, KRITA_SPACING_RANGE.1);
    }
    config.auto_spacing = auto_spacing;
}

/// Changes only the native spacing and the auto flag. Ownership and every other field stay as they are.
#[tauri::command]
pub async fn rust_brush_set_spacing(spacing: f32, auto_spacing: bool) -> Result<(), String> {
    let mut guard = GLOBAL_SESSION.lock().unwrap();
    if let Some(session) = guard.as_mut() {
        apply_spacing(&mut session.engine.config, spacing, auto_spacing);
    }
    Ok(())
}

#[tauri::command]
pub fn rust_brush_get_telemetry() -> Option<StrokeTelemetryDto> {
    if let Ok(guard) = LAST_TELEMETRY.lock() {
        guard.clone()
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn canvas_size_getter_accepts_null_pointers_and_never_reports_a_negative_size() {
        // Tests share one global session, so only the contract is checked: null is safe and a written size is not negative.
        rust_overlay_get_canvas_size(std::ptr::null_mut(), std::ptr::null_mut());
        let (mut width, mut height) = (-7_i32, -9_i32);
        rust_overlay_get_canvas_size(&mut width, &mut height);
        assert!(width == -7 || width > 0, "width {width}");
        assert!(height == -9 || height > 0, "height {height}");
    }

    use super::*;

    /// A stroke started now reports whether the native engine painted it. Uses the shared session, so only one test does this.
    fn stroke_paints() -> bool {
        let mut dirty = (0, 0, 0, 0);
        rust_overlay_begin_stroke_dirty(10.0, 10.0, 1.0, 0.0, &mut dirty.0, &mut dirty.1, &mut dirty.2, &mut dirty.3);
        let painted = rust_overlay_begin_stroke_dirty(12.0, 12.0, 1.0, 0.1, std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut());
        rust_overlay_end_stroke();
        painted
    }

    #[test]
    fn paint_block_stops_native_strokes_until_it_is_cleared() {
        rust_overlay_init(128, 128);
        assert!(stroke_paints());
        tauri::async_runtime::block_on(rust_brush_set_paint_blocked(true)).unwrap();
        assert!(!stroke_paints());
        tauri::async_runtime::block_on(rust_brush_set_paint_blocked(false)).unwrap();
        assert!(stroke_paints());
    }

    #[test]
    fn studio_pressure_curve_is_applied_once() {
        // Halves every value. Applying it twice would give 0.25 at pressure 1.0.
        let mut halved = [0.0f32; 256];
        for (index, value) in halved.iter_mut().enumerate() {
            *value = index as f32 / 255.0 * 0.5;
        }
        let mut config = BrushConfig::native_app_default();
        assert_eq!(curve_mapped_pressure(&config, 1.0), 1.0);
        config.pressure_lut = Some(Box::new(halved));
        assert!((curve_mapped_pressure(&config, 1.0) - 0.5).abs() < 1e-6);
        assert_eq!(curve_mapped_pressure(&config, 0.0), 0.0);
        assert!((curve_mapped_pressure(&config, 7.0) - 0.5).abs() < 1e-6);
    }

    #[test]
    fn test_tip_after_clear_resets_only_predefined() {
        use std::sync::Arc;
        let predefined = BrushTipType::Predefined {
            tip_data: Arc::new(PredefinedTipData::from_rgba(1, 1, &[0, 0, 0, 255])),
            scale: 1.0,
            angle_radians: 0.0,
        };
        assert_eq!(tip_after_clear(predefined), BrushTipType::default());
        let calligraphy = BrushTipType::Auto { aspect_ratio: 0.6, angle_radians: 0.785 };
        assert_eq!(tip_after_clear(calligraphy.clone()), calligraphy);
    }

    #[test]
    fn test_load_result_dto_reports_engine_values() {
        let config = BrushConfig { diameter: 12.0, opacity: 0.5, flow: 0.25, softness: 0.1, spacing: 0.2, ..BrushConfig::default() };
        let pair = SpacingPair { fixed: 0.4, auto_coeff: 2.5 };
        let dto = load_result_dto(&config, false, vec!["note".into()], &[], pair);
        assert_eq!(dto, BrushPresetLoadDto { engine_supported: false, ignored: vec!["note".into()], size: 12.0, opacity: 0.5, flow: 0.25, softness: 0.1, spacing: 0.2, dynamics_curves: Vec::new(), auto_spacing: false, fixed_spacing: 0.4, auto_spacing_coeff: 2.5, unsaved: PresetEdits::default() });
    }

    #[test]
    fn apply_spacing_changes_only_spacing_and_the_auto_flag() {
        let mut config = BrushConfig { diameter: 9.0, spacing: 0.2, auto_spacing: false, ..BrushConfig::default() };
        apply_spacing(&mut config, 1.5, true);
        assert_eq!((config.spacing, config.auto_spacing, config.diameter), (1.5, true, 9.0));
    }

    #[test]
    fn apply_spacing_clamps_zero_negative_and_huge_values() {
        let mut config = BrushConfig::default();
        apply_spacing(&mut config, 0.0, false);
        assert_eq!(config.spacing, KRITA_SPACING_RANGE.0);
        apply_spacing(&mut config, -3.0, false);
        assert_eq!(config.spacing, KRITA_SPACING_RANGE.0);
        apply_spacing(&mut config, 99.0, true);
        assert_eq!(config.spacing, KRITA_SPACING_RANGE.1);
    }

    #[test]
    fn apply_spacing_ignores_non_finite_values() {
        let mut config = BrushConfig { spacing: 0.3, ..BrushConfig::default() };
        apply_spacing(&mut config, f32::NAN, false);
        assert_eq!(config.spacing, 0.3);
    }

    #[test]
    fn studio_curves_keep_only_sensors_the_studio_lists() {
        use sketch_core::brush::dynamics::DynamicsCalculationMode;
        use sketch_core::brush::kpp::CurvePoint;
        let curve = |sensor, points: Vec<CurvePoint>| SensorCurve { param: "size", calculation_mode: DynamicsCalculationMode::Max, sensor, points };
        let curves = vec![
            curve(SensorType::Pressure, vec![CurvePoint::new(0.0, 0.0), CurvePoint::new(1.0, 1.0)]),
            curve(SensorType::FuzzyStroke, Vec::new()),
            curve(SensorType::Fuzzy, Vec::new()),
        ];
        let dto = studio_curves(&curves);
        assert_eq!(dto.len(), 1, "fuzzy sensors have no Studio id and are not sent");
        assert_eq!(dto[0], PresetCurveDto { param: "size".into(), calculation_mode: "max".into(), sensor: "pressure".into(), points: vec![CurvePointDto { input_value: 0.0, output_value: 0.0, is_corner: false }, CurvePointDto { input_value: 1.0, output_value: 1.0, is_corner: false }] });
    }

    #[test]
    fn test_pressure_flags_default_to_keeping_engine_value() {
        let dto: BrushConfigDto = serde_json::from_str(
            r#"{"diameter":1,"spacing":0.1,"softness":0,"color":[0,0,0,255],"opacity":1,"flow":1}"#,
        )
        .unwrap();
        assert_eq!(dto.size_by_pressure, None);
        assert_eq!(dto.opacity_by_pressure, None);
    }

    #[test]
    fn test_levels_omitted_by_the_dto_keep_the_engine_values() {
        let dto: BrushConfigDto = serde_json::from_str(r#"{"softness":0,"color":[0,0,0,255]}"#).unwrap();
        assert_eq!((dto.diameter, dto.spacing, dto.opacity, dto.flow), (None, None, None, None));
        let current = BrushConfig { diameter: 14.0, spacing: 0.3, opacity: 0.6, flow: 0.4, ..BrushConfig::default() };
        assert_eq!(kept_levels(&dto, &current), (14.0, 0.3, 0.6, 0.4));
    }

    #[test]
    fn test_levels_sent_by_the_dto_win_over_the_engine() {
        let dto = BrushConfigDto { diameter: Some(5.0), spacing: Some(0.2), opacity: Some(0.9), flow: Some(0.8), ..base_dto() };
        let current = BrushConfig { diameter: 14.0, spacing: 0.3, opacity: 0.6, flow: 0.4, ..BrushConfig::default() };
        assert_eq!(kept_levels(&dto, &current), (5.0, 0.2, 0.9, 0.8));
    }

    fn base_dto() -> BrushConfigDto {
        BrushConfigDto {
            diameter: Some(20.0),
            spacing: Some(0.1),
            softness: 0.0,
            color: [0, 0, 0, 255],
            opacity: Some(1.0),
            flow: Some(1.0),
            size_by_pressure: Some(false),
            opacity_by_pressure: Some(false),
            is_erase: false,
            antialias: true,
            blend_mode: None,
            aspect_ratio: None,
            angle_radians: None,
            texture_by_pressure: None,
        }
    }

    #[test]
    fn test_dto_with_aspect_and_angle_builds_auto_tip_in_radians() {
        let mut dto = base_dto();
        dto.aspect_ratio = Some(0.25);
        dto.angle_radians = Some(0.785);
        let config: BrushConfig = dto.into();
        assert_eq!(
            config.tip_type,
            BrushTipType::Auto { aspect_ratio: 0.25, angle_radians: 0.785 }
        );
    }

    #[test]
    fn test_dto_without_tip_fields_builds_round_default() {
        let config: BrushConfig = base_dto().into();
        assert_eq!(config.tip_type, BrushTipType::default());
    }

    #[test]
    fn test_merge_keeps_existing_oval_tip_when_write_has_no_tip_fields() {
        let oval = BrushTipType::Auto { aspect_ratio: 0.3, angle_radians: 0.5 };
        let merged = merge_tip_type(oval.clone(), BrushTipType::default(), false);
        assert_eq!(merged, oval);
    }

    #[test]
    fn test_merge_takes_incoming_tip_when_write_carries_tip() {
        let oval = BrushTipType::Auto { aspect_ratio: 0.3, angle_radians: 0.5 };
        let incoming = BrushTipType::Auto { aspect_ratio: 0.6, angle_radians: 1.0 };
        assert_eq!(merge_tip_type(oval, incoming.clone(), true), incoming);
    }

    #[test]
    fn test_merge_keeps_predefined_tip_when_incoming_is_round_default() {
        let predefined = BrushTipType::Predefined {
            tip_data: std::sync::Arc::new(sketch_core::PredefinedTipData::from_gbr_grayscale(1, 1, &[255], false)),
            scale: 1.0,
            angle_radians: 0.0,
        };
        assert_eq!(merge_tip_type(predefined.clone(), BrushTipType::default(), true), predefined);
    }

    #[test]
    fn test_merge_with_no_tip_fields_keeps_predefined_tip() {
        let predefined = BrushTipType::Predefined {
            tip_data: std::sync::Arc::new(sketch_core::PredefinedTipData::from_gbr_grayscale(1, 1, &[255], false)),
            scale: 2.0,
            angle_radians: 0.3,
        };
        assert_eq!(merge_tip_type(predefined.clone(), BrushTipType::default(), false), predefined);
    }
}

/// Copies the `x, y, w, h` rect of a row-major RGBA buffer (`stride` bytes per row) into `dst`.
/// Returns false and writes nothing when the rect is empty, starts before 0, leaves the buffer,
/// or `dst` is not exactly `w * h * 4` bytes.
fn copy_rect_rgba(src: &[u8], width: usize, height: usize, stride: usize, rect: [i32; 4], dst: &mut [u8]) -> bool {
    let [x, y, w, h] = rect;
    if x < 0 || y < 0 || w <= 0 || h <= 0 {
        return false;
    }
    let (x, y, w, h) = (x as usize, y as usize, w as usize, h as usize);
    if x + w > width || y + h > height || dst.len() != w * h * 4 {
        return false;
    }
    for row in 0..h {
        let src_start = (y + row) * stride + x * 4;
        let dst_start = row * w * 4;
        dst[dst_start..dst_start + w * 4].copy_from_slice(&src[src_start..src_start + w * 4]);
    }
    true
}

/// Copies a canvas rect of the display framebuffer into a caller-owned buffer under the session lock.
/// The native side never keeps a pointer into Rust memory, so a concurrent `rust_overlay_init` cannot dangle it.
#[unsafe(no_mangle)]
pub extern "C" fn rust_overlay_copy_display_rect(x: i32, y: i32, w: i32, h: i32, dst: *mut u8, dst_len: usize) -> bool {
    if dst.is_null() {
        return false;
    }
    let mut guard = GLOBAL_SESSION.lock().unwrap();
    let Some(session) = guard.as_mut() else {
        return false;
    };
    settle_cpu_pixels(session);
    let stack = &session.stack;
    // SAFETY: the caller passes a buffer of `dst_len` bytes it owns for the duration of this call.
    let dst_slice = unsafe { std::slice::from_raw_parts_mut(dst, dst_len) };
    copy_rect_rgba(
        stack.get_display_pixels(),
        stack.width as usize,
        stack.height as usize,
        stack.display_framebuffer.stride,
        [x, y, w, h],
        dst_slice,
    )
}

#[cfg(test)]
mod copy_rect_tests {
    use super::copy_rect_rgba;

    /// 4x3 buffer where each byte's value is its index mod 256, so copied rows are easy to check.
    fn grid() -> Vec<u8> {
        (0..4 * 3 * 4).map(|i| (i % 256) as u8).collect()
    }

    #[test]
    fn copies_inner_rect_row_by_row() {
        let src = grid();
        let mut dst = vec![0u8; 2 * 2 * 4];
        assert!(copy_rect_rgba(&src, 4, 3, 16, [1, 1, 2, 2], &mut dst));
        assert_eq!(&dst[0..8], &src[16 + 4..16 + 12]);
        assert_eq!(&dst[8..16], &src[32 + 4..32 + 12]);
    }

    #[test]
    fn rejects_zero_and_negative_sizes_and_origins() {
        let src = grid();
        let mut dst = vec![0u8; 0];
        assert!(!copy_rect_rgba(&src, 4, 3, 16, [0, 0, 0, 2], &mut dst));
        assert!(!copy_rect_rgba(&src, 4, 3, 16, [0, 0, -1, 2], &mut dst));
        let mut dst = vec![0u8; 4];
        assert!(!copy_rect_rgba(&src, 4, 3, 16, [-1, 0, 1, 1], &mut dst));
        assert!(!copy_rect_rgba(&src, 4, 3, 16, [0, -1, 1, 1], &mut dst));
    }

    #[test]
    fn rejects_rects_outside_buffer_and_mismatched_dst() {
        let src = grid();
        let mut dst = vec![0u8; 4];
        assert!(!copy_rect_rgba(&src, 4, 3, 16, [4, 0, 1, 1], &mut dst));
        assert!(!copy_rect_rgba(&src, 4, 3, 16, [0, 2, 1, 2], &mut dst));
        let mut small = vec![7u8; 4];
        assert!(!copy_rect_rgba(&src, 4, 3, 16, [0, 0, 2, 1], &mut small));
        assert_eq!(small, vec![7u8; 4], "dst untouched on failure");
    }
}

#[cfg(test)]
mod bundle_dynamics_fixture {
    use super::*;
    use std::collections::BTreeMap;
    use std::path::Path;

    /// Regenerates `ui/engine/__tests__/fixtures/bundle_dynamics_curves.json`: the real `dynamicsCurves` DTO of
    /// every bundled preset, read (never written) from the local app library. Ignored: needs that library.
    /// Run: `cargo test --manifest-path rust/app/Cargo.toml regenerate_bundle_dynamics_fixture -- --ignored`
    #[test]
    #[ignore]
    fn regenerate_bundle_dynamics_fixture() {
        let root = Path::new(&std::env::var("HOME").expect("HOME is set")).join("Library/Application Support/com.laya.app/resources");
        let presets_dir = root.join("presets");
        let brushes_dir = root.join("brushes");
        let patterns_dir = root.join("patterns");
        let base = BrushConfig::default();
        let mut fixture: BTreeMap<String, Vec<PresetCurveDto>> = BTreeMap::new();
        for entry in std::fs::read_dir(&presets_dir).expect("presets dir exists") {
            let name = entry.expect("readable entry").file_name().to_string_lossy().to_string();
            if !name.ends_with(".kpp") {
                continue;
            }
            match sketch_core::brush::preset_files::load_brush_from_files(&presets_dir.join(&name), &brushes_dir, &patterns_dir, &base) {
                Ok(loaded) => {
                    fixture.insert(name, studio_curves(&loaded.dynamics_curves));
                }
                Err(error) => eprintln!("skipped {name}: {error}"),
            }
        }
        let out = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../ui/engine/__tests__/fixtures/bundle_dynamics_curves.json");
        std::fs::create_dir_all(out.parent().expect("has parent")).expect("fixtures dir");
        std::fs::write(&out, serde_json::to_string_pretty(&fixture).expect("serializes")).expect("fixture written");
        eprintln!("wrote {} presets to {}", fixture.len(), out.display());
    }
}
