//! The release tail stays on the display across flushes until it is replaced or removed. Needs a GPU adapter; prints and
//! returns early without one, so CI without Metal skips it.

use sketch_core::brush::PaintingMode;
use sketch_core::stroke::MovingAverageConfig;
use sketch_core::{BrushConfig, CanvasView, PixelBrushEngine, StrokeEvent};
use sketch_gpu::{gpu_dab_from_record, request_device, GpuBrushRenderer, GpuDab, StrokeSettings};

const SIZE: u32 = 96;
const EVENTS: usize = 40;
/// The tail is the one after this event. The events after it are real dabs that must not erase it.
const TAIL_AT: usize = 20;

fn config() -> BrushConfig {
    let moving_average = MovingAverageConfig { enabled: true, window_ms: 460.0, ..Default::default() };
    BrushConfig { diameter: 14.0, spacing: 0.2, softness: 0.4, antialias: true, opacity: 0.7, flow: 0.8, painting_mode: PaintingMode::Wash, moving_average, ..BrushConfig::default() }
}

fn event(step: usize) -> StrokeEvent {
    let t = step as f32;
    StrokeEvent::new(12.0 + t * 1.7, 40.0 + (t * 0.3).sin() * 14.0, 0.4 + 0.6 * (t / EVENTS as f32), t * 0.012)
}

/// Per event: the real dabs it paints, and the release tail that lifting the pen after it would stamp.
struct Frames {
    real: Vec<Vec<GpuDab>>,
    tail: Vec<Vec<GpuDab>>,
}

fn frames(config: &BrushConfig) -> Frames {
    let mut engine = PixelBrushEngine::new(config.clone());
    engine.set_stroke_seed(7);
    engine.enable_dab_log();
    let mut scratch = CanvasView::new(0, 0);
    let mut out = Frames { real: Vec::new(), tail: Vec::new() };
    for step in 0..EVENTS {
        if step == 0 {
            engine.begin_stroke(event(step), &mut scratch);
        } else {
            engine.paint_to(event(step), &mut scratch);
        }
        out.real.push(engine.take_dab_log().iter().filter_map(|record| gpu_dab_from_record(record, config)).collect());
        out.tail.push(engine.release_tail_dabs().iter().filter_map(|record| gpu_dab_from_record(record, config)).collect());
    }
    out
}

fn renderer(config: &BrushConfig) -> Option<GpuBrushRenderer> {
    let (device, queue, _) = match request_device() {
        Ok(found) => found,
        Err(error) => {
            eprintln!("skipping tail persistence test: {error}");
            return None;
        }
    };
    let mut renderer = GpuBrushRenderer::new(device, queue, SIZE, SIZE);
    renderer.begin_stroke(&StrokeSettings { alpha_locked: false, painting: sketch_core::brush::PaintingMode::Wash, erase: false, blend_mode: sketch_core::brush::ColorBlendMode::Normal, opacity: config.opacity, color: config.color, texture: None, image_tip: None }).expect("begin stroke");
    Some(renderer)
}

/// Queues the dabs for one frame and flushes it. `tail` is the tail to show, or `None` to leave the tail call out.
fn frame(renderer: &mut GpuBrushRenderer, real: &[GpuDab], tail: Option<&[GpuDab]>) {
    renderer.queue_dabs(real);
    if let Some(tail) = tail {
        renderer.queue_tail_dabs(tail);
    }
    renderer.flush_frame();
}

#[test]
fn tail_stays_until_replaced_or_removed() {
    let config = config();
    let frames = frames(&config);
    let tail = &frames.tail[TAIL_AT];
    assert!(!tail.is_empty(), "the moving average must hold a tail after event {TAIL_AT}");
    // `shown` gets the tail; `control` gets the same tail re-sent every frame; `plain` never sees a tail.
    let (Some(mut shown), Some(mut control), Some(mut plain)) = (renderer(&config), renderer(&config), renderer(&config)) else { return };
    for step in 0..=TAIL_AT {
        frame(&mut shown, &frames.real[step], Some(&frames.tail[step]));
        frame(&mut control, &frames.real[step], Some(&frames.tail[step]));
        frame(&mut plain, &frames.real[step], None);
    }
    let with_tail = shown.read_display();
    assert_eq!(with_tail, control.read_display());
    assert_ne!(with_tail, plain.read_display(), "the tail must be visible before the idle flushes");

    // Idle flushes with nothing queued: no work, no change, the tail stays on the display.
    for _ in 0..3 {
        assert_eq!(shown.flush_frame(), None);
        frame(&mut control, &[], Some(tail));
    }
    assert_eq!(shown.read_display(), with_tail, "an idle flush erased the tail");
    assert_eq!(shown.read_display(), control.read_display());

    // Real dabs with no new tail call: the tail is redrawn on top of them.
    for step in TAIL_AT + 1..TAIL_AT + 4 {
        frame(&mut shown, &frames.real[step], None);
        frame(&mut control, &frames.real[step], Some(tail));
        frame(&mut plain, &frames.real[step], None);
        assert_eq!(shown.read_display(), control.read_display(), "real dabs at event {step} dropped the tail");
        assert_ne!(shown.read_display(), plain.read_display());
    }

    // An empty tail removes it: the display matches the one with no tail at all.
    frame(&mut shown, &[], Some(&[]));
    frame(&mut control, &[], Some(&[]));
    assert_eq!(shown.read_display(), plain.read_display(), "an empty tail left the tail on the display");
    assert_eq!(control.read_display(), plain.read_display());
}

#[test]
fn new_stroke_shows_no_old_tail() {
    let config = config();
    let frames = frames(&config);
    let Some(mut used) = renderer(&config) else { return };
    let Some(mut fresh) = renderer(&config) else { return };
    // `fresh` gets the old stroke's real dabs but never a tail: that is the committed layer the new stroke starts from.
    for step in 0..=TAIL_AT {
        frame(&mut used, &frames.real[step], Some(&frames.tail[step]));
        frame(&mut fresh, &frames.real[step], None);
    }
    assert_ne!(used.read_display(), fresh.read_display(), "the old tail must be on the display before the new stroke");

    used.begin_stroke(&StrokeSettings { alpha_locked: false, painting: sketch_core::brush::PaintingMode::Wash, erase: false, blend_mode: sketch_core::brush::ColorBlendMode::Normal, opacity: config.opacity, color: config.color, texture: None, image_tip: None }).expect("begin stroke");
    fresh.begin_stroke(&StrokeSettings { alpha_locked: false, painting: sketch_core::brush::PaintingMode::Wash, erase: false, blend_mode: sketch_core::brush::ColorBlendMode::Normal, opacity: config.opacity, color: config.color, texture: None, image_tip: None }).expect("begin stroke");
    assert_eq!(used.flush_frame(), None);
    assert!(used.read_display() == fresh.read_display(), "a new stroke showed the old tail");

    // Real dabs of the new stroke with no tail call must not bring the old tail back either.
    for step in 0..3 {
        frame(&mut used, &frames.real[step], None);
        frame(&mut fresh, &frames.real[step], None);
    }
    assert!(used.read_display() == fresh.read_display(), "the old tail came back with the new stroke's dabs");
}
