//! GPU stroke path (macOS, `SKETCH_GPU=1` only). One stroke at a time.
//!
//! A stroke the GPU can paint runs the engine in geometry-only mode: the engine still does its stabiliser, spacing and
//! dynamics work and logs every dab, but writes no pixels. The dabs are queued on the GPU renderer, flushed once per
//! display frame, and read back into the CPU layer at stroke end. Anything the GPU cannot paint is refused at stroke
//! start and runs on CPU exactly as with the flag off. If the GPU fails mid-stroke, the stroke's recorded events are
//! replayed on CPU, so the stroke is not lost.
//!
//! Lock order: `GLOBAL_SESSION`, then `GPU_PAINT`, then `gpu_canvas::GPU_CANVAS`. Frame and readback work never waits
//! for the GPU; only `settle` (clear, export, new canvas, or a CPU stroke after a GPU one) does.

use std::collections::VecDeque;
use std::sync::Mutex;

use sketch_core::brush::rect::Rect;
use sketch_core::{BrushConfig, ColorBlendMode, EditTarget, LayerKind, StrokeEvent};
use sketch_gpu::{
    check_supported, gpu_dab_from_record, stroke_texture_offset, texture_mask_lut, CanvasPresenter, DirtyRect, GpuBrushRenderer, GpuDab,
    PendingReadback, StrokeSettings, StrokeTexture,
};

use crate::brush_commands::BrushSession;

static GPU_PAINT: Mutex<Option<GpuPaint>> = Mutex::new(None);

/// Renderer plus the bookkeeping that outlives one stroke. `disabled` is set after a failure; the session then stays on CPU.
pub struct GpuPaint {
    renderer: GpuBrushRenderer,
    /// Layer whose pixels the GPU layer holds. Only the CPU rects written since its last sync are sent before a stroke.
    synced_layer: Option<String>,
    stroke: Option<ActiveStroke>,
    /// Readbacks in flight, oldest first. Each one is a full copy of the layer at its stroke's end, so applying them in
    /// order gives the final layer. Two quick strokes queue two readbacks; the second never replaces the first.
    readbacks: VecDeque<PendingStrokeReadback>,
    /// Canvas rect whose display changed on the GPU and is not yet copied to the presenter.
    frame_dirty: Option<DirtyRect>,
    disabled: bool,
}

/// One GPU stroke in progress: the settings it started with and every event, for a CPU replay on failure.
struct ActiveStroke {
    config: BrushConfig,
    events: Vec<StrokeEvent>,
    dirty: Option<DirtyRect>,
}

/// A stroke's readback in flight, and the layer and canvas rect it writes back into.
struct PendingStrokeReadback {
    layer_id: String,
    rect: DirtyRect,
    pending: PendingReadback,
}

impl GpuPaint {
    pub fn new(renderer: GpuBrushRenderer) -> Self {
        Self { renderer, synced_layer: None, stroke: None, readbacks: VecDeque::new(), frame_dirty: None, disabled: false }
    }

    pub fn is_stroke_active(&self) -> bool {
        self.stroke.is_some()
    }

    /// True while the CPU layer is not the truth: a stroke is painting or a readback has not been applied yet.
    pub fn cpu_layer_is_stale(&self) -> bool {
        self.stroke.is_some() || !self.readbacks.is_empty()
    }
}

/// Why this stroke must run on CPU, or `None` when the GPU can paint it. Checked at stroke start only.
pub fn refusal(session: &BrushSession) -> Option<String> {
    let stack = &session.stack;
    let Some(layer) = stack.active_layer() else {
        return Some("no active layer".into());
    };
    if layer.kind != LayerKind::Raster {
        return Some("active layer is not raster".into());
    }
    if layer.edit_target == EditTarget::Mask {
        return Some("editing a layer mask".into());
    }
    if layer.locked || !layer.visible {
        return Some("layer is hidden or locked".into());
    }
    if layer.mask.is_some() {
        return Some("layer has a mask".into());
    }
    if layer.is_clipped {
        return Some("clipped layer".into());
    }
    if layer.alpha_locked {
        return Some("alpha lock".into());
    }
    if layer.opacity != 1.0 {
        return Some("layer opacity is not 100%".into());
    }
    if layer.blend_mode != ColorBlendMode::Normal {
        return Some("layer blend mode is not Normal".into());
    }
    if stack.layers.iter().filter(|other| other.visible).count() != 1 {
        return Some("more than one visible layer".into());
    }
    if !stack.background_visible || stack.background_color != [255, 255, 255, 255] {
        return Some("background is not white paper".into());
    }
    check_supported(&session.engine.config).err()
}

/// Canvas rect covering the boxes of `dabs`, clipped to `width` x `height`. `None` when no dab lands on the canvas.
pub fn dab_bounds(dabs: &[GpuDab], width: u32, height: u32) -> Option<DirtyRect> {
    let mut bounds: Option<(i64, i64, i64, i64)> = None;
    for dab in dabs {
        let x0 = (dab.blit_x as i64).max(0);
        let y0 = (dab.blit_y as i64).max(0);
        let x1 = (dab.blit_x as i64 + dab.size_x as i64).min(width as i64);
        let y1 = (dab.blit_y as i64 + dab.size_y as i64).min(height as i64);
        if x1 <= x0 || y1 <= y0 {
            continue;
        }
        bounds = Some(match bounds {
            None => (x0, y0, x1, y1),
            Some((a, b, c, d)) => (a.min(x0), b.min(y0), c.max(x1), d.max(y1)),
        });
    }
    bounds.map(|(x0, y0, x1, y1)| DirtyRect { x: x0 as u32, y: y0 as u32, w: (x1 - x0) as u32, h: (y1 - y0) as u32 })
}

/// Union of two canvas rects. `None` is the empty rect.
pub fn union_rect(a: Option<DirtyRect>, b: Option<DirtyRect>) -> Option<DirtyRect> {
    match (a, b) {
        (None, other) | (other, None) => other,
        (Some(a), Some(b)) => {
            let x0 = a.x.min(b.x);
            let y0 = a.y.min(b.y);
            let x1 = (a.x + a.w).max(b.x + b.w);
            let y1 = (a.y + a.h).max(b.y + b.h);
            Some(DirtyRect { x: x0, y: y0, w: x1 - x0, h: y1 - y0 })
        }
    }
}

/// Engine dab log -> GPU dab list, queued on the renderer. Returns the canvas rect the queued dabs cover.
fn queue_logged_dabs(session: &mut BrushSession, paint: &mut GpuPaint, config: &BrushConfig) -> Option<DirtyRect> {
    let dabs: Vec<GpuDab> = session.engine.take_dab_log().iter().filter_map(|record| gpu_dab_from_record(record, config)).collect();
    paint.renderer.queue_dabs(&dabs);
    dab_bounds(&dabs, session.stack.width, session.stack.height)
}

fn stroke_settings_for(config: &BrushConfig, seed: u64) -> (f32, [u8; 4], Option<StrokeTexture<'_>>) {
    let texture = config.texture.as_ref().map(|texture| StrokeTexture {
        pattern: texture.pattern.as_ref(),
        offset: stroke_texture_offset(texture, seed),
        scale: texture.scale,
        lut: texture_mask_lut(texture),
    });
    (config.opacity, config.color, texture)
}

/// Mutable access to a layer's pixels by id.
fn layer_mut<'a>(session: &'a mut BrushSession, layer_id: &str) -> Result<&'a mut sketch_core::Layer, String> {
    session.stack.layers.iter_mut().find(|layer| layer.id == layer_id).ok_or_else(|| format!("layer {layer_id} is gone"))
}

/// Sends the whole layer to the GPU. Used when the GPU holds a different layer (or none yet).
fn upload_whole_layer(session: &mut BrushSession, paint: &mut GpuPaint, layer_id: &str) -> Result<(), String> {
    let layer = layer_mut(session, layer_id)?;
    let (width, height) = (layer.buffer.width, layer.buffer.height);
    let pixels = layer.buffer.copy_rgba_rect(0, 0, width, height).ok_or("layer has no pixels")?;
    // The whole layer is in the upload, so earlier CPU writes need no second send.
    layer.buffer.clear_dirty();
    paint.renderer.upload_rect(&pixels, DirtyRect { x: 0, y: 0, w: width, h: height })?;
    paint.synced_layer = Some(layer_id.to_string());
    Ok(())
}

/// Sends only the rects the CPU wrote since the GPU last synced this layer. Cost follows the edit, not the canvas size.
fn upload_dirty_rects(session: &mut BrushSession, paint: &mut GpuPaint, layer_id: &str) -> Result<(), String> {
    let layer = layer_mut(session, layer_id)?;
    for [x, y, w, h] in layer.buffer.take_dirty_rects() {
        let rect = DirtyRect { x, y, w, h };
        let pixels = layer.buffer.copy_rgba_rect(x, y, w, h).ok_or_else(|| format!("dirty rect {rect:?} has no pixels"))?;
        paint.renderer.upload_rect(&pixels, rect)?;
    }
    Ok(())
}

/// Brings the GPU layer up to date with the CPU layer before a stroke. A different layer gets the whole layer. The same
/// layer gets its dirty rects. While a readback is pending the GPU layer is the truth, so nothing is sent.
fn sync_layer(session: &mut BrushSession, paint: &mut GpuPaint) -> Result<(), String> {
    let layer_id = session.stack.active_layer_id.clone();
    if paint.synced_layer.as_deref() != Some(layer_id.as_str()) {
        if !paint.readbacks.is_empty() {
            // The pending readbacks belong to the layer the GPU holds. Land them on CPU before switching.
            settle(session, paint)?;
        }
        return upload_whole_layer(session, paint, &layer_id);
    }
    if !paint.readbacks.is_empty() {
        return Ok(());
    }
    upload_dirty_rects(session, paint, &layer_id)
}

/// Starts a GPU stroke on the active layer. The caller has checked `refusal` and that the GPU is running. Returns the
/// canvas rect of the first dabs, or an error (the caller then runs the stroke on CPU).
pub fn begin(session: &mut BrushSession, paint: &mut GpuPaint, event: StrokeEvent, seed: u64) -> Result<Option<DirtyRect>, String> {
    let config = session.engine.config.clone();
    sync_layer(session, paint)?;
    let (opacity, color, texture) = stroke_settings_for(&config, seed);
    paint.renderer.begin_stroke(&StrokeSettings { opacity, color, texture });
    session.engine.set_stroke_seed(seed);
    session.engine.set_geometry_only(true);
    session.engine.enable_dab_log();
    let _ = session.engine.begin_stroke_on_stack(event, &mut session.stack);
    let dirty = queue_logged_dabs(session, paint, &config);
    // The display will be rebuilt from the GPU layer, so the whole canvas must reach the presenter on the next frame.
    paint.frame_dirty = Some(DirtyRect { x: 0, y: 0, w: session.stack.width, h: session.stack.height });
    paint.stroke = Some(ActiveStroke { config, events: vec![event], dirty });
    Ok(dirty)
}

/// Adds one event to the GPU stroke. Returns the canvas rect its dabs cover. On error the stroke state is unchanged
/// for this event, and the caller must fall back.
pub fn paint(session: &mut BrushSession, paint: &mut GpuPaint, event: StrokeEvent) -> Result<Option<DirtyRect>, String> {
    let Some(stroke) = paint.stroke.as_ref() else {
        return Err("no GPU stroke".into());
    };
    let config = stroke.config.clone();
    let _ = session.engine.paint_to_stack(event, &mut session.stack);
    let dirty = queue_logged_dabs(session, paint, &config);
    let stroke = paint.stroke.as_mut().expect("checked above");
    stroke.events.push(event);
    stroke.dirty = union_rect(stroke.dirty, dirty);
    Ok(dirty)
}

/// Ends the GPU stroke: queues the final dabs, flushes, and starts the readback. The readback is applied on a later
/// frame by `frame`, or by `settle`. Returns the canvas rect the stroke touched.
pub fn end(session: &mut BrushSession, paint: &mut GpuPaint) -> Result<Option<DirtyRect>, String> {
    let Some(stroke) = paint.stroke.take() else {
        return Ok(None);
    };
    let _ = session.engine.finish_stroke_on_stack(&mut session.stack);
    let tail = queue_logged_dabs(session, paint, &stroke.config);
    session.engine.set_geometry_only(false);
    session.engine.disable_dab_log();
    session.engine.end_stroke();
    let flushed = paint.renderer.flush_frame();
    paint.frame_dirty = union_rect(paint.frame_dirty, flushed);
    let dirty = union_rect(union_rect(stroke.dirty, tail), flushed);
    if let Some(rect) = dirty {
        let layer_id = session.stack.active_layer_id.clone();
        let pending = paint.renderer.start_layer_readback_rect(rect);
        paint.readbacks.push_back(PendingStrokeReadback { layer_id, rect, pending });
    }
    Ok(dirty)
}

/// Writes a finished readback (the rect only, `rect.w * 4` bytes per row) into the CPU layer and composites its rect
/// into the CPU display. A layer deleted while its readback was in flight has nothing to land on, so the readback is
/// dropped.
fn apply_readback(session: &mut BrushSession, readback: PendingStrokeReadback, bytes: &[u8]) -> Result<(), String> {
    let rect = readback.rect;
    let Ok(layer) = layer_mut(session, &readback.layer_id) else {
        return Ok(());
    };
    if !layer.buffer.write_rgba_rect(rect.x, rect.y, rect.w, rect.h, bytes, rect.w as usize * 4) {
        return Err(format!("readback rect {rect:?} does not fit the layer"));
    }
    // The GPU layer already holds these pixels. The write above marked them dirty, and the next stroke must not send
    // them back, so this is the one place that forgets dirty flags. Nothing else is unsynced here: every CPU write
    // settles pending readbacks first, so no CPU-only edit can be lost.
    layer.buffer.clear_dirty();
    session.stack.composite_rect(&Rect { x: rect.x as i32, y: rect.y as i32, w: rect.w as i32, h: rect.h as i32 });
    Ok(())
}

/// Applies every readback that has finished, oldest first. Stops at the first one still in flight. Never waits.
fn poll_readback(session: &mut BrushSession, paint: &mut GpuPaint) -> Result<(), String> {
    let device = paint.renderer.device().clone();
    while let Some(readback) = paint.readbacks.front_mut() {
        let Some(result) = readback.pending.try_take(&device) else {
            break;
        };
        let readback = paint.readbacks.pop_front().expect("front was just seen");
        apply_readback(session, readback, &result?)?;
    }
    Ok(())
}

/// Blocks until every pending readback is applied. For the flows that read or change the CPU layer: clear, the CPU pixel
/// readers, and a CPU stroke after a GPU one. Stroke start and frame paths never call it.
pub fn settle(session: &mut BrushSession, paint: &mut GpuPaint) -> Result<(), String> {
    let device = paint.renderer.device().clone();
    while let Some(readback) = paint.readbacks.front_mut() {
        let bytes = loop {
            let _ = device.poll(wgpu::PollType::wait_indefinitely());
            if let Some(result) = readback.pending.try_take(&device) {
                break result?;
            }
        };
        let readback = paint.readbacks.pop_front().expect("front was just seen");
        apply_readback(session, readback, &bytes)?;
    }
    Ok(())
}

/// One display frame: queues nothing new, submits the frame's dab and composite work, copies the changed display rect
/// into the presenter, and applies a finished readback. Never waits for the GPU.
pub fn frame(session: &mut BrushSession, paint: &mut GpuPaint, presenter: &mut CanvasPresenter) -> Result<(), String> {
    let flushed = paint.renderer.flush_frame();
    paint.frame_dirty = union_rect(paint.frame_dirty, flushed);
    poll_readback(session, paint)?;
    if let Some(rect) = paint.frame_dirty.take() {
        presenter.ensure_canvas_size(session.stack.width, session.stack.height);
        presenter.copy_rect_from(paint.renderer.display_texture(), [rect.x, rect.y, rect.w, rect.h])?;
    }
    Ok(())
}

/// Ends the GPU path for this session after a failure. The stroke in progress (if any) is replayed on CPU from its
/// events, so no input is lost. The CPU stroke stays open: the events still to come continue it, and the caller ends it
/// as usual. Later strokes stay on CPU.
pub fn fall_back_to_cpu(session: &mut BrushSession, paint: &mut GpuPaint, reason: &str) {
    eprintln!("[GPU stroke] falling back to CPU for the rest of this session: {reason}");
    paint.disabled = true;
    if let Err(error) = settle(session, paint) {
        eprintln!("[GPU stroke] pending readback lost: {error}");
    }
    paint.frame_dirty = None;
    session.engine.set_geometry_only(false);
    session.engine.disable_dab_log();
    let _ = session.engine.take_dab_log();
    let Some(stroke) = paint.stroke.take() else {
        return;
    };
    for (index, event) in stroke.events.iter().enumerate() {
        if index == 0 {
            let _ = session.engine.begin_stroke_on_stack(*event, &mut session.stack);
        } else {
            let _ = session.engine.paint_to_stack(*event, &mut session.stack);
        }
    }
}

#[cfg(target_os = "macos")]
mod glue {
    use super::*;
    use crate::brush_commands::GLOBAL_SESSION;
    use crate::gpu_canvas;

    fn log_engine(engine: &str, reason: &str) {
        eprintln!("[GPU stroke] engine={engine} reason={reason}");
    }

    /// Why the GPU cannot take this stroke right now, or `None` when it can. Logged by the caller.
    fn unavailable(session: &BrushSession, paint: Option<&GpuPaint>) -> Option<String> {
        if !gpu_canvas::is_running() {
            return Some("GPU canvas is not running".into());
        }
        if paint.is_some_and(|paint| paint.disabled) {
            return Some("GPU path disabled after a failure".into());
        }
        refusal(session)
    }

    /// Starts a stroke on the GPU when it can. `Some(dirty)` means the GPU took the stroke, and `dirty` goes back to
    /// native. `None` means the stroke runs on CPU through the normal path. With `SKETCH_GPU` off this does nothing.
    pub fn begin_stroke(session: &mut BrushSession, event: StrokeEvent, seed: u64) -> Option<Option<DirtyRect>> {
        if !gpu_canvas::requested() {
            return None;
        }
        let mut guard = GPU_PAINT.lock().ok()?;
        if let Some(reason) = unavailable(session, guard.as_ref()) {
            // A CPU stroke must start from the finished layer, so apply any readback still in flight first.
            if let Some(paint) = guard.as_mut() {
                settle_or_fall_back(session, paint);
            }
            log_engine("CPU", &reason);
            return None;
        }
        let Some((device, queue)) = gpu_canvas::shared_device() else {
            log_engine("CPU", "GPU canvas has no device");
            return None;
        };
        let paint = guard.get_or_insert_with(|| GpuPaint::new(GpuBrushRenderer::new(device, queue, session.stack.width, session.stack.height)));
        match begin(session, paint, event, seed) {
            Ok(dirty) => {
                log_engine("GPU", "all checks passed");
                Some(dirty)
            }
            Err(error) => {
                fall_back_to_cpu(session, paint, &error);
                log_engine("CPU", &error);
                None
            }
        }
    }

    /// Adds an event to the GPU stroke. `None` means no GPU stroke is active (or it just fell back), so the caller
    /// paints this event on CPU.
    pub fn paint_event(session: &mut BrushSession, event: StrokeEvent) -> Option<Option<DirtyRect>> {
        let mut guard = GPU_PAINT.lock().ok()?;
        let paint = guard.as_mut()?;
        if !paint.is_stroke_active() {
            return None;
        }
        match super::paint(session, paint, event) {
            Ok(dirty) => Some(dirty),
            Err(error) => {
                fall_back_to_cpu(session, paint, &error);
                None
            }
        }
    }

    /// Ends the GPU stroke if one is active. `None` means the caller ends a CPU stroke as usual.
    pub fn end_stroke(session: &mut BrushSession) -> Option<Option<DirtyRect>> {
        let mut guard = GPU_PAINT.lock().ok()?;
        let paint = guard.as_mut()?;
        if !paint.is_stroke_active() {
            return None;
        }
        match end(session, paint) {
            Ok(dirty) => Some(dirty),
            Err(error) => {
                // Replayed on CPU, the stroke is still open, so finish it here.
                fall_back_to_cpu(session, paint, &error);
                let dirty = session.engine.finish_stroke_on_stack(&mut session.stack);
                session.engine.end_stroke();
                Some(dirty.map(|r| DirtyRect { x: r.x as u32, y: r.y as u32, w: r.w as u32, h: r.h as u32 }))
            }
        }
    }

    /// Per display frame, from the main thread. Returns false when the GPU path failed and the presenter must go too.
    /// Lock order: session, then GPU paint, then the presenter (inside `with_presenter`).
    pub fn frame_tick() -> bool {
        let Ok(mut session_guard) = GLOBAL_SESSION.lock() else {
            return true;
        };
        let Ok(mut guard) = GPU_PAINT.lock() else {
            return true;
        };
        let (Some(session), Some(paint)) = (session_guard.as_mut(), guard.as_mut()) else {
            return true;
        };
        match gpu_canvas::with_presenter(|presenter| frame(session, paint, presenter)) {
            Some(Err(error)) => {
                fall_back_to_cpu(session, paint, &error);
                false
            }
            _ => true,
        }
    }

    /// True while the GPU owns the canvas pixels: a stroke is painting or a readback has not been applied. The CPU
    /// display is stale then, so it must not be uploaded, and the frame loop keeps ticking until the readback lands.
    pub fn gpu_owns_pixels() -> bool {
        GPU_PAINT.lock().ok().and_then(|guard| guard.as_ref().map(GpuPaint::cpu_layer_is_stale)).unwrap_or(false)
    }

    /// Applies any pending readback before a flow that reads or changes the CPU layer (clear, export, record).
    pub fn settle_session(session: &mut BrushSession) {
        if let Ok(mut guard) = GPU_PAINT.lock() {
            if let Some(paint) = guard.as_mut() {
                settle_or_fall_back(session, paint);
            }
        }
    }

    fn settle_or_fall_back(session: &mut BrushSession, paint: &mut GpuPaint) {
        if let Err(error) = settle(session, paint) {
            fall_back_to_cpu(session, paint, &error);
        }
    }

    /// The presenter is going away (a native fallback). Any stroke in progress is replayed on CPU first.
    pub fn abandon() {
        let Ok(mut session_guard) = GLOBAL_SESSION.lock() else {
            return;
        };
        if let (Some(session), Ok(mut guard)) = (session_guard.as_mut(), GPU_PAINT.lock()) {
            if let Some(paint) = guard.as_mut() {
                fall_back_to_cpu(session, paint, "GPU canvas is going away");
            }
            *guard = None;
        }
    }

    /// A new canvas replaces the old one. An unfinished stroke or readback belongs to the old canvas, so the renderer
    /// is dropped and the next GPU stroke builds one at the new size.
    pub fn reset_for_new_canvas() {
        if let Ok(mut guard) = GPU_PAINT.lock() {
            *guard = None;
        }
    }

    /// Builds the GPU brush renderer for the session's canvas size now, so its pipelines are compiled when the canvas is
    /// set or replaced, not inside the first stroke's handler. Replaces a renderer of another size. Skipped while a
    /// stroke or readback is in flight, since that renderer still holds the stroke. Lock order: session, then GPU paint.
    pub fn warm_up() {
        if !gpu_canvas::requested() {
            return;
        }
        let Ok(session_guard) = GLOBAL_SESSION.lock() else {
            return;
        };
        let Some(session) = session_guard.as_ref() else {
            return;
        };
        let Ok(mut guard) = GPU_PAINT.lock() else {
            return;
        };
        if guard.as_ref().is_some_and(GpuPaint::cpu_layer_is_stale) {
            return;
        }
        let Some((device, queue)) = gpu_canvas::shared_device() else {
            return;
        };
        let started = std::time::Instant::now();
        *guard = Some(GpuPaint::new(GpuBrushRenderer::new(device, queue, session.stack.width, session.stack.height)));
        eprintln!("[GPU stroke] renderer ready for {}x{} in {:.1} ms", session.stack.width, session.stack.height, started.elapsed().as_secs_f64() * 1000.0);
    }
}

#[cfg(target_os = "macos")]
pub use glue::*;

#[cfg(test)]
mod tests {
    use super::*;
    use sketch_core::brush::kpp::KppDocument;
    use sketch_core::brush::preset_load::{load_brush, BrushAssets};
    use sketch_core::{CompositeStack, Layer, PatternRegistry, PixelBrushEngine, TipRegistry};
    use sketch_gpu::CanvasPresenter;

    const SIDE: u32 = 600;
    const SEED: u64 = 7;
    /// Parity bound from the plan, per channel.
    const MAX_DIFF: u8 = 4;
    const SK2_06: &[u8] = include_bytes!("../../engine/core/fixtures/krita/sketch_v2_sketch_grainy.kpp");
    const GRAIN: &[u8] = include_bytes!("../../engine/gpu/tests/fixtures/Graphite_RealGrain_01.png");

    /// The SK2-06 grain preset at `diameter` px. Same loader the app uses for a library preset.
    fn sk2_06(diameter: f32) -> BrushConfig {
        let settings = KppDocument::parse(SK2_06).expect("kpp").settings().expect("settings");
        let assets = BrushAssets { tip: None, pattern: Some(("Graphite_RealGrain_01.png".to_string(), GRAIN.to_vec())) };
        let mut config = load_brush(&settings, &BrushConfig::native_app_default(), &assets).config;
        config.diameter = diameter;
        config
    }

    fn session_with(config: BrushConfig) -> BrushSession {
        BrushSession {
            stack: CompositeStack::with_background(SIDE, SIDE, [255, 255, 255, 255], true),
            engine: PixelBrushEngine::new(config),
            tip_registry: TipRegistry::new(),
            pattern_registry: PatternRegistry::new(),
            stroke_start_timestamp: 0.0,
            paint_blocked: false,
            loaded_preset_id: None,
        }
    }

    /// A curved stroke across the middle of the canvas, pressure rising along it.
    fn stroke(offset_y: f32) -> Vec<StrokeEvent> {
        (0..40)
            .map(|step| {
                let t = step as f32 / 39.0;
                let x = SIDE as f32 * (0.2 + 0.6 * t);
                let y = SIDE as f32 * 0.5 + offset_y + 90.0 * (t * std::f32::consts::TAU).sin();
                StrokeEvent::new(x, y, 0.4 + 0.6 * t, t * 0.2)
            })
            .collect()
    }

    /// The CPU app path: the same calls `brush_commands` makes for one stroke.
    fn cpu_stroke(session: &mut BrushSession, events: &[StrokeEvent]) {
        session.engine.set_stroke_seed(SEED);
        for (index, event) in events.iter().enumerate() {
            if index == 0 {
                let _ = session.engine.begin_stroke_on_stack(*event, &mut session.stack);
            } else {
                let _ = session.engine.paint_to_stack(*event, &mut session.stack);
            }
        }
        let _ = session.engine.finish_stroke_on_stack(&mut session.stack);
        session.engine.end_stroke();
    }

    /// The GPU app path for one stroke, as `brush_commands` drives it through the glue, minus the native frame loop.
    fn gpu_stroke_run(session: &mut BrushSession, paint: &mut GpuPaint, events: &[StrokeEvent]) {
        begin(session, paint, events[0], SEED).expect("begin");
        for event in &events[1..] {
            super::paint(session, paint, *event).expect("paint");
        }
        end(session, paint).expect("end");
    }

    /// Presenter + renderer on one device. `None` (test skipped) when the machine has no GPU adapter.
    fn gpu_paint() -> Option<(GpuPaint, CanvasPresenter)> {
        let presenter = match CanvasPresenter::new_offscreen() {
            Ok(presenter) => presenter,
            Err(error) => {
                eprintln!("skipping GPU stroke test: {error}");
                return None;
            }
        };
        let (device, queue) = presenter.shared_device();
        Some((GpuPaint::new(GpuBrushRenderer::new(device, queue, SIDE, SIDE)), presenter))
    }

    fn max_diff(a: &[u8], b: &[u8]) -> u8 {
        a.iter().zip(b).map(|(x, y)| x.abs_diff(*y)).max().unwrap_or(0)
    }

    #[test]
    fn one_gpu_stroke_matches_the_cpu_display() {
        let Some((mut paint, mut presenter)) = gpu_paint() else { return };
        let events = stroke(0.0);
        let mut cpu = session_with(sk2_06(100.0));
        cpu_stroke(&mut cpu, &events);
        let mut gpu = session_with(sk2_06(100.0));
        gpu_stroke_run(&mut gpu, &mut paint, &events);
        frame(&mut gpu, &mut paint, &mut presenter).expect("frame");
        settle(&mut gpu, &mut paint).expect("settle");
        let diff = max_diff(gpu.stack.get_display_pixels(), cpu.stack.get_display_pixels());
        assert!(diff <= MAX_DIFF, "display differs by {diff}/255");
        assert!(!paint.cpu_layer_is_stale(), "nothing is left in flight after settle");
    }

    #[test]
    fn two_quick_strokes_match_two_cpu_strokes_without_waiting() {
        let Some((mut paint, _presenter)) = gpu_paint() else { return };
        let first = stroke(-120.0);
        let second = stroke(110.0);
        let mut cpu = session_with(sk2_06(100.0));
        cpu_stroke(&mut cpu, &first);
        cpu_stroke(&mut cpu, &second);
        let mut gpu = session_with(sk2_06(100.0));
        gpu_stroke_run(&mut gpu, &mut paint, &first);
        // No settle and no frame between the strokes: the second must start while the first readback is in flight.
        gpu_stroke_run(&mut gpu, &mut paint, &second);
        settle(&mut gpu, &mut paint).expect("settle");
        let diff = max_diff(gpu.stack.get_display_pixels(), cpu.stack.get_display_pixels());
        assert!(diff <= MAX_DIFF, "two-stroke display differs by {diff}/255");
    }

    #[test]
    fn clear_between_strokes_leaves_only_the_second_stroke() {
        let Some((mut paint, _presenter)) = gpu_paint() else { return };
        let first = stroke(-120.0);
        let second = stroke(110.0);
        let mut cpu = session_with(sk2_06(100.0));
        cpu_stroke(&mut cpu, &first);
        cpu.stack.clear_active_layer_if_editable();
        cpu_stroke(&mut cpu, &second);
        let mut gpu = session_with(sk2_06(100.0));
        gpu_stroke_run(&mut gpu, &mut paint, &first);
        // The clear flow: end any stroke, settle the readback, then clear the CPU layer.
        settle(&mut gpu, &mut paint).expect("settle before clear");
        gpu.stack.clear_active_layer_if_editable();
        gpu_stroke_run(&mut gpu, &mut paint, &second);
        settle(&mut gpu, &mut paint).expect("settle");
        let diff = max_diff(gpu.stack.get_display_pixels(), cpu.stack.get_display_pixels());
        assert!(diff <= MAX_DIFF, "display after clear differs by {diff}/255");
    }

    #[test]
    fn cpu_stroke_between_gpu_strokes_is_uploaded_before_the_next_gpu_stroke() {
        let Some((mut paint, mut presenter)) = gpu_paint() else { return };
        let (first, middle, last) = (stroke(-120.0), stroke(0.0), stroke(110.0));
        let mut cpu = session_with(sk2_06(100.0));
        for events in [&first, &middle, &last] {
            cpu_stroke(&mut cpu, events);
        }
        let mut gpu = session_with(sk2_06(100.0));
        gpu_stroke_run(&mut gpu, &mut paint, &first);
        // A CPU stroke starts only from a finished layer, as `begin_stroke` does before it paints on CPU.
        settle(&mut gpu, &mut paint).expect("settle before the CPU stroke");
        cpu_stroke(&mut gpu, &middle);
        // The next GPU stroke must see the CPU stroke's pixels, so its dirty tiles go to the GPU first.
        gpu_stroke_run(&mut gpu, &mut paint, &last);
        frame(&mut gpu, &mut paint, &mut presenter).expect("frame");
        settle(&mut gpu, &mut paint).expect("settle");
        let diff = max_diff(gpu.stack.get_display_pixels(), cpu.stack.get_display_pixels());
        assert!(diff <= MAX_DIFF, "display after a CPU stroke differs by {diff}/255");
        assert!(active_dirty_rects(&mut gpu).is_empty(), "every dirty tile was synced or landed by the readback");
    }

    /// Takes the dirty rects of the active layer, which clears them.
    fn active_dirty_rects(session: &mut BrushSession) -> Vec<[u32; 4]> {
        let active_id = session.stack.active_layer_id.clone();
        session.stack.layers.iter_mut().find(|layer| layer.id == active_id).expect("active layer").buffer.take_dirty_rects()
    }

    #[test]
    fn a_failure_mid_stroke_replays_every_event_on_cpu() {
        let Some((mut paint, _presenter)) = gpu_paint() else { return };
        let events = stroke(0.0);
        let mut cpu = session_with(sk2_06(100.0));
        cpu_stroke(&mut cpu, &events);
        let mut gpu = session_with(sk2_06(100.0));
        begin(&mut gpu, &mut paint, events[0], SEED).expect("begin");
        for event in &events[1..20] {
            super::paint(&mut gpu, &mut paint, *event).expect("paint");
        }
        fall_back_to_cpu(&mut gpu, &mut paint, "test: simulated device loss");
        assert!(!paint.is_stroke_active());
        // The rest of the stroke continues on CPU, then ends there, as the native side does.
        for event in &events[20..] {
            let _ = gpu.engine.paint_to_stack(*event, &mut gpu.stack);
        }
        let _ = gpu.engine.finish_stroke_on_stack(&mut gpu.stack);
        gpu.engine.end_stroke();
        assert_eq!(gpu.stack.get_display_pixels(), cpu.stack.get_display_pixels(), "every event reached the CPU layer");
    }

    #[test]
    fn refuses_what_the_gpu_does_not_paint() {
        let mut session = session_with(sk2_06(100.0));
        assert_eq!(refusal(&session), None, "one visible raster layer with the SK2-06 wash is painted on GPU");
        session.stack.layers.push(Layer::new("second".into(), "Second".into(), SIDE, SIDE));
        assert!(refusal(&session).unwrap().contains("visible layer"), "a second visible layer");
        session.stack.layers.pop();
        session.engine.config.is_erase = true;
        assert!(refusal(&session).is_some(), "erase is not ported");
        session.engine.config.is_erase = false;
        session.stack.background_visible = false;
        assert!(refusal(&session).unwrap().contains("background"), "no white paper");
    }

    #[test]
    fn union_of_rects_is_the_bounding_box() {
        let a = Some(DirtyRect { x: 10, y: 10, w: 5, h: 5 });
        let b = Some(DirtyRect { x: 20, y: 0, w: 2, h: 3 });
        assert_eq!(union_rect(a, b), Some(DirtyRect { x: 10, y: 0, w: 12, h: 15 }));
        assert_eq!(union_rect(None, a), a);
        assert_eq!(union_rect(None, None), None);
    }

    /// Main-thread cost of stroke start (`begin`) and stroke end (`end`) on a 2048 px canvas that already holds strokes.
    /// Timing only, so it is ignored by default. Run: `cargo test --release --manifest-path rust/app/Cargo.toml --lib
    /// bench_stroke_start_end -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn bench_stroke_start_end_main_thread_ms() {
        use std::time::Instant;
        const BIG: u32 = 2048;
        let Ok(presenter) = CanvasPresenter::new_offscreen() else { return };
        let (device, queue) = presenter.shared_device();
        let mut paint = GpuPaint::new(GpuBrushRenderer::new(device, queue, BIG, BIG));
        let mut session = session_with(sk2_06(100.0));
        session.stack = CompositeStack::with_background(BIG, BIG, [255, 255, 255, 255], true);
        for (run, offset) in [-300.0f32, -150.0, 0.0, 150.0, 300.0].into_iter().enumerate() {
            let events = stroke(offset);
            let started = Instant::now();
            begin(&mut session, &mut paint, events[0], SEED).expect("begin");
            let start_ms = started.elapsed().as_secs_f64() * 1e3;
            for event in &events[1..] {
                super::paint(&mut session, &mut paint, *event).expect("paint");
            }
            let ended = Instant::now();
            end(&mut session, &mut paint).expect("end");
            let end_ms = ended.elapsed().as_secs_f64() * 1e3;
            // Stands in for the frames between two strokes, so the readback has landed before the next start.
            settle(&mut session, &mut paint).expect("settle");
            eprintln!("[bench] stroke {run}: start {start_ms:.3} ms, end {end_ms:.3} ms");
        }
    }
}
