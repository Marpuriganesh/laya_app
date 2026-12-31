//! Paints a loaded brush along a validated stroke through the app's engine path.
//!
//! Mirrors `native_overlay.m` and `brush_commands.rs`: the pressure LUT is applied to the input
//! pressure before the engine sees it (index `round(p * 255)`), time is stroke-relative via
//! `stroke_event_time_seconds`, and the stroke runs begin / paint / finish on a `CompositeStack`.

use std::time::Instant;

use serde::Serialize;
use sketch_core::brush::kpp::CurvePoint;
use sketch_core::brush::preset_load::curve_lut;
use sketch_core::stroke::{apply_pressure_lut, stroke_event_time_seconds};
use sketch_core::brush::preset_load::LoadedBrush;
use sketch_core::{BrushConfig, CompositeStack, DabRecord, PixelBrushEngine, StrokeEvent};

use crate::stroke_file::{InputEvent, StrokeFile};

/// One dab as the engine stamped it, tagged with the event that produced it.
#[derive(Debug, Clone, Copy, Serialize)]
pub struct DabRow {
    pub event_index: usize,
    pub x: f32,
    pub y: f32,
    pub time: f32,
    pub pressure: f32,
    pub diameter: f32,
    pub opacity: f32,
    pub flow: f32,
    pub angle_radians: f32,
    pub aspect_ratio: f32,
}

/// Timing and input for one engine call: begin, one paint per later event, or finish.
#[derive(Debug, Clone, Serialize)]
pub struct EventRow {
    pub index: usize,
    pub phase: &'static str,
    pub x: f32,
    pub y: f32,
    /// File time in seconds, as given.
    pub t: f64,
    /// Pressure from the file.
    pub pressure_input: f32,
    /// Pressure after the pressure curve, the value the engine received. Equal to input when no curve.
    pub pressure_engine: f32,
    pub dab_count: usize,
    pub ms: f64,
}

/// Everything one paint run produced.
pub struct PaintOutcome {
    pub width: u32,
    pub height: u32,
    /// RGBA8 composite of the stroke over white paper, as the app shows it.
    pub pixels: Vec<u8>,
    pub events: Vec<EventRow>,
    pub dabs: Vec<DabRow>,
    pub total_ms: f64,
}

/// Applies the stroke file's overrides to the brush's config. Absent keys keep the brush's value,
/// and stabilizers always come from the stroke file.
pub fn configure(mut config: BrushConfig, stroke: &StrokeFile) -> BrushConfig {
    if let Some(size) = stroke.size {
        config.diameter = size;
    }
    if let Some(color) = stroke.color {
        config.color = color;
    }
    config.moving_average = stroke.moving_average;
    config.pull_string = stroke.pull_string;
    config
}

/// Paints the stroke. An unsupported engine paints nothing and returns a blank canvas.
pub fn paint(brush: &LoadedBrush, stroke: &StrokeFile) -> PaintOutcome {
    let mut stack = CompositeStack::with_background(stroke.width, stroke.height, [255, 255, 255, 255], true);
    let mut outcome = PaintOutcome { width: stroke.width, height: stroke.height, pixels: Vec::new(), events: Vec::new(), dabs: Vec::new(), total_ms: 0.0 };
    if brush.engine_supported {
        let lut = stroke.pressure_curve.as_ref().map(|points| {
            let knots: Vec<CurvePoint> = points.iter().map(|&(input, output)| CurvePoint::new(input, output)).collect();
            curve_lut(&knots)
        });
        let mut engine = PixelBrushEngine::new(configure(brush.config.clone(), stroke));
        paint_stroke_into(&mut engine, &mut stack, lut, stroke, &mut outcome);
    }
    outcome.pixels = stack.get_display_pixels().to_vec();
    outcome
}

/// Runs one stroke (begin, paint per event, finish) on an existing engine and stack, with the
/// seed and dab log handled here. `lut` is applied to each input pressure, as the native overlay does.
pub fn paint_stroke_into(
    engine: &mut PixelBrushEngine,
    stack: &mut CompositeStack,
    lut: Option<[f32; 256]>,
    stroke: &StrokeFile,
    outcome: &mut PaintOutcome,
) {
    engine.set_stroke_seed(stroke.seed);
    engine.enable_dab_log();
    let mut run = Run { engine, stack, lut, outcome };
    run.paint_stroke(stroke);
    run.engine.disable_dab_log();
}

/// Mutable state for one run. `lut` is the pressure curve, applied once here as `native_overlay.m` does.
struct Run<'a> {
    engine: &'a mut PixelBrushEngine,
    stack: &'a mut CompositeStack,
    lut: Option<[f32; 256]>,
    outcome: &'a mut PaintOutcome,
}

impl Run<'_> {
    fn paint_stroke(&mut self, stroke: &StrokeFile) {
        let start_t = stroke.events[0].t;
        for (index, input) in stroke.events.iter().enumerate() {
            let pressure_engine = self.engine_pressure(input.pressure);
            let time = stroke_event_time_seconds(input.t, start_t);
            let event = StrokeEvent::with_tilt(input.x, input.y, pressure_engine, time, input.tilt_x, input.tilt_y);
            let phase = if index == 0 { "begin" } else { "paint" };
            let start = Instant::now();
            if index == 0 {
                self.engine.begin_stroke_on_stack(event, self.stack);
            } else {
                self.engine.paint_to_stack(event, self.stack);
            }
            self.record(EventRow::new(index, phase, input, pressure_engine), start);
        }
        self.finish(stroke.events.len(), stroke.events[stroke.events.len() - 1]);
    }

    fn engine_pressure(&self, pressure: f32) -> f32 {
        self.lut.as_ref().map_or(pressure, |lut| apply_pressure_lut(lut, pressure))
    }

    fn finish(&mut self, index: usize, last: InputEvent) {
        let start = Instant::now();
        self.engine.finish_stroke_on_stack(self.stack);
        self.engine.end_stroke();
        let pressure_engine = self.engine_pressure(last.pressure);
        self.record(EventRow::new(index, "finish", &last, pressure_engine), start);
    }

    /// Stores the call's timing and moves the dabs taken from the engine's log into the outcome.
    fn record(&mut self, mut row: EventRow, start: Instant) {
        let taken = self.engine.take_dab_log();
        row.ms = start.elapsed().as_secs_f64() * 1000.0;
        row.dab_count = taken.len();
        self.outcome.total_ms += row.ms;
        self.outcome.dabs.extend(taken.into_iter().map(|dab| dab_row(row.index, dab)));
        self.outcome.events.push(row);
    }
}

impl EventRow {
    fn new(index: usize, phase: &'static str, input: &InputEvent, pressure_engine: f32) -> Self {
        Self {
            index,
            phase,
            x: input.x,
            y: input.y,
            t: input.t,
            pressure_input: input.pressure,
            pressure_engine,
            dab_count: 0,
            ms: 0.0,
        }
    }
}

fn dab_row(event_index: usize, dab: DabRecord) -> DabRow {
    DabRow {
        event_index,
        x: dab.x,
        y: dab.y,
        time: dab.time,
        pressure: dab.pressure,
        diameter: dab.diameter,
        opacity: dab.opacity,
        flow: dab.flow,
        angle_radians: dab.angle_radians,
        aspect_ratio: dab.aspect_ratio,
    }
}
