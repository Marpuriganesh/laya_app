//! Parity matrix: the core engine's CPU layer against the GPU layer, for every tip config and a pairwise
//! covering of the brush settings. Each row is one stroke. Both paths get the same dab log, so any difference
//! is in the dab shaders, not in the dynamics.
//!
//! The harness is parameterised by `TipConfig`. Adding an image tip means a new variant plus its `apply`
//! arm and one more `run_matrix` test; the rest (pairwise rows, strokes, comparison) is shared.
//!
//! Needs a wgpu adapter. Panics with the reason when there is none, so a missing GPU never counts as a pass.

use std::collections::HashSet;
use std::sync::Arc;

use sketch_core::brush::dynamics::{SensorDynamicsMapping, SensorType};
use sketch_core::brush::krita_mask::AutoMaskShape;
use sketch_core::brush::texture::TextureConfig;
use sketch_core::brush::tip::BrushTipType;
use sketch_core::brush::{PaintingMode, PatternData, TextureBlendMode};
use sketch_core::{BrushConfig, CompositeStack, PixelBrushEngine, StrokeEvent};
use sketch_gpu::{check_supported, gpu_dab_from_record, request_device, stroke_texture_offset, texture_mask_lut, GpuBrushRenderer, StrokeSettings, StrokeTexture};

/// Parity bound from the plan: f16 coverage rounding plus the 8-bit store, at most 4/255 per channel.
const MAX_CHANNEL_DIFF: u8 = 4;
const STROKE_SEED: u64 = 7;
/// Seed for the pairwise row generator. Fixed, so the matrix is the same on every run.
const PAIRWISE_SEED: u64 = 0x5eed_0001;

/// Which falloff the tip uses. Image tips will add variants here.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TipConfig {
    Auto(AutoMaskShape),
}

impl TipConfig {
    fn label(self) -> &'static str {
        match self {
            Self::Auto(AutoMaskShape::Circle) => "circle",
            Self::Auto(AutoMaskShape::Gauss) => "gauss",
        }
    }

    /// Sets the tip-specific fields of `config`. Everything else comes from the matrix row.
    fn apply(self, config: &mut BrushConfig) {
        match self {
            Self::Auto(shape) => config.auto_mask = shape,
        }
    }
}

const DIAMETERS: [f32; 8] = [1.0, 2.0, 3.0, 8.0, 31.0, 100.0, 500.0, 1000.0];
const SOFTNESSES: [f32; 3] = [0.0, 0.5, 1.0];
const ASPECTS: [f32; 3] = [1.0, 0.3, 0.05];
const ANGLES_DEG: [f32; 5] = [0.0, 17.0, 90.0, 200.0, 359.0];

/// Where the stroke sits relative to the canvas.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Placement {
    /// Whole dabs well inside the canvas, on integer pixel centres.
    Centred,
    /// Same stroke shifted by a fraction of a pixel, so every dab centre is sub-pixel.
    SubPixel,
    /// Starts on the left edge, so the first dabs are clipped by the canvas.
    ClippedEdge,
    /// Every dab lies fully left of the canvas.
    FullyOutside,
}

/// Dab-input extremes. The API takes these as floats, so the core is allowed to clamp or ignore them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Input {
    Normal,
    ZeroDiameter,
    NegativeDiameter,
    NanSoftness,
    ZeroAspect,
    NanAngle,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Stroke {
    Short,
    /// Many dabs, curving back over itself, so dabs overlap heavily.
    Long,
}

const PLACEMENTS: [Placement; 4] = [Placement::Centred, Placement::SubPixel, Placement::ClippedEdge, Placement::FullyOutside];
const INPUTS: [Input; 6] = [Input::Normal, Input::ZeroDiameter, Input::NegativeDiameter, Input::NanSoftness, Input::ZeroAspect, Input::NanAngle];

/// Number of levels per matrix dimension, in the order `Case::from_row` reads them.
const LEVELS: [usize; 12] = [
    DIAMETERS.len(),
    SOFTNESSES.len(),
    ASPECTS.len(),
    ANGLES_DEG.len(),
    2, // antialias
    PLACEMENTS.len(),
    2, // dynamics (pressure size, opacity and rotation)
    2, // flow and opacity
    2, // colour
    2, // stroke
    2, // texture
    INPUTS.len(),
];

/// One matrix row, with every setting resolved to a value.
#[derive(Clone, Copy, Debug)]
struct Case {
    diameter: f32,
    softness: f32,
    aspect: f32,
    angle_deg: f32,
    antialias: bool,
    placement: Placement,
    dynamics: bool,
    flow_opacity: bool,
    colour: bool,
    stroke: Stroke,
    texture: bool,
    input: Input,
}

impl Case {
    /// Reads one pairwise row. Indices follow `LEVELS`.
    fn from_row(row: &[usize]) -> Self {
        Self {
            diameter: DIAMETERS[row[0]],
            softness: SOFTNESSES[row[1]],
            aspect: ASPECTS[row[2]],
            angle_deg: ANGLES_DEG[row[3]],
            antialias: row[4] == 1,
            placement: PLACEMENTS[row[5]],
            dynamics: row[6] == 1,
            flow_opacity: row[7] == 1,
            colour: row[8] == 1,
            stroke: if row[9] == 1 { Stroke::Long } else { Stroke::Short },
            texture: row[10] == 1,
            input: INPUTS[row[11]],
        }
    }

    fn describe(&self, tip: TipConfig) -> String {
        format!(
            "{} d={} soft={} aspect={} angle={} aa={} place={:?} dyn={} flow_op={} colour={} stroke={:?} texture={} input={:?}",
            tip.label(),
            self.diameter,
            self.softness,
            self.aspect,
            self.angle_deg,
            self.antialias,
            self.placement,
            self.dynamics,
            self.flow_opacity,
            self.colour,
            self.stroke,
            self.texture,
            self.input
        )
    }

    /// The diameter the core sees, after the input override.
    fn effective_diameter(&self) -> f32 {
        match self.input {
            Input::ZeroDiameter => 0.0,
            Input::NegativeDiameter => -5.0,
            _ => self.diameter,
        }
    }

    /// Canvas side: room for the largest dab plus margin. Never below 96 px.
    fn side(&self) -> u32 {
        (self.diameter * 2.0 + 64.0).ceil().max(96.0) as u32
    }

    /// Whether this row should put visible paint on the layer. Fully-outside and degenerate inputs may not.
    fn expects_paint(&self) -> bool {
        self.placement != Placement::FullyOutside && self.input == Input::Normal
    }
}

/// The brush config a row describes, for one tip.
fn config_for(tip: TipConfig, case: &Case) -> BrushConfig {
    let (flow, opacity) = if case.flow_opacity { (0.6, 0.7) } else { (1.0, 1.0) };
    let color = if case.colour { [200, 40, 120, 255] } else { [0, 0, 0, 255] };
    let aspect_ratio = if case.input == Input::ZeroAspect { 0.0 } else { case.aspect };
    let angle = if case.input == Input::NanAngle { f32::NAN } else { case.angle_deg.to_radians() };
    let mut config = BrushConfig {
        diameter: case.effective_diameter(),
        spacing: 0.15,
        softness: if case.input == Input::NanSoftness { f32::NAN } else { case.softness },
        antialias: case.antialias,
        color,
        opacity,
        flow,
        painting_mode: PaintingMode::Wash,
        texture: if case.texture { Some(subtract_texture()) } else { None },
        tip_type: BrushTipType::Auto { aspect_ratio, angle_radians: angle },
        ..BrushConfig::default()
    };
    tip.apply(&mut config);
    config.size_by_pressure = case.dynamics;
    config.opacity_by_pressure = case.dynamics;
    if case.dynamics {
        config.dynamics.set_mapping("angle", Some(SensorDynamicsMapping::new(SensorType::Pressure, 0.0, 0.5)));
    }
    config
}

/// A 16x16 grain with Subtract, the same texture the parity test uses.
fn subtract_texture() -> TextureConfig {
    let bytes: Vec<u8> = (0..16 * 16).map(|i: u32| ((i * 37) % 256) as u8).collect();
    TextureConfig { pattern: Arc::new(PatternData::from_grayscale(16, 16, bytes)), mode: TextureBlendMode::Subtract, strength: 0.8, contrast: 1.4, neutral_point: 0.56, ..TextureConfig::default() }
}

/// The stroke for a row. Coordinates scale with the canvas side, so one placement works at every diameter.
fn stroke_events(case: &Case) -> Vec<StrokeEvent> {
    let side = case.side() as f32;
    let steps = match case.stroke {
        Stroke::Short => 12,
        Stroke::Long => 60,
    };
    let wiggle = match case.stroke {
        Stroke::Short => 0.06,
        Stroke::Long => 0.12,
    };
    let (origin_x, origin_y, run) = match case.placement {
        Placement::Centred => (0.2 * side, 0.5 * side, 0.6 * side),
        Placement::SubPixel => (0.2 * side + 0.37, 0.5 * side + 0.61, 0.6 * side),
        Placement::ClippedEdge => (0.0, 0.5 * side, 0.6 * side),
        // Every dab centre is at least `2d + 40` left of the edge, and a dab reaches at most `d/2 + 2` from its centre.
        Placement::FullyOutside => (-(2.0 * case.diameter + 40.0), 0.5 * side, 0.0),
    };
    (0..steps)
        .map(|step| {
            let t = step as f32 / (steps - 1) as f32;
            let x = origin_x + run * t;
            let y = origin_y + wiggle * side * (t * std::f32::consts::TAU * 1.5).sin();
            let pressure = if case.dynamics { 0.45 + 0.55 * t } else { 1.0 };
            StrokeEvent::new(x, y, pressure, t * 0.2)
        })
        .collect()
}

/// The CPU layer: the app path, painting a composite stack, with the layer read back pixel by pixel.
fn cpu_layer(config: &BrushConfig, events: &[StrokeEvent], side: u32) -> Vec<u8> {
    let mut stack = CompositeStack::with_background(side, side, [255, 255, 255, 255], true);
    let mut engine = PixelBrushEngine::new(config.clone());
    engine.set_stroke_seed(STROKE_SEED);
    for (index, event) in events.iter().enumerate() {
        if index == 0 {
            engine.begin_stroke_on_stack(*event, &mut stack);
        } else {
            engine.paint_to_stack(*event, &mut stack);
        }
    }
    engine.finish_stroke_on_stack(&mut stack);
    let layer = stack.active_layer().expect("active layer");
    let mut out = Vec::with_capacity((side * side * 4) as usize);
    for y in 0..side {
        for x in 0..side {
            out.extend_from_slice(&layer.buffer.get_pixel(x, y).unwrap_or([0; 4]));
        }
    }
    out
}

/// The GPU layer, plus the adapter name. The dab log is converted per event and flushed per event.
fn gpu_layer(config: &BrushConfig, events: &[StrokeEvent], side: u32) -> (Vec<u8>, String) {
    check_supported(config).expect("config is in the ported subset");
    let (device, queue, adapter) = request_device().expect("a GPU adapter is required for the parity matrix");
    let mut renderer = GpuBrushRenderer::new(device, queue, side, side);
    let lut = config.texture.as_ref().map(texture_mask_lut);
    let offset = config.texture.as_ref().map(|texture| stroke_texture_offset(texture, STROKE_SEED));
    let texture = config.texture.as_ref().zip(lut).zip(offset).map(|((texture, lut), offset)| StrokeTexture { pattern: texture.pattern.as_ref(), offset, scale: texture.scale, lut });
    renderer.begin_stroke(&StrokeSettings { opacity: config.opacity, color: config.color, texture });
    let mut engine = PixelBrushEngine::new(config.clone());
    engine.set_stroke_seed(STROKE_SEED);
    engine.enable_dab_log();
    let mut scratch = sketch_core::CanvasView::new(0, 0);
    for (index, event) in events.iter().enumerate() {
        if index == 0 {
            engine.begin_stroke(*event, &mut scratch);
        } else {
            engine.paint_to(*event, &mut scratch);
        }
        queue_logged_dabs(&mut engine, config, &mut renderer);
        renderer.flush_frame();
    }
    engine.finish_stroke(&mut scratch);
    queue_logged_dabs(&mut engine, config, &mut renderer);
    renderer.flush_frame();
    let mut pending = renderer.start_layer_readback();
    (take_readback(&mut pending, renderer.device()), adapter)
}

fn queue_logged_dabs(engine: &mut PixelBrushEngine, config: &BrushConfig, renderer: &mut GpuBrushRenderer) {
    let dabs: Vec<_> = engine.take_dab_log().iter().filter_map(|record| gpu_dab_from_record(record, config)).collect();
    renderer.queue_dabs(&dabs);
}

/// Waits for an async readback, polling the device as the app does.
fn take_readback(pending: &mut sketch_gpu::PendingReadback, device: &wgpu::Device) -> Vec<u8> {
    loop {
        if let Some(result) = pending.try_take(device) {
            return result.expect("layer readback");
        }
    }
}

/// Outcome of one row: the worst channel difference, and how many CPU layer pixels carry paint.
#[derive(Debug, Clone, Copy)]
struct RowResult {
    max_diff: u8,
    painted: usize,
}

fn compare_layers(cpu: &[u8], gpu: &[u8]) -> RowResult {
    let mut max_diff = 0u8;
    let mut painted = 0;
    for (a, b) in cpu.chunks_exact(4).zip(gpu.chunks_exact(4)) {
        if a[3] != 0 {
            painted += 1;
        }
        for channel in 0..4 {
            max_diff = max_diff.max(a[channel].abs_diff(b[channel]));
        }
    }
    RowResult { max_diff, painted }
}

/// Runs one row on both paths. Returns the result and the adapter name.
fn run_row(tip: TipConfig, case: &Case) -> (RowResult, String) {
    let config = config_for(tip, case);
    let side = case.side();
    let events = stroke_events(case);
    let cpu = cpu_layer(&config, &events, side);
    let (gpu, adapter) = gpu_layer(&config, &events, side);
    assert_eq!(cpu.len(), gpu.len(), "layer sizes differ for {}", case.describe(tip));
    (compare_layers(&cpu, &gpu), adapter)
}

/// Pairwise covering array: every pair of values for every pair of dimensions appears in at least one row.
/// Greedy: take an uncovered pair, fix those two, then pick each other dimension's value to cover the most
/// still-uncovered pairs (ties broken by the seeded generator). Deterministic for a given seed.
fn pairwise_rows(levels: &[usize], seed: u64) -> Vec<Vec<usize>> {
    let mut rng = Lcg(seed);
    let mut uncovered = all_pairs(levels);
    let mut rows = Vec::new();
    while let Some(pair) = uncovered.iter().min().copied() {
        let (i, a, j, b) = pair;
        let mut row = vec![usize::MAX; levels.len()];
        row[i] = a;
        row[j] = b;
        for dim in 0..levels.len() {
            if row[dim] == usize::MAX {
                row[dim] = best_value(&row, dim, levels[dim], &uncovered, &mut rng);
            }
        }
        for (_, _, key) in pairs_of(&row) {
            uncovered.remove(&key);
        }
        rows.push(row);
    }
    rows
}

/// The value for `dim` that covers the most uncovered pairs with the dimensions already fixed in `row`.
fn best_value(row: &[usize], dim: usize, levels: usize, uncovered: &HashSet<Pair>, rng: &mut Lcg) -> usize {
    let mut best: Option<(usize, usize)> = None;
    for value in 0..levels {
        let mut trial = row.to_vec();
        trial[dim] = value;
        let gain = (0..row.len()).filter(|&other| other != dim && trial[other] != usize::MAX).filter(|&other| uncovered.contains(&pair_key(dim, value, other, trial[other]))).count();
        match best {
            None => best = Some((gain, value)),
            Some((best_gain, _)) if gain > best_gain => best = Some((gain, value)),
            Some((best_gain, _)) if gain == best_gain && rng.next(2) == 0 => best = Some((gain, value)),
            _ => {}
        }
    }
    best.expect("at least one level").1
}

/// One covered pair: `(dim_i, value_i, dim_j, value_j)` with `dim_i < dim_j`.
type Pair = (usize, usize, usize, usize);

fn pair_key(dim_a: usize, value_a: usize, dim_b: usize, value_b: usize) -> Pair {
    if dim_a < dim_b { (dim_a, value_a, dim_b, value_b) } else { (dim_b, value_b, dim_a, value_a) }
}

fn all_pairs(levels: &[usize]) -> HashSet<Pair> {
    let mut pairs = HashSet::new();
    for i in 0..levels.len() {
        for j in i + 1..levels.len() {
            for a in 0..levels[i] {
                for b in 0..levels[j] {
                    pairs.insert((i, a, j, b));
                }
            }
        }
    }
    pairs
}

/// Every pair of fixed dimensions in a full row, as `(i, j, key)`.
fn pairs_of(row: &[usize]) -> Vec<(usize, usize, Pair)> {
    let mut out = Vec::new();
    for i in 0..row.len() {
        for j in i + 1..row.len() {
            out.push((i, j, (i, row[i], j, row[j])));
        }
    }
    out
}

/// Small deterministic generator for tie-breaks. Not for anything that needs statistical quality.
struct Lcg(u64);

impl Lcg {
    fn next(&mut self, bound: usize) -> usize {
        self.0 = self.0.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
        ((self.0 >> 33) as usize) % bound
    }
}

/// Runs every pairwise row for one tip. Each row must match within `MAX_CHANNEL_DIFF`, and every row whose
/// setting should paint must paint something, so a broken stroke cannot pass by being empty on both sides.
fn run_matrix(tip: TipConfig) {
    let rows = pairwise_rows(&LEVELS, PAIRWISE_SEED);
    let mut failures = Vec::new();
    let mut worst: Option<(u8, String)> = None;
    let mut adapter = String::new();
    eprintln!("[parity matrix] {}: {} rows", tip.label(), rows.len());
    for row in &rows {
        let case = Case::from_row(row);
        let (result, name) = run_row(tip, &case);
        adapter = name;
        let label = case.describe(tip);
        if worst.as_ref().is_none_or(|(diff, _)| result.max_diff > *diff) {
            worst = Some((result.max_diff, label.clone()));
        }
        if result.max_diff > MAX_CHANNEL_DIFF {
            failures.push(format!("{label}: max diff {}/255 (bound {MAX_CHANNEL_DIFF})", result.max_diff));
        }
        if case.expects_paint() && result.painted == 0 {
            failures.push(format!("{label}: expected paint, CPU layer is empty"));
        }
    }
    let (diff, label) = worst.expect("at least one row");
    eprintln!("[parity matrix] {}: adapter {adapter}; worst diff {diff}/255 at {label}", tip.label());
    assert!(failures.is_empty(), "{} of {} rows failed for {}:\n{}", failures.len(), rows.len(), tip.label(), failures.join("\n"));
}

#[test]
fn pairwise_covers_every_pair_of_values() {
    let rows = pairwise_rows(&LEVELS, PAIRWISE_SEED);
    let mut covered = HashSet::new();
    for row in &rows {
        for (_, _, key) in pairs_of(row) {
            covered.insert(key);
        }
    }
    assert_eq!(covered, all_pairs(&LEVELS), "the pairwise rows must cover every value pair");
    assert!(rows.len() < 200, "the pairwise set should stay small, got {} rows", rows.len());
}

#[test]
fn circle_matrix_matches_cpu() {
    run_matrix(TipConfig::Auto(AutoMaskShape::Circle));
}

#[test]
fn gauss_matrix_matches_cpu() {
    run_matrix(TipConfig::Auto(AutoMaskShape::Gauss));
}
