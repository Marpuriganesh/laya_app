use std::cell::Cell;
use crate::brush::blitter::CanvasBlitter;
use crate::brush::pixel_surface::PixelSurface;
use crate::brush::config::BrushConfig;
use crate::brush::fuzzy::{FuzzyDab, FuzzyStream};
use crate::brush::rasterizer::MaskRasterizer;
use crate::brush::rect::Rect;
use crate::brush::wash::WashStroke;
use crate::brush::speed_smoother::KritaSpeedSmoother;

/// Krita `checkSizeTooSmall` (kis_paintop_utils.h): dabs under 0.01 px are not painted. Sizes are
/// not floored at 1 px, so sub-pixel dabs keep their size.
const MIN_DAB_DIAMETER_PX: f32 = 0.01;

/// Krita drawing-angle state between dabs: the last painted dab position and the angle it was given.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
struct DabDirection {
    last_position: Option<(f32, f32)>,
    last_angle: f32,
}
use crate::brush::PaintingMode;
use crate::composite::{CompositeStack, EditTarget};
use crate::stroke::event::StrokeEvent;
use crate::stroke::trajectory::MIN_DAB_SPACING_PX;
use crate::stroke::moving_average::MovingAverageStabilizer;
use crate::stroke::pull_string::PullStringStabilizer;
use crate::stroke::trajectory::StrokeTrajectory;

/// Krita `KisBrush::hotSpot`: the smallest brush mask is one pixel wide. Smaller dabs still use this footprint.
const MIN_MASK_DIAMETER_PX: f32 = 1.0;

/// The values one dab was stamped with, as the engine actually used them.
/// `x`, `y`, `time` and `pressure` are the input event's values, before jitter.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DabRecord {
    pub x: f32,
    pub y: f32,
    /// Stroke-relative event time in seconds.
    pub time: f32,
    /// Input pressure after the LUT was applied by the caller, in `[0, 1]`.
    pub pressure: f32,
    /// Final dab diameter in pixels.
    pub diameter: f32,
    /// Combined per-dab alpha multiplier (flow x opacity x pressure or dynamics factors).
    pub opacity: f32,
    /// Effective flow scalar (`config.flow` x flow dynamics factor).
    pub flow: f32,
    /// Tip rotation in radians, including angle dynamics.
    pub angle_radians: f32,
    /// Ellipse aspect ratio used for this dab (1.0 for image tips).
    pub aspect_ratio: f32,
    /// Mask origin: the pre-jitter top-left the tip mask and texture were generated at (canvas pixels).
    pub mask_x: i32,
    pub mask_y: i32,
    /// Blit origin: where the mask is composited, after jitter. Equal to `mask_x/y` without jitter.
    pub blit_x: i32,
    pub blit_y: i32,
    /// Sub-pixel centre of the dab inside its mask box, from `mask_x/y`: the mask samples at `(i + 0.5) - sub`.
    pub sub_x: f32,
    pub sub_y: f32,
    /// Effective softness after dynamics, in `[0, 1]`.
    pub softness: f32,
    /// Texture strength after dynamics, `(strength x dynamic)` clamped to `[0, 1]`. Zero when there is no texture.
    pub texture_strength: f32,
}

/// Out of line and marked cold so the logging code stays off the hot dab path when the log is disabled.
#[cold]
#[inline(never)]
fn push_dab_record(log: &mut Vec<DabRecord>, record: DabRecord) {
    log.push(record);
}

/// Orchestrates stroke stepping along midpoint quadratic Bézier splines,
/// analytical dab mask generation, and canvas blitting.
/// Canvas point in window points (the unit Krita speed uses): canvas pixels divided by canvas pixels per window point.
fn window_point(event: StrokeEvent, canvas_px_per_point: f32) -> (f64, f64) {
    ((event.x / canvas_px_per_point) as f64, (event.y / canvas_px_per_point) as f64)
}

#[derive(Debug, Clone)]
pub struct PixelBrushEngine {
    pub config: BrushConfig,
    pub trajectory: StrokeTrajectory,
    pub moving_average: MovingAverageStabilizer,
    pub pull_string: PullStringStabilizer,
    pub rasterizer: MaskRasterizer,
    pub tip_rasterizer: crate::brush::tip::BrushTipRasterizer,
    pub blitter: CanvasBlitter,
    pub alpha_locked: bool,
    pub active_vector_events: Vec<StrokeEvent>,
    pub current_velocity: f32,
    /// Canvas pixels per window point under the current view. Velocity is measured in window points, so
    /// the size and velocity sensors do not depend on zoom (Krita measures speed in view pixels).
    pub canvas_px_per_point: f32,
    /// Krita-style speed estimate (window points per second). Fed by every raw event.
    pub speed_smoother: KritaSpeedSmoother,
    pub total_distance: f32,
    pub current_stroke_direction: f32,
    pub initial_stroke_direction: f32,
    pub has_initial_direction: bool,
    prev_raw_event: Option<StrokeEvent>,
    /// Last event that reached the trajectory. Drawing angle is measured on it, so the rotation follows the drawn path.
    prev_stabilized_event: Option<StrokeEvent>,
    scratch_mask: Vec<u8>,
    /// Coverage and pre-stroke pixels for `PaintingMode::Wash`. Cleared at each stroke start.
    pub wash: WashStroke,
    /// Per-dab observer log. `None` (the default) records nothing and allocates nothing.
    pub dab_log: Option<Vec<DabRecord>>,
    /// Geometry-only mode: dabs are computed and logged, but no mask, texture or blit is produced. The canvas is
    /// not touched and no dirty rect is returned. Same dynamics and spacing code as painting.
    geometry_only: bool,
    /// Seed for Krita fuzzy sensors. Set it with `set_stroke_seed` before `begin_stroke`. Same seed, same stroke.
    pub stroke_seed: u64,
    /// Index of the next dab in the current stroke. Cell so the spacing and paint closures can share it.
    dab_counter: Cell<u64>,
    /// Dynamic part of the last dab's rotation (radians), so the brush cursor can follow it. Zero without angle dynamics.
    live_dab_angle_delta: Cell<f32>,
    /// Krita drawing-angle state: last painted dab position and its angle (KisDistanceInformation lastPosition / lastAngle).
    dab_direction: Cell<DabDirection>,
}

impl PixelBrushEngine {
    /// Constructs a new `PixelBrushEngine` with the given brush configuration.
    pub fn new(config: BrushConfig) -> Self {
        Self {
            config,
            trajectory: StrokeTrajectory::new(),
            moving_average: MovingAverageStabilizer::new(),
            pull_string: PullStringStabilizer::new(),
            rasterizer: MaskRasterizer::new(),
            tip_rasterizer: crate::brush::tip::BrushTipRasterizer::new(),
            blitter: CanvasBlitter::new(),
            alpha_locked: false,
            active_vector_events: Vec::with_capacity(512),
            current_velocity: 0.0,
            canvas_px_per_point: 1.0,
            speed_smoother: KritaSpeedSmoother::new(),
            total_distance: 0.0,
            current_stroke_direction: 0.0,
            initial_stroke_direction: 0.0,
            has_initial_direction: false,
            prev_raw_event: None,
            prev_stabilized_event: None,
            scratch_mask: Vec::with_capacity(4096),
            wash: WashStroke::default(),
            dab_log: None,
            geometry_only: false,
            stroke_seed: 0,
            dab_counter: Cell::new(0),
            live_dab_angle_delta: Cell::new(0.0),
            dab_direction: Cell::new(DabDirection::default()),
        }
    }

    /// Sets the zoom used for velocity: canvas pixels per window point. A non-finite or non-positive value means 1.0.
    pub fn set_canvas_px_per_point(&mut self, canvas_px_per_point: f32) {
        self.canvas_px_per_point = if canvas_px_per_point.is_finite() && canvas_px_per_point > 0.0 { canvas_px_per_point } else { 1.0 };
    }

    /// Sets the seed for fuzzy sensors. Call before `begin_stroke`; the seed applies to the next stroke.
    pub fn set_stroke_seed(&mut self, seed: u64) {
        self.stroke_seed = seed;
    }

    /// Fuzzy context for the dab the trajectory is about to yield, without advancing the counter.
    /// Spacing is computed with this, before the dab it leads to is painted.
    fn peek_fuzzy(stroke_seed: u64, dab_counter: &Cell<u64>) -> FuzzyDab {
        FuzzyDab::new(stroke_seed, dab_counter.get())
    }

    /// Fuzzy context for the dab being painted now, then advances the counter to the next dab.
    fn take_fuzzy(stroke_seed: u64, dab_counter: &Cell<u64>) -> FuzzyDab {
        let index = dab_counter.get();
        dab_counter.set(index.wrapping_add(1));
        FuzzyDab::new(stroke_seed, index)
    }

    /// Starts recording every dab the engine stamps. Recording stays on until `disable_dab_log`.
    pub fn enable_dab_log(&mut self) {
        self.dab_log.get_or_insert_with(Vec::new);
    }

    /// Stops recording and drops any records not yet taken.
    pub fn disable_dab_log(&mut self) {
        self.dab_log = None;
    }

    /// Returns the records since the last call and clears them. Empty when recording is off.
    pub fn take_dab_log(&mut self) -> Vec<DabRecord> {
        match self.dab_log.as_mut() {
            Some(log) => std::mem::take(log),
            None => Vec::new(),
        }
    }

    /// Switches geometry-only mode on or off. In this mode the engine logs every dab (needs `enable_dab_log`)
    /// without rasterising its mask or texture, and never writes the canvas. Dab positions, sizes and spacing
    /// match painting exactly, since both run the same code.
    pub fn set_geometry_only(&mut self, geometry_only: bool) {
        self.geometry_only = geometry_only;
    }

    /// Begins a new stroke at the given starting event, stamping an initial dab.
    pub fn begin_stroke(
        &mut self,
        start_event: StrokeEvent,
        canvas: &mut impl PixelSurface,
    ) -> Option<Rect> {
        let mut dirty: Option<Rect> = None;
        let config = &self.config;
        let tip_rasterizer = &self.tip_rasterizer;
        let blitter = &self.blitter;
        self.wash.clear();
        let scratch = &mut self.scratch_mask;
        let wash = &mut self.wash;
        let alpha_locked = self.alpha_locked;
        let dab_log = &mut self.dab_log;
        let live_angle_delta = &self.live_dab_angle_delta;
        let dab_direction = &self.dab_direction;
        let geometry_only = self.geometry_only;
        let stroke_seed = self.stroke_seed;
        let dab_counter = &self.dab_counter;
        dab_counter.set(0);
        self.dab_direction.set(DabDirection::default());

        self.current_velocity = 0.0;
        self.speed_smoother.clear();
        let start_window_point = window_point(start_event, self.canvas_px_per_point);
        self.speed_smoother.next_speed(start_window_point, start_event.time as f64);
        self.total_distance = 0.0;
        self.current_stroke_direction = 0.0;
        self.initial_stroke_direction = 0.0;
        self.has_initial_direction = false;
        self.prev_raw_event = Some(start_event);

        // Composable smoothing pipeline: Moving Average -> Pull String -> Trajectory
        let event_after_avg = self.moving_average.begin_stroke(start_event, &self.config.moving_average);
        let seed_event = self.pull_string.begin_stroke(event_after_avg, &self.config.pull_string);
        self.prev_stabilized_event = Some(seed_event);

        self.trajectory.begin_stroke(seed_event, |dab| {
            dirty = Self::paint_dab_impl(dab, config, tip_rasterizer, blitter, scratch, wash, canvas, 0.0, 0.0, 0.0, 0.0, alpha_locked, Self::take_fuzzy(stroke_seed, dab_counter), dab_log, live_angle_delta, dab_direction, geometry_only);
        });

        dirty
    }

    /// Paints from the current stroke trajectory to `next_event` using continuous
    /// Midpoint Quadratic Bézier Spline interpolation (C¹ smooth tangent continuity).
    pub fn paint_to(&mut self, next_event: StrokeEvent, canvas: &mut impl PixelSurface) -> Option<Rect> {
        // Speed in window points per second, Krita-smoothed. Window points keep it independent of zoom.
        let next_window_point = window_point(next_event, self.canvas_px_per_point);
        let velocity = self.speed_smoother.next_speed(next_window_point, next_event.time as f64) as f32;
        let dist_step = if let Some(p) = self.prev_raw_event {
            ((next_event.x - p.x).powi(2) + (next_event.y - p.y).powi(2)).sqrt()
        } else {
            0.0
        };
        self.current_velocity = velocity;
        self.total_distance += dist_step;
        self.prev_raw_event = Some(next_event);

        // Composable smoothing pipeline: Moving Average -> Pull String -> Trajectory
        let stabilized_event = self
            .moving_average
            .add_event(next_event, &self.config.moving_average)
            .and_then(|event_after_avg| self.pull_string.add_event(event_after_avg, &self.config.pull_string))?;
        self.update_drawing_direction(stabilized_event);

        let current_velocity = self.current_velocity;
        let current_distance = self.total_distance;
        let current_direction = self.current_stroke_direction;
        let initial_direction = self.initial_stroke_direction;

        let mut dirty_rect: Option<Rect> = None;
        let config = &self.config;
        let tip_rasterizer = &self.tip_rasterizer;
        let blitter = &self.blitter;
        let scratch = &mut self.scratch_mask;
        let wash = &mut self.wash;
        let alpha_locked = self.alpha_locked;
        let dab_log = &mut self.dab_log;
        let live_angle_delta = &self.live_dab_angle_delta;
        let dab_direction = &self.dab_direction;
        let geometry_only = self.geometry_only;
        let stroke_seed = self.stroke_seed;
        let dab_counter = &self.dab_counter;

        self.trajectory.add_event(
            stabilized_event,
            |dab| Self::compute_step_distance_impl(dab, config, current_velocity, current_distance, current_direction, initial_direction, Self::peek_fuzzy(stroke_seed, dab_counter)),
            |dab| {
                if let Some(r) = Self::paint_dab_impl(dab, config, tip_rasterizer, blitter, scratch, wash, canvas, current_velocity, current_distance, current_direction, initial_direction, alpha_locked, Self::take_fuzzy(stroke_seed, dab_counter), dab_log, live_angle_delta, dab_direction, geometry_only) {
                    dirty_rect = match dirty_rect {
                        None => Some(r),
                        Some(d) => Some(d.expand_to_include(Some(&r))),
                    };
                }
            },
        );

        dirty_rect
    }

    /// Krita `KisAlgebra2D::directionBetweenPoints` on dabs: the angle from the last dab to `(x, y)`, then records the dab.
    /// The first dab has no previous dab, so it takes the stroke heading. Coincident dabs (under 0.01 px apart)
    /// keep the last angle, since their heading is undefined.
    fn track_drawing_angle(dab_direction: &Cell<DabDirection>, x: f32, y: f32, first_dab_angle_rad: f32) -> f32 {
        let track = dab_direction.get();
        let angle = match track.last_position {
            Some((last_x, last_y)) if (x - last_x).hypot(y - last_y) > 0.01 => (y - last_y).atan2(x - last_x),
            Some(_) => track.last_angle,
            None => first_dab_angle_rad,
        };
        dab_direction.set(DabDirection { last_position: Some((x, y)), last_angle: angle });
        angle
    }

    /// Updates the drawing angle from the segment between the previous and the new trajectory event.
    /// Measuring on the stabilised path (not the raw pen) keeps the rotation on the path the dabs follow.
    /// A segment shorter than 0.01 px keeps the previous angle, since its heading is undefined.
    fn update_drawing_direction(&mut self, stabilized_event: StrokeEvent) {
        let Some(previous) = self.prev_stabilized_event.replace(stabilized_event) else {
            return;
        };
        let (dx, dy) = (stabilized_event.x - previous.x, stabilized_event.y - previous.y);
        if (dx * dx + dy * dy).sqrt() > 0.01 {
            let dir = dy.atan2(dx);
            self.current_stroke_direction = dir;
            if !self.has_initial_direction && self.total_distance > 1.0 {
                self.initial_stroke_direction = dir;
                self.has_initial_direction = true;
            }
        }
    }

    /// Paints an entire batch of coalesced pointer events received in a single frame.
    /// Returns the combined bounding dirty rectangle enclosing all stamped dabs.
    pub fn paint_coalesced_events(
        &mut self,
        events: &[StrokeEvent],
        canvas: &mut impl PixelSurface,
    ) -> Option<Rect> {
        let mut combined_dirty: Option<Rect> = None;

        for event in events {
            if let Some(dirty) = self.paint_to(*event, canvas) {
                combined_dirty = match combined_dirty {
                    None => Some(dirty),
                    Some(curr) => Some(curr.expand_to_include(Some(&dirty))),
                };
            }
        }

        combined_dirty
    }

    /// Finishes the stroke by stamping the final segment from the last midpoint to the final event.
    /// Resets smoothing filter state and cleanly completes the trajectory without artificial snap artifacts.
    pub fn finish_stroke(&mut self, canvas: &mut impl PixelSurface) -> Option<Rect> {
        let mut dirty_rect: Option<Rect> = None;
        let config = &self.config;
        let tip_rasterizer = &self.tip_rasterizer;
        let blitter = &self.blitter;
        let scratch = &mut self.scratch_mask;
        let wash = &mut self.wash;
        let alpha_locked = self.alpha_locked;
        let dab_log = &mut self.dab_log;
        let live_angle_delta = &self.live_dab_angle_delta;
        let dab_direction = &self.dab_direction;
        let geometry_only = self.geometry_only;
        let stroke_seed = self.stroke_seed;
        let dab_counter = &self.dab_counter;

        // If pull string stabilizer has connect_to_tip_on_release enabled, bridge remaining leash slack
        let vel = self.current_velocity;
        let dist = self.total_distance;
        let current_dir = self.current_stroke_direction;
        let initial_dir = self.initial_stroke_direction;

        // Moving Average release tail: the averaged path catches up to the lift-off point.
        // It runs through pull string and trajectory like live input, so no snap is possible.
        for tail_event in self.moving_average.finish_stroke(&self.config.moving_average) {
            if let Some(stabilized_event) = self.pull_string.add_event(tail_event, &self.config.pull_string) {
                self.trajectory.add_event(
                    stabilized_event,
                    |dab| Self::compute_step_distance_impl(dab, config, vel, dist, current_dir, initial_dir, Self::peek_fuzzy(stroke_seed, dab_counter)),
                    |dab| {
                        if let Some(r) = Self::paint_dab_impl(dab, config, tip_rasterizer, blitter, scratch, wash, canvas, vel, dist, current_dir, initial_dir, alpha_locked, Self::take_fuzzy(stroke_seed, dab_counter), dab_log, live_angle_delta, dab_direction, geometry_only) {
                            dirty_rect = match dirty_rect {
                                None => Some(r),
                                Some(d) => Some(d.expand_to_include(Some(&r))),
                            };
                        }
                    },
                );
            }
        }

        if let Some(final_event) = self.pull_string.finish_stroke(&self.config.pull_string) {
            self.trajectory.add_event(
                final_event,
                |dab| Self::compute_step_distance_impl(dab, config, vel, dist, current_dir, initial_dir, Self::peek_fuzzy(stroke_seed, dab_counter)),
                |dab| {
                    if let Some(r) = Self::paint_dab_impl(dab, config, tip_rasterizer, blitter, scratch, wash, canvas, vel, dist, current_dir, initial_dir, alpha_locked, Self::take_fuzzy(stroke_seed, dab_counter), dab_log, live_angle_delta, dab_direction, geometry_only) {
                        dirty_rect = match dirty_rect {
                            None => Some(r),
                            Some(d) => Some(d.expand_to_include(Some(&r))),
                        };
                    }
                },
            );
        }

        self.pull_string.reset();

        // Finish remaining trajectory segment to the final smoothed event
        self.trajectory.finish_stroke(
            |dab| Self::compute_step_distance_impl(dab, config, vel, dist, current_dir, initial_dir, Self::peek_fuzzy(stroke_seed, dab_counter)),
            |dab| {
                if let Some(r) = Self::paint_dab_impl(dab, config, tip_rasterizer, blitter, scratch, wash, canvas, vel, dist, current_dir, initial_dir, alpha_locked, Self::take_fuzzy(stroke_seed, dab_counter), dab_log, live_angle_delta, dab_direction, geometry_only) {
                    dirty_rect = match dirty_rect {
                        None => Some(r),
                        Some(d) => Some(d.expand_to_include(Some(&r))),
                    };
                }
            },
        );

        dirty_rect
    }

    /// Completes the current stroke and clears active trajectory state.
    pub fn end_stroke(&mut self) {
        self.moving_average.reset();
        self.pull_string.reset();
        self.trajectory.end_stroke();
        self.current_velocity = 0.0;
        self.total_distance = 0.0;
        self.current_stroke_direction = 0.0;
        self.initial_stroke_direction = 0.0;
        self.has_initial_direction = false;
        self.prev_raw_event = None;
        self.prev_stabilized_event = None;
    }

    /// Begins a stroke on the active layer of a composite stack, immediately
    /// updating the display framebuffer's dirty region.
    pub fn begin_stroke_on_stack(
        &mut self,
        start_event: StrokeEvent,
        stack: &mut CompositeStack,
    ) -> Option<Rect> {
        self.active_vector_events.clear();
        let dirty = if let Some(active_layer) = stack.active_layer_mut() {
            if active_layer.locked || !active_layer.visible {
                return None;
            }
            if active_layer.kind == crate::composite::LayerKind::Vector {
                self.active_vector_events.push(start_event);
            }
            if active_layer.edit_target == EditTarget::Mask {
                if let Some(ref mut mask) = active_layer.mask {
                    if !mask.enabled {
                        return None;
                    }
                    self.alpha_locked = false;
                    self.begin_stroke(start_event, &mut mask.buffer)
                } else {
                    None
                }
            } else {
                self.alpha_locked = active_layer.alpha_locked;
                self.begin_stroke(start_event, &mut active_layer.buffer)
            }
        } else {
            None
        };
        if let Some(ref r) = dirty {
            stack.composite_rect(r);
        }
        dirty
    }

    /// Paints to the active layer of a composite stack, updating the display framebuffer's dirty region.
    pub fn paint_to_stack(
        &mut self,
        next_event: StrokeEvent,
        stack: &mut CompositeStack,
    ) -> Option<Rect> {
        let dirty = if let Some(active_layer) = stack.active_layer_mut() {
            if active_layer.locked || !active_layer.visible {
                return None;
            }
            if active_layer.kind == crate::composite::LayerKind::Vector {
                self.active_vector_events.push(next_event);
            }
            if active_layer.edit_target == EditTarget::Mask {
                if let Some(ref mut mask) = active_layer.mask {
                    if !mask.enabled {
                        return None;
                    }
                    self.alpha_locked = false;
                    self.paint_to(next_event, &mut mask.buffer)
                } else {
                    None
                }
            } else {
                self.alpha_locked = active_layer.alpha_locked;
                self.paint_to(next_event, &mut active_layer.buffer)
            }
        } else {
            None
        };
        if let Some(ref r) = dirty {
            stack.composite_rect(r);
        }
        dirty
    }

    /// Finishes the stroke on the active layer of a composite stack.
    pub fn finish_stroke_on_stack(&mut self, stack: &mut CompositeStack) -> Option<Rect> {
        let dirty = if let Some(active_layer) = stack.active_layer_mut() {
            if active_layer.locked || !active_layer.visible {
                self.active_vector_events.clear();
                return None;
            }
            let res = if active_layer.edit_target == EditTarget::Mask {
                if let Some(ref mut mask) = active_layer.mask {
                    self.finish_stroke(&mut mask.buffer)
                } else {
                    None
                }
            } else {
                self.finish_stroke(&mut active_layer.buffer)
            };

            // If drawing on a Vector Layer, record the completed stroke
            if active_layer.kind == crate::composite::LayerKind::Vector && self.active_vector_events.len() >= 2 {
                let vstroke = crate::vector::VectorStroke::new(
                    format!("vstroke-{}", self.active_vector_events[0].time.to_bits()),
                    self.active_vector_events.clone(),
                    self.config.color,
                    self.config.diameter,
                    self.config.opacity,
                    self.config.blend_mode,
                );
                if let Some(ref mut vdata) = active_layer.vector_data {
                    vdata.add_stroke(vstroke);
                }
            }
            self.active_vector_events.clear();
            res
        } else {
            self.active_vector_events.clear();
            None
        };
        if let Some(ref r) = dirty {
            stack.composite_rect(r);
        }
        dirty
    }

    /// Rotation (radians, engine convention) of the last dab: the static tip angle plus the last dab's dynamic part.
    /// Before any dab it is the static tip angle. The brush cursor outline turns by this.
    pub fn live_dab_angle_radians(&self) -> f32 {
        let static_angle = match self.config.tip_type {
            crate::brush::tip::BrushTipType::Auto { angle_radians, .. } => angle_radians,
            crate::brush::tip::BrushTipType::Predefined { angle_radians, .. } => angle_radians,
        };
        static_angle + self.live_dab_angle_delta.get()
    }

    /// Computes instantaneous dab diameter accounting for dynamics and pressure sensitivity.
    pub fn compute_diameter(&self, pressure: f32) -> f32 {
        let dummy_event = StrokeEvent::new(0.0, 0.0, pressure, 0.0);
        let fuzzy = Self::peek_fuzzy(self.stroke_seed, &self.dab_counter);
        Self::compute_diameter_impl(&dummy_event, &self.config, self.current_velocity, self.total_distance, self.current_stroke_direction, self.initial_stroke_direction, fuzzy)
    }

    #[inline]
    fn compute_diameter_impl(
        event: &StrokeEvent,
        config: &BrushConfig,
        velocity_px_sec: f32,
        distance_px: f32,
        stroke_direction_rad: f32,
        initial_stroke_direction_rad: f32,
        fuzzy: FuzzyDab,
    ) -> f32 {
        if config.dynamics.size.is_active() {
            let out = config.dynamics.size.evaluate(event, velocity_px_sec, distance_px, stroke_direction_rad, initial_stroke_direction_rad, fuzzy, FuzzyStream::Size);
            (config.diameter * out).max(MIN_DAB_DIAMETER_PX)
        } else if config.size_by_pressure {
            let mapped = event.pressure;
            config.diameter * mapped.max(0.05)
        } else {
            config.diameter
        }
    }

    #[inline]
    fn compute_step_distance_impl(
        event: &StrokeEvent,
        config: &BrushConfig,
        velocity_px_sec: f32,
        distance_px: f32,
        stroke_direction_rad: f32,
        initial_stroke_direction_rad: f32,
        fuzzy: FuzzyDab,
    ) -> f32 {
        let base_diameter = Self::compute_diameter_impl(
            event,
            config,
            velocity_px_sec,
            distance_px,
            stroke_direction_rad,
            initial_stroke_direction_rad,
            fuzzy,
        );
        let spacing_factor = if config.dynamics.spacing.is_active() {
            let s = config.dynamics.spacing.evaluate(
                event,
                velocity_px_sec,
                distance_px,
                stroke_direction_rad,
                initial_stroke_direction_rad,
                fuzzy,
                FuzzyStream::Spacing,
            );
            (config.spacing * s).clamp(0.01, 10.0)
        } else {
            config.spacing
        };
        let step = if config.auto_spacing { Self::krita_auto_step(base_diameter, spacing_factor) } else { base_diameter * spacing_factor };
        // Krita `MIN_DISTANCE_SPACING`: spacing never drops below half a pixel.
        step.max(MIN_DAB_SPACING_PX)
    }

    /// Krita `calcAutoSpacing` (kis_paintop_utils.h): the step is `coeff * dab size` below 1 px, and
    /// `coeff * sqrt(dab size)` from 1 px up. The square root keeps large dabs from getting sparse.
    pub fn krita_auto_step(diameter: f32, coeff: f32) -> f32 {
        let size = diameter.max(0.0);
        coeff * if size < 1.0 { size } else { size.sqrt() }
    }

    /// Paints a single circular dab at the given event coordinates.
    pub fn paint_dab_at(&mut self, event: StrokeEvent, canvas: &mut impl PixelSurface) -> Option<Rect> {
        let alpha_locked = self.alpha_locked;
        let fuzzy = Self::take_fuzzy(self.stroke_seed, &self.dab_counter);
        Self::paint_dab_impl(
            event,
            &self.config,
            &self.tip_rasterizer,
            &self.blitter,
            &mut self.scratch_mask,
            &mut self.wash,
            canvas,
            self.current_velocity,
            self.total_distance,
            self.current_stroke_direction,
            self.initial_stroke_direction,
            alpha_locked,
            fuzzy,
            &mut self.dab_log,
            &self.live_dab_angle_delta,
            &self.dab_direction,
            self.geometry_only,
        )
    }

    /// Aspect ratio of the dab: the Auto tip's ratio times its Ratio dynamic, clamped to `[0.01, 1]`.
    /// Image tips are not stretched, so they get 1.0. Used by both the mask and the dab log.
    fn dab_aspect_ratio(config: &BrushConfig, event: &StrokeEvent, velocity_px_sec: f32, distance_px: f32, stroke_direction_rad: f32, initial_stroke_direction_rad: f32, fuzzy: FuzzyDab) -> f32 {
        let crate::brush::tip::BrushTipType::Auto { aspect_ratio, .. } = config.tip_type else {
            return 1.0;
        };
        if config.dynamics.ratio.is_active() {
            let ar_mod = config.dynamics.ratio.evaluate(event, velocity_px_sec, distance_px, stroke_direction_rad, initial_stroke_direction_rad, fuzzy, FuzzyStream::Ratio);
            (aspect_ratio * ar_mod).clamp(0.01, 1.0)
        } else {
            aspect_ratio.clamp(0.01, 1.0)
        }
    }

    #[inline]
    fn paint_dab_impl(
        event: StrokeEvent,
        config: &BrushConfig,
        tip_rasterizer: &crate::brush::tip::BrushTipRasterizer,
        blitter: &CanvasBlitter,
        scratch_mask: &mut Vec<u8>,
        wash: &mut WashStroke,
        canvas: &mut impl PixelSurface,
        velocity_px_sec: f32,
        distance_px: f32,
        stroke_direction_rad: f32,
        initial_stroke_direction_rad: f32,
        alpha_locked: bool,
        fuzzy: FuzzyDab,
        dab_log: &mut Option<Vec<DabRecord>>,
        live_angle_delta: &Cell<f32>,
        dab_direction: &Cell<DabDirection>,
        geometry_only: bool,
    ) -> Option<Rect> {
        // Krita drawing angle is per dab: the heading from the last painted dab to this one (KisPaintInformation::drawingAngle).
        // Measured on the dab path, which is a smooth Bezier, not on raw input segments, so input noise cannot wobble the tip.
        let drawing_angle_rad = Self::track_drawing_angle(dab_direction, event.x, event.y, stroke_direction_rad);
        let diameter = Self::compute_diameter_impl(&event, config, velocity_px_sec, distance_px, stroke_direction_rad, initial_stroke_direction_rad, fuzzy);
        // Krita Scatter moves the dab centre before anything reads its position (KisBrushOp::paintAt).
        // Spacing is decided earlier from the stroke path, so it is not changed here.
        let scatter_input = crate::brush::scatter::ScatterInput { event: &event, velocity_px_sec, distance_px, stroke_direction_rad, initial_stroke_direction_rad, fuzzy };
        let (scatter_dx, scatter_dy) = crate::brush::scatter::dab_offset(&config.scatter, scatter_input, diameter);
        let event = StrokeEvent { x: event.x + scatter_dx, y: event.y + scatter_dy, ..event };
        let radius = diameter.max(MIN_MASK_DIAMETER_PX) * 0.5;
        let (half_width, half_height) = config.tip_type.half_extent(diameter.max(MIN_MASK_DIAMETER_PX));
        let dest_x = (event.x - half_width).floor() as i32;
        let dest_y = (event.y - half_height).floor() as i32;
        let sub_x = event.x - dest_x as f32;
        let sub_y = event.y - dest_y as f32;

        let mut angle_radians = match config.tip_type {
            crate::brush::tip::BrushTipType::Auto { angle_radians, .. } => angle_radians,
            crate::brush::tip::BrushTipType::Predefined { angle_radians, .. } => angle_radians,
        };

        let mut dynamic_angle_delta = 0.0_f32;
        if config.dynamics.angle.is_active() {
            let dyn_angle = config.dynamics.angle.evaluate_rotation_turns(&event, velocity_px_sec, distance_px, drawing_angle_rad, initial_stroke_direction_rad, fuzzy, FuzzyStream::Rotation);
            dynamic_angle_delta = dyn_angle * std::f32::consts::TAU;
            angle_radians += dynamic_angle_delta;
        }
        live_angle_delta.set(dynamic_angle_delta);

        let effective_softness = if config.dynamics.softness.is_active() {
            let scale = config.dynamics.softness.evaluate(&event, velocity_px_sec, distance_px, stroke_direction_rad, initial_stroke_direction_rad, fuzzy, FuzzyStream::Softness);
            (config.softness * scale).clamp(0.0, 1.0)
        } else {
            config.softness
        };

        // Aspect ratio actually used by the dab. Image tips are not stretched, so they log 1.0.
        let logged_aspect_ratio = Self::dab_aspect_ratio(config, &event, velocity_px_sec, distance_px, stroke_direction_rad, initial_stroke_direction_rad, fuzzy);

        // Krita puts the tip mask on the canvas rotated by -(tip angle + rotation), y down:
        // kis_current_outline_fetcher.cpp:130 uses rotateRadians(-rotation); kis_brush.cpp:603 and :700 pass -angle
        // for image tips; kis_auto_brush.cpp:300 passes +angle, but the applicator samples the canvas through
        // the inverse rotation (kis_brush_mask_scalar_applicator.h:53-54), which again gives canvas axis -angle.
        // Our rasterisers sample the canvas through the same inverse as `angle`, so they get the negated value.
        let mask_angle_radians = -angle_radians;

        // 1. Generate dab mask according to tip geometry (Auto ellipse vs Predefined image).
        // Geometry-only dabs skip the mask. Spacing never reads mask size, so the dab list is the same.
        let (dab_w, dab_h) = if geometry_only {
            (0, 0)
        } else {
            match config.tip_type {
                crate::brush::tip::BrushTipType::Auto { .. } => tip_rasterizer.render_auto_brush(
                    radius,
                    logged_aspect_ratio,
                    mask_angle_radians,
                    effective_softness,
                    sub_x,
                    sub_y,
                    config.antialias,
                    config.auto_mask,
                    scratch_mask,
                ),
                crate::brush::tip::BrushTipType::Predefined { ref tip_data, scale, .. } => tip_rasterizer.render_predefined_tip(
                    tip_data,
                    diameter * scale,
                    mask_angle_radians,
                    sub_x,
                    sub_y,
                    scratch_mask,
                ),
            }
        };

        // 2. Apply paper texture grain modulation in world canvas coordinates if enabled
        let mut logged_texture_strength = 0.0_f32;
        if let Some(ref texture_config) = config.texture {
            // Krita: texture strength = strength x curve (kis_texture_option.cpp:311-312). The base
            // strength is in `texture_config.strength`, so only the curve and pressure multiply here.
            let pressure_strength = if config.texture_by_pressure {
                event.pressure
            } else {
                1.0
            };
            let curve_strength = if config.dynamics.texture_strength.is_active() {
                config.dynamics.texture_strength.evaluate(&event, velocity_px_sec, distance_px, stroke_direction_rad, initial_stroke_direction_rad, fuzzy, FuzzyStream::TextureStrength)
            } else {
                1.0
            };
            // Same total as `apply_texture_to_dab` computes from these two factors. Logged for the GPU prototype.
            logged_texture_strength = (texture_config.strength * pressure_strength * curve_strength).clamp(0.0, 1.0);
            if !geometry_only {
                crate::brush::texture::apply_texture_to_dab(
                    &mut scratch_mask[..dab_w * dab_h],
                    dab_w,
                    dab_h,
                    dest_x,
                    dest_y,
                    texture_config,
                    pressure_strength * curve_strength,
                    fuzzy,
                );
            }
        }

        // Per-dab alpha: flow times the opacity, flow and pressure dynamics. The master opacity is not
        // in here. Buildup multiplies it in per dab; Wash applies it once to the whole stroke.
        let mut dab_alpha = config.flow;
        if config.dynamics.opacity.is_active() {
            dab_alpha *= config.dynamics.opacity.evaluate(&event, velocity_px_sec, distance_px, stroke_direction_rad, initial_stroke_direction_rad, fuzzy, FuzzyStream::Opacity);
        } else if config.opacity_by_pressure {
            dab_alpha *= event.pressure;
        }

        let mut flow_dynamic = 1.0_f32;
        if config.dynamics.flow.is_active() {
            flow_dynamic = config.dynamics.flow.evaluate(&event, velocity_px_sec, distance_px, stroke_direction_rad, initial_stroke_direction_rad, fuzzy, FuzzyStream::Flow);
            dab_alpha *= flow_dynamic;
        }
        let is_wash = config.painting_mode == PaintingMode::Wash;
        let flow_opacity = if is_wash { dab_alpha } else { dab_alpha * config.opacity };

        let mut final_dest_x = dest_x;
        let mut final_dest_y = dest_y;

        if config.dynamics.jitter.is_active() {
            let jitter_eval = config.dynamics.jitter.evaluate(&event, velocity_px_sec, distance_px, stroke_direction_rad, initial_stroke_direction_rad, fuzzy, FuzzyStream::Jitter);
            let max_jitter = jitter_eval * radius;
            if max_jitter > 0.01 {
                let seed = ((event.x * 12.9898 + event.y * 78.233).sin() * 43758.5453).fract().abs();
                let jitter_angle = seed * std::f32::consts::TAU;
                let jitter_r = seed * max_jitter;
                final_dest_x += (jitter_angle.cos() * jitter_r).round() as i32;
                final_dest_y += (jitter_angle.sin() * jitter_r).round() as i32;
            }
        }

        // Observer log: records the values this dab used. Off by default, so the cost is one branch.
        if let Some(log) = dab_log.as_mut() {
            let record = DabRecord {
                x: event.x,
                y: event.y,
                time: event.time,
                pressure: event.pressure,
                diameter,
                opacity: flow_opacity,
                flow: config.flow * flow_dynamic,
                angle_radians,
                aspect_ratio: logged_aspect_ratio,
                mask_x: dest_x,
                mask_y: dest_y,
                blit_x: final_dest_x,
                blit_y: final_dest_y,
                sub_x,
                sub_y,
                softness: effective_softness,
                texture_strength: logged_texture_strength,
            };
            push_dab_record(log, record);
        }

        if geometry_only {
            return None;
        }

        let mode = if config.is_erase {
            crate::brush::ColorBlendMode::Erase
        } else {
            config.blend_mode
        };

        if is_wash {
            return wash.blit_dab(canvas, scratch_mask, dab_w, dab_h, final_dest_x, final_dest_y, config.color, dab_alpha, config.opacity, mode, alpha_locked);
        }
        blitter.blit_dab_locked(
            canvas,
            scratch_mask,
            dab_w,
            dab_h,
            final_dest_x,
            final_dest_y,
            config.color,
            flow_opacity,
            mode,
            alpha_locked,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::brush::canvas::CanvasView;
    use crate::brush::config::BrushConfig;
    use crate::brush::tip::BrushTipType;
    use crate::brush::dynamics::SensorType;
    use crate::brush::fuzzy::FuzzyDab;

    /// Stamps one dab at the canvas center with a flat, hard, non-pressure ellipse tip.
    /// Returns the red channel of the center pixel offset by `(dx, dy)` (255 = untouched white).
    fn stamp_probe(aspect_ratio: f32, angle_radians: f32, dx: i32, dy: i32) -> u8 {
        let config = BrushConfig {
            diameter: 20.0,
            softness: 0.0,
            size_by_pressure: false,
            antialias: false,
            color: [0, 0, 0, 255],
            tip_type: BrushTipType::Auto { aspect_ratio, angle_radians },
            ..BrushConfig::default()
        };
        let mut engine = PixelBrushEngine::new(config);
        let mut canvas = CanvasView::new(64, 64);
        engine.paint_dab_at(StrokeEvent::new(32.0, 32.0, 1.0, 0.0), &mut canvas);
        let x = (32 + dx) as u32;
        let y = (32 + dy) as u32;
        canvas.get_pixel(x, y).expect("probe inside canvas")[0]
    }

    #[test]
    fn sub_pixel_dabs_paint_a_continuous_line_not_dots() {
        // A 0.3 px dab can only cover the pixel under its centre, and the step floors at 0.5 px.
        // Without a one-pixel mask, the covered pixel alternates and leaves gaps. Krita's smallest mask is 1 px.
        let config = BrushConfig { diameter: 0.3, spacing: 0.2, size_by_pressure: false, ..BrushConfig::default() };
        let mut engine = PixelBrushEngine::new(config);
        let mut canvas = CanvasView::new(64, 32);
        engine.begin_stroke(StrokeEvent::new(8.0, 16.0, 0.5, 0.0), &mut canvas);
        engine.paint_to(StrokeEvent::new(56.0, 16.0, 0.5, 0.5), &mut canvas);
        engine.finish_stroke(&mut canvas);
        for x in 12..52 {
            // A 1 px footprint on the pixel boundary reaches about 50% ink. A bare 0.3 px dab reaches about 6%.
            let darkest = (14..19).filter_map(|y| canvas.get_pixel(x, y)).map(|p| p[0]).min().unwrap_or(255);
            assert!(darkest <= 200, "column {x} has no solid ink (darkest {darkest}): sub-pixel dabs left a gap");
        }
    }

    #[test]
    fn minimum_mask_footprint_is_one_pixel_so_tiny_dabs_keep_their_alpha() {
        // Diameter 0.01 (the velocity floor) paints the same one-pixel footprint as diameter 1.
        let tiny = BrushConfig { diameter: 0.01, spacing: 0.5, size_by_pressure: false, ..BrushConfig::default() };
        let one = BrushConfig { diameter: 1.0, spacing: 0.5, size_by_pressure: false, ..BrushConfig::default() };
        let mut tiny_canvas = CanvasView::new(32, 32);
        let mut one_canvas = CanvasView::new(32, 32);
        for (config, canvas) in [(tiny, &mut tiny_canvas), (one, &mut one_canvas)] {
            let mut engine = PixelBrushEngine::new(config);
            engine.begin_stroke(StrokeEvent::new(16.0, 16.0, 0.5, 0.0), canvas);
            engine.finish_stroke(canvas);
        }
        assert_eq!(tiny_canvas.as_slice(), one_canvas.as_slice());
    }

    #[test]
    fn test_step_distance_floors_at_half_a_pixel_like_krita() {
        // Diameter 0.2 px with spacing 0.1 would step 0.02 px. Krita's MIN_DISTANCE_SPACING is 0.5 px.
        let event = StrokeEvent::new(0.0, 0.0, 1.0, 0.0);
        let tiny = BrushConfig { diameter: 0.2, spacing: 0.1, size_by_pressure: false, ..BrushConfig::default() };
        let step = PixelBrushEngine::compute_step_distance_impl(&event, &tiny, 0.0, 0.0, 0.0, 0.0, FuzzyDab::new(1, 0));
        assert_eq!(step, 0.5);
        // Above the floor the step is unchanged: 10 px * 0.1 = 1 px.
        let large = BrushConfig { diameter: 10.0, spacing: 0.1, size_by_pressure: false, ..BrushConfig::default() };
        assert_eq!(PixelBrushEngine::compute_step_distance_impl(&event, &large, 0.0, 0.0, 0.0, 0.0, FuzzyDab::new(1, 0)), 1.0);
    }

    #[test]
    fn krita_auto_step_is_linear_below_one_pixel_and_sqrt_above() {
        // Krita: coeff * size below 1 px, coeff * sqrt(size) from 1 px up.
        assert!((PixelBrushEngine::krita_auto_step(0.5, 0.8) - 0.4).abs() < 1e-6);
        assert!((PixelBrushEngine::krita_auto_step(1.0, 0.8) - 0.8).abs() < 1e-6);
        assert!((PixelBrushEngine::krita_auto_step(4.0, 0.8) - 1.6).abs() < 1e-6);
        // Zero and negative sizes give a zero step, which the 0.5 px floor then raises.
        assert_eq!(PixelBrushEngine::krita_auto_step(0.0, 0.8), 0.0);
        assert_eq!(PixelBrushEngine::krita_auto_step(-3.0, 0.8), 0.0);
        // A zero coefficient gives no step; the floor still applies in compute_step_distance_impl.
        assert_eq!(PixelBrushEngine::krita_auto_step(4.0, 0.0), 0.0);
    }

    #[test]
    fn auto_spacing_step_uses_krita_formula_and_keeps_the_floor() {
        let event = StrokeEvent::new(0.0, 0.0, 1.0, 0.0);
        let auto = BrushConfig { diameter: 4.0, spacing: 0.8, auto_spacing: true, size_by_pressure: false, ..BrushConfig::default() };
        let step = PixelBrushEngine::compute_step_distance_impl(&event, &auto, 0.0, 0.0, 0.0, 0.0, FuzzyDab::new(1, 0));
        assert!((step - 1.6).abs() < 1e-6, "0.8 * sqrt(4) = 1.6, not 0.8 * 4 = 3.2; got {step}");
        let tiny = BrushConfig { diameter: 0.2, spacing: 0.1, auto_spacing: true, size_by_pressure: false, ..BrushConfig::default() };
        assert_eq!(PixelBrushEngine::compute_step_distance_impl(&event, &tiny, 0.0, 0.0, 0.0, 0.0, FuzzyDab::new(1, 0)), 0.5);
    }

    #[test]
    fn test_native_stamp_uses_aspect_ratio_unrotated() {
        // Radius 10, aspect 0.25 → half-height 2.5 px. A probe 6 px up/down is outside, 6 px left/right is inside.
        assert_eq!(stamp_probe(0.25, 0.0, 0, 6), 255, "vertical probe should miss a flat tip");
        assert!(stamp_probe(0.25, 0.0, 6, 0) < 255, "horizontal probe should hit the wide axis");
    }

    #[test]
    fn test_native_stamp_uses_angle_in_radians() {
        // Quarter turn swaps the long and short axes.
        let half_pi = std::f32::consts::FRAC_PI_2;
        assert!(stamp_probe(0.25, half_pi, 0, 6) < 255, "rotated tip should hit vertically");
        assert_eq!(stamp_probe(0.25, half_pi, 6, 0), 255, "rotated tip should miss horizontally");
    }

    /// Config for a flat tip (aspect 0.25, 40 px wide, hard, black ink) with an optional drawing-angle rotation at strength 1.
    fn flat_tip_config(tip_type: BrushTipType, drawing_angle: bool) -> BrushConfig {
        let mut config = BrushConfig {
            diameter: 40.0,
            softness: 0.0,
            size_by_pressure: false,
            antialias: false,
            color: [0, 0, 0, 255],
            tip_type,
            ..BrushConfig::default()
        };
        if drawing_angle {
            config.dynamics.angle = crate::brush::dynamics::PropertyDynamicsConfig {
                mappings: vec![crate::brush::dynamics::SensorDynamicsMapping::new(SensorType::StrokeDirection, 0.0, 1.0)],
                constant: 1.0,
                ..Default::default()
            };
        }
        config
    }

    /// Major-axis orientation in radians, in [0, pi), of the ink on `canvas`, from the ink-weighted second moments.
    /// Angles use atan2(dy, dx) with y down, the same convention as the stroke heading.
    fn ink_major_axis(canvas: &CanvasView, size: u32) -> f32 {
        let (mut total, mut sum_x, mut sum_y) = (0.0_f64, 0.0_f64, 0.0_f64);
        let mut pixels = Vec::new();
        for y in 0..size {
            for x in 0..size {
                let ink = 255 - canvas.get_pixel(x, y).expect("inside canvas")[0] as u32;
                if ink > 0 {
                    let (px, py, w) = (x as f64 + 0.5, y as f64 + 0.5, ink as f64);
                    total += w;
                    sum_x += w * px;
                    sum_y += w * py;
                    pixels.push((px, py, w));
                }
            }
        }
        let (cx, cy) = (sum_x / total, sum_y / total);
        let (mut sxx, mut syy, mut sxy) = (0.0, 0.0, 0.0);
        for (px, py, w) in pixels {
            sxx += w * (px - cx).powi(2);
            syy += w * (py - cy).powi(2);
            sxy += w * (px - cx) * (py - cy);
        }
        (0.5 * (2.0 * sxy).atan2(sxx - syy)).rem_euclid(std::f64::consts::PI) as f32
    }

    /// Paints one dab at the canvas centre with the stroke heading set to `heading_rad`, and returns the ink's major axis.
    fn dab_major_axis(config: BrushConfig, heading_rad: f32) -> f32 {
        let size = 80_u32;
        let mut engine = PixelBrushEngine::new(config);
        engine.current_stroke_direction = heading_rad;
        let mut canvas = CanvasView::new(size, size);
        engine.paint_dab_at(StrokeEvent::new(40.0, 40.0, 1.0, 0.0), &mut canvas);
        ink_major_axis(&canvas, size)
    }

    /// Smallest distance between two orientations modulo pi, in radians.
    fn axis_distance(a: f32, b: f32) -> f32 {
        let d = (a - b).rem_euclid(std::f32::consts::PI);
        d.min(std::f32::consts::PI - d)
    }

    fn auto_flat_tip() -> BrushTipType {
        BrushTipType::Auto { aspect_ratio: 0.25, angle_radians: 0.0 }
    }

    fn image_flat_tip() -> BrushTipType {
        // 40x40 image with a central 40x10 band of ink. The square box holds the band at any angle, so the
        // probe measures the rotation sign and not the unrotated box clipping.
        let mut mask = vec![0_u8; 40 * 40];
        for y in 15..25 {
            mask[y * 40..(y + 1) * 40].fill(255);
        }
        let tip_data = crate::brush::tip::PredefinedTipData { width: 40, height: 40, mask, color_data: None };
        BrushTipType::Predefined { tip_data: std::sync::Arc::new(tip_data), scale: 1.0, angle_radians: 0.0 }
    }

    /// Headings in degrees (atan2, y down). Each dab's ink must stay aligned with the heading, as Krita does.
    const DRAWING_ANGLE_HEADINGS_DEG: [f32; 6] = [0.0, 45.0, 90.0, 135.0, 180.0, 270.0];

    #[test]
    fn drawing_angle_auto_tip_follows_heading() {
        let mut failures = Vec::new();
        for heading_deg in DRAWING_ANGLE_HEADINGS_DEG {
            let heading = heading_deg.to_radians();
            let axis = dab_major_axis(flat_tip_config(auto_flat_tip(), true), heading);
            if axis_distance(axis, heading) >= 5.0_f32.to_radians() {
                failures.push(format!("heading {heading_deg}: axis {:.2} deg", axis.to_degrees()));
            }
        }
        assert!(failures.is_empty(), "auto tip does not follow heading: {failures:?}");
    }

    #[test]
    fn drawing_angle_image_tip_follows_heading() {
        let mut failures = Vec::new();
        for heading_deg in DRAWING_ANGLE_HEADINGS_DEG {
            let heading = heading_deg.to_radians();
            let axis = dab_major_axis(flat_tip_config(image_flat_tip(), true), heading);
            if axis_distance(axis, heading) >= 5.0_f32.to_radians() {
                failures.push(format!("heading {heading_deg}: axis {:.2} deg", axis.to_degrees()));
            }
        }
        assert!(failures.is_empty(), "image tip does not follow heading: {failures:?}");
    }

    #[test]
    fn static_tip_angle_matches_krita_sign() {
        // Krita draws the mask rotated by -angle (y down), so a static 30 deg auto tip has its long axis at -30 = 150 deg.
        let angle = 30.0_f32.to_radians();
        let tip = BrushTipType::Auto { aspect_ratio: 0.25, angle_radians: angle };
        let axis = dab_major_axis(flat_tip_config(tip, false), 0.0);
        assert!(axis_distance(axis, -angle) < 5.0_f32.to_radians(), "static auto 30deg: axis {} deg, Krita -30", axis.to_degrees());
    }


    fn dab_log_test_engine() -> PixelBrushEngine {
        let config = BrushConfig {
            diameter: 10.0,
            spacing: 0.2,
            size_by_pressure: false,
            ..BrushConfig::default()
        };
        PixelBrushEngine::new(config)
    }

    #[test]
    fn test_dab_log_is_off_by_default_and_records_nothing() {
        let mut engine = dab_log_test_engine();
        let mut canvas = CanvasView::new(64, 64);
        assert!(engine.dab_log.is_none());
        engine.begin_stroke(StrokeEvent::new(10.0, 10.0, 1.0, 0.0), &mut canvas);
        engine.paint_to(StrokeEvent::new(40.0, 10.0, 1.0, 0.1), &mut canvas);
        engine.finish_stroke(&mut canvas);
        assert!(engine.dab_log.is_none());
        assert!(engine.take_dab_log().is_empty());
    }

    #[test]
    fn test_dab_log_records_each_stamped_dab_with_used_values() {
        let mut engine = dab_log_test_engine();
        let mut canvas = CanvasView::new(64, 64);
        engine.enable_dab_log();
        engine.begin_stroke(StrokeEvent::new(10.0, 10.0, 0.5, 0.0), &mut canvas);
        let first = engine.take_dab_log();
        assert_eq!(first.len(), 1, "begin stamps one dab");
        assert_eq!((first[0].x, first[0].y), (10.0, 10.0));
        assert_eq!(first[0].pressure, 0.5);
        assert_eq!(first[0].time, 0.0);
        assert!((first[0].diameter - 10.0).abs() < 1e-6, "size_by_pressure is off, so diameter is the config value");
        assert!((first[0].opacity - 1.0).abs() < 1e-6, "flow * opacity is 1.0 for default config");
        assert!((first[0].aspect_ratio - 1.0).abs() < 1e-6, "default tip is round");

        engine.paint_to(StrokeEvent::new(40.0, 10.0, 0.5, 0.1), &mut canvas);
        let moved = engine.take_dab_log();
        assert!(!moved.is_empty(), "moving 30 px with 2 px spacing stamps dabs");
        assert!(moved.iter().all(|dab| dab.time >= 0.0 && dab.time <= 0.1 + 1e-6));
        assert!(engine.take_dab_log().is_empty(), "take clears the log");
    }

    #[test]
    fn test_dab_log_records_mask_origin_sub_pixel_and_softness() {
        let mut engine = dab_log_test_engine();
        let mut canvas = CanvasView::new(64, 64);
        engine.enable_dab_log();
        engine.begin_stroke(StrokeEvent::new(10.25, 10.5, 0.5, 0.0), &mut canvas);
        let dab = engine.take_dab_log()[0];
        // Auto tip is a square of `diameter`: half-extent 5, so the mask starts at floor(10.25 - 5) = 5.
        assert_eq!((dab.mask_x, dab.mask_y), (5, 5));
        assert_eq!((dab.blit_x, dab.blit_y), (dab.mask_x, dab.mask_y), "no jitter: blit is the mask origin");
        assert!((dab.sub_x - 5.25).abs() < 1e-5 && (dab.sub_y - 5.5).abs() < 1e-5);
        assert_eq!(dab.texture_strength, 0.0, "no texture configured");
        assert!((dab.softness - BrushConfig::default().softness).abs() < 1e-6, "no softness dynamics: the config value is logged");
    }

    #[test]
    fn test_dab_log_disable_drops_records() {
        let mut engine = dab_log_test_engine();
        let mut canvas = CanvasView::new(64, 64);
        engine.enable_dab_log();
        engine.begin_stroke(StrokeEvent::new(10.0, 10.0, 1.0, 0.0), &mut canvas);
        engine.disable_dab_log();
        assert!(engine.dab_log.is_none());
        assert!(engine.take_dab_log().is_empty());
    }

    /// Dab records of a straight 80 px stroke along y = 60, with the given Scatter settings.
    fn scatter_stroke_dabs(scatter: crate::brush::scatter::ScatterConfig) -> Vec<DabRecord> {
        let config = BrushConfig { diameter: 10.0, spacing: 0.2, size_by_pressure: false, scatter, ..BrushConfig::default() };
        let mut engine = PixelBrushEngine::new(config);
        let mut canvas = CanvasView::new(128, 128);
        engine.set_stroke_seed(7);
        engine.enable_dab_log();
        engine.begin_stroke(StrokeEvent::new(20.0, 60.0, 1.0, 0.0), &mut canvas);
        engine.paint_to(StrokeEvent::new(100.0, 60.0, 1.0, 0.1), &mut canvas);
        engine.take_dab_log()
    }

    #[test]
    fn scatter_moves_dabs_and_leaves_spacing_alone() {
        let plain = scatter_stroke_dabs(crate::brush::scatter::ScatterConfig::default());
        let scattered = scatter_stroke_dabs(crate::brush::scatter::ScatterConfig { enabled: true, ..Default::default() });
        assert_eq!(plain.len(), scattered.len(), "spacing follows the stroke path, not the moved dabs");
        assert!(scattered.iter().any(|dab| (dab.y - 60.0).abs() > 0.5), "some dab moves off the path");
    }

    #[test]
    fn scatter_with_zero_strength_matches_the_plain_stroke() {
        let plain = scatter_stroke_dabs(crate::brush::scatter::ScatterConfig::default());
        let zero = scatter_stroke_dabs(crate::brush::scatter::ScatterConfig { enabled: true, strength: 0.0, ..Default::default() });
        let positions = |dabs: &[DabRecord]| dabs.iter().map(|dab| (dab.x, dab.y)).collect::<Vec<_>>();
        assert_eq!(positions(&plain), positions(&zero));
    }

    #[test]
    fn scatter_offsets_stay_within_diameter_times_strength() {
        // Strength 1 and diameter 10: each axis moves at most 10 px (KisScatterOption.cpp:40-47).
        let scattered = scatter_stroke_dabs(crate::brush::scatter::ScatterConfig { enabled: true, strength: 1.0, ..Default::default() });
        assert!(scattered.iter().all(|dab| (dab.y - 60.0).abs() <= 10.0 + 1e-3), "{:?}", scattered.iter().map(|d| d.y).collect::<Vec<_>>());
    }

    /// Dab records and the canvas after a bent stroke with size, ratio, rotation, flow, jitter, softness and texture
    /// dynamics, Scatter, and pressure-driven texture. `geometry_only` switches the masks, texture and blit off.
    fn geometry_test_run(geometry_only: bool) -> (Vec<DabRecord>, CanvasView, Option<Rect>) {
        use crate::brush::dynamics::{SensorDynamicsMapping, SensorType};
        let mut config = BrushConfig {
            diameter: 14.0,
            spacing: 0.25,
            softness: 0.6,
            size_by_pressure: false,
            texture_by_pressure: true,
            scatter: crate::brush::scatter::ScatterConfig { enabled: true, strength: 0.5, ..Default::default() },
            tip_type: BrushTipType::Auto { aspect_ratio: 0.6, angle_radians: 0.3 },
            texture: Some(crate::brush::texture::TextureConfig {
                pattern: std::sync::Arc::new(crate::brush::texture::PatternData::from_grayscale(16, 16, (0..256).map(|i| (i * 37 % 256) as u8).collect())),
                strength: 0.8,
                ..Default::default()
            }),
            ..BrushConfig::default()
        };
        config.dynamics.set_mapping("size", Some(SensorDynamicsMapping::new(SensorType::Random, 0.5, 1.0)));
        config.dynamics.set_mapping("ratio", Some(SensorDynamicsMapping::new(SensorType::Random, 0.3, 1.0)));
        config.dynamics.set_mapping("angle", Some(SensorDynamicsMapping::new(SensorType::Random, 0.0, 0.5)));
        config.dynamics.set_mapping("flow", Some(SensorDynamicsMapping::new(SensorType::Random, 0.4, 1.0)));
        config.dynamics.set_mapping("jitter", Some(SensorDynamicsMapping::new(SensorType::Random, 0.0, 1.0)));
        config.dynamics.set_mapping("softness", Some(SensorDynamicsMapping::new(SensorType::Velocity, 0.2, 1.0)));
        config.dynamics.set_mapping("texture", Some(SensorDynamicsMapping::new(SensorType::Random, 0.5, 1.0)));
        let mut engine = PixelBrushEngine::new(config);
        let mut canvas = CanvasView::new(128, 128);
        engine.set_stroke_seed(11);
        engine.set_geometry_only(geometry_only);
        engine.enable_dab_log();
        let mut dirty = engine.begin_stroke(StrokeEvent::new(20.0, 30.0, 0.8, 0.0), &mut canvas);
        for (x, y, time) in [(60.0, 40.0, 0.05), (100.0, 90.0, 0.1), (110.0, 30.0, 0.15)] {
            let step = engine.paint_to(StrokeEvent::new(x, y, 0.6, time), &mut canvas);
            dirty = match (dirty, step) {
                (Some(a), Some(b)) => Some(a.expand_to_include(Some(&b))),
                (a, b) => a.or(b),
            };
        }
        dirty = engine.finish_stroke(&mut canvas).or(dirty);
        (engine.take_dab_log(), canvas, dirty)
    }

    #[test]
    fn geometry_only_dab_list_equals_the_painting_path_dab_list() {
        let (painted, _, _) = geometry_test_run(false);
        let (geometry, _, _) = geometry_test_run(true);
        assert!(painted.len() > 20, "stroke stamps enough dabs to compare: {}", painted.len());
        let sizes: Vec<f32> = painted.iter().map(|dab| dab.diameter).collect();
        assert!(sizes.iter().any(|size| (size - sizes[0]).abs() > 1e-3), "size dynamics are active");
        assert!(painted.iter().any(|dab| dab.texture_strength > 0.0), "texture is active");
        assert!(painted.iter().any(|dab| dab.aspect_ratio < 1.0), "ratio dynamics are active");
        assert_eq!(geometry, painted, "same dabs, bit for bit, in the same order");
    }

    #[test]
    fn geometry_only_leaves_the_canvas_untouched_and_paints_no_dirty_rect() {
        let (_, painted_canvas, painted_dirty) = geometry_test_run(false);
        let (_, geometry_canvas, geometry_dirty) = geometry_test_run(true);
        assert!(painted_dirty.is_some(), "painting reports a dirty rect");
        assert!(geometry_dirty.is_none(), "geometry-only reports no dirty rect");
        let blank = CanvasView::new(128, 128);
        let changed = |canvas: &CanvasView| (0..128).any(|y| (0..128).any(|x| canvas.get_pixel(x, y) != blank.get_pixel(x, y)));
        assert!(changed(&painted_canvas), "painting changes pixels");
        assert!(!changed(&geometry_canvas), "geometry-only never writes the canvas");
    }

    /// Strokes a bent path with the given stabilizers on and lifts the pen at its last point.
    /// Pull string snaps its leash to the lift point (`connect_to_tip_on_release`). Returns how far the last dab is from it.
    fn lift_gap_with_stabilizers(moving_average: bool, pull_string: bool) -> f32 {
        use crate::stroke::{moving_average::MovingAverageConfig, pull_string::PullStringConfig};
        let config = BrushConfig {
            diameter: 10.0,
            spacing: 0.2,
            size_by_pressure: false,
            moving_average: MovingAverageConfig { enabled: moving_average, ..Default::default() },
            pull_string: PullStringConfig { enabled: pull_string, connect_to_tip_on_release: true, ..Default::default() },
            ..BrushConfig::default()
        };
        let mut engine = PixelBrushEngine::new(config);
        let mut canvas = CanvasView::new(256, 128);
        let path = [(20.0, 60.0), (60.0, 60.0), (100.0, 70.0), (140.0, 60.0), (180.0, 40.0), (200.0, 60.0)];
        engine.enable_dab_log();
        engine.begin_stroke(StrokeEvent::new(path[0].0, path[0].1, 1.0, 0.0), &mut canvas);
        for (index, &(x, y)) in path.iter().enumerate().skip(1) {
            engine.paint_to(StrokeEvent::new(x, y, 1.0, index as f32 * 0.05), &mut canvas);
        }
        engine.finish_stroke(&mut canvas);
        let dabs = engine.take_dab_log();
        let last = dabs.last().expect("the stroke stamps dabs");
        let (lift_x, lift_y) = (200.0, 60.0);
        ((last.x - lift_x).powi(2) + (last.y - lift_y).powi(2)).sqrt()
    }

    #[test]
    fn stroke_with_both_stabilizers_finishes_at_the_lift_point_like_each_alone() {
        // Each stabilizer alone is the reference. With both on, the stroke must still end at the lift point,
        // within one dab diameter (10 px), the same as the references. Without the lift snap, pull string alone
        // ends ~14.6 px short; that is its default behaviour and is not covered here.
        let gap_none = lift_gap_with_stabilizers(false, false);
        let gap_average = lift_gap_with_stabilizers(true, false);
        let gap_string = lift_gap_with_stabilizers(false, true);
        let gap_both = lift_gap_with_stabilizers(true, true);
        for (label, gap) in [("none", gap_none), ("moving average", gap_average), ("pull string", gap_string), ("both", gap_both)] {
            assert!(gap <= 10.0, "{label}: last dab is {gap} px from the lift point");
        }
    }

    #[test]
    fn test_native_stamp_round_tip_hits_both_axes() {
        assert!(stamp_probe(1.0, 0.0, 0, 6) < 255);
        assert!(stamp_probe(1.0, 0.0, 6, 0) < 255);
    }

    /// Paints one stroke with a fuzzy size mapping and returns the dab diameters.
    fn fuzzy_stroke_diameters(sensor: SensorType, seed: u64) -> Vec<f32> {
        use crate::brush::dynamics::DynamicsCurve;
        let mut config = dab_log_test_engine().config;
        config.dynamics.set_sensor_mapping("size", sensor, true, 0.0, 1.0, DynamicsCurve::linear());
        let mut engine = PixelBrushEngine::new(config);
        let mut canvas = CanvasView::new(256, 64);
        engine.set_stroke_seed(seed);
        engine.enable_dab_log();
        engine.begin_stroke(StrokeEvent::new(10.0, 32.0, 0.5, 0.0), &mut canvas);
        engine.paint_to(StrokeEvent::new(200.0, 32.0, 0.5, 0.5), &mut canvas);
        engine.finish_stroke(&mut canvas);
        engine.take_dab_log().iter().map(|dab| dab.diameter).collect()
    }

    /// Diameters of a stroke drawn at the same window-point speed. Canvas points are window points times `zoom`.
    fn velocity_stroke_diameters(zoom: f32) -> Vec<f32> {
        use crate::brush::dynamics::DynamicsCurve;
        let mut config = dab_log_test_engine().config;
        config.dynamics.set_sensor_mapping("size", SensorType::Velocity, true, 0.0, 1.0, DynamicsCurve::linear());
        let mut engine = PixelBrushEngine::new(config);
        engine.set_canvas_px_per_point(zoom);
        let mut canvas = CanvasView::new(4096, 512);
        engine.enable_dab_log();
        engine.begin_stroke(StrokeEvent::new(10.0 * zoom, 32.0 * zoom, 0.5, 0.0), &mut canvas);
        engine.paint_to(StrokeEvent::new(200.0 * zoom, 32.0 * zoom, 0.5, 0.5), &mut canvas);
        engine.finish_stroke(&mut canvas);
        engine.take_dab_log().iter().map(|dab| dab.diameter).collect()
    }

    #[test]
    fn velocity_sensor_does_not_change_with_zoom() {
        // The same hand speed in window points must give the same dab sizes at every zoom.
        let at_fit = velocity_stroke_diameters(1.0);
        let zoomed_in = velocity_stroke_diameters(4.0);
        // Dab spacing is in canvas pixels, so zoom 4 stamps more dabs over the same window distance.
        // The segment has one velocity, so every dab after the first has the same diameter at each zoom.
        assert!(at_fit.len() > 10 && zoomed_in.len() > at_fit.len(), "a 190 pt stroke stamps many dabs");
        let fit_size = at_fit[at_fit.len() - 1];
        let zoomed_size = zoomed_in[zoomed_in.len() - 1];
        assert!((fit_size - zoomed_size).abs() < 1e-4, "diameter {fit_size} at zoom 1 vs {zoomed_size} at zoom 4");
        assert!(zoomed_in[1..].iter().all(|d| (d - zoomed_size).abs() < 1e-4));
    }

    #[test]
    fn canvas_px_per_point_falls_back_to_one_for_bad_values() {
        let mut engine = dab_log_test_engine();
        for bad in [0.0, -2.0, f32::NAN, f32::INFINITY] {
            engine.set_canvas_px_per_point(3.0);
            engine.set_canvas_px_per_point(bad);
            assert_eq!(engine.canvas_px_per_point, 1.0, "input {bad}");
        }
        engine.set_canvas_px_per_point(0.25);
        assert_eq!(engine.canvas_px_per_point, 0.25);
    }

    #[test]
    fn fuzzy_size_is_repeatable_for_the_same_seed() {
        let first = fuzzy_stroke_diameters(SensorType::Fuzzy, 7);
        let again = fuzzy_stroke_diameters(SensorType::Fuzzy, 7);
        assert!(first.len() > 10, "a 190 px stroke stamps many dabs");
        assert_eq!(first, again);
    }

    #[test]
    fn fuzzy_size_changes_with_the_seed_and_stays_in_range() {
        let a = fuzzy_stroke_diameters(SensorType::Fuzzy, 7);
        let b = fuzzy_stroke_diameters(SensorType::Fuzzy, 8);
        assert_ne!(a, b, "different seeds give different strokes");
        for diameter in a.iter().chain(b.iter()) {
            // Krita size factor is 0.5 * (1 + fuzzy) in [0, 1]; the engine floors at Krita's 0.01 px, not 1 px.
            assert!(diameter.is_finite() && *diameter >= MIN_DAB_DIAMETER_PX && *diameter <= 10.0 + 1e-4, "{diameter}");
        }
        let distinct = a.iter().filter(|d| (**d - a[0]).abs() > 1e-3).count();
        assert!(distinct > a.len() / 2, "per-dab fuzzy varies the size of most dabs");
    }

    /// Dab log of a fuzzy stroke (size, rotation, opacity and scatter) with the given stabiliser config.
    fn fuzzy_stabilised_dabs(moving_average: bool, pull_string: bool) -> Vec<DabRecord> {
        use crate::brush::dynamics::DynamicsCurve;
        use crate::brush::scatter::ScatterConfig;
        use crate::stroke::{moving_average::MovingAverageConfig, pull_string::PullStringConfig};
        let mut config = dab_log_test_engine().config;
        config.dynamics.set_sensor_mapping("size", SensorType::Fuzzy, true, 0.0, 1.0, DynamicsCurve::linear());
        config.dynamics.set_sensor_mapping("angle", SensorType::Fuzzy, true, 0.0, 1.0, DynamicsCurve::linear());
        config.dynamics.set_sensor_mapping("opacity", SensorType::Fuzzy, true, 0.0, 1.0, DynamicsCurve::linear());
        config.scatter = ScatterConfig { enabled: true, strength: 1.0, ..Default::default() };
        config.moving_average = MovingAverageConfig { enabled: moving_average, window_ms: 100.0, velocity_multiplier: 1.5, weight: 0.0 };
        config.pull_string = PullStringConfig { enabled: pull_string, ..Default::default() };
        let mut engine = PixelBrushEngine::new(config);
        let mut canvas = CanvasView::new(256, 128);
        engine.set_stroke_seed(7);
        engine.enable_dab_log();
        engine.begin_stroke(StrokeEvent::new(10.0, 32.0, 0.5, 0.0), &mut canvas);
        for step in 1..=40 {
            engine.paint_to(StrokeEvent::new(10.0 + step as f32 * 4.0, 32.0, 0.5, step as f32 * 0.02), &mut canvas);
        }
        engine.finish_stroke(&mut canvas);
        engine.take_dab_log()
    }

    fn distinct_count(values: &[f32]) -> usize {
        values.iter().filter(|v| (**v - values[0]).abs() > 1e-3).count()
    }

    /// Regression guard: a stabiliser must not stop fuzzy size, rotation, opacity or scatter from varying per dab.
    #[test]
    fn fuzzy_dynamics_vary_with_and_without_each_stabiliser() {
        for (label, ma, ps) in [("none", false, false), ("average", true, false), ("string", false, true), ("both", true, true)] {
            let dabs = fuzzy_stabilised_dabs(ma, ps);
            assert!(dabs.len() > 40, "{label}: a 160 px stroke stamps many dabs");
            let sizes: Vec<f32> = dabs.iter().map(|d| d.diameter).collect();
            let angles: Vec<f32> = dabs.iter().map(|d| d.angle_radians).collect();
            let alphas: Vec<f32> = dabs.iter().map(|d| d.opacity).collect();
            let offsets_y: Vec<f32> = dabs.iter().map(|d| d.y).collect();
            for (name, values) in [("size", &sizes), ("angle", &angles), ("opacity", &alphas), ("scatter", &offsets_y)] {
                assert!(distinct_count(values) > values.len() / 2, "{label}: fuzzy {name} should vary per dab");
            }
        }
    }

    #[test]
    fn fuzzystroke_size_is_the_same_on_every_dab() {
        let diameters = fuzzy_stroke_diameters(SensorType::FuzzyStroke, 7);
        assert!(diameters.len() > 10);
        assert!(diameters.iter().all(|d| (d - diameters[0]).abs() < 1e-4), "{diameters:?}");
        let other_seed = fuzzy_stroke_diameters(SensorType::FuzzyStroke, 8);
        assert!((other_seed[0] - diameters[0]).abs() > 1e-4, "a new seed picks a new stroke value");
    }

    #[test]
    fn live_dab_angle_is_the_static_tip_angle_before_any_dab_and_without_dynamics() {
        let tip = BrushTipType::Auto { aspect_ratio: 0.25, angle_radians: 0.3 };
        let mut engine = PixelBrushEngine::new(flat_tip_config(tip, false));
        assert!((engine.live_dab_angle_radians() - 0.3).abs() < 1e-6);
        let mut canvas = CanvasView::new(80, 80);
        engine.paint_dab_at(StrokeEvent::new(40.0, 40.0, 1.0, 0.0), &mut canvas);
        assert!((engine.live_dab_angle_radians() - 0.3).abs() < 1e-6);
    }

    #[test]
    fn live_dab_angle_is_the_angle_of_the_last_dab() {
        // The brush cursor turns by this value, so it must equal the rotation the last dab was drawn with.
        let tip = BrushTipType::Auto { aspect_ratio: 0.25, angle_radians: 0.3 };
        let mut engine = PixelBrushEngine::new(flat_tip_config(tip, true));
        engine.enable_dab_log();
        engine.current_stroke_direction = 1.0;
        let mut canvas = CanvasView::new(80, 80);
        engine.paint_dab_at(StrokeEvent::new(40.0, 40.0, 1.0, 0.0), &mut canvas);
        let last_dab_angle = engine.take_dab_log().last().expect("one dab").angle_radians;
        assert!((engine.live_dab_angle_radians() - last_dab_angle).abs() < 1e-5, "{} vs {last_dab_angle}", engine.live_dab_angle_radians());
        assert!((last_dab_angle - 0.3).abs() > 1e-3, "the drawing angle moves the rotation");
    }

    #[test]
    fn stroke_seed_is_read_at_begin_stroke_and_default_is_zero() {
        let mut engine = dab_log_test_engine();
        assert_eq!(engine.stroke_seed, 0);
        engine.set_stroke_seed(99);
        assert_eq!(engine.stroke_seed, 99);
    }

    /// Noisy, duplicated, high-rate pen stream along `path(t)`: +-0.8 px jitter, and every fifth sample repeated 0.2 ms later.
    fn rotation_probe_stream(path: impl Fn(f32) -> (f32, f32), duration: f32, rate_hz: f32) -> Vec<StrokeEvent> {
        let mut seed = 0x9E37_79B9_u32;
        let mut noise = move || {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (seed >> 8) as f32 / (1u32 << 24) as f32 * 2.0 - 1.0
        };
        let mut events = Vec::new();
        for i in 0..=(duration * rate_hz) as usize {
            let t = i as f32 / rate_hz;
            let (x, y) = path(t);
            let event = StrokeEvent::new(x + noise() * 0.8, y + noise() * 0.8, 1.0, t);
            events.push(event);
            if i % 5 == 2 {
                events.push(StrokeEvent::new(event.x, event.y, 1.0, t + 0.0002));
            }
        }
        events
    }

    /// Per-dab drawing-angle error against the dab path, in degrees, wrapped to (-90, 90].
    /// Krita's angle is the chord from the previous dab to this one, so the reference is that same chord.
    /// A centred tangent would add one dab of lag on curves, which Krita also has.
    /// The flat tip is symmetric, so the angle is compared modulo pi. The mask convention is `angle = -tangent`.
    fn rotation_errors_deg(dabs: &[DabRecord]) -> Vec<f32> {
        let mut errors = Vec::new();
        for i in 1..dabs.len() {
            let (dx, dy) = (dabs[i].x - dabs[i - 1].x, dabs[i].y - dabs[i - 1].y);
            if (dx * dx + dy * dy).sqrt() < 1.0 {
                continue;
            }
            let raw = -dabs[i].angle_radians - dy.atan2(dx);
            let wrapped = (raw + std::f32::consts::FRAC_PI_2).rem_euclid(std::f32::consts::PI) - std::f32::consts::FRAC_PI_2;
            errors.push(wrapped.to_degrees());
        }
        errors
    }

    /// Strokes `path` with the drawing angle on and returns the dab log.
    fn rotation_probe_dabs(path: &dyn Fn(f32) -> (f32, f32), duration: f32, moving_average: bool, pull_string: bool) -> Vec<DabRecord> {
        use crate::stroke::{moving_average::MovingAverageConfig, pull_string::PullStringConfig};
        let config = BrushConfig {
            moving_average: MovingAverageConfig { enabled: moving_average, window_ms: 100.0, velocity_multiplier: 1.5, weight: 0.0 },
            pull_string: PullStringConfig { enabled: pull_string, ..Default::default() },
            ..flat_tip_config(BrushTipType::Auto { aspect_ratio: 0.25, angle_radians: 0.0 }, true)
        };
        let mut engine = PixelBrushEngine::new(config);
        let mut canvas = CanvasView::new(400, 400);
        let stream = rotation_probe_stream(path, duration, 240.0);
        engine.enable_dab_log();
        engine.begin_stroke(stream[0], &mut canvas);
        for event in &stream[1..] {
            engine.paint_to(*event, &mut canvas);
        }
        engine.finish_stroke(&mut canvas);
        engine.take_dab_log()
    }

    #[test]
    fn first_dab_takes_the_stroke_heading() {
        let track = Cell::new(DabDirection::default());
        let angle = PixelBrushEngine::track_drawing_angle(&track, 10.0, 10.0, 0.7);
        assert_eq!(angle, 0.7);
        assert_eq!(track.get().last_position, Some((10.0, 10.0)));
    }

    #[test]
    fn drawing_angle_is_the_heading_from_the_last_dab() {
        let track = Cell::new(DabDirection::default());
        PixelBrushEngine::track_drawing_angle(&track, 0.0, 0.0, 0.0);
        let angle = PixelBrushEngine::track_drawing_angle(&track, 0.0, 2.0, 0.0);
        assert!((angle - std::f32::consts::FRAC_PI_2).abs() < 1e-6, "down the screen is +90 deg, got {angle}");
        let angle = PixelBrushEngine::track_drawing_angle(&track, -3.0, 2.0, 0.0);
        assert!((angle - std::f32::consts::PI).abs() < 1e-6, "left is 180 deg, got {angle}");
    }

    #[test]
    fn coincident_dab_keeps_the_last_angle() {
        let track = Cell::new(DabDirection::default());
        PixelBrushEngine::track_drawing_angle(&track, 0.0, 0.0, 0.0);
        let angle = PixelBrushEngine::track_drawing_angle(&track, 0.0, 2.0, 0.0);
        // Zero and sub-0.01 px steps have no heading, so the previous angle stays.
        assert_eq!(PixelBrushEngine::track_drawing_angle(&track, 0.0, 2.0, 1.5), angle);
        assert_eq!(PixelBrushEngine::track_drawing_angle(&track, 0.005, 2.0, 1.5), angle);
    }

    #[test]
    fn drawing_angle_is_the_dab_chord_heading_on_noisy_input() {
        // Integer screen points scaled by 3.7 jitter by up to 1.85 px. Each dab's angle must be the heading of the
        // chord from the previous dab, so the rotation moves with the dab path and not with each raw input step.
        let mut engine = PixelBrushEngine::new(flat_tip_config(auto_flat_tip(), true));
        let mut canvas = CanvasView::new(400, 400);
        engine.enable_dab_log();
        engine.begin_stroke(StrokeEvent::new(20.0, 200.0, 1.0, 0.0), &mut canvas);
        for i in 1..=60 {
            let x = (20.0_f32 + 3.7 * i as f32 * 2.0).round();
            let y = (200.0_f32 + 3.7 * if i % 2 == 0 { 1.0 } else { -1.0 }).round();
            engine.paint_to(StrokeEvent::new(x, y, 1.0, i as f32 * 0.008), &mut canvas);
        }
        let dabs = engine.take_dab_log();
        // The tip angle is -heading (mask convention), so angle + heading is the same constant for every dab.
        let offsets: Vec<f32> = dabs
            .windows(2)
            .filter(|pair| (pair[1].x - pair[0].x).hypot(pair[1].y - pair[0].y) > 0.01)
            .map(|pair| (pair[1].angle_radians + (pair[1].y - pair[0].y).atan2(pair[1].x - pair[0].x) + std::f32::consts::PI).rem_euclid(std::f32::consts::TAU) - std::f32::consts::PI)
            .collect();
        assert!(offsets.len() > 50, "dabs {}", dabs.len());
        let spread = offsets.iter().fold((f32::MAX, f32::MIN), |(lo, hi), a| (lo.min(*a), hi.max(*a)));
        assert!(spread.1 - spread.0 < 1e-3, "offset spread {:.3} deg: angle does not follow the dab chord", (spread.1 - spread.0).to_degrees());
    }

    #[test]
    fn drawing_angle_follows_the_stabilised_path_for_both_stabilisers() {
        let s_curve = |t: f32| (40.0 + 320.0 * t / 1.2, 200.0 + 90.0 * (t * 5.2).sin());
        let circle = |t: f32| (200.0 + 120.0 * (t * 2.0).cos(), 200.0 + 120.0 * (t * 2.0).sin());
        let shapes: [(&str, &dyn Fn(f32) -> (f32, f32), f32); 2] = [("s_curve", &s_curve, 1.2), ("circle", &circle, 3.14)];
        for (name, path, duration) in shapes {
            for (label, moving_average, pull_string) in [("average", true, false), ("string", false, true)] {
                let dabs = rotation_probe_dabs(path, duration, moving_average, pull_string);
                let errors = rotation_errors_deg(&dabs);
                let mean = errors.iter().map(|e| e.abs()).sum::<f32>() / errors.len() as f32;
                let jumps = errors.iter().filter(|e| e.abs() > 30.0).count();
                assert!(mean < 5.0, "{name} {label}: mean drawing-angle error {mean:.1} deg");
                assert!(jumps <= 1, "{name} {label}: {jumps} rotation jumps over 30 deg");
            }
        }
    }
}
