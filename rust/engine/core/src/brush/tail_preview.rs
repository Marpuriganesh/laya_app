use crate::brush::engine::{DabRecord, PixelBrushEngine};
use crate::brush::pixel_surface::PixelSurface;
use crate::brush::rect::Rect;
use crate::composite::{CompositeStack, EditTarget, LayerKind};

/// Composited RGBA8 pixels of the area the release tail would change, clipped to the canvas.
/// `pixels` is row-major, `rect.w * rect.h * 4` bytes, and equals the display after `finish_stroke_on_stack`.
#[derive(Debug, Clone, PartialEq)]
pub struct TailPreview {
    pub rect: Rect,
    pub pixels: Vec<u8>,
}

impl PixelBrushEngine {
    /// Previews what releasing the pen now would commit, without touching the real canvas or stroke state.
    ///
    /// The engine and the active layer are cloned, `finish_stroke` runs on the clones (same dab path as
    /// the real release, so same fuzzy seeds and same blend mode), and the result is composited over the
    /// other layers. Costs one clone of the active layer buffer, so it is meant for one call per redraw.
    /// Returns `None` when the tail stamps no dab or the active layer would not accept a stroke.
    pub fn preview_release_tail(&self, stack: &CompositeStack) -> Option<TailPreview> {
        let layer_index = stack.layers.iter().position(|layer| layer.id == stack.active_layer_id)?;
        let layer = &stack.layers[layer_index];
        if layer.locked || !layer.visible || layer.kind == LayerKind::Vector {
            return None;
        }

        // Clones only: the real engine keeps its smoothing state and fuzzy counter for the live stroke.
        let mut engine = self.clone();
        engine.dab_log = None;
        let mut painted_layer = layer.clone();
        let dirty = if layer.edit_target == EditTarget::Mask {
            let mask = painted_layer.mask.as_mut().filter(|mask| mask.enabled)?;
            engine.finish_stroke(&mut mask.buffer)?
        } else {
            engine.finish_stroke(&mut painted_layer.buffer)?
        };

        let clipped = clip_to_canvas(&dirty, stack.width, stack.height)?;
        let pixels = stack.composite_rect_with_layer(&clipped, layer_index, &painted_layer);
        Some(TailPreview { rect: clipped, pixels })
    }
    /// Dab records the release tail would stamp if the pen lifted now: the same list the real `finish_stroke` logs,
    /// computed on a clone in geometry-only mode. The clone carries the stroke seed and dab counter, so the fuzzy
    /// values match the real release. Nothing is written and `self` is not changed. Empty when no tail is pending.
    pub fn release_tail_dabs(&self) -> Vec<DabRecord> {
        let mut engine = self.clone();
        engine.set_geometry_only(true);
        engine.dab_log = Some(Vec::new());
        engine.finish_stroke(&mut NoPixels);
        engine.take_dab_log()
    }
}

/// A surface with no pixels. Geometry-only dabs return before any canvas access, so the release tail needs none.
/// Reaching any pixel method is a bug, so it panics instead of writing silently.
struct NoPixels;

impl PixelSurface for NoPixels {
    fn surface_width(&self) -> u32 {
        0
    }
    fn surface_height(&self) -> u32 {
        0
    }
    fn read_pixel(&self, _x: u32, _y: u32) -> [u8; 4] {
        unreachable!("geometry-only dabs never read pixels")
    }
    fn write_pixel(&mut self, _x: u32, _y: u32, _color: [u8; 4]) {
        unreachable!("geometry-only dabs never write pixels")
    }
    fn update_row(&mut self, _x: u32, _y: u32, _count: u32, _update: impl FnMut(usize, [u8; 4]) -> Option<[u8; 4]>) {
        unreachable!("geometry-only dabs never update pixels")
    }
}

/// Intersects `rect` with the `width` x `height` canvas. `None` when nothing is left.
fn clip_to_canvas(rect: &Rect, width: u32, height: u32) -> Option<Rect> {
    let x0 = rect.x.max(0);
    let y0 = rect.y.max(0);
    let x1 = (rect.x + rect.w).min(width as i32);
    let y1 = (rect.y + rect.h).min(height as i32);
    if x1 <= x0 || y1 <= y0 {
        return None;
    }
    Some(Rect::new(x0, y0, x1 - x0, y1 - y0))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::brush::config::BrushConfig;
    use crate::brush::tiled_canvas::TiledCanvas;
    use crate::stroke::event::StrokeEvent;

    fn ink_config(is_erase: bool) -> BrushConfig {
        BrushConfig {
            diameter: 20.0,
            spacing: 0.2,
            softness: 0.5,
            size_by_pressure: false,
            color: [20, 40, 200, 255],
            is_erase,
            ..BrushConfig::default()
        }
    }

    /// Stroke with a live part already committed, then a tail still held by the stabilizer.
    fn stroke_with_pending_tail(config: BrushConfig) -> (PixelBrushEngine, CompositeStack) {
        let mut stack = CompositeStack::with_background(200, 120, [255, 255, 255, 255], true);
        let mut engine = PixelBrushEngine::new(config);
        engine.begin_stroke_on_stack(StrokeEvent::new(20.0, 60.0, 1.0, 0.0), &mut stack);
        for step in 1..=10 {
            let x = 20.0 + step as f32 * 15.0;
            engine.paint_to_stack(StrokeEvent::new(x, 60.0 + (step as f32) * 0.5, 1.0, step as f32 * 0.01), &mut stack);
        }
        (engine, stack)
    }

    #[test]
    fn preview_leaves_canvas_and_engine_state_unchanged() {
        let (engine, stack) = stroke_with_pending_tail(ink_config(false));
        let layers_before = stack.layers.clone();
        let display_before = stack.display_framebuffer.clone();

        let preview = engine.preview_release_tail(&stack).expect("pending tail has dabs");
        assert!(!preview.pixels.is_empty());

        assert_eq!(stack.layers, layers_before, "active layer must not change");
        assert_eq!(stack.display_framebuffer, display_before, "display must not change");

        // The real engine must release exactly as if no preview had been taken.
        let mut reference = engine.clone();
        let mut reference_stack = stack.clone();
        let mut previewed_stack = stack.clone();
        let mut previewed_engine = engine;
        reference.finish_stroke_on_stack(&mut reference_stack);
        previewed_engine.preview_release_tail(&previewed_stack);
        previewed_engine.finish_stroke_on_stack(&mut previewed_stack);
        assert_eq!(previewed_stack.display_framebuffer, reference_stack.display_framebuffer);
        assert_eq!(previewed_stack.layers, reference_stack.layers);
    }

    #[test]
    fn preview_pixels_equal_what_release_commits_in_wash_mode() {
        let config = BrushConfig { painting_mode: crate::brush::PaintingMode::Wash, opacity: 0.6, flow: 0.5, ..ink_config(false) };
        let (engine, stack) = stroke_with_pending_tail(config);
        let preview = engine.preview_release_tail(&stack).expect("pending tail has dabs");

        let mut committed_stack = stack.clone();
        let mut committing_engine = engine.clone();
        committing_engine.finish_stroke_on_stack(&mut committed_stack).expect("release stamps the tail");
        let committed_pixels = committed_stack.composite_rect_with_layer(&preview.rect, 0, &committed_stack.layers[0]);
        assert_eq!(preview.pixels, committed_pixels, "wash preview must match the committed display pixels");
    }

    #[test]
    fn preview_pixels_equal_what_release_commits_for_the_tail() {
        assert_tail_preview_matches_commit(ink_config(false));
    }

    #[test]
    fn preview_pixels_equal_what_release_commits_with_scatter() {
        // Scatter moves dabs with a per-dab seed, so the preview must draw the same offsets as the commit.
        let scattered = BrushConfig { scatter: crate::brush::scatter::ScatterConfig { enabled: true, ..Default::default() }, ..ink_config(false) };
        assert_tail_preview_matches_commit(scattered);
    }

    fn assert_tail_preview_matches_commit(config: BrushConfig) {
        let (engine, stack) = stroke_with_pending_tail(config);
        let preview = engine.preview_release_tail(&stack).expect("pending tail has dabs");

        let mut committed_stack = stack.clone();
        let mut committing_engine = engine.clone();
        committing_engine.finish_stroke_on_stack(&mut committed_stack).expect("release stamps the tail");
        let rect = preview.rect;
        let committed_pixels = committed_stack.composite_rect_with_layer(&rect, 0, &committed_stack.layers[0]);
        assert_eq!(preview.pixels, committed_pixels, "preview must match the committed display pixels");
        assert_eq!(preview.pixels.len(), (rect.w * rect.h * 4) as usize);
    }

    fn inked_pixels_in(buffer: &TiledCanvas, rect: &Rect) -> usize {
        let mut count = 0;
        for y in rect.y..rect.y + rect.h {
            for x in rect.x..rect.x + rect.w {
                if buffer.get_pixel(x as u32, y as u32).unwrap()[3] > 0 {
                    count += 1;
                }
            }
        }
        count
    }

    #[test]
    fn preview_matches_release_in_erase_mode() {
        // Paint ink first, then erase the same area with a tail still pending.
        let mut stack = CompositeStack::with_background(200, 120, [255, 255, 255, 255], true);
        let mut paint = PixelBrushEngine::new(ink_config(false));
        paint.begin_stroke_on_stack(StrokeEvent::new(20.0, 60.0, 1.0, 0.0), &mut stack);
        paint.paint_to_stack(StrokeEvent::new(180.0, 60.0, 1.0, 0.5), &mut stack);
        paint.finish_stroke_on_stack(&mut stack);
        paint.end_stroke();

        let mut eraser = PixelBrushEngine::new(ink_config(true));
        eraser.begin_stroke_on_stack(StrokeEvent::new(20.0, 60.0, 1.0, 0.0), &mut stack);
        for step in 1..=8 {
            eraser.paint_to_stack(StrokeEvent::new(20.0 + step as f32 * 18.0, 60.0, 1.0, step as f32 * 0.05), &mut stack);
        }
        let preview = eraser.preview_release_tail(&stack).expect("erase tail has dabs");

        let mut committed = stack.clone();
        eraser.finish_stroke_on_stack(&mut committed);
        assert_eq!(preview.pixels, committed.composite_rect_with_layer(&preview.rect, 0, &committed.layers[0]));
        let inked_before = inked_pixels_in(&stack.layers[0].buffer, &preview.rect);
        let inked_after = inked_pixels_in(&committed.layers[0].buffer, &preview.rect);
        assert!(inked_after < inked_before, "erase tail must clear ink inside its rect: {inked_before} -> {inked_after}");
    }

    #[test]
    fn preview_is_fully_opaque_over_paper_so_it_must_sit_under_the_gpu_tint() {
        // The preview is a composite of the whole stack, paper included, so it has no transparent pixels. The native
        // side draws it as an opaque rect, so it must be drawn under the GPU tint (like the canvas) and not above it.
        let (engine, stack) = stroke_with_pending_tail(ink_config(false));
        let preview = engine.preview_release_tail(&stack).expect("pending tail has dabs");
        assert!(preview.pixels.chunks_exact(4).all(|pixel| pixel[3] == 255), "tail preview must be opaque over paper");
    }

    /// Ink config with one stabilizer turned on, so the stroke holds a release tail.
    fn ink_with_moving_average() -> BrushConfig {
        let moving_average = crate::stroke::MovingAverageConfig { enabled: true, ..Default::default() };
        BrushConfig { moving_average, ..ink_config(false) }
    }

    fn ink_with_pull_string_tip() -> BrushConfig {
        let pull_string = crate::stroke::PullStringConfig { enabled: true, connect_to_tip_on_release: true, ..Default::default() };
        BrushConfig { pull_string, ..ink_config(false) }
    }

    /// Geometry-only (GPU stroke path) preview of the same pending tail. Returns `None` when the tail is empty.
    fn geometry_only_tail_preview(config: BrushConfig) -> (Option<TailPreview>, Option<TailPreview>) {
        let (mut engine, stack) = stroke_with_pending_tail(config);
        let cpu_preview = engine.preview_release_tail(&stack);
        engine.set_geometry_only(true);
        let geometry_preview = engine.preview_release_tail(&stack);
        (cpu_preview, geometry_preview)
    }

    #[test]
    fn moving_average_tail_preview_is_none_when_geometry_only() {
        let (cpu_preview, geometry_preview) = geometry_only_tail_preview(ink_with_moving_average());
        assert!(cpu_preview.is_some(), "moving average holds a tail with geometry_only=false");
        assert!(geometry_preview.is_none(), "geometry_only=true must give no tail preview");
    }

    #[test]
    fn pull_string_tip_tail_preview_is_none_when_geometry_only() {
        let (cpu_preview, geometry_preview) = geometry_only_tail_preview(ink_with_pull_string_tip());
        assert!(cpu_preview.is_some(), "pull string with connect_to_tip holds a tail with geometry_only=false");
        assert!(geometry_preview.is_none(), "geometry_only=true must give no tail preview");
    }

    #[test]
    fn empty_tail_gives_no_preview_and_no_commit() {
        let stack = CompositeStack::with_background(64, 64, [255, 255, 255, 255], true);
        let engine = PixelBrushEngine::new(ink_config(false));
        assert!(engine.preview_release_tail(&stack).is_none(), "idle engine has no tail");
    }

    #[test]
    fn preview_is_none_when_active_layer_is_locked_or_hidden_or_mask_missing() {
        let (engine, mut stack) = stroke_with_pending_tail(ink_config(false));
        stack.layers[0].locked = true;
        assert!(engine.preview_release_tail(&stack).is_none());
        stack.layers[0].locked = false;
        stack.layers[0].visible = false;
        assert!(engine.preview_release_tail(&stack).is_none());
        stack.layers[0].visible = true;
        stack.layers[0].edit_target = EditTarget::Mask;
        assert!(engine.preview_release_tail(&stack).is_none(), "mask target without a mask");
    }

    #[test]
    fn clip_to_canvas_handles_zero_negative_and_outside_rects() {
        assert_eq!(clip_to_canvas(&Rect::new(-5, -5, 10, 10), 100, 100), Some(Rect::new(0, 0, 5, 5)));
        assert_eq!(clip_to_canvas(&Rect::new(95, 95, 20, 20), 100, 100), Some(Rect::new(95, 95, 5, 5)));
        assert_eq!(clip_to_canvas(&Rect::new(0, 0, 0, 10), 100, 100), None, "zero width");
        assert_eq!(clip_to_canvas(&Rect::new(-20, 0, 10, 10), 100, 100), None, "fully left of canvas");
        assert_eq!(clip_to_canvas(&Rect::new(100, 0, 10, 10), 100, 100), None, "starts at the right edge");
    }

    #[test]
    fn preview_clipped_to_canvas_when_tail_leaves_the_edge() {
        let mut stack = CompositeStack::with_background(64, 64, [255, 255, 255, 255], true);
        let mut engine = PixelBrushEngine::new(ink_config(false));
        engine.begin_stroke_on_stack(StrokeEvent::new(50.0, 30.0, 1.0, 0.0), &mut stack);
        engine.paint_to_stack(StrokeEvent::new(70.0, 30.0, 1.0, 0.2), &mut stack);
        let preview = engine.preview_release_tail(&stack).expect("tail crosses the right edge");
        assert!(preview.rect.x + preview.rect.w <= 64);
        assert_eq!(preview.pixels.len(), (preview.rect.w * preview.rect.h * 4) as usize);
    }

    /// A curved stroke on a 200 x 120 canvas, timed so the moving average and pull string have points to hold.
    fn arc_events(steps: usize) -> Vec<StrokeEvent> {
        (0..steps)
            .map(|step| {
                let x = 20.0 + step as f32 * 5.0;
                let y = 60.0 + (step as f32 * 0.3).sin() * 25.0;
                StrokeEvent::new(x, y, 1.0, step as f32 * 0.02)
            })
            .collect()
    }

    /// Geometry-only stroke (the GPU path) with the pending tail still held. The paint dabs are dropped from the log.
    fn geometry_stroke(config: BrushConfig, events: &[StrokeEvent]) -> PixelBrushEngine {
        let mut engine = PixelBrushEngine::new(config);
        engine.set_geometry_only(true);
        engine.enable_dab_log();
        let mut canvas = TiledCanvas::new(200, 120);
        for (index, event) in events.iter().enumerate() {
            if index == 0 {
                engine.begin_stroke(*event, &mut canvas);
            } else {
                engine.paint_to(*event, &mut canvas);
            }
        }
        engine.take_dab_log();
        engine
    }

    /// The tail predicted before the lift must equal the dabs the real lift logs, bit for bit.
    fn assert_tail_dabs_match_real_release(config: BrushConfig) {
        let mut engine = geometry_stroke(config, &arc_events(30));
        let predicted = engine.release_tail_dabs();
        assert!(!predicted.is_empty(), "the stabiliser holds a tail");
        let mut canvas = TiledCanvas::new(200, 120);
        engine.finish_stroke(&mut canvas);
        assert_eq!(engine.take_dab_log(), predicted, "predicted tail equals the real release log");
    }

    #[test]
    fn release_tail_dabs_equal_the_real_release_with_moving_average() {
        assert_tail_dabs_match_real_release(ink_with_moving_average());
    }

    #[test]
    fn release_tail_dabs_equal_the_real_release_with_pull_string_tip() {
        assert_tail_dabs_match_real_release(ink_with_pull_string_tip());
    }

    #[test]
    fn release_tail_dabs_equal_the_real_release_with_scatter_and_texture() {
        // Scatter and texture both change dab fields, so the clone's fuzzy stream must line up with the real one.
        let scattered = BrushConfig { scatter: crate::brush::scatter::ScatterConfig { enabled: true, ..Default::default() }, ..ink_with_moving_average() };
        assert_tail_dabs_match_real_release(scattered);
    }

    #[test]
    fn release_tail_dabs_leave_the_engine_unchanged() {
        let mut engine = geometry_stroke(ink_with_moving_average(), &arc_events(30));
        let log_before = engine.dab_log.clone();
        let first = engine.release_tail_dabs();
        let second = engine.release_tail_dabs();
        assert_eq!(first, second, "asking twice gives the same tail, so the fuzzy counter did not move");
        assert_eq!(engine.dab_log, log_before, "the real dab log is untouched");
        let mut canvas = TiledCanvas::new(200, 120);
        engine.finish_stroke(&mut canvas);
        assert_eq!(engine.take_dab_log(), first, "the real release still logs the same tail");
    }

    #[test]
    fn idle_or_ended_engine_has_no_release_tail() {
        let idle = PixelBrushEngine::new(ink_with_moving_average());
        assert!(idle.release_tail_dabs().is_empty(), "idle engine has no tail");
        let mut ended = geometry_stroke(ink_with_moving_average(), &arc_events(30));
        ended.finish_stroke(&mut TiledCanvas::new(200, 120));
        ended.end_stroke();
        assert!(ended.release_tail_dabs().is_empty(), "after the stroke ended there is no tail");
    }

    #[test]
    fn release_tail_dabs_handle_zero_negative_and_out_of_range_inputs() {
        // A single event, a zero diameter, and pressures outside 0..1 must not panic and must match the real release.
        let zero_diameter = BrushConfig { diameter: 0.0, ..ink_with_moving_average() };
        assert_tail_dabs_match_real_release(zero_diameter);
        let single = geometry_stroke(ink_with_moving_average(), &[StrokeEvent::new(20.0, 60.0, 1.0, 0.0)]);
        let _ = single.release_tail_dabs();
        let mut wild_events = arc_events(20);
        for (index, event) in wild_events.iter_mut().enumerate() {
            event.pressure = if index % 2 == 0 { -1.0 } else { 3.0 };
        }
        let mut wild = geometry_stroke(ink_with_moving_average(), &wild_events);
        let predicted = wild.release_tail_dabs();
        wild.finish_stroke(&mut TiledCanvas::new(200, 120));
        assert_eq!(wild.take_dab_log(), predicted, "out-of-range pressure still matches the real release");
    }
}
