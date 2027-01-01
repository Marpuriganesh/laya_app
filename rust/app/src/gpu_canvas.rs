//! Stage 1 GPU canvas, macOS glue only. The presenter lives in `sketch_gpu::present`.
//!
//! Off by default. `requested()` is true only when the env var `SKETCH_GPU=1`; with it off, nothing here runs and no
//! wgpu instance is created. The CPU keeps painting `display_framebuffer`. This module mirrors its dirty rects into a
//! texture and draws the visible artboard. ObjC calls the `rust_gpu_canvas_*` functions on the main thread.
//!
//! The main thread never waits for the GPU. Acquiring a drawable can block until one is free, so a render thread owns
//! the swapchain and does every acquire and present. The main thread only uploads (queued writes) and leaves the newest
//! view in `PresentSlot`; the render thread takes that state after it has a drawable, so the frame it draws is current.
//! Lock order: `GLOBAL_SESSION`, `gpu_stroke::GPU_PAINT`, `GPU_CANVAS`. The render thread takes `GPU_CANVAS` only for the
//! draw encode and submit, never while it waits for a drawable, and never while it holds the slot lock.

use crate::frame_timing::{self, Kind};
use crate::settings::CursorStyle;
use crate::tip_outline_overlay::shared_outline;
use sketch_gpu::cursor::{CursorFrame, CursorShape};
use sketch_gpu::present::clamp_rect;
use sketch_gpu::surface::surface_pixels;
use sketch_gpu::{AcquiredFrame, CanvasPresenter, SceneFrame, SceneLayout, Swapchain};
use std::ffi::c_void;
use std::ptr::NonNull;
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

static GPU_CANVAS: Mutex<Option<CanvasPresenter>> = Mutex::new(None);
/// Hand-off to the render thread while the GPU canvas runs. `None` when it is off.
static PRESENT_SLOT: Mutex<Option<Arc<PresentSlot>>> = Mutex::new(None);

/// How long the render thread waits before retrying after a skipped drawable (occluded window, swapchain reconfigured).
const SKIPPED_FRAME_RETRY: Duration = Duration::from_millis(4);

/// Shortest gap between two frames in Immediate mode. Fifo is paced by the display; Immediate is not, so without this
/// the render thread could present once per input event. 8 ms is about 120 Hz, the same rate as the stroke timer.
const IMMEDIATE_MIN_INTERVAL: Duration = Duration::from_millis(8);

/// The native side's state for one frame, in AppKit units (points, window space with y up). Filled on the main thread and
/// read only during `rust_gpu_canvas_present`. `scene_from_state` turns it into device px. Field order and types match
/// `GpuFrameState` in native_overlay.h.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct GpuFrameState {
    /// Drawable (content view) size in points.
    pub view_width_pt: f32,
    pub view_height_pt: f32,
    /// Backing scale: device px per point.
    pub px_per_pt: f32,
    /// Artboard rect in window points, y up.
    pub artboard_x_pt: f32,
    pub artboard_y_pt: f32,
    pub artboard_w_pt: f32,
    pub artboard_h_pt: f32,
    /// Non-zero for the dark theme.
    pub dark: u8,
    /// Non-zero when the cursor is drawn (over the artboard and not over a panel).
    pub cursor_visible: u8,
    pub cursor_x_pt: f32,
    pub cursor_y_pt: f32,
    /// Ring radius in points with pressure applied. Used when no outline is shown.
    pub cursor_ring_radius_pt: f32,
    /// Points per canvas px for the outline: zoom times pressure.
    pub cursor_pt_per_canvas_px: f32,
    /// Live dab angle in radians.
    pub dab_angle: f32,
    /// `CursorStyle` discriminant.
    pub cursor_style: u8,
    /// Age of the newest input event in ms. Negative when this frame carries no input.
    pub input_age_ms: f64,
}

/// One frame's state from the main thread. The render thread draws the newest one only.
#[derive(Clone, Debug, PartialEq)]
pub struct PresentRequest {
    pub scene: SceneFrame,
    /// When the newest input event that this frame shows arrived. `None` for repaints that carry no input.
    pub input_at: Option<Instant>,
    pub handed_off: Instant,
}

#[derive(Default)]
struct SlotState {
    pending: Option<PresentRequest>,
    shutdown: bool,
    failed: Option<String>,
}

/// Mutex and condvar between the main thread (writer) and the render thread (reader). Holds no GPU objects.
#[derive(Default)]
pub struct PresentSlot {
    state: Mutex<SlotState>,
    wake: Condvar,
}

/// Merges two optional input times, keeping the newer one (the input that is actually on screen after this frame).
fn newer_input(a: Option<Instant>, b: Option<Instant>) -> Option<Instant> {
    match (a, b) {
        (Some(a), Some(b)) => Some(a.max(b)),
        (a, b) => a.or(b),
    }
}

impl PresentSlot {
    /// Replaces any unpresented request with `request`, keeping the newer input time. Never blocks on the GPU.
    pub fn submit(&self, request: PresentRequest) -> Result<(), String> {
        let mut state = self.state.lock().map_err(|_| "present slot poisoned".to_string())?;
        if let Some(error) = &state.failed {
            return Err(error.clone());
        }
        let input_at = newer_input(state.pending.as_ref().and_then(|older| older.input_at), request.input_at);
        state.pending = Some(PresentRequest { input_at, ..request });
        self.wake.notify_one();
        Ok(())
    }

    /// Blocks until a request is pending. False once shutdown has been requested.
    fn wait_for_request(&self) -> bool {
        let Ok(mut state) = self.state.lock() else {
            return false;
        };
        while state.pending.is_none() && !state.shutdown {
            state = match self.wake.wait(state) {
                Ok(guard) => guard,
                Err(_) => return false,
            };
        }
        !state.shutdown
    }

    /// Takes the newest pending request, if any.
    fn take_request(&self) -> Option<PresentRequest> {
        self.state.lock().ok()?.pending.take()
    }

    /// Puts a request back that could not be drawn yet (the swapchain had to be resized first). A newer one wins.
    fn requeue(&self, request: PresentRequest) {
        if let Ok(mut state) = self.state.lock() {
            let newer = state.pending.take();
            let input_at = newer_input(request.input_at, newer.as_ref().and_then(|r| r.input_at));
            state.pending = Some(PresentRequest { input_at, ..newer.unwrap_or(request) });
            self.wake.notify_one();
        }
    }

    fn fail(&self, error: String) {
        if let Ok(mut state) = self.state.lock() {
            state.failed = Some(error);
        }
    }

    fn request_shutdown(&self) {
        if let Ok(mut state) = self.state.lock() {
            state.shutdown = true;
        }
        self.wake.notify_all();
    }

}

/// True when the user asked for the GPU canvas with `SKETCH_GPU=1`.
pub fn requested() -> bool {
    std::env::var("SKETCH_GPU").is_ok_and(|value| value == "1")
}

/// Present mode from `SKETCH_PRESENT`: `immediate` turns display sync off, anything else (unset, `fifo`, or an unknown
/// value, which is logged) is Fifo, the default.
pub fn present_mode_from_env(value: Option<&str>) -> wgpu::PresentMode {
    match value {
        Some("immediate") => wgpu::PresentMode::Immediate,
        None | Some("fifo") => wgpu::PresentMode::Fifo,
        Some(other) => {
            eprintln!("[GPU canvas] SKETCH_PRESENT={other:?} is not immediate or fifo; using fifo");
            wgpu::PresentMode::Fifo
        }
    }
}

/// How long the render thread sleeps before its next frame in Immediate mode, given the time since the last frame ended.
/// Zero once `IMMEDIATE_MIN_INTERVAL` has passed. It only runs when a request is pending, so it never busy-waits.
pub fn immediate_pace_wait(since_last_frame: Duration) -> Duration {
    IMMEDIATE_MIN_INTERVAL.saturating_sub(since_last_frame)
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
    let wanted = present_mode_from_env(std::env::var("SKETCH_PRESENT").ok().as_deref());
    match unsafe { CanvasPresenter::new_for_surface(target, width, height, wanted) } {
        Ok(mut presenter) => {
            let adapter_name = presenter.adapter_name.clone();
            let Some(swapchain) = presenter.take_swapchain() else {
                eprintln!("[GPU canvas] disabled, staying on CPU: no swapchain");
                return false;
            };
            let present_mode = swapchain.present_mode();
            if !spawn_render_thread(swapchain) {
                eprintln!("[GPU canvas] disabled, staying on CPU: render thread did not start");
                return false;
            }
            eprintln!("[GPU canvas] stage 1 present on {adapter_name} at {width}x{height}px, {present_mode:?}");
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

/// Starts the render thread that owns `swapchain`. Returns false when the thread cannot start.
fn spawn_render_thread(swapchain: Swapchain) -> bool {
    let slot = Arc::new(PresentSlot::default());
    let thread_slot = Arc::clone(&slot);
    let spawned = std::thread::Builder::new().name("gpu-present".into()).spawn(move || render_loop(thread_slot, swapchain));
    if spawned.is_err() {
        return false;
    }
    if let Ok(mut guard) = PRESENT_SLOT.lock() {
        *guard = Some(slot);
    }
    true
}

/// The render thread: waits for a request, acquires a drawable (may block for a refresh), then draws and presents the
/// newest request. Exits on shutdown or on a surface failure, which it reports through the slot. Owns the swapchain.
fn render_loop(slot: Arc<PresentSlot>, mut swapchain: Swapchain) {
    let immediate = matches!(swapchain.present_mode(), wgpu::PresentMode::Immediate);
    let mut last_frame_end: Option<Instant> = None;
    while slot.wait_for_request() {
        if let (true, Some(end)) = (immediate, last_frame_end) {
            std::thread::sleep(immediate_pace_wait(end.elapsed()));
        }
        if let Err(error) = render_once(&slot, &mut swapchain) {
            eprintln!("[GPU canvas] render thread stopped: {error}");
            slot.fail(error);
            return;
        }
        last_frame_end = Some(Instant::now());
    }
}

/// One frame. The order is the freshness rule: acquire first (this may wait for a refresh, and the main thread can queue
/// newer requests meanwhile), then take the newest request. Its view is the newest handed off at that moment. Uploads the
/// main thread queued before that handoff are on the same queue, so the draw submitted below reads them. The frame shows
/// the state as it is at submit, never an older hand-off.
fn render_once(slot: &PresentSlot, swapchain: &mut Swapchain) -> Result<(), String> {
    let acquire_start = Instant::now();
    let Some(frame) = swapchain.acquire()? else {
        std::thread::sleep(SKIPPED_FRAME_RETRY);
        return Ok(());
    };
    frame_timing::record(Kind::Acquire, acquire_start.elapsed().as_secs_f64() * 1000.0);
    let Some(request) = slot.take_request() else {
        return Ok(());
    };
    let surface_px = request.scene.layout.surface_px;
    if surface_px != [swapchain.size().0, swapchain.size().1] {
        drop(frame);
        swapchain.resize(surface_px[0], surface_px[1]);
        slot.requeue(request);
        return Ok(());
    }
    draw_and_present(swapchain, frame, &request)
}

/// Encodes and submits the canvas draw under `GPU_CANVAS`, then presents. A missing presenter means shutdown is under
/// way, so the frame is dropped.
fn draw_and_present(swapchain: &Swapchain, frame: AcquiredFrame, request: &PresentRequest) -> Result<(), String> {
    let submit_start = Instant::now();
    // Age of the newest input this frame includes, at the moment its draw is submitted.
    if let Some(input_at) = request.input_at {
        frame_timing::record(Kind::FrameInputAge, input_at.elapsed().as_secs_f64() * 1000.0);
    }
    let drawn = with_presenter(|presenter| presenter.draw_frame(&frame, &request.scene));
    match drawn {
        None => return Ok(()),
        Some(Err(error)) => return Err(error),
        Some(Ok(())) => {}
    }
    swapchain.present(frame);
    frame_timing::record(Kind::Submit, submit_start.elapsed().as_secs_f64() * 1000.0);
    if let Some(input_at) = request.input_at {
        frame_timing::record(Kind::InputToPresent, input_at.elapsed().as_secs_f64() * 1000.0);
    }
    Ok(())
}

/// Converts the native frame state to the scene to draw. Runs on the main thread: reading the tip outline takes the
/// session lock, which the render thread never holds. The render thread gets only the finished scene.
pub fn scene_from_state(state: &GpuFrameState) -> SceneFrame {
    let layout = SceneLayout::from_points(
        [state.view_width_pt, state.view_height_pt],
        state.px_per_pt,
        [state.artboard_x_pt, state.artboard_y_pt, state.artboard_w_pt, state.artboard_h_pt],
        state.dark != 0,
    );
    let cursor = (state.cursor_visible != 0).then(|| cursor_frame(state, &layout, outline_for_style(state.cursor_style)));
    SceneFrame { layout, cursor }
}

/// The brush's outline when the tip-outline style is chosen and the brush has one. Reads the session, so main thread only.
fn outline_for_style(cursor_style: u8) -> Option<Arc<[(f32, f32)]>> {
    if cursor_style == CursorStyle::TipOutline as u8 { shared_outline() } else { None }
}

fn cursor_frame(state: &GpuFrameState, layout: &SceneLayout, outline: Option<Arc<[(f32, f32)]>>) -> CursorFrame {
    CursorFrame {
        centre_px: layout.point_px([state.cursor_x_pt, state.cursor_y_pt]),
        px_per_pt: layout.px_per_pt,
        shape: cursor_shape(state, outline),
    }
}

/// Crosshair when chosen. Otherwise the outline when there is one, else the ring, as the CG path falls back.
fn cursor_shape(state: &GpuFrameState, outline: Option<Arc<[(f32, f32)]>>) -> CursorShape {
    if state.cursor_style == CursorStyle::CrosshairDot as u8 {
        return CursorShape::Crosshair;
    }
    match outline {
        Some(points) => CursorShape::Outline { points, angle: state.dab_angle, pt_per_canvas_px: state.cursor_pt_per_canvas_px },
        None => CursorShape::Ring { radius_pt: state.cursor_ring_radius_pt },
    }
}

/// The input time for an age in ms. `None` for a negative or non-finite age, which means no input in this frame.
fn input_time(age_ms: f64, now: Instant) -> Option<Instant> {
    if !(age_ms.is_finite() && age_ms >= 0.0) {
        return None;
    }
    Duration::try_from_secs_f64(age_ms / 1000.0).ok().and_then(|age| now.checked_sub(age))
}

/// Queues the whole scene (backdrop, paper shadow, paper, canvas, cursor) for the render thread to draw and present, then
/// returns without waiting for the GPU. `state` is read during the call only. Returns false when the GPU path failed and
/// the caller must drop it.
///
/// # Safety
/// `state` must be null or point to a valid `GpuFrameState`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rust_gpu_canvas_present(state: *const GpuFrameState) -> bool {
    let Some(state) = (unsafe { state.as_ref() }) else {
        return false;
    };
    let Some(slot) = PRESENT_SLOT.lock().ok().and_then(|guard| guard.clone()) else {
        return false;
    };
    let handed_off = Instant::now();
    let request = PresentRequest {
        scene: scene_from_state(state),
        input_at: input_time(state.input_age_ms, handed_off),
        handed_off,
    };
    match slot.submit(request) {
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

/// Stops the render thread and drops the presenter. Called when the GPU path falls back to CPU paint. Does not wait
/// for the render thread: if it is inside a drawable wait, it drops its swapchain when that returns.
#[unsafe(no_mangle)]
pub extern "C" fn rust_gpu_canvas_disable() {
    if let Ok(mut guard) = PRESENT_SLOT.lock() {
        if let Some(slot) = guard.take() {
            slot.request_shutdown();
        }
    }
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
        assert!(!unsafe { rust_gpu_canvas_present(std::ptr::null()) });
        assert!(!unsafe { rust_gpu_canvas_present(&GpuFrameState::default()) });
    }

    #[test]
    fn present_mode_defaults_to_fifo_and_immediate_is_opt_in() {
        assert_eq!(present_mode_from_env(None), wgpu::PresentMode::Fifo);
        assert_eq!(present_mode_from_env(Some("fifo")), wgpu::PresentMode::Fifo);
        assert_eq!(present_mode_from_env(Some("immediate")), wgpu::PresentMode::Immediate);
        assert_eq!(present_mode_from_env(Some("Immediate")), wgpu::PresentMode::Fifo);
        assert_eq!(present_mode_from_env(Some("")), wgpu::PresentMode::Fifo);
    }

    #[test]
    fn immediate_pacing_waits_only_the_rest_of_the_interval() {
        assert_eq!(immediate_pace_wait(Duration::ZERO), IMMEDIATE_MIN_INTERVAL);
        assert_eq!(immediate_pace_wait(Duration::from_millis(3)), Duration::from_millis(5));
        assert_eq!(immediate_pace_wait(IMMEDIATE_MIN_INTERVAL), Duration::ZERO);
        assert_eq!(immediate_pace_wait(Duration::from_secs(1)), Duration::ZERO);
    }

    fn request_at(x: f32, input_at: Option<Instant>) -> PresentRequest {
        let layout = SceneLayout { surface_px: [10, 10], px_per_pt: 1.0, view_height_pt: 10.0, artboard_px: [x, 0.0, 10.0, 10.0], dark: false };
        PresentRequest { scene: SceneFrame { layout, cursor: None }, input_at, handed_off: Instant::now() }
    }

    #[test]
    fn newest_request_replaces_an_unpresented_one_and_keeps_the_newer_input() {
        let slot = PresentSlot::default();
        let older_input = Instant::now().checked_sub(Duration::from_millis(20));
        slot.submit(request_at(1.0, older_input)).unwrap();
        slot.submit(request_at(2.0, None)).unwrap();
        let taken = slot.take_request().expect("one request pending");
        assert_eq!(taken.scene.layout.artboard_px[0], 2.0);
        assert_eq!(taken.input_at, older_input, "a repaint without input keeps the earlier input time");
        assert!(slot.take_request().is_none());
    }

    #[test]
    fn newer_input_wins_when_both_requests_carry_input() {
        let earlier = Instant::now();
        let later = earlier + Duration::from_millis(5);
        assert_eq!(newer_input(Some(earlier), Some(later)), Some(later));
        assert_eq!(newer_input(Some(later), Some(earlier)), Some(later));
        assert_eq!(newer_input(None, Some(later)), Some(later));
        assert_eq!(newer_input(None, None), None);
    }

    #[test]
    fn requeue_keeps_a_newer_request_that_arrived_meanwhile() {
        let slot = PresentSlot::default();
        slot.submit(request_at(3.0, None)).unwrap();
        let taken = slot.take_request().unwrap();
        slot.submit(request_at(4.0, None)).unwrap();
        slot.requeue(taken);
        assert_eq!(slot.take_request().unwrap().scene.layout.artboard_px[0], 4.0);
    }

    #[test]
    fn a_failed_slot_refuses_new_requests_and_shutdown_ends_the_wait() {
        let slot = PresentSlot::default();
        slot.fail("device lost".into());
        assert_eq!(slot.submit(request_at(0.0, None)).unwrap_err(), "device lost");
        slot.request_shutdown();
        assert!(!slot.wait_for_request(), "shutdown returns without blocking");
    }

    fn visible_state() -> GpuFrameState {
        GpuFrameState {
            view_width_pt: 200.0,
            view_height_pt: 100.0,
            px_per_pt: 2.0,
            artboard_x_pt: 10.0,
            artboard_y_pt: 20.0,
            artboard_w_pt: 100.0,
            artboard_h_pt: 50.0,
            cursor_visible: 1,
            cursor_x_pt: 30.0,
            cursor_y_pt: 40.0,
            cursor_ring_radius_pt: 5.0,
            cursor_pt_per_canvas_px: 0.5,
            cursor_style: CursorStyle::Circle as u8,
            ..GpuFrameState::default()
        }
    }

    #[test]
    fn scene_from_state_places_the_artboard_top_left_in_device_px() {
        let scene = scene_from_state(&visible_state());
        assert_eq!(scene.layout.surface_px, [400, 200]);
        // Top edge is 100 - (20 + 50) = 30 pt down, at 2 px per pt.
        assert_eq!(scene.layout.artboard_px, [20.0, 60.0, 200.0, 100.0]);
    }

    #[test]
    fn cursor_is_placed_with_y_flipped_and_is_a_ring_for_the_circle_style() {
        let scene = scene_from_state(&visible_state());
        let cursor = scene.cursor.expect("cursor shown");
        assert_eq!(cursor.centre_px, [60.0, 120.0]);
        assert_eq!(cursor.shape, CursorShape::Ring { radius_pt: 5.0 });
    }

    #[test]
    fn hidden_cursor_and_zero_state_draw_no_cursor() {
        let hidden = GpuFrameState { cursor_visible: 0, ..visible_state() };
        assert!(scene_from_state(&hidden).cursor.is_none());
        let zero = scene_from_state(&GpuFrameState::default());
        assert_eq!(zero.layout.surface_px, [1, 1]);
        assert!(zero.cursor.is_none());
    }

    #[test]
    fn crosshair_style_selects_the_crosshair_even_with_an_outline() {
        let state = GpuFrameState { cursor_style: CursorStyle::CrosshairDot as u8, ..visible_state() };
        let outline: Arc<[(f32, f32)]> = Arc::from(vec![(1.0, 0.0), (0.0, 1.0), (-1.0, 0.0)]);
        assert_eq!(cursor_shape(&state, Some(outline)), CursorShape::Crosshair);
    }

    #[test]
    fn outline_is_used_when_present_and_the_ring_when_not() {
        let state = GpuFrameState { cursor_style: CursorStyle::TipOutline as u8, ..visible_state() };
        assert_eq!(cursor_shape(&state, None), CursorShape::Ring { radius_pt: 5.0 });
        let outline: Arc<[(f32, f32)]> = Arc::from(vec![(1.0, 0.0), (0.0, 1.0), (-1.0, 0.0)]);
        let shape = cursor_shape(&state, Some(Arc::clone(&outline)));
        assert_eq!(shape, CursorShape::Outline { points: outline, angle: 0.0, pt_per_canvas_px: 0.5 });
    }

    #[test]
    fn only_the_tip_outline_style_reads_the_outline() {
        assert!(outline_for_style(CursorStyle::Circle as u8).is_none());
        assert!(outline_for_style(CursorStyle::CrosshairDot as u8).is_none());
    }

    #[test]
    fn input_time_rejects_negative_and_non_finite_ages() {
        let now = Instant::now();
        assert!(input_time(-1.0, now).is_none());
        assert!(input_time(f64::NAN, now).is_none());
        assert!(input_time(f64::INFINITY, now).is_none());
        assert_eq!(input_time(0.0, now), Some(now));
        let five_ms_ago = input_time(5.0, now).expect("valid age");
        assert_eq!(now.duration_since(five_ms_ago), Duration::from_millis(5));
    }
}
