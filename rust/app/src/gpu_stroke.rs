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
use sketch_core::brush::PaintingMode;
use sketch_core::brush::tip::BrushTipType;
use sketch_core::{BrushConfig, ColorBlendMode, CompositeStack, EditTarget, LayerKind, StrokeEvent};
use sketch_gpu::{
    check_supported, check_tip_fits, gpu_dab_from_record, stroke_texture_offset, texture_mask_lut, CanvasPresenter, DirtyRect, GpuBrushRenderer,
    GpuDab, PendingReadback, StackCompositor, StackLayer, StackMask, StrokeSettings, StrokeTexture, TileRect, stack_mask_texture, stack_texture, stack_texture_from_rgba,
};

use crate::brush_commands::BrushSession;

static GPU_PAINT: Mutex<Option<GpuPaint>> = Mutex::new(None);

/// Renderer plus the bookkeeping that outlives one stroke. `disabled` is set after a failure; the session then stays on CPU.
pub struct GpuPaint {
    renderer: GpuBrushRenderer,
    /// Canvas size the renderer was built for. A different document size means a different renderer.
    size: (u32, u32),
    /// Layer whose pixels the GPU layer holds. Only the CPU rects written since its last sync are sent before a stroke.
    synced_layer: Option<String>,
    stroke: Option<ActiveStroke>,
    /// Readbacks in flight, oldest first. Each one is a full copy of the layer at its stroke's end, so applying them in
    /// order gives the final layer. Two quick strokes queue two readbacks; the second never replaces the first.
    readbacks: VecDeque<PendingStrokeReadback>,
    /// Canvas rect whose display changed on the GPU and is not yet copied to the presenter.
    frame_dirty: Option<DirtyRect>,
    disabled: bool,
    /// Composites the layers around the active one. Reuses its targets between frames.
    compositor: StackCompositor,
    /// The layers the display composites around the active layer. Built lazily for a stroke, dropped when idle.
    stack_cache: Option<StackCache>,
}

/// Layers the display composites around the active layer, built from the CPU layers for one stroke.
/// `below` is the paper with the visible layers under the active one, composited bottom to top (masks applied). `above`
/// has one entry per visible layer over the active one (`None` for the rest). Views keep their textures alive.
pub struct StackCache {
    /// Composite of every run below `run_start`, over the paper.
    below: wgpu::TextureView,
    /// Index of the layer that starts the active layer's clip run. Layers from here up are read from `cached`.
    run_start: usize,
    /// One entry per layer index: the pixels and enabled mask of each visible layer from `run_start` up, except the active one.
    cached: Vec<Option<CachedLayer>>,
    /// The active layer's enabled mask, if any. Its pixels are the renderer's layer, not cached here.
    active_mask: Option<wgpu::TextureView>,
    active: usize,
}

/// A layer in the active layer's clip run or above it, as the display reads it: its pixels and its enabled mask.
pub struct CachedLayer {
    pixels: wgpu::TextureView,
    mask: Option<wgpu::TextureView>,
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
    pub fn new(renderer: GpuBrushRenderer, width: u32, height: u32) -> Self {
        let compositor = StackCompositor::new(renderer.device(), renderer.queue());
        Self { renderer, size: (width, height), synced_layer: None, stroke: None, readbacks: VecDeque::new(), frame_dirty: None, disabled: false, compositor, stack_cache: None }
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
    check_supported(&session.engine.config).err()
}

/// Buildup always runs on CPU. Measured headless (`buildup_bench`, release, full-canvas fast strokes): the GPU spends
/// about 0.16 ms per dab on its per-dab copy and pass, and buildup dabs overlap their neighbours, so they cannot share
/// a pass. CPU was faster at every point measured: diameter 3 to 500 px, spacing 0.15 to 1.0 (GPU/CPU 1.9x to 210x).
/// The GPU buildup path stays in the renderer for its parity tests and benches.
pub fn buildup_refusal(config: &BrushConfig) -> Option<String> {
    (config.painting_mode == PaintingMode::Buildup).then(|| "buildup is faster on CPU (GPU per-dab cost)".into())
}

/// Why a `width` x `height` canvas cannot be GPU textures on a device whose texture limit is `max_dimension`, or `None`.
/// A texture over the limit is a wgpu validation error, which panics, so this is checked before any renderer is built.
pub fn canvas_fits(max_dimension: u32, width: u32, height: u32) -> Result<(), String> {
    if width == 0 || height == 0 {
        return Err(format!("empty {width}x{height} canvas"));
    }
    if width > max_dimension || height > max_dimension {
        return Err(format!("{width}x{height} canvas is over the GPU texture limit of {max_dimension}"));
    }
    Ok(())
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

/// The stabiliser's release tail as GPU dabs: what lifting the pen now would stamp. Empty when the active layer would
/// refuse a stroke (locked or hidden), the same check `preview_release_tail` makes.
fn release_tail_gpu_dabs(session: &BrushSession, config: &BrushConfig) -> Vec<GpuDab> {
    let accepts_stroke = session.stack.active_layer().is_some_and(|layer| !layer.locked && layer.visible);
    if !accepts_stroke {
        return Vec::new();
    }
    session.engine.release_tail_dabs().iter().filter_map(|record| gpu_dab_from_record(record, config)).collect()
}

/// Replaces the renderer's pending tail with the tail for the engine's current state. Latest wins, so the tail shown
/// on the next frame is always the one for the newest event. Returns the canvas rect the new tail covers.
/// The tail is never queued as stroke dabs, so it never reaches the stroke's dirty rect or its readback.
fn update_tail(session: &BrushSession, paint: &mut GpuPaint, config: &BrushConfig) -> Option<DirtyRect> {
    let dabs = release_tail_gpu_dabs(session, config);
    paint.renderer.queue_tail_dabs(&dabs);
    dab_bounds(&dabs, session.stack.width, session.stack.height)
}

/// The renderer's settings for one stroke: opacity, colour, paper texture and the image tip (if any), all from `config`.
fn stroke_settings_for(config: &BrushConfig, seed: u64, alpha_locked: bool) -> StrokeSettings<'_> {
    let texture = config.texture.as_ref().map(|texture| StrokeTexture {
        pattern: texture.pattern.as_ref(),
        offset: stroke_texture_offset(texture, seed),
        scale: texture.scale,
        mode: texture.mode,
        soft: texture.use_soft_texturing,
        lut: texture_mask_lut(texture),
    });
    let image_tip = match &config.tip_type {
        BrushTipType::Predefined { tip_data, .. } => Some(tip_data.as_ref()),
        BrushTipType::Auto { .. } => None,
    };
    StrokeSettings { opacity: config.opacity, color: config.color, painting: config.painting_mode, erase: sketch_gpu::erases(config), alpha_locked, blend_mode: config.blend_mode, texture, image_tip }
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
    let alpha_locked = session.stack.active_layer().is_some_and(|layer| layer.alpha_locked);
    paint.renderer.begin_stroke(&stroke_settings_for(&config, seed, alpha_locked))?;
    session.engine.set_stroke_seed(seed);
    session.engine.set_geometry_only(true);
    session.engine.enable_dab_log();
    let _ = session.engine.begin_stroke_on_stack(event, &mut session.stack);
    let dirty = queue_logged_dabs(session, paint, &config);
    let tail = update_tail(session, paint, &config);
    // The display will be rebuilt from the GPU layer, so the whole canvas must reach the presenter on the next frame.
    // The layers around it are rebuilt from the CPU layers, so a cache from an earlier stroke is dropped here.
    paint.stack_cache = None;
    paint.frame_dirty = Some(DirtyRect { x: 0, y: 0, w: session.stack.width, h: session.stack.height });
    paint.stroke = Some(ActiveStroke { config, events: vec![event], dirty });
    Ok(union_rect(dirty, tail))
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
    let tail = update_tail(session, paint, &config);
    let stroke = paint.stroke.as_mut().expect("checked above");
    stroke.events.push(event);
    stroke.dirty = union_rect(stroke.dirty, dirty);
    Ok(union_rect(dirty, tail))
}

/// Ends the GPU stroke: queues the final dabs, flushes, and starts the readback. The readback is applied on a later
/// frame by `frame`, or by `settle`. Returns the canvas rect the stroke touched.
pub fn end(session: &mut BrushSession, paint: &mut GpuPaint) -> Result<Option<DirtyRect>, String> {
    let Some(stroke) = paint.stroke.take() else {
        return Ok(None);
    };
    let _ = session.engine.finish_stroke_on_stack(&mut session.stack);
    // The lift ends the shown tail. An empty tail makes this flush recomposite its rect from the real coverage.
    paint.renderer.queue_tail_dabs(&[]);
    let tail = queue_logged_dabs(session, paint, &stroke.config);
    session.engine.set_geometry_only(false);
    session.engine.disable_dab_log();
    session.engine.end_stroke();
    // Every queued dab must reach the layer before the readback, so this drains a buildup stroke held back by the cap.
    let flushed = paint.renderer.drain();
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
    paint.stack_cache = None;
    let flushed = paint.renderer.drain();
    paint.frame_dirty = union_rect(paint.frame_dirty, flushed);
    let device = paint.renderer.device().clone();
    while let Some(readback) = paint.readbacks.front_mut() {
        let result = loop {
            let _ = device.poll(wgpu::PollType::wait_indefinitely());
            if let Some(result) = readback.pending.try_take(&device) {
                break result;
            }
        };
        // Popped before the result is read, so a failed readback is dropped, not retried forever (a retry would fail
        // the same way and leave the CPU layer marked stale for good).
        let readback = paint.readbacks.pop_front().expect("front was just seen");
        apply_readback(session, readback, &result?)?;
    }
    Ok(())
}

/// True when the renderer's own display is exact: one visible layer, the active one, Normal at full opacity, unclipped and
/// unmasked, over white paper.
fn renderer_shows_stack(stack: &CompositeStack) -> bool {
    let mut visible = stack.layers.iter().filter(|layer| layer.visible);
    let only = visible.next();
    let single = only.is_some_and(|layer| {
        layer.id == stack.active_layer_id && layer.opacity == 1.0 && layer.blend_mode == ColorBlendMode::Normal && !layer.is_clipped && layer.mask.as_ref().is_none_or(|mask| !mask.enabled)
    }) && visible.next().is_none();
    single && stack.background_visible && stack.background_color == [255, 255, 255, 255]
}

/// One layer as the stack compositor reads it. `mask` is the layer's enabled mask view from `layer_mask_view`.
fn stack_layer_for<'a>(layer: &sketch_core::Layer, pixels: &'a wgpu::TextureView, mask: Option<&'a wgpu::TextureView>) -> StackLayer<'a> {
    let inverted = layer.mask.as_ref().is_some_and(|mask| mask.inverted);
    StackLayer {
        pixels,
        opacity: layer.opacity,
        blend_mode: layer.blend_mode,
        visible: layer.visible,
        clipped: layer.is_clipped,
        mask: mask.map(|view| StackMask { view, inverted }),
    }
}

/// The layer's enabled mask as an R8 texture view, from the red byte of each mask pixel (as the CPU reads it). `None`
/// when the layer has no enabled mask.
fn layer_mask_view(device: &wgpu::Device, queue: &wgpu::Queue, layer: &sketch_core::Layer, width: u32, height: u32) -> Result<Option<wgpu::TextureView>, String> {
    let Some(mask) = layer.mask.as_ref().filter(|mask| mask.enabled) else {
        return Ok(None);
    };
    let red: Vec<u8> = (0..height as usize).flat_map(|row| (0..width as usize).map(move |column| (row, column))).map(|(row, column)| mask.buffer.buffer[row * mask.buffer.stride + column * 4]).collect();
    let texture = stack_mask_texture(device, queue, width, height, &red)?;
    Ok(Some(texture.create_view(&Default::default())))
}

/// Index of the layer that starts the active layer's clip run: the nearest layer at or below `active` that is not clipped,
/// or 0 when the clip chain reaches the bottom. A clipped layer takes its clip base from this layer, so the run must be
/// composited on top of the composite below it, not merged into it.
fn clip_run_start(layers: &[sketch_core::Layer], active: usize) -> usize {
    let mut start = active;
    while start > 0 && layers[start].is_clipped {
        start -= 1;
    }
    start
}

/// Composites one run of below layers over `running` into `next`. `prepend` puts `running` in as the run's base, which
/// is right for every run after the first. The first run starts from the paper, so a clipped bottom layer has no base,
/// as on CPU. Invisible layers stay in the list: a hidden base layer still resets the clip base.
fn fold_run(paint: &GpuPaint, stack: &CompositeStack, running: &wgpu::Texture, next: &wgpu::Texture, run: &[sketch_core::Layer], prepend: bool) -> Result<(), String> {
    let (width, height) = (stack.width, stack.height);
    let device = paint.renderer.device();
    let queue = paint.renderer.queue();
    let full = TileRect { x: 0, y: 0, width, height };
    let mut uploads = Vec::with_capacity(run.len());
    let mut masks = Vec::with_capacity(run.len());
    for layer in run {
        uploads.push(layer_upload_view(device, queue, layer, width, height)?);
        masks.push(layer_mask_view(device, queue, layer, width, height)?);
    }
    let running_view = running.create_view(&Default::default());
    let mut inputs = Vec::with_capacity(run.len() + 1);
    if prepend {
        inputs.push(StackLayer { pixels: &running_view, opacity: 1.0, blend_mode: ColorBlendMode::Normal, visible: true, clipped: false, mask: None });
    }
    for ((layer, upload), mask) in run.iter().zip(&uploads).zip(&masks) {
        // An invisible layer is never read, so it points at `running` and costs no upload.
        let pixels = upload.as_ref().unwrap_or(&running_view);
        inputs.push(stack_layer_for(layer, pixels, mask.as_ref()));
    }
    paint.compositor.composite_rect(next, full, stack.background_color, stack.background_visible, &inputs).map_err(|error| error.to_string())
}

/// The layer's pixels as a texture view, or `None` when the layer is hidden.
fn layer_upload_view(device: &wgpu::Device, queue: &wgpu::Queue, layer: &sketch_core::Layer, width: u32, height: u32) -> Result<Option<wgpu::TextureView>, String> {
    if !layer.visible {
        return Ok(None);
    }
    let pixels = layer.buffer.copy_rgba_rect(0, 0, width, height).ok_or("layer has no pixels")?;
    let upload = stack_texture_from_rgba(device, queue, width, height, &pixels)?;
    Ok(Some(upload.create_view(&Default::default())))
}

/// Builds the layers around the active one from the CPU layers. Each visible layer below is uploaded on its own into one
/// scratch texture and folded into a running composite, so memory does not grow with the layer count. Layers above keep
/// one view each. The active layer is not read here: the renderer holds its pixels.
fn build_stack_cache(session: &BrushSession, paint: &GpuPaint) -> Result<StackCache, String> {
    let stack = &session.stack;
    let (width, height) = (stack.width, stack.height);
    let device = paint.renderer.device();
    let queue = paint.renderer.queue();
    let compositor = &paint.compositor;
    let active = stack.layers.iter().position(|layer| layer.id == stack.active_layer_id).ok_or("no active layer")?;
    let run_start = clip_run_start(&stack.layers, active);
    let full = TileRect { x: 0, y: 0, width, height };
    let (paper, paper_visible) = (stack.background_color, stack.background_visible);
    let mut running = stack_texture(device, width, height, "stack below a");
    let mut next = stack_texture(device, width, height, "stack below b");
    compositor.composite_rect(&running, full, paper, paper_visible, &[]).map_err(|error| error.to_string())?;
    let mut start = 0;
    while start < run_start {
        // A run is one base layer and the clipped layers above it: their clip base is the run's base, so one call
        // composites the whole run and the base is never lost across the fold.
        let mut end = start + 1;
        while end < run_start && stack.layers[end].is_clipped {
            end += 1;
        }
        fold_run(paint, stack, &running, &next, &stack.layers[start..end], start > 0)?;
        std::mem::swap(&mut running, &mut next);
        start = end;
    }
    let below = running.create_view(&Default::default());
    let mut cached = Vec::with_capacity(stack.layers.len());
    for (index, layer) in stack.layers.iter().enumerate() {
        if index < run_start || index == active || !layer.visible {
            cached.push(None);
            continue;
        }
        let pixels = layer.buffer.copy_rgba_rect(0, 0, width, height).ok_or("layer has no pixels")?;
        let upload = stack_texture_from_rgba(device, queue, width, height, &pixels)?;
        let mask = layer_mask_view(device, queue, layer, width, height)?;
        cached.push(Some(CachedLayer { pixels: upload.create_view(&Default::default()), mask }));
    }
    let active_mask = layer_mask_view(device, queue, &stack.layers[active], width, height)?;
    Ok(StackCache { below, run_start, cached, active_mask, active })
}

/// Composites `rect` of the display: the cached layers around `active_pixels` (the renderer's layer, or its tail layer),
/// over the paper.
fn compose_display_rect(paint: &GpuPaint, stack: &CompositeStack, active_pixels: &wgpu::Texture, rect: DirtyRect) -> Result<(), String> {
    let Some(cache) = paint.stack_cache.as_ref() else {
        return Ok(());
    };
    let active_view = active_pixels.create_view(&Default::default());
    let mut layers = Vec::with_capacity(stack.layers.len() + 1);
    layers.push(StackLayer { pixels: &cache.below, opacity: 1.0, blend_mode: ColorBlendMode::Normal, visible: true, clipped: false, mask: None });
    // Hidden layers stay in the list: a hidden base still resets the clip base, as on CPU. They are never read.
    for (index, layer) in stack.layers.iter().enumerate().skip(cache.run_start) {
        if index == cache.active {
            layers.push(stack_layer_for(layer, &active_view, cache.active_mask.as_ref()));
            continue;
        }
        let cached = cache.cached[index].as_ref();
        let pixels = cached.map_or(&cache.below, |layer_pixels| &layer_pixels.pixels);
        layers.push(stack_layer_for(layer, pixels, cached.and_then(|layer_pixels| layer_pixels.mask.as_ref())));
    }
    let target = TileRect { x: rect.x as i32, y: rect.y as i32, width: rect.w, height: rect.h };
    let (paper, paper_visible) = (stack.background_color, stack.background_visible);
    paint.compositor.composite_rect(paint.renderer.display_texture(), target, paper, paper_visible, &layers).map_err(|error| error.to_string())
}

/// A layer edit with no stroke (add, delete, reorder, active switch, visibility, opacity, blend, clip, mask) changed
/// what the display shows. Lands pending readbacks, then brings the GPU's active layer up to date and drops the stack
/// cache, so the next frame rebuilds the display from the CPU layers. Not called during a stroke: the stroke's own frames
/// rebuild it.
pub fn layers_changed(session: &mut BrushSession, paint: &mut GpuPaint) {
    if !paint.is_stroke_active() {
        if let Err(error) = settle(session, paint).and_then(|()| upload_active_layer(session, paint)) {
            fall_back_to_cpu(session, paint, &error);
        }
    }
    paint.stack_cache = None;
    paint.frame_dirty = Some(DirtyRect { x: 0, y: 0, w: session.stack.width, h: session.stack.height });
}

/// Brings the GPU's copy of the active layer up to date. When the GPU already holds this layer, only the rects the CPU
/// wrote since (an opacity drag writes none) are sent. A different layer (after an active switch) gets the whole layer.
/// Callers settle first, so the CPU layer is the truth.
fn upload_active_layer(session: &mut BrushSession, paint: &mut GpuPaint) -> Result<(), String> {
    let layer_id = session.stack.active_layer_id.clone();
    if paint.synced_layer.as_deref() == Some(layer_id.as_str()) {
        return upload_dirty_rects(session, paint, &layer_id);
    }
    upload_whole_layer(session, paint, &layer_id)
}

/// One display frame's work, without the presenter copy: submits the renderer's flush, applies finished readbacks, and
/// composites the changed rect over the layers when the renderer's display is not exact. Returns the rect the presenter
/// must copy. Never waits for the GPU.
pub fn refresh_display(session: &mut BrushSession, paint: &mut GpuPaint) -> Result<Option<DirtyRect>, String> {
    let flushed = paint.renderer.flush_frame();
    paint.frame_dirty = union_rect(paint.frame_dirty, flushed);
    poll_readback(session, paint)?;
    let rect = paint.frame_dirty.take();
    if let Some(rect) = rect {
        if renderer_shows_stack(&session.stack) {
            paint.stack_cache = None;
        } else {
            if paint.stack_cache.is_none() {
                paint.stack_cache = Some(build_stack_cache(session, paint)?);
            }
            compose_display_rect(paint, &session.stack, paint.renderer.layer_texture(), rect)?;
            if let Some(tail) = paint.renderer.tail_shown_rect() {
                compose_display_rect(paint, &session.stack, paint.renderer.tail_layer_texture(), tail)?;
            }
        }
    }
    // Idle: nothing is in flight, so the cache goes. The next stroke rebuilds it from the CPU layers.
    if !paint.is_stroke_active() && paint.readbacks.is_empty() {
        paint.stack_cache = None;
    }
    Ok(rect)
}

/// One display frame: refreshes the display (see `refresh_display`) and copies the changed rect into the presenter.
/// Never waits for the GPU.
pub fn frame(session: &mut BrushSession, paint: &mut GpuPaint, presenter: &mut CanvasPresenter) -> Result<(), String> {
    let Some(rect) = refresh_display(session, paint)? else {
        return Ok(());
    };
    presenter.ensure_canvas_size(session.stack.width, session.stack.height);
    presenter.copy_rect_from(paint.renderer.display_texture(), [rect.x, rect.y, rect.w, rect.h])?;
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
    // The CPU layer changes here (a replayed stroke, or a lost readback), so thumbnails must refetch it.
    crate::layer_thumbnails::note_layers_changed();
    paint.frame_dirty = None;
    paint.stack_cache = None;
    paint.renderer.queue_tail_dabs(&[]);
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
        if let Some(reason) = buildup_refusal(&session.engine.config) {
            return Some(reason);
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
        // A renderer of another size belongs to a document that is gone. Its readbacks must not land on this one.
        if guard.as_ref().is_some_and(|paint| paint.size != (session.stack.width, session.stack.height)) {
            *guard = None;
        }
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
        // A canvas over the texture limit runs on CPU, as an image tip over it does. The GPU stays on for later strokes.
        let max_dimension = device.limits().max_texture_dimension_2d;
        if let Err(reason) = canvas_fits(max_dimension, session.stack.width, session.stack.height) {
            if let Some(paint) = guard.as_mut() {
                settle_or_fall_back(session, paint);
            }
            log_engine("CPU", &reason);
            return None;
        }
        // An image tip larger than the device's texture limit runs on CPU. The GPU stays on for later strokes.
        if let Err(reason) = check_tip_fits(&session.engine.config, max_dimension) {
            if let Some(paint) = guard.as_mut() {
                settle_or_fall_back(session, paint);
            }
            log_engine("CPU", &reason);
            return None;
        }
        let (width, height) = (session.stack.width, session.stack.height);
        let paint = guard.get_or_insert_with(|| GpuPaint::new(GpuBrushRenderer::new(device, queue, width, height), width, height));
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

    /// True while a GPU stroke is painting. Undo and redo wait for it to end.
    pub fn gpu_stroke_active() -> bool {
        GPU_PAINT.lock().ok().and_then(|guard| guard.as_ref().map(GpuPaint::is_stroke_active)).unwrap_or(false)
    }

    /// True while the GPU owns the canvas pixels: a stroke is painting or a readback has not been applied. The CPU
    /// display is stale then, so it must not be uploaded, and the frame loop keeps ticking until the readback lands.
    pub fn gpu_owns_pixels() -> bool {
        GPU_PAINT.lock().ok().and_then(|guard| guard.as_ref().map(GpuPaint::cpu_layer_is_stale)).unwrap_or(false)
    }

    /// Layer edits between strokes, from the app's layer commands. No-op when the GPU path is not running.
    pub fn layers_changed_session(session: &mut BrushSession) {
        if let Ok(mut guard) = GPU_PAINT.lock() {
            if let Some(paint) = guard.as_mut() {
                layers_changed(session, paint);
            }
        }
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
        let (width, height) = (session.stack.width, session.stack.height);
        // Another size is a document that is gone: its renderer goes even mid-stroke, since its readbacks must not land
        // on this document. The same size with work in flight is left alone.
        if guard.as_ref().is_some_and(|paint| paint.size != (width, height)) {
            *guard = None;
        } else if guard.as_ref().is_some_and(GpuPaint::cpu_layer_is_stale) {
            return;
        }
        let Some((device, queue)) = gpu_canvas::shared_device() else {
            return;
        };
        if let Err(reason) = canvas_fits(device.limits().max_texture_dimension_2d, width, height) {
            eprintln!("[GPU stroke] no renderer: {reason}");
            return;
        }
        let started = std::time::Instant::now();
        *guard = Some(GpuPaint::new(GpuBrushRenderer::new(device, queue, width, height), width, height));
        eprintln!("[GPU stroke] renderer ready for {width}x{height} in {:.1} ms", started.elapsed().as_secs_f64() * 1000.0);
    }
}

#[cfg(target_os = "macos")]
pub use glue::*;

#[cfg(test)]
mod tests {
    use super::*;
    use sketch_core::brush::kpp::KppDocument;
    use sketch_core::brush::preset_load::{decode_tip_file, load_brush, BrushAssets};
    use sketch_core::brush::tip::PredefinedTipData;
    use sketch_core::{CompositeStack, Layer, PatternRegistry, PixelBrushEngine, TipRegistry};
    use sketch_gpu::CanvasPresenter;
    use std::sync::Arc;

    const BOKEY_GBR: &[u8] = include_bytes!("../../../resources/brushes/bokey_circle.gbr");

    const SIDE: u32 = 600;
    const SEED: u64 = 7;
    /// Parity bound from the plan, per channel.
    const MAX_DIFF: u8 = 4;
    const SK2_06: &[u8] = include_bytes!("../../engine/core/fixtures/krita/sketch_v2_sketch_grainy.kpp");
    const SK2_04: &[u8] = include_bytes!("../../engine/core/fixtures/krita/sketch_v2_2b_shader.kpp");
    const GRAIN: &[u8] = include_bytes!("../../engine/gpu/tests/fixtures/Graphite_RealGrain_01.png");

    /// A preset at `diameter` px, with the grain pattern. Same loader the app uses for a library preset.
    fn preset(kpp: &[u8], diameter: f32) -> BrushConfig {
        let settings = KppDocument::parse(kpp).expect("kpp").settings().expect("settings");
        let assets = BrushAssets { tip: None, pattern: Some(("Graphite_RealGrain_01.png".to_string(), GRAIN.to_vec())) };
        let mut config = load_brush(&settings, &BrushConfig::native_app_default(), &assets).config;
        config.diameter = diameter;
        config
    }

    fn sk2_06(diameter: f32) -> BrushConfig {
        preset(SK2_06, diameter)
    }

    /// The same config with the Moving Average stabiliser on at its 460 ms window (SK2-04/SK2-06 in the app).
    fn with_moving_average(mut config: BrushConfig) -> BrushConfig {
        config.moving_average = sketch_core::stroke::MovingAverageConfig { enabled: true, window_ms: 460.0, ..Default::default() };
        config
    }

    fn session_with(config: BrushConfig) -> BrushSession {
        session_sized(config, SIDE)
    }

    fn session_sized(config: BrushConfig, side: u32) -> BrushSession {
        BrushSession {
            stack: CompositeStack::with_background(side, side, [255, 255, 255, 255], true),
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

    /// A slower curve, about 12 ms per point, so a 460 ms moving-average window holds many points and keeps a tail.
    fn slow_stroke(side: u32) -> Vec<StrokeEvent> {
        let side = side as f32;
        (0..90)
            .map(|step| {
                let t = step as f32 / 89.0;
                let x = side * (0.2 + 0.6 * t);
                let y = side * 0.5 + 60.0 * (t * std::f32::consts::TAU).sin();
                StrokeEvent::new(x, y, 0.5 + 0.5 * t, step as f32 * 0.012)
            })
            .collect()
    }

    /// Starts a CPU stroke and paints it up to the last event, without the lift (the tail stays pending).
    fn cpu_begin(session: &mut BrushSession, first: StrokeEvent) {
        session.engine.set_stroke_seed(SEED);
        let _ = session.engine.begin_stroke_on_stack(first, &mut session.stack);
    }

    /// The CPU display with the pending tail laid on top, the way the GPU display should show it: the committed
    /// display everywhere, and the CPU tail preview's pixels over the preview rect.
    fn expected_display_with_tail(cpu: &BrushSession, side: u32) -> Vec<u8> {
        let preview = cpu.engine.preview_release_tail(&cpu.stack).expect("the stabiliser holds a tail");
        let mut display = cpu.stack.get_display_pixels().to_vec();
        let row_bytes = preview.rect.w as usize * 4;
        for row in 0..preview.rect.h as usize {
            let start = ((preview.rect.y as usize + row) * side as usize + preview.rect.x as usize) * 4;
            display[start..start + row_bytes].copy_from_slice(&preview.pixels[row * row_bytes..(row + 1) * row_bytes]);
        }
        display
    }

    /// Flushes the renderer (what a display frame does) and reads the display texture back.
    fn gpu_display(paint: &mut GpuPaint) -> Vec<u8> {
        let _ = paint.renderer.flush_frame();
        paint.renderer.read_display()
    }

    /// The CPU layer's pixels, as the readback writes them.
    fn layer_pixels(session: &mut BrushSession) -> Vec<u8> {
        let (width, height) = (session.stack.width, session.stack.height);
        let active_id = session.stack.active_layer_id.clone();
        let layer = session.stack.layers.iter().find(|layer| layer.id == active_id).expect("active layer");
        layer.buffer.copy_rgba_rect(0, 0, width, height).expect("layer pixels")
    }

    #[test]
    fn mid_stroke_tail_on_the_display_matches_the_cpu_tail_preview() {
        for (kpp, label) in [(SK2_06, "SK2-06"), (SK2_04, "SK2-04")] {
            let Some((mut paint, _presenter)) = gpu_paint() else { return };
            let events = slow_stroke(SIDE);
            let config = with_moving_average(preset(kpp, 100.0));
            let mut cpu = session_with(config.clone());
            let mut gpu = session_with(config);
            cpu_begin(&mut cpu, events[0]);
            for event in &events[1..60] {
                let _ = cpu.engine.paint_to_stack(*event, &mut cpu.stack);
            }
            begin(&mut gpu, &mut paint, events[0], SEED).expect("begin");
            for event in &events[1..60] {
                super::paint(&mut gpu, &mut paint, *event).expect("paint");
            }
            let expected = expected_display_with_tail(&cpu, SIDE);
            let shown = gpu_display(&mut paint);
            let diff = max_diff(&shown, &expected);
            assert!(diff <= MAX_DIFF, "{label}: mid-stroke display with the tail differs by {diff}/255");
        }
    }

    #[test]
    fn tail_frames_then_end_leave_no_residue_and_match_a_pure_cpu_stroke() {
        let Some((mut paint, _presenter)) = gpu_paint() else { return };
        let events = slow_stroke(SIDE);
        let config = with_moving_average(sk2_06(100.0));
        let mut cpu = session_with(config.clone());
        cpu_stroke(&mut cpu, &events);
        let mut gpu = session_with(config);
        begin(&mut gpu, &mut paint, events[0], SEED).expect("begin");
        for (index, event) in events[1..].iter().enumerate() {
            super::paint(&mut gpu, &mut paint, *event).expect("paint");
            if index % 5 == 4 {
                // A display frame every five events: each one shows a tail, and the next one must remove it.
                let _ = paint.renderer.flush_frame();
            }
        }
        end(&mut gpu, &mut paint).expect("end");
        settle(&mut gpu, &mut paint).expect("settle");
        let layer_diff = max_diff(&layer_pixels(&mut gpu), &layer_pixels(&mut cpu));
        assert!(layer_diff <= MAX_DIFF, "the CPU layer differs from a pure CPU stroke by {layer_diff}/255");
        let display = gpu_display(&mut paint);
        assert!(max_diff(&display, cpu.stack.get_display_pixels()) <= MAX_DIFF, "the GPU display has no tail left after the lift");
    }

    #[test]
    fn a_tail_that_moves_and_shrinks_leaves_no_old_pixels() {
        let Some((mut paint, _presenter)) = gpu_paint() else { return };
        let events = slow_stroke(SIDE);
        let config = with_moving_average(preset(SK2_04, 100.0));
        let mut cpu = session_with(config.clone());
        let mut gpu = session_with(config);
        cpu_begin(&mut cpu, events[0]);
        begin(&mut gpu, &mut paint, events[0], SEED).expect("begin");
        let mut done = 1;
        let mut rects = Vec::new();
        for upto in [30, 45, 60, 75, 90] {
            for event in &events[done..upto] {
                let _ = cpu.engine.paint_to_stack(*event, &mut cpu.stack);
                super::paint(&mut gpu, &mut paint, *event).expect("paint");
            }
            done = upto;
            rects.push(cpu.engine.preview_release_tail(&cpu.stack).expect("tail").rect);
            let expected = expected_display_with_tail(&cpu, SIDE);
            let diff = max_diff(&gpu_display(&mut paint), &expected);
            assert!(diff <= MAX_DIFF, "after {upto} events the display differs by {diff}/255 (old tail left behind?)");
        }
        let moved = rects.windows(2).any(|pair| pair[0].x != pair[1].x || pair[0].y != pair[1].y || pair[0].w != pair[1].w || pair[0].h != pair[1].h);
        assert!(moved, "the tail rect changed between frames, so the test exercised a move or a shrink");
    }

    /// Pixels of `outer` outside `inner` must match between two displays. Used where the tail moved off its old rect.
    fn outside_matches(shown: &[u8], expected: &[u8], side: u32, inner: DirtyRect, outer: DirtyRect) -> u8 {
        let mut worst = 0;
        for y in outer.y..outer.y + outer.h {
            for x in outer.x..outer.x + outer.w {
                let inside_inner = x >= inner.x && x < inner.x + inner.w && y >= inner.y && y < inner.y + inner.h;
                if inside_inner {
                    continue;
                }
                let at = (y * side + x) as usize * 4;
                worst = worst.max(max_diff(&shown[at..at + 4], &expected[at..at + 4]));
            }
        }
        worst
    }

    #[test]
    fn a_tail_that_moves_or_vanishes_without_new_dabs_leaves_no_old_pixels() {
        // No events between the frames, so nothing real covers the old tail: only the tail update can clear it.
        let Some((mut paint, _presenter)) = gpu_paint() else { return };
        let events = slow_stroke(SIDE);
        let config = with_moving_average(sk2_06(100.0));
        let mut cpu = session_with(config.clone());
        let mut gpu = session_with(config.clone());
        cpu_begin(&mut cpu, events[0]);
        begin(&mut gpu, &mut paint, events[0], SEED).expect("begin");
        let mut early_engine = None;
        for (index, event) in events[1..60].iter().enumerate() {
            let _ = cpu.engine.paint_to_stack(*event, &mut cpu.stack);
            super::paint(&mut gpu, &mut paint, *event).expect("paint");
            if index + 1 == 30 {
                early_engine = Some(gpu.engine.clone());
            }
        }
        let committed = cpu.stack.get_display_pixels().to_vec();
        let late_tail = dab_bounds(&release_tail_gpu_dabs(&gpu, &config), SIDE, SIDE).expect("late tail");
        let _ = gpu_display(&mut paint);

        // The tail of the earlier state sits elsewhere. Showing it must clear the later tail's pixels off the display.
        let early_dabs: Vec<GpuDab> = early_engine.expect("snapshot").release_tail_dabs().iter().filter_map(|record| gpu_dab_from_record(record, &config)).collect();
        let early_tail = dab_bounds(&early_dabs, SIDE, SIDE).expect("early tail");
        assert!(early_tail != late_tail, "the tail moved between the two states");
        paint.renderer.queue_tail_dabs(&early_dabs);
        let shown = gpu_display(&mut paint);
        let worst = outside_matches(&shown, &committed, SIDE, early_tail, late_tail);
        assert!(worst <= MAX_DIFF, "the old tail's pixels are still on the display ({worst}/255)");

        // The pen lifts with nothing pending: the display must be the committed display again, everywhere.
        paint.renderer.queue_tail_dabs(&[]);
        let cleared = gpu_display(&mut paint);
        let diff = max_diff(&cleared, &committed);
        assert!(diff <= MAX_DIFF, "an empty tail leaves residue ({diff}/255)");
    }

    /// Release-mode timing of the tail on a 500 px canvas with Moving Average at 460 ms: the CPU cost of computing the
    /// tail dabs per event, and the flush cost with and without a tail. Timing only, so ignored by default. Run:
    /// `cargo test --release --manifest-path rust/app/Cargo.toml --lib bench_release_tail_cost -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn bench_release_tail_cost_ma460_500px() {
        use std::time::Instant;
        const SIDE_500: u32 = 500;
        let Ok(presenter) = CanvasPresenter::new_offscreen() else { return };
        let (device, queue) = presenter.shared_device();
        let config = with_moving_average(sk2_06(100.0));
        let events = slow_stroke(SIDE_500);

        let mut with_tail = session_sized(config.clone(), SIDE_500);
        let mut paint = GpuPaint::new(GpuBrushRenderer::new(device.clone(), queue.clone(), SIDE_500, SIDE_500), SIDE_500, SIDE_500);
        begin(&mut with_tail, &mut paint, events[0], SEED).expect("begin");
        let (mut tail_ms, mut flush_tail_ms) = (Vec::new(), Vec::new());
        for event in &events[1..] {
            super::paint(&mut with_tail, &mut paint, *event).expect("paint");
            let started = Instant::now();
            let _ = release_tail_gpu_dabs(&with_tail, &config);
            tail_ms.push(started.elapsed().as_secs_f64() * 1e3);
            let started = Instant::now();
            let _ = paint.renderer.flush_frame();
            flush_tail_ms.push(started.elapsed().as_secs_f64() * 1e3);
        }

        let mut without_tail = session_sized(config.clone(), SIDE_500);
        let mut plain = GpuPaint::new(GpuBrushRenderer::new(device, queue, SIDE_500, SIDE_500), SIDE_500, SIDE_500);
        begin(&mut without_tail, &mut plain, events[0], SEED).expect("begin");
        let mut flush_plain_ms = Vec::new();
        for event in &events[1..] {
            let _ = without_tail.engine.paint_to_stack(*event, &mut without_tail.stack);
            let _ = queue_logged_dabs(&mut without_tail, &mut plain, &config);
            let started = Instant::now();
            let _ = plain.renderer.flush_frame();
            flush_plain_ms.push(started.elapsed().as_secs_f64() * 1e3);
        }
        for (label, samples) in [("tail dabs (per event)", &tail_ms), ("flush with tail", &flush_tail_ms), ("flush without tail", &flush_plain_ms)] {
            eprintln!("[bench] {label}: mean {:.3} ms, max {:.3} ms over {} events", mean(samples), max(samples), samples.len());
        }
    }

    fn mean(samples: &[f64]) -> f64 {
        samples.iter().sum::<f64>() / samples.len().max(1) as f64
    }

    fn max(samples: &[f64]) -> f64 {
        samples.iter().copied().fold(0.0, f64::max)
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
        Some((GpuPaint::new(GpuBrushRenderer::new(device, queue, SIDE, SIDE), SIDE, SIDE), presenter))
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
    fn buildup_is_refused_on_the_gpu_and_wash_and_erase_wash_are_not() {
        let buildup = |config| in_mode(config, PaintingMode::Buildup, false);
        assert!(buildup_refusal(&buildup(sk2_06(100.0))).is_some_and(|reason| reason.contains("CPU")));
        assert!(buildup_refusal(&in_mode(sk2_06(3.0), PaintingMode::Buildup, true)).is_some(), "erase buildup too");
        assert_eq!(buildup_refusal(&in_mode(sk2_06(100.0), PaintingMode::Wash, false)), None);
        assert_eq!(buildup_refusal(&in_mode(sk2_06(100.0), PaintingMode::Wash, true)), None);
    }

    /// A GPU wash stroke, a buildup stroke on CPU (what `begin_stroke` does for buildup), then a GPU wash stroke: the
    /// GPU must see the CPU buildup's pixels, and a CPU buildup after GPU strokes starts from the settled layer.
    #[test]
    fn cpu_buildup_between_gpu_wash_strokes_matches_the_all_cpu_sequence() {
        let Some((mut paint, mut presenter)) = gpu_paint() else { return };
        let (first, middle, last) = (stroke(-120.0), stroke(0.0), stroke(110.0));
        let wash = |config| in_mode(config, PaintingMode::Wash, false);
        let buildup = |config| in_mode(config, PaintingMode::Buildup, false);
        let mut cpu = session_with(wash(sk2_06(100.0)));
        cpu_stroke(&mut cpu, &first);
        cpu.engine.config = buildup(sk2_06(100.0));
        cpu_stroke(&mut cpu, &middle);
        cpu.engine.config = wash(sk2_06(100.0));
        cpu_stroke(&mut cpu, &last);
        let mut gpu = session_with(wash(sk2_06(100.0)));
        gpu_stroke_run(&mut gpu, &mut paint, &first);
        settle(&mut gpu, &mut paint).expect("settle before the CPU stroke");
        gpu.engine.config = buildup(sk2_06(100.0));
        cpu_stroke(&mut gpu, &middle);
        gpu.engine.config = wash(sk2_06(100.0));
        gpu_stroke_run(&mut gpu, &mut paint, &last);
        frame(&mut gpu, &mut paint, &mut presenter).expect("frame");
        let (layer, display) = settled_layer_and_display(&mut gpu, &mut paint);
        let layer_diff = max_diff(&layer, &layer_pixels(&mut cpu));
        assert!(layer_diff <= MAX_DIFF, "layer after a CPU buildup differs by {layer_diff}/255");
        let diff = max_diff(&display, cpu.stack.get_display_pixels());
        assert!(diff <= MAX_DIFF, "display after a CPU buildup differs by {diff}/255");
        assert!(active_dirty_rects(&mut gpu).is_empty(), "every dirty tile was synced or landed by the readback");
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

    /// `config` with its tip replaced by `tip` at scale 1, unrotated.
    fn with_image_tip(mut config: BrushConfig, tip: PredefinedTipData) -> BrushConfig {
        config.tip_type = BrushTipType::Predefined { tip_data: Arc::new(tip), scale: 1.0, angle_radians: 0.0 };
        config
    }

    /// `config` with a plain round auto tip, so a stroke after an image stroke has no image tip.
    fn with_round_tip(mut config: BrushConfig) -> BrushConfig {
        config.tip_type = BrushTipType::Auto { aspect_ratio: 1.0, angle_radians: 0.0 };
        config
    }

    /// The bundled `bokey_circle.gbr`, through the same decode the app uses for a tip file.
    fn bokey_tip() -> PredefinedTipData {
        decode_tip_file("bokey_circle.gbr", BOKEY_GBR).expect("bokey_circle.gbr decodes")
    }

    /// A hard-edged 12 x 12 checker (3 px cells): a tip whose every bilinear edge is a full-contrast step.
    fn checker_tip() -> PredefinedTipData {
        let mask = (0..144u32).map(|index| if ((index % 12) / 3 + (index / 12) / 3) % 2 == 0 { 255 } else { 0 }).collect();
        PredefinedTipData { width: 12, height: 12, mask, color_data: None }
    }

    #[test]
    fn image_tip_stroke_with_moving_average_tail_matches_cpu_mid_stroke() {
        let Some((mut paint, _presenter)) = gpu_paint() else { return };
        let events = slow_stroke(SIDE);
        let config = with_moving_average(with_image_tip(sk2_06(100.0), bokey_tip()));
        let mut cpu = session_with(config.clone());
        let mut gpu = session_with(config);
        cpu_begin(&mut cpu, events[0]);
        begin(&mut gpu, &mut paint, events[0], SEED).expect("begin");
        for event in &events[1..60] {
            let _ = cpu.engine.paint_to_stack(*event, &mut cpu.stack);
            super::paint(&mut gpu, &mut paint, *event).expect("paint");
        }
        let expected = expected_display_with_tail(&cpu, SIDE);
        let diff = max_diff(&gpu_display(&mut paint), &expected);
        assert!(diff <= MAX_DIFF, "image tip mid-stroke display with the tail differs by {diff}/255");
    }

    #[test]
    fn image_tip_stroke_with_moving_average_matches_cpu_after_end() {
        let Some((mut paint, _presenter)) = gpu_paint() else { return };
        let events = slow_stroke(SIDE);
        let config = with_moving_average(with_image_tip(sk2_06(100.0), bokey_tip()));
        let mut cpu = session_with(config.clone());
        cpu_stroke(&mut cpu, &events);
        let mut gpu = session_with(config);
        begin(&mut gpu, &mut paint, events[0], SEED).expect("begin");
        for (index, event) in events[1..].iter().enumerate() {
            super::paint(&mut gpu, &mut paint, *event).expect("paint");
            if index % 5 == 4 {
                let _ = paint.renderer.flush_frame();
            }
        }
        end(&mut gpu, &mut paint).expect("end");
        settle(&mut gpu, &mut paint).expect("settle");
        let layer_diff = max_diff(&layer_pixels(&mut gpu), &layer_pixels(&mut cpu));
        assert!(layer_diff <= MAX_DIFF, "image tip layer differs from a pure CPU stroke by {layer_diff}/255");
        let display = gpu_display(&mut paint);
        assert!(max_diff(&display, cpu.stack.get_display_pixels()) <= MAX_DIFF, "image tip display keeps a tail after the lift");
    }

    /// Two strokes, each with its own tip, on one GPU renderer and one CPU session. Changing `engine.config` between
    /// them is what the app does between strokes, so the second stroke must not see the first one's tip.
    fn two_strokes_with_tips(first_config: BrushConfig, second_config: BrushConfig) -> Option<u8> {
        let (mut paint, _presenter) = gpu_paint()?;
        let (first, second) = (stroke(-120.0), stroke(110.0));
        let mut cpu = session_with(first_config.clone());
        cpu_stroke(&mut cpu, &first);
        cpu.engine.config = second_config.clone();
        cpu_stroke(&mut cpu, &second);
        let mut gpu = session_with(first_config);
        gpu_stroke_run(&mut gpu, &mut paint, &first);
        settle(&mut gpu, &mut paint).expect("settle between strokes");
        gpu.engine.config = second_config;
        gpu_stroke_run(&mut gpu, &mut paint, &second);
        settle(&mut gpu, &mut paint).expect("settle");
        let diff = max_diff(gpu.stack.get_display_pixels(), cpu.stack.get_display_pixels());
        Some(diff)
    }

    #[test]
    fn two_strokes_with_different_image_tips_each_paint_with_their_own_tip() {
        let base = sk2_06(100.0);
        let Some(diff) = two_strokes_with_tips(with_image_tip(base.clone(), bokey_tip()), with_image_tip(base, checker_tip())) else { return };
        assert!(diff <= MAX_DIFF, "second image tip stroke differs by {diff}/255 (stale first tip?)");
    }

    #[test]
    fn image_tip_stroke_then_round_brush_stroke_paints_each_with_its_own_tip() {
        let base = sk2_06(100.0);
        let Some(diff) = two_strokes_with_tips(with_image_tip(base.clone(), checker_tip()), with_round_tip(base)) else { return };
        assert!(diff <= MAX_DIFF, "round stroke after an image stroke differs by {diff}/255 (stale image tip?)");
    }

    #[test]
    fn refuses_what_the_gpu_does_not_paint() {
        let mut session = session_with(sk2_06(100.0));
        assert_eq!(refusal(&session), None, "one visible raster layer with the SK2-06 wash is painted on GPU");
        session.stack.layers.push(Layer::new("second".into(), "Second".into(), SIDE, SIDE));
        assert_eq!(refusal(&session), None, "a second visible Normal layer is composited on GPU");
        let second_id = session.stack.layers[1].id.clone();
        assert!(session.stack.add_layer_mask(&second_id));
        assert_eq!(refusal(&session), None, "a masked layer above the active one is composited on GPU");
        session.stack.layers[1].mask = None;
        session.stack.layers[1].blend_mode = ColorBlendMode::Screen;
        assert_eq!(refusal(&session), None, "a blended layer below or above is composited on GPU");
        session.stack.layers[1].blend_mode = ColorBlendMode::Normal;
        session.stack.layers[0].blend_mode = ColorBlendMode::Multiply;
        assert_eq!(refusal(&session), None, "a blended active layer is composited on GPU");
        session.stack.layers[0].blend_mode = ColorBlendMode::Normal;
        let (first, second) = (session.stack.layers[0].id.clone(), session.stack.layers[1].id.clone());
        session.stack.set_active_layer(&second);
        session.stack.layers[0].is_clipped = true;
        assert_eq!(refusal(&session), None, "a clipped layer under the active one is composited on GPU");
        session.stack.layers[0].is_clipped = false;
        session.stack.layers[1].is_clipped = true;
        assert_eq!(refusal(&session), None, "a clipped active layer is composited on GPU");
        session.stack.layers[1].is_clipped = false;
        session.stack.set_active_layer(&first);
        session.stack.layers.pop();
        session.engine.config.is_erase = true;
        assert_eq!(refusal(&session), None, "erase is painted on GPU");
        session.engine.config.is_erase = false;
        session.engine.config.blend_mode = ColorBlendMode::Multiply;
        assert_eq!(refusal(&session), None, "colour blend modes are painted on GPU");
        session.engine.config.blend_mode = ColorBlendMode::Normal;
        session.stack.background_visible = false;
        assert_eq!(refusal(&session), None, "any paper colour is composited on GPU");
        session.stack.layers[0].alpha_locked = true;
        assert_eq!(refusal(&session), None, "alpha lock is painted on GPU");
        session.stack.layers[0].alpha_locked = false;
    }

    /// White paper, three layers: `bottom` (50%, half filled), `middle` (active, empty), `top` (70%, a translucent patch).
    /// Both filled layers matter to the display, so a wrong layer or opacity shows.
    fn layered_session(config: BrushConfig) -> BrushSession {
        let mut session = session_with(config);
        let bottom = session.stack.layers[0].id.clone();
        for (id, name) in [("middle", "Middle"), ("top", "Top")] {
            session.stack.add_layer(id.into(), name.into()).expect("add layer");
        }
        session.stack.set_layer_opacity(&bottom, 0.5);
        session.stack.set_layer_opacity("top", 0.7);
        fill_layer(&mut session, &bottom, [0, 0, SIDE / 2, SIDE], [200, 60, 40, 255]);
        fill_layer(&mut session, "top", [SIDE / 4, SIDE / 4, SIDE / 2, SIDE / 2], [30, 120, 220, 160]);
        session.stack.set_active_layer("middle");
        session
    }

    /// Fills `rect` (x, y, w, h) of a CPU layer with one colour and recomposites the CPU display.
    fn fill_layer(session: &mut BrushSession, layer_id: &str, rect: [u32; 4], rgba: [u8; 4]) {
        let [x, y, w, h] = rect;
        let bytes: Vec<u8> = std::iter::repeat(rgba).take((w * h) as usize).flatten().collect();
        let layer = layer_mut(session, layer_id).expect("layer");
        assert!(layer.buffer.write_rgba_rect(x, y, w, h, &bytes, w as usize * 4));
        session.stack.composite_rect(&Rect { x: 0, y: 0, w: SIDE as i32, h: SIDE as i32 });
    }

    /// Changes opacity, visibility and the active layer between strokes, as the UI does (no pixel edits).
    fn restyle(session: &mut BrushSession) {
        let bottom = session.stack.layers[0].id.clone();
        session.stack.set_layer_opacity(&bottom, 0.25);
        session.stack.set_layer_visibility("top", false);
        session.stack.set_active_layer(&bottom);
    }

    /// Gives a layer a mask: a left-to-right grey ramp, enabled, inverted as asked. Recomposites the CPU display.
    fn ramp_mask(session: &mut BrushSession, layer_id: &str, inverted: bool) {
        assert!(session.stack.add_layer_mask(layer_id));
        assert!(session.stack.set_layer_mask_inverted(layer_id, inverted));
        let layer = layer_mut(session, layer_id).expect("layer");
        let mask = layer.mask.as_mut().expect("mask");
        for y in 0..SIDE {
            for x in 0..SIDE {
                let value = (x * 255 / (SIDE - 1)) as u8;
                mask.buffer.set_pixel(x, y, [value, value, value, 255]);
            }
        }
        recomposite(session);
    }

    /// Masks on all three layers (the bottom one inverted) and `top` clipped to the active layer, so the clip spans it.
    fn masked_and_clipped(session: &mut BrushSession) {
        let bottom = session.stack.layers[0].id.clone();
        ramp_mask(session, &bottom, true);
        ramp_mask(session, "middle", false);
        ramp_mask(session, "top", false);
        assert!(session.stack.set_layer_clipped("top", true));
        recomposite(session);
    }

    /// Recomposites the whole CPU display (the CPU only recomposites the rects a stroke or edit touched).
    fn recomposite(session: &mut BrushSession) {
        session.stack.composite_rect(&Rect { x: 0, y: 0, w: SIDE as i32, h: SIDE as i32 });
    }

    /// One display frame's flush and composite, then the display read back (waits; tests only).
    fn composed_display(session: &mut BrushSession, paint: &mut GpuPaint) -> Vec<u8> {
        let _ = refresh_display(session, paint).expect("refresh");
        paint.renderer.read_display()
    }

    #[test]
    fn stack_display_mid_stroke_with_tail_matches_cpu() {
        let Some((mut paint, _presenter)) = gpu_paint() else { return };
        let events = slow_stroke(SIDE);
        let config = with_moving_average(preset(SK2_06, 100.0));
        let mut cpu = layered_session(config.clone());
        let mut gpu = layered_session(config);
        cpu_begin(&mut cpu, events[0]);
        for event in &events[1..60] {
            let _ = cpu.engine.paint_to_stack(*event, &mut cpu.stack);
        }
        begin(&mut gpu, &mut paint, events[0], SEED).expect("begin");
        for event in &events[1..60] {
            super::paint(&mut gpu, &mut paint, *event).expect("paint");
        }
        let expected = expected_display_with_tail(&cpu, SIDE);
        let shown = composed_display(&mut gpu, &mut paint);
        let diff = max_diff(&shown, &expected);
        assert!(diff <= MAX_DIFF, "mid-stroke display over three layers, with the tail, differs by {diff}/255");
    }

    #[test]
    fn stack_stroke_matches_cpu_display_and_layer_at_the_end() {
        let Some((mut paint, _presenter)) = gpu_paint() else { return };
        let events = stroke(0.0);
        let config = sk2_06(100.0);
        let mut cpu = layered_session(config.clone());
        cpu_stroke(&mut cpu, &events);
        let mut gpu = layered_session(config);
        gpu_stroke_run(&mut gpu, &mut paint, &events);
        let shown = composed_display(&mut gpu, &mut paint);
        let display_diff = max_diff(&shown, cpu.stack.get_display_pixels());
        assert!(display_diff <= MAX_DIFF, "display over three layers differs by {display_diff}/255");
        settle(&mut gpu, &mut paint).expect("settle");
        let layer_diff = max_diff(&layer_pixels(&mut gpu), &layer_pixels(&mut cpu));
        assert!(layer_diff <= MAX_DIFF, "the active layer differs from a pure CPU stroke by {layer_diff}/255");
    }

    #[test]
    fn stack_blend_modes_match_cpu_display_and_layer() {
        let events = stroke(0.0);
        for (active_mode, above_mode) in [(ColorBlendMode::Multiply, ColorBlendMode::Normal), (ColorBlendMode::Screen, ColorBlendMode::Overlay)] {
            // A fresh renderer per case: the GPU layer is keyed by id, and both cases call their active layer `middle`.
            let Some((mut paint, _presenter)) = gpu_paint() else { return };
            let mut cpu = layered_session(sk2_06(100.0));
            let mut gpu = layered_session(sk2_06(100.0));
            for session in [&mut cpu, &mut gpu] {
                session.stack.set_layer_blend_mode("middle", active_mode);
                session.stack.set_layer_blend_mode("top", above_mode);
            }
            cpu_stroke(&mut cpu, &events);
            gpu_stroke_run(&mut gpu, &mut paint, &events);
            let shown = composed_display(&mut gpu, &mut paint);
            let diff = max_diff(&shown, cpu.stack.get_display_pixels());
            assert!(diff <= MAX_DIFF, "{active_mode:?} active over {above_mode:?} above differs by {diff}/255");
            settle(&mut gpu, &mut paint).expect("settle");
            let layer_diff = max_diff(&layer_pixels(&mut gpu), &layer_pixels(&mut cpu));
            assert!(layer_diff <= MAX_DIFF, "the layer under a blend mode differs by {layer_diff}/255");
        }
    }

    #[test]
    fn stack_mask_and_clip_match_cpu_display_and_layer() {
        let Some((mut paint, _presenter)) = gpu_paint() else { return };
        let events = stroke(0.0);
        let mut cpu = layered_session(sk2_06(100.0));
        let mut gpu = layered_session(sk2_06(100.0));
        masked_and_clipped(&mut cpu);
        masked_and_clipped(&mut gpu);
        cpu_stroke(&mut cpu, &events);
        gpu_stroke_run(&mut gpu, &mut paint, &events);
        let shown = composed_display(&mut gpu, &mut paint);
        let diff = max_diff(&shown, cpu.stack.get_display_pixels());
        assert!(diff <= MAX_DIFF, "display with masks and a clip over the active layer differs by {diff}/255");
        settle(&mut gpu, &mut paint).expect("settle");
        let layer_diff = max_diff(&layer_pixels(&mut gpu), &layer_pixels(&mut cpu));
        assert!(layer_diff <= MAX_DIFF, "the masked active layer differs from a pure CPU stroke by {layer_diff}/255");
    }

    /// Adds `clip` (clipped, full canvas, translucent green) between `bottom` and the active `middle`. The clip base is the
    /// bottom layer's left half, so the clipped layer shows there only.
    fn clipped_below_active(session: &mut BrushSession) {
        session.stack.add_layer("clip".into(), "Clip".into()).expect("add layer");
        let bottom = session.stack.layers[0].id.clone();
        let order: Vec<String> = [bottom.as_str(), "clip", "middle", "top"].iter().map(|id| id.to_string()).collect();
        session.stack.reorder_layers(&order).expect("reorder");
        assert!(session.stack.set_layer_clipped("clip", true));
        session.stack.set_active_layer("middle");
        fill_layer(session, "clip", [0, 0, SIDE, SIDE], [20, 200, 90, 200]);
    }

    #[test]
    fn clipped_layer_below_the_active_one_matches_cpu_display_and_layer() {
        let Some((mut paint, _presenter)) = gpu_paint() else { return };
        let events = slow_stroke(SIDE);
        let config = with_moving_average(preset(SK2_06, 100.0));
        let mut cpu = layered_session(config.clone());
        let mut gpu = layered_session(config);
        clipped_below_active(&mut cpu);
        clipped_below_active(&mut gpu);
        cpu_begin(&mut cpu, events[0]);
        for event in &events[1..60] {
            let _ = cpu.engine.paint_to_stack(*event, &mut cpu.stack);
        }
        begin(&mut gpu, &mut paint, events[0], SEED).expect("begin");
        for event in &events[1..60] {
            super::paint(&mut gpu, &mut paint, *event).expect("paint");
        }
        let mid = max_diff(&composed_display(&mut gpu, &mut paint), &expected_display_with_tail(&cpu, SIDE));
        assert!(mid <= MAX_DIFF, "mid-stroke display with a clipped layer below differs by {mid}/255");
        end(&mut gpu, &mut paint).expect("end");
        let _ = cpu.engine.finish_stroke_on_stack(&mut cpu.stack);
        cpu.engine.end_stroke();
        let shown = composed_display(&mut gpu, &mut paint);
        let diff = max_diff(&shown, cpu.stack.get_display_pixels());
        assert!(diff <= MAX_DIFF, "display with a clipped layer below the active one differs by {diff}/255");
        settle(&mut gpu, &mut paint).expect("settle");
        let layer_diff = max_diff(&layer_pixels(&mut gpu), &layer_pixels(&mut cpu));
        assert!(layer_diff <= MAX_DIFF, "the active layer differs by {layer_diff}/255");
    }

    /// `middle` (the active layer) clipped to the bottom layer, optionally with the bottom layer hidden.
    fn clipped_active(session: &mut BrushSession, bottom_hidden: bool) {
        assert!(session.stack.set_layer_clipped("middle", true));
        if bottom_hidden {
            let bottom = session.stack.layers[0].id.clone();
            assert!(session.stack.set_layer_visibility(&bottom, false));
        }
        recomposite(session);
    }

    /// Runs the same clipped-active stroke on CPU and GPU and checks the display mid-stroke (with the tail) and after end,
    /// then the layer.
    fn check_clipped_active_stroke(bottom_hidden: bool) {
        let Some((mut paint, _presenter)) = gpu_paint() else { return };
        let events = slow_stroke(SIDE);
        let config = with_moving_average(preset(SK2_06, 100.0));
        let mut cpu = layered_session(config.clone());
        let mut gpu = layered_session(config);
        clipped_active(&mut cpu, bottom_hidden);
        clipped_active(&mut gpu, bottom_hidden);
        cpu_begin(&mut cpu, events[0]);
        for event in &events[1..60] {
            let _ = cpu.engine.paint_to_stack(*event, &mut cpu.stack);
        }
        begin(&mut gpu, &mut paint, events[0], SEED).expect("begin");
        for event in &events[1..60] {
            super::paint(&mut gpu, &mut paint, *event).expect("paint");
        }
        let mid = max_diff(&composed_display(&mut gpu, &mut paint), &expected_display_with_tail(&cpu, SIDE));
        assert!(mid <= MAX_DIFF, "mid-stroke display with a clipped active layer (bottom hidden: {bottom_hidden}) differs by {mid}/255");
        for event in &events[60..] {
            let _ = cpu.engine.paint_to_stack(*event, &mut cpu.stack);
            super::paint(&mut gpu, &mut paint, *event).expect("paint");
        }
        end(&mut gpu, &mut paint).expect("end");
        let _ = cpu.engine.finish_stroke_on_stack(&mut cpu.stack);
        cpu.engine.end_stroke();
        let diff = max_diff(&composed_display(&mut gpu, &mut paint), cpu.stack.get_display_pixels());
        assert!(diff <= MAX_DIFF, "display with a clipped active layer (bottom hidden: {bottom_hidden}) differs by {diff}/255");
        settle(&mut gpu, &mut paint).expect("settle");
        let layer_diff = max_diff(&layer_pixels(&mut gpu), &layer_pixels(&mut cpu));
        assert!(layer_diff <= MAX_DIFF, "the clipped active layer differs by {layer_diff}/255");
    }

    #[test]
    fn clipped_active_layer_matches_cpu_display_and_layer() {
        check_clipped_active_stroke(false);
    }

    #[test]
    fn clipped_active_layer_over_a_hidden_base_matches_cpu_display_and_layer() {
        check_clipped_active_stroke(true);
    }

    /// The cache is dropped at stroke start even when no layer edit told the GPU path (no settle, no `layers_changed`):
    /// the second stroke sees the opacity and visibility set after the first display frame.
    #[test]
    fn stack_cache_is_dropped_at_stroke_start_without_a_layer_edit_call() {
        let Some((mut paint, _presenter)) = gpu_paint() else { return };
        let mut cpu = layered_session(sk2_06(100.0));
        let mut gpu = layered_session(sk2_06(100.0));
        let first = stroke(0.0);
        cpu_stroke(&mut cpu, &first);
        gpu_stroke_run(&mut gpu, &mut paint, &first);
        let _ = composed_display(&mut gpu, &mut paint);
        for session in [&mut cpu, &mut gpu] {
            let bottom = session.stack.layers[0].id.clone();
            session.stack.set_layer_opacity(&bottom, 0.25);
            session.stack.set_layer_visibility("top", false);
        }
        let second = stroke(40.0);
        cpu_stroke(&mut cpu, &second);
        gpu_stroke_run(&mut gpu, &mut paint, &second);
        let diff = max_diff(&composed_display(&mut gpu, &mut paint), cpu.stack.get_display_pixels());
        assert!(diff <= MAX_DIFF, "second stroke differs by {diff}/255 (cache kept across stroke start?)");
    }

    #[test]
    fn stack_mask_edit_between_strokes_is_seen() {
        let Some((mut paint, _presenter)) = gpu_paint() else { return };
        let mut cpu = layered_session(sk2_06(100.0));
        let mut gpu = layered_session(sk2_06(100.0));
        let first = stroke(0.0);
        cpu_stroke(&mut cpu, &first);
        gpu_stroke_run(&mut gpu, &mut paint, &first);
        let _ = composed_display(&mut gpu, &mut paint);
        settle(&mut gpu, &mut paint).expect("settle");
        ramp_mask(&mut cpu, "top", true);
        ramp_mask(&mut gpu, "top", true);
        let second = stroke(40.0);
        cpu_stroke(&mut cpu, &second);
        gpu_stroke_run(&mut gpu, &mut paint, &second);
        let shown = composed_display(&mut gpu, &mut paint);
        let diff = max_diff(&shown, cpu.stack.get_display_pixels());
        assert!(diff <= MAX_DIFF, "second stroke after a mask edit differs by {diff}/255 (stale mask?)");
    }

    #[test]
    fn stack_cache_follows_opacity_visibility_and_active_layer_between_strokes() {
        let Some((mut paint, _presenter)) = gpu_paint() else { return };
        let mut cpu = layered_session(sk2_06(100.0));
        let mut gpu = layered_session(sk2_06(100.0));
        let first = stroke(0.0);
        cpu_stroke(&mut cpu, &first);
        gpu_stroke_run(&mut gpu, &mut paint, &first);
        let _ = composed_display(&mut gpu, &mut paint);
        settle(&mut gpu, &mut paint).expect("settle");
        restyle(&mut cpu);
        restyle(&mut gpu);
        let second = stroke(40.0);
        cpu_stroke(&mut cpu, &second);
        gpu_stroke_run(&mut gpu, &mut paint, &second);
        let shown = composed_display(&mut gpu, &mut paint);
        let diff = max_diff(&shown, cpu.stack.get_display_pixels());
        assert!(diff <= MAX_DIFF, "second stroke after a restyle differs by {diff}/255 (stale cache?)");
    }

    /// The stack is edited between strokes with no settle: a layer is added and filled, the order changes, the active
    /// layer switches away and back. The second stroke must see all of it, as the CPU does.
    #[test]
    fn layer_add_reorder_and_active_switch_between_strokes_match_cpu() {
        let Some((mut paint, _presenter)) = gpu_paint() else { return };
        let (first, second) = (stroke(-60.0), stroke(40.0));
        let mut cpu = layered_session(sk2_06(100.0));
        let mut gpu = layered_session(sk2_06(100.0));
        cpu_stroke(&mut cpu, &first);
        gpu_stroke_run(&mut gpu, &mut paint, &first);
        let _ = composed_display(&mut gpu, &mut paint);
        let bottom = gpu.stack.layers[0].id.clone();
        for session in [&mut cpu, &mut gpu] {
            session.stack.add_layer("extra".into(), "Extra".into()).expect("add layer");
            fill_layer(session, "extra", [SIDE / 3, 0, SIDE / 3, SIDE], [250, 200, 20, 255]);
            let order: Vec<String> = [bottom.as_str(), "extra", "middle", "top"].iter().map(|id| id.to_string()).collect();
            session.stack.reorder_layers(&order).expect("reorder");
            session.stack.set_active_layer("top");
            session.stack.set_active_layer("middle");
        }
        layers_changed(&mut gpu, &mut paint);
        cpu_stroke(&mut cpu, &second);
        gpu_stroke_run(&mut gpu, &mut paint, &second);
        let shown = composed_display(&mut gpu, &mut paint);
        let diff = max_diff(&shown, cpu.stack.get_display_pixels());
        assert!(diff <= MAX_DIFF, "display after add, reorder and active switch differs by {diff}/255");
        settle(&mut gpu, &mut paint).expect("settle");
        let layer_diff = max_diff(&layer_pixels(&mut gpu), &layer_pixels(&mut cpu));
        assert!(layer_diff <= MAX_DIFF, "the active layer differs by {layer_diff}/255");
    }

    /// The painted layer is deleted while its readback may still be in flight (no settle). The readback has nothing to
    /// land on, so it is dropped, and the display matches the CPU without that layer.
    #[test]
    fn deleting_the_painted_layer_right_after_a_stroke_matches_cpu() {
        let Some((mut paint, _presenter)) = gpu_paint() else { return };
        let events = stroke(0.0);
        let mut cpu = layered_session(sk2_06(100.0));
        let mut gpu = layered_session(sk2_06(100.0));
        cpu_stroke(&mut cpu, &events);
        gpu_stroke_run(&mut gpu, &mut paint, &events);
        for session in [&mut cpu, &mut gpu] {
            session.stack.remove_layer("middle").expect("delete");
            session.stack.set_active_layer("bottom");
        }
        layers_changed(&mut gpu, &mut paint);
        let shown = composed_display(&mut gpu, &mut paint);
        let diff = max_diff(&shown, cpu.stack.get_display_pixels());
        assert!(diff <= MAX_DIFF, "display after deleting the painted layer differs by {diff}/255");
        settle(&mut gpu, &mut paint).expect("a dropped readback is not an error");
    }

    #[test]
    fn union_of_rects_is_the_bounding_box() {
        let a = Some(DirtyRect { x: 10, y: 10, w: 5, h: 5 });
        let b = Some(DirtyRect { x: 20, y: 0, w: 2, h: 3 });
        assert_eq!(union_rect(a, b), Some(DirtyRect { x: 10, y: 0, w: 12, h: 15 }));
        assert_eq!(union_rect(None, a), a);
        assert_eq!(union_rect(None, None), None);
    }

    /// The config with its painting mode and erase flag set, as the engine reads them for one stroke.
    fn in_mode(mut config: BrushConfig, painting: sketch_core::brush::PaintingMode, erase: bool) -> BrushConfig {
        config.painting_mode = painting;
        config.is_erase = erase;
        config
    }

    /// The CPU layer and display after `settle`, for the GPU session. Settling applies the last stroke's readback.
    fn settled_layer_and_display(session: &mut BrushSession, paint: &mut GpuPaint) -> (Vec<u8>, Vec<u8>) {
        settle(session, paint).expect("settle");
        (layer_pixels(session), session.stack.get_display_pixels().to_vec())
    }

    #[test]
    fn one_buildup_stroke_matches_the_cpu_layer_and_display() {
        let Some((mut paint, mut presenter)) = gpu_paint() else { return };
        let events = stroke(0.0);
        let buildup = |config| in_mode(config, sketch_core::brush::PaintingMode::Buildup, false);
        let mut cpu = session_with(buildup(sk2_06(100.0)));
        cpu_stroke(&mut cpu, &events);
        let mut gpu = session_with(buildup(sk2_06(100.0)));
        gpu_stroke_run(&mut gpu, &mut paint, &events);
        frame(&mut gpu, &mut paint, &mut presenter).expect("frame");
        let (layer, display) = settled_layer_and_display(&mut gpu, &mut paint);
        let layer_diff = max_diff(&layer, &layer_pixels(&mut cpu));
        assert!(layer_diff <= MAX_DIFF, "buildup layer differs by {layer_diff}/255");
        let display_diff = max_diff(&display, cpu.stack.get_display_pixels());
        assert!(display_diff <= MAX_DIFF, "buildup display differs by {display_diff}/255");
    }

    #[test]
    fn buildup_mid_stroke_tail_with_texture_matches_the_cpu_tail_preview() {
        for (kpp, label) in [(SK2_06, "SK2-06"), (SK2_04, "SK2-04")] {
            let Some((mut paint, _presenter)) = gpu_paint() else { return };
            let events = slow_stroke(SIDE);
            let config = in_mode(with_moving_average(preset(kpp, 100.0)), sketch_core::brush::PaintingMode::Buildup, false);
            let mut cpu = session_with(config.clone());
            let mut gpu = session_with(config);
            cpu_begin(&mut cpu, events[0]);
            for event in &events[1..60] {
                let _ = cpu.engine.paint_to_stack(*event, &mut cpu.stack);
            }
            begin(&mut gpu, &mut paint, events[0], SEED).expect("begin");
            for event in &events[1..60] {
                super::paint(&mut gpu, &mut paint, *event).expect("paint");
            }
            let expected = expected_display_with_tail(&cpu, SIDE);
            let diff = max_diff(&gpu_display(&mut paint), &expected);
            assert!(diff <= MAX_DIFF, "{label}: buildup mid-stroke display with the tail differs by {diff}/255");
        }
    }

    /// A colour blend mode over existing paint, in wash and buildup, on the app path: layer and display after the end.
    #[test]
    fn blend_modes_over_existing_paint_match_the_cpu_in_wash_and_buildup() {
        use sketch_core::brush::PaintingMode::{Buildup, Wash};
        for painting in [Wash, Buildup] {
            for mode in [ColorBlendMode::Multiply, ColorBlendMode::Difference, ColorBlendMode::Behind] {
                let Some((mut paint, _presenter)) = gpu_paint() else { return };
                let (painted, blended) = (stroke(-60.0), stroke(40.0));
                let normal = in_mode(sk2_06(100.0), Buildup, false);
                let blending = BrushConfig { blend_mode: mode, ..in_mode(sk2_06(100.0), painting, false) };
                let mut cpu = session_with(normal.clone());
                cpu_stroke(&mut cpu, &painted);
                cpu.engine.config = blending.clone();
                cpu_stroke(&mut cpu, &blended);
                let mut gpu = session_with(normal);
                gpu_stroke_run(&mut gpu, &mut paint, &painted);
                gpu.engine.config = blending;
                gpu_stroke_run(&mut gpu, &mut paint, &blended);
                let (layer, display) = settled_layer_and_display(&mut gpu, &mut paint);
                let layer_diff = max_diff(&layer, &layer_pixels(&mut cpu));
                assert!(layer_diff <= MAX_DIFF, "{mode:?} {painting:?}: layer differs by {layer_diff}/255");
                let display_diff = max_diff(&display, cpu.stack.get_display_pixels());
                assert!(display_diff <= MAX_DIFF, "{mode:?} {painting:?}: display differs by {display_diff}/255");
            }
        }
    }

    /// A colour blend mode mid-stroke with Moving Average on: the display shows the release tail, as the CPU tail preview does.
    #[test]
    fn blend_mode_mid_stroke_tail_matches_the_cpu_tail_preview() {
        use sketch_core::brush::PaintingMode::{Buildup, Wash};
        for painting in [Wash, Buildup] {
            let Some((mut paint, _presenter)) = gpu_paint() else { return };
            let events = slow_stroke(SIDE);
            let config = BrushConfig { blend_mode: ColorBlendMode::Multiply, ..in_mode(with_moving_average(preset(SK2_06, 100.0)), painting, false) };
            let mut cpu = session_with(config.clone());
            let mut gpu = session_with(config);
            cpu_begin(&mut cpu, events[0]);
            for event in &events[1..60] {
                let _ = cpu.engine.paint_to_stack(*event, &mut cpu.stack);
            }
            begin(&mut gpu, &mut paint, events[0], SEED).expect("begin");
            for event in &events[1..60] {
                super::paint(&mut gpu, &mut paint, *event).expect("paint");
            }
            let expected = expected_display_with_tail(&cpu, SIDE);
            let diff = max_diff(&gpu_display(&mut paint), &expected);
            assert!(diff <= MAX_DIFF, "{painting:?}: mid-stroke Multiply display with the tail differs by {diff}/255");
        }
    }

    /// Semi-transparent paint on the left half of the active layer, then Alpha Lock on it. The right half stays transparent,
    /// so both the locked paint and the transparent skip are tested.
    fn alpha_locked_over_paint(session: &mut BrushSession) {
        fill_layer(session, "middle", [0, 0, SIDE / 2, SIDE], [40, 90, 200, 120]);
        assert!(session.stack.set_layer_alpha_lock("middle", true));
    }

    /// Alpha Lock on the active layer: wash and buildup, Normal, a colour blend mode and erase, over existing paint.
    #[test]
    fn alpha_lock_over_existing_paint_matches_the_cpu_in_wash_and_buildup() {
        use sketch_core::brush::PaintingMode::{Buildup, Wash};
        let events = stroke(0.0);
        for (painting, mode, erase) in [(Wash, ColorBlendMode::Normal, false), (Buildup, ColorBlendMode::Normal, false), (Buildup, ColorBlendMode::Multiply, false), (Wash, ColorBlendMode::Multiply, false), (Wash, ColorBlendMode::Normal, true), (Buildup, ColorBlendMode::Normal, true)] {
            let Some((mut paint, _presenter)) = gpu_paint() else { return };
            let config = in_mode(BrushConfig { blend_mode: mode, ..sk2_06(100.0) }, painting, erase);
            let mut cpu = layered_session(config.clone());
            let mut gpu = layered_session(config);
            alpha_locked_over_paint(&mut cpu);
            alpha_locked_over_paint(&mut gpu);
            cpu_stroke(&mut cpu, &events);
            gpu_stroke_run(&mut gpu, &mut paint, &events);
            let (layer, display) = settled_layer_and_display(&mut gpu, &mut paint);
            let layer_diff = max_diff(&layer, &layer_pixels(&mut cpu));
            assert!(layer_diff <= MAX_DIFF, "{painting:?} {mode:?} erase={erase} alpha lock: layer differs by {layer_diff}/255");
            let display_diff = max_diff(&display, cpu.stack.get_display_pixels());
            assert!(display_diff <= MAX_DIFF, "{painting:?} {mode:?} erase={erase} alpha lock: display differs by {display_diff}/255");
        }
    }

    /// Alpha Lock with Moving Average on, mid-stroke: the release tail is painted with the lock too.
    #[test]
    fn alpha_lock_mid_stroke_tail_matches_the_cpu_in_wash_and_buildup() {
        use sketch_core::brush::PaintingMode::{Buildup, Wash};
        let events = slow_stroke(SIDE);
        for painting in [Wash, Buildup] {
            let Some((mut paint, _presenter)) = gpu_paint() else { return };
            let config = with_moving_average(in_mode(sk2_06(100.0), painting, false));
            let mut cpu = layered_session(config.clone());
            let mut gpu = layered_session(config);
            alpha_locked_over_paint(&mut cpu);
            alpha_locked_over_paint(&mut gpu);
            cpu_begin(&mut cpu, events[0]);
            for event in &events[1..60] {
                let _ = cpu.engine.paint_to_stack(*event, &mut cpu.stack);
            }
            begin(&mut gpu, &mut paint, events[0], SEED).expect("begin");
            for event in &events[1..60] {
                super::paint(&mut gpu, &mut paint, *event).expect("paint");
            }
            let mid = max_diff(&composed_display(&mut gpu, &mut paint), &expected_display_with_tail(&cpu, SIDE));
            assert!(mid <= MAX_DIFF, "{painting:?} alpha lock: mid-stroke display with the tail differs by {mid}/255");
        }
    }

    #[test]
    fn erase_over_existing_paint_matches_the_cpu_in_wash_and_buildup() {
        use sketch_core::brush::PaintingMode::{Buildup, Wash};
        for erase_mode in [Wash, Buildup] {
            let Some((mut paint, _presenter)) = gpu_paint() else { return };
            let (painted, erased) = (stroke(-60.0), stroke(40.0));
            let base = in_mode(sk2_06(100.0), Buildup, false);
            let erasing = in_mode(sk2_06(100.0), erase_mode, true);
            let mut cpu = session_with(base.clone());
            cpu_stroke(&mut cpu, &painted);
            cpu.engine.config = erasing.clone();
            cpu_stroke(&mut cpu, &erased);
            let mut gpu = session_with(base);
            gpu_stroke_run(&mut gpu, &mut paint, &painted);
            gpu.engine.config = erasing;
            // No settle between the strokes: the erase starts from the painted layer while its readback is in flight.
            gpu_stroke_run(&mut gpu, &mut paint, &erased);
            let (layer, display) = settled_layer_and_display(&mut gpu, &mut paint);
            let layer_diff = max_diff(&layer, &layer_pixels(&mut cpu));
            assert!(layer_diff <= MAX_DIFF, "{erase_mode:?} erase: layer differs by {layer_diff}/255");
            let display_diff = max_diff(&display, cpu.stack.get_display_pixels());
            assert!(display_diff <= MAX_DIFF, "{erase_mode:?} erase: display differs by {display_diff}/255");
        }
    }

    #[test]
    fn switching_wash_buildup_and_erase_between_strokes_matches_the_cpu() {
        use sketch_core::brush::PaintingMode::{Buildup, Wash};
        let Some((mut paint, _presenter)) = gpu_paint() else { return };
        let modes = [(Wash, false), (Buildup, false), (Wash, true), (Buildup, true), (Buildup, false)];
        let strokes: Vec<Vec<StrokeEvent>> = [-120.0, -40.0, 30.0, 80.0, 120.0].into_iter().map(stroke).collect();
        let mut cpu = session_with(sk2_06(100.0));
        let mut gpu = session_with(sk2_06(100.0));
        for (events, (painting, erase)) in strokes.iter().zip(modes) {
            cpu.engine.config = in_mode(sk2_06(100.0), painting, erase);
            cpu_stroke(&mut cpu, events);
            gpu.engine.config = in_mode(sk2_06(100.0), painting, erase);
            gpu_stroke_run(&mut gpu, &mut paint, events);
        }
        let (layer, display) = settled_layer_and_display(&mut gpu, &mut paint);
        let layer_diff = max_diff(&layer, &layer_pixels(&mut cpu));
        assert!(layer_diff <= MAX_DIFF, "mode switches: layer differs by {layer_diff}/255");
        let display_diff = max_diff(&display, cpu.stack.get_display_pixels());
        assert!(display_diff <= MAX_DIFF, "mode switches: display differs by {display_diff}/255");
    }

    #[test]
    fn batched_buildup_frame_is_the_same_layer_as_one_flush_per_event() {
        let Some((mut per_event, _presenter)) = gpu_paint() else { return };
        let Some((mut batched, _presenter)) = gpu_paint() else { return };
        let events = stroke(0.0);
        let config = in_mode(sk2_06(100.0), sketch_core::brush::PaintingMode::Buildup, false);
        let mut one_by_one = session_with(config.clone());
        begin(&mut one_by_one, &mut per_event, events[0], SEED).expect("begin");
        for event in &events[1..] {
            super::paint(&mut one_by_one, &mut per_event, *event).expect("paint");
            let _ = per_event.renderer.flush_frame();
        }
        end(&mut one_by_one, &mut per_event).expect("end");
        let (per_event_layer, _) = settled_layer_and_display(&mut one_by_one, &mut per_event);

        let mut one_frame = session_with(config);
        begin(&mut one_frame, &mut batched, events[0], SEED).expect("begin");
        for event in &events[1..] {
            super::paint(&mut one_frame, &mut batched, *event).expect("paint");
        }
        end(&mut one_frame, &mut batched).expect("end");
        let (batched_layer, _) = settled_layer_and_display(&mut one_frame, &mut batched);
        assert!(per_event_layer == batched_layer, "a frame of queued events must paint the same layer as one flush per event");
    }

    /// A curling stroke across a `side` canvas: two loops, so dabs overlap and the stroke is long.
    fn loop_stroke(side: u32) -> Vec<StrokeEvent> {
        let side = side as f32;
        (0..60)
            .map(|step| {
                let t = step as f32 / 59.0;
                let turns = 2.0 * std::f32::consts::TAU * t;
                let (x, y) = (side * 0.5 + 0.3 * side * turns.cos(), side * 0.5 + 0.3 * side * turns.sin());
                StrokeEvent::new(x, y, 1.0, t * 0.5)
            })
            .collect()
    }

    /// A 2048 px buildup stroke with 1000 px dabs, the largest box a dab copies here (about 16 MB each). Painted as the
    /// app paints it: one flush per event, with no wait. The copied bytes in flight must stay under the cap plus one dab,
    /// every dab must reach the layer, and the layer must match the CPU.
    #[test]
    fn long_buildup_stroke_at_2048_px_stays_bounded_and_matches_cpu() {
        use sketch_gpu::renderer::BUILDUP_INFLIGHT_CAP;
        const BIG: u32 = 2048;
        let Ok(presenter) = CanvasPresenter::new_offscreen() else { return };
        let (device, queue) = presenter.shared_device();
        let mut paint = GpuPaint::new(GpuBrushRenderer::new(device, queue, BIG, BIG), BIG, BIG);
        let config = in_mode(sk2_06(1000.0), sketch_core::brush::PaintingMode::Buildup, false);
        let events = loop_stroke(BIG);
        let mut cpu = session_sized(config.clone(), BIG);
        cpu_stroke(&mut cpu, &events);
        let mut gpu = session_sized(config, BIG);
        begin(&mut gpu, &mut paint, events[0], SEED).expect("begin");
        for event in &events[1..] {
            super::paint(&mut gpu, &mut paint, *event).expect("paint");
            let _ = paint.renderer.flush_frame();
        }
        end(&mut gpu, &mut paint).expect("end");
        let (layer, display) = settled_layer_and_display(&mut gpu, &mut paint);
        let peak = paint.renderer.buildup_inflight_peak_bytes();
        let one_dab = 2048 * 2048 * 4;
        eprintln!("[2048 buildup] in-flight peak {} MB (cap {} MB)", peak >> 20, BUILDUP_INFLIGHT_CAP >> 20);
        assert!(peak > 0, "the stroke copied boxes, so some bytes were in flight");
        assert!(peak <= BUILDUP_INFLIGHT_CAP + one_dab, "in-flight copies reached {peak} bytes, over the cap");
        let layer_diff = max_diff(&layer, &layer_pixels(&mut cpu));
        assert!(layer_diff <= MAX_DIFF, "2048 buildup layer differs by {layer_diff}/255");
        let display_diff = max_diff(&display, cpu.stack.get_display_pixels());
        assert!(display_diff <= MAX_DIFF, "2048 buildup display differs by {display_diff}/255");
    }

    /// Per-event GPU cost of a buildup stroke at one diameter: the time for one frame's flush (encode, submit and wait)
    /// after each event, on a 2048 px canvas. Timing only, so it is ignored by default. Run: `cargo test --release
    /// --manifest-path rust/app/Cargo.toml --lib bench_buildup_event_cost -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn bench_buildup_event_cost() {
        use std::time::Instant;
        const BIG: u32 = 2048;
        let Ok(presenter) = CanvasPresenter::new_offscreen() else { return };
        let (device, queue) = presenter.shared_device();
        for diameter in [100.0_f32, 500.0] {
            let mut paint = GpuPaint::new(GpuBrushRenderer::new(device.clone(), queue.clone(), BIG, BIG), BIG, BIG);
            let mut session = session_with(in_mode(sk2_06(diameter), sketch_core::brush::PaintingMode::Buildup, false));
            session.stack = CompositeStack::with_background(BIG, BIG, [255, 255, 255, 255], true);
            let events = stroke(0.0);
            begin(&mut session, &mut paint, events[0], SEED).expect("begin");
            let mut costs = Vec::new();
            for event in &events[1..] {
                super::paint(&mut session, &mut paint, *event).expect("paint");
                let started = Instant::now();
                let _ = paint.renderer.flush_frame();
                paint.renderer.wait_for_gpu();
                costs.push(started.elapsed().as_secs_f64() * 1e3);
            }
            end(&mut session, &mut paint).expect("end");
            settle(&mut session, &mut paint).expect("settle");
            eprintln!("[bench] buildup {diameter} px: {} events, mean {:.3} ms, max {:.3} ms per event flush", costs.len(), mean(&costs), max(&costs));
        }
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
        let mut paint = GpuPaint::new(GpuBrushRenderer::new(device, queue, BIG, BIG), BIG, BIG);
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

    #[test]
    fn canvas_over_the_texture_limit_is_refused_before_a_renderer_is_built() {
        assert!(canvas_fits(8192, 8192, 8192).is_ok());
        assert!(canvas_fits(8192, 8193, 100).is_err());
        assert!(canvas_fits(8192, 100, 8193).is_err());
        assert!(canvas_fits(8192, 0, 100).is_err());
        assert!(canvas_fits(8192, 100, 0).is_err());
    }
}
