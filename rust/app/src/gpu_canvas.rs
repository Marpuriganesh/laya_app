//! Stage 0 GPU canvas spike, macOS glue only. The surface logic lives in `sketch_gpu::surface`.
//!
//! Off by default. `requested()` is true only when the env var `SKETCH_GPU=1`; with it off, nothing here runs and
//! no wgpu instance is ever created. ObjC calls the `rust_gpu_canvas_*` functions on the main thread.

use sketch_gpu::surface::{surface_pixels, ClearSurface};
use std::ffi::c_void;
use std::ptr::NonNull;
use std::sync::Mutex;

/// Stage 0 test colour: magenta at 35% alpha, straight. Visible over the paper, light enough to see the canvas under it.
const SPIKE_CLEAR_RGBA: [f32; 4] = [1.0, 0.2, 0.6, 0.35];

static GPU_CANVAS: Mutex<Option<ClearSurface>> = Mutex::new(None);

/// True when the user asked for the spike with `SKETCH_GPU=1`.
pub fn requested() -> bool {
    std::env::var("SKETCH_GPU").is_ok_and(|value| value == "1")
}

/// Creates the surface on `ns_view` (a view whose layer is a CAMetalLayer), sized `width_pt` x `height_pt` points at
/// `scale`. Returns false and logs when the GPU path cannot start, so the caller can drop its view.
///
/// # Safety
/// `ns_view` must be a live `NSView` for as long as the surface exists (until the app exits in this spike).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rust_gpu_canvas_start(ns_view: *mut c_void, width_pt: f32, height_pt: f32, scale: f32) -> bool {
    let Some(view) = NonNull::new(ns_view) else {
        return false;
    };
    let appkit = raw_window_handle::AppKitWindowHandle::new(view);
    let target = wgpu::SurfaceTargetUnsafe::RawHandle {
        raw_display_handle: Some(raw_window_handle::RawDisplayHandle::AppKit(raw_window_handle::AppKitDisplayHandle::new())),
        raw_window_handle: raw_window_handle::RawWindowHandle::AppKit(appkit),
    };
    let width = surface_pixels(width_pt, scale);
    let height = surface_pixels(height_pt, scale);
    match unsafe { ClearSurface::new(target, width, height, SPIKE_CLEAR_RGBA) } {
        Ok(surface) => {
            eprintln!("[GPU canvas] spike on {} at {width}x{height}px", surface.adapter_name);
            *GPU_CANVAS.lock().unwrap() = Some(surface);
            true
        }
        Err(error) => {
            eprintln!("[GPU canvas] disabled, staying on CPU: {error}");
            false
        }
    }
}

/// Matches the swapchain to the view's size in points and backing scale. Same size is a no-op.
#[unsafe(no_mangle)]
pub extern "C" fn rust_gpu_canvas_resize(width_pt: f32, height_pt: f32, scale: f32) {
    if let Some(surface) = GPU_CANVAS.lock().unwrap().as_mut() {
        surface.resize(surface_pixels(width_pt, scale), surface_pixels(height_pt, scale));
    }
}

/// Clears and presents one frame. Returns false when the surface reports an error (the frame is skipped).
#[unsafe(no_mangle)]
pub extern "C" fn rust_gpu_canvas_render() -> bool {
    let mut guard = GPU_CANVAS.lock().unwrap();
    let Some(surface) = guard.as_mut() else {
        return false;
    };
    match surface.render() {
        Ok(()) => true,
        Err(error) => {
            eprintln!("[GPU canvas] render error: {error}");
            false
        }
    }
}
