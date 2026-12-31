//! Stage 1 GPU canvas, macOS glue only. The presenter lives in `sketch_gpu::present`.
//!
//! Off by default. `requested()` is true only when the env var `SKETCH_GPU=1`; with it off, nothing here runs and no
//! wgpu instance is created. The CPU keeps painting `display_framebuffer`. This module mirrors its dirty rects into a
//! texture and draws the visible artboard. ObjC calls the `rust_gpu_canvas_*` functions on the main thread.

use sketch_gpu::surface::surface_pixels;
use sketch_gpu::present::clamp_rect;
use sketch_gpu::{CanvasPresenter, ViewUniform};
use std::ffi::c_void;
use std::ptr::NonNull;
use std::sync::Mutex;

static GPU_CANVAS: Mutex<Option<CanvasPresenter>> = Mutex::new(None);

/// True when the user asked for the GPU canvas with `SKETCH_GPU=1`.
pub fn requested() -> bool {
    std::env::var("SKETCH_GPU").is_ok_and(|value| value == "1")
}

/// Creates the presenter on `ns_view` (a view whose layer is a CAMetalLayer), sized `width_pt` x `height_pt` points at
/// `scale`. Returns false and logs when the GPU path cannot start, so the caller can drop its view.
///
/// # Safety
/// `ns_view` must be a live `NSView` for as long as the presenter exists (until `rust_gpu_canvas_disable`).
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
    match unsafe { CanvasPresenter::new_for_surface(target, width, height) } {
        Ok(presenter) => {
            eprintln!("[GPU canvas] stage 1 present on {} at {width}x{height}px", presenter.adapter_name);
            if let Ok(mut guard) = GPU_CANVAS.lock() {
                *guard = Some(presenter);
            }
            true
        }
        Err(error) => {
            eprintln!("[GPU canvas] disabled, staying on CPU: {error}");
            false
        }
    }
}

/// Places the artboard in the visible view and presents. The origin and size are in device px, with the origin at the
/// artboard's top-left relative to the view (y down). The swapchain is resized only when the view's pixel size changes.
/// Returns false when the GPU path failed and must be dropped.
#[unsafe(no_mangle)]
pub extern "C" fn rust_gpu_canvas_present_view(
    width_pt: f32,
    height_pt: f32,
    scale: f32,
    origin_x_px: f32,
    origin_y_px: f32,
    size_w_px: f32,
    size_h_px: f32,
    radius_px: f32,
) -> bool {
    let Ok(mut guard) = GPU_CANVAS.lock() else {
        return false;
    };
    let Some(presenter) = guard.as_mut() else {
        return false;
    };
    presenter.resize_surface(surface_pixels(width_pt, scale), surface_pixels(height_pt, scale));
    let view = ViewUniform::new([origin_x_px, origin_y_px], [size_w_px, size_h_px], radius_px);
    match presenter.present(&view) {
        Ok(()) => true,
        Err(error) => {
            eprintln!("[GPU canvas] present failed: {error}");
            false
        }
    }
}

/// True while the presenter exists. The stroke path needs it to paint and present on the GPU.
pub fn is_running() -> bool {
    GPU_CANVAS.lock().is_ok_and(|guard| guard.is_some())
}

/// The presenter's device and queue. The stroke renderer is built on them, so both share textures.
pub fn shared_device() -> Option<(wgpu::Device, wgpu::Queue)> {
    let guard = GPU_CANVAS.lock().ok()?;
    guard.as_ref().map(CanvasPresenter::shared_device)
}

/// Runs `action` on the presenter if it exists. `None` when the GPU canvas is off.
pub fn with_presenter<R>(action: impl FnOnce(&mut CanvasPresenter) -> R) -> Option<R> {
    let mut guard = GPU_CANVAS.lock().ok()?;
    guard.as_mut().map(action)
}

/// Runs one GPU stroke frame: flush, copy the changed display rect into the mirror, and apply a finished readback.
/// Called by the native frame loop on the main thread, before the present. False means the GPU failed and the native
/// side must drop the Metal view (the stroke has already been replayed on CPU).
#[unsafe(no_mangle)]
pub extern "C" fn rust_gpu_stroke_frame() -> bool {
    crate::gpu_stroke::frame_tick()
}

/// True while the native loop must keep ticking: a GPU stroke is painting or a readback is still in flight.
#[unsafe(no_mangle)]
pub extern "C" fn rust_gpu_stroke_needs_frame() -> bool {
    crate::gpu_stroke::gpu_owns_pixels()
}

/// Replays any GPU stroke on CPU and drops the GPU stroke state. Called before `rust_gpu_canvas_disable` on a fallback.
#[unsafe(no_mangle)]
pub extern "C" fn rust_gpu_stroke_abandon() {
    crate::gpu_stroke::abandon();
}

/// Drops the presenter and its surface. Called when the GPU path falls back to CPU paint.
#[unsafe(no_mangle)]
pub extern "C" fn rust_gpu_canvas_disable() {
    if let Ok(mut guard) = GPU_CANVAS.lock() {
        guard.take();
    }
}

/// Mirrors a rect of the CPU display framebuffer into the GPU canvas. `rect` is None for the whole canvas. Clips the rect
/// to the canvas and uploads it, rebuilding the mips for that area. Returns true when the GPU path is off (nothing to do)
/// or the upload worked, and false when it failed and the caller must fall back. Called under the session lock, so it
/// takes only the GPU lock (lock order: session, then GPU).
pub fn upload_display(pixels: &[u8], stride: usize, width: u32, height: u32, rect: Option<[i32; 4]>) -> bool {
    let Ok(mut guard) = GPU_CANVAS.lock() else {
        return false;
    };
    let Some(presenter) = guard.as_mut() else {
        return true;
    };
    presenter.ensure_canvas_size(width, height);
    let clipped = match rect {
        None => [0, 0, width, height],
        Some(rect) => match clamp_rect(rect, width, height) {
            Some(clipped) => clipped,
            None => return true,
        },
    };
    match presenter.upload_rect(pixels, stride, clipped) {
        Ok(()) => true,
        Err(error) => {
            eprintln!("[GPU canvas] upload failed: {error}");
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn upload_is_a_no_op_when_the_gpu_path_is_off() {
        // No presenter exists in unit tests, so the GPU path is off and every upload reports success.
        let pixels = [0u8; 16];
        assert!(upload_display(&pixels, 8, 2, 2, Some([0, 0, 2, 2])));
        assert!(upload_display(&pixels, 8, 2, 2, None));
    }

    #[test]
    fn disable_without_a_presenter_does_nothing() {
        rust_gpu_canvas_disable();
        assert!(!rust_gpu_canvas_present_view(10.0, 10.0, 1.0, 0.0, 0.0, 10.0, 10.0, 0.0));
    }
}
