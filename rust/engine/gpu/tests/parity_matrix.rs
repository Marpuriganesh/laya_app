//! Parity matrix: the core engine's CPU layer against the GPU layer, for every tip config and a pairwise
//! covering of the brush settings. Each row is one stroke. Both paths get the same dab log, so any difference
//! is in the dab shaders, not in the dynamics.
//!
//! The harness is parameterised by `TipConfig`: auto tips (falloff shapes) and image tips (`ImageTip`, synthetic
//! masks plus the two bundled files decoded by the app's decode path). Each variant gets one `run_matrix` test;
//! the rows, strokes and comparison are shared.
//!
//! Needs a wgpu adapter. Panics with the reason when there is none, so a missing GPU never counts as a pass.

use std::collections::HashSet;
use std::sync::Arc;

use sketch_core::brush::dynamics::{SensorDynamicsMapping, SensorType};
use sketch_core::brush::krita_mask::AutoMaskShape;
use sketch_core::brush::texture::{TextureConfig, TextureCutoffPolicy};
use sketch_core::brush::preset_load::decode_tip_file;
use sketch_core::brush::scatter::ScatterConfig;
use sketch_core::brush::tip::{BrushTipType, PredefinedTipData};
use sketch_core::brush::{PaintingMode, PatternData, TextureBlendMode};
use sketch_core::{BrushConfig, CompositeStack, PixelBrushEngine, StrokeEvent};
use sketch_gpu::{check_supported, gpu_dab_from_record, request_device, stroke_texture_offset, texture_mask_lut, GpuBrushRenderer, StrokeSettings, StrokeTexture};

/// Parity bound from the plan: f16 coverage rounding plus the 8-bit store, at most 4/255 per channel.
const MAX_CHANNEL_DIFF: u8 = 4;
const STROKE_SEED: u64 = 7;
/// Seed for the pairwise row generator. Fixed, so the matrix is the same on every run.
const PAIRWISE_SEED: u64 = 0x5eed_0001;

/// Which tip the row paints with: an auto tip with its falloff, or an image tip.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TipConfig {
    Auto(AutoMaskShape),
    Image(ImageTip),
}

impl TipConfig {
    fn label(self) -> &'static str {
        match self {
            Self::Auto(AutoMaskShape::Circle) => "circle",
            Self::Auto(AutoMaskShape::Gauss) => "gauss",
            Self::Image(kind) => kind.label(),
        }
    }

    /// Whether the CPU paints anything with this tip. A tip with a 1 px side never does (see `ImageTip::paints`).
    fn paints(self) -> bool {
        match self {
            Self::Auto(_) => true,
            Self::Image(kind) => kind.paints(),
        }
    }
}

/// Image tips the matrix paints. Synthetic ones cover the shapes and sizes; the last two are bundled files.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ImageTip {
    /// 40 x 20 soft ellipse: the width drives the size, the height is half of it.
    Wide,
    /// 20 x 40 soft ellipse.
    Tall,
    /// One pixel. The CPU samples no point (the edge cut leaves no sample), so it paints nothing.
    OnePixel,
    /// 2 x 1: a one-pixel row, which the CPU also never samples.
    TwoByOne,
    /// 2 x 2 with four different values, the smallest tip with a real bilinear sample.
    TwoByTwo,
    /// 12 x 12 hard-edged checker with 3 px cells: every bilinear cell edge is a full-contrast step.
    Checker,
    /// 24 x 24 smooth diagonal ramp.
    Gradient,
    /// 2048 x 2048 soft ellipse, the largest tip the matrix paints.
    Large,
    /// `resources/brushes/bokey_circle.gbr`, decoded by `decode_tip_file`.
    BundledGbr,
    /// `resources/brushes/chalk.png`, decoded by `decode_tip_file`.
    BundledPng,
}

impl ImageTip {
    fn label(self) -> &'static str {
        match self {
            Self::Wide => "image-wide",
            Self::Tall => "image-tall",
            Self::OnePixel => "image-1x1",
            Self::TwoByOne => "image-2x1",
            Self::TwoByTwo => "image-2x2",
            Self::Checker => "image-checker",
            Self::Gradient => "image-gradient",
            Self::Large => "image-2048",
            Self::BundledGbr => "image-bokey-gbr",
            Self::BundledPng => "image-chalk-png",
        }
    }

    /// False for a tip with a 1 px side: the CPU's edge cut (`yr >= src - 1`) rejects every sample, so the dab is empty.
    fn paints(self) -> bool {
        !matches!(self, Self::OnePixel | Self::TwoByOne)
    }

    /// The decoded tip. Synthetic masks are built here; the bundled files go through the app's decode path.
    fn data(self) -> PredefinedTipData {
        match self {
            Self::Wide => soft_ellipse(40, 20),
            Self::Tall => soft_ellipse(20, 40),
            Self::OnePixel => PredefinedTipData { width: 1, height: 1, mask: vec![200], color_data: None },
            Self::TwoByOne => PredefinedTipData { width: 2, height: 1, mask: vec![255, 90], color_data: None },
            Self::TwoByTwo => PredefinedTipData { width: 2, height: 2, mask: vec![0, 255, 128, 64], color_data: None },
            Self::Checker => checker(12, 3),
            Self::Gradient => gradient(24),
            Self::Large => soft_ellipse(2048, 2048),
            Self::BundledGbr => decode_tip_file("bokey_circle.gbr", BOKEY_GBR).expect("bokey_circle.gbr decodes"),
            Self::BundledPng => decode_tip_file("chalk.png", CHALK_PNG).expect("chalk.png decodes"),
        }
    }
}

const BOKEY_GBR: &[u8] = include_bytes!("../../../../resources/brushes/bokey_circle.gbr");
const CHALK_PNG: &[u8] = include_bytes!("../../../../resources/brushes/chalk.png");

/// A `width` x `height` soft ellipse: 255 at the centre, falling to 0 at the edge.
fn soft_ellipse(width: u32, height: u32) -> PredefinedTipData {
    let mut mask = Vec::with_capacity((width * height) as usize);
    for y in 0..height {
        for x in 0..width {
            let nx = (x as f32 + 0.5) / width as f32 * 2.0 - 1.0;
            let ny = (y as f32 + 0.5) / height as f32 * 2.0 - 1.0;
            let radius_sq = nx * nx + ny * ny;
            mask.push(if radius_sq >= 1.0 { 0 } else { (255.0 * (1.0 - radius_sq)) as u8 });
        }
    }
    PredefinedTipData { width, height, mask, color_data: None }
}

/// A `side` x `side` checker of `cell` px squares, 0 and 255, so every cell edge is a hard step.
fn checker(side: u32, cell: u32) -> PredefinedTipData {
    let mask = (0..side * side).map(|index| if ((index % side) / cell + (index / side) / cell) % 2 == 0 { 255 } else { 0 }).collect();
    PredefinedTipData { width: side, height: side, mask, color_data: None }
}

/// A `side` x `side` diagonal ramp from 0 to 255.
fn gradient(side: u32) -> PredefinedTipData {
    let last = (2 * side - 2) as f32;
    let mask = (0..side * side).map(|index| ((((index % side) + (index / side)) as f32 / last) * 255.0) as u8).collect();
    PredefinedTipData { width: side, height: side, mask, color_data: None }
}

const DIAMETERS: [f32; 8] = [1.0, 2.0, 3.0, 8.0, 31.0, 100.0, 500.0, 1000.0];
const SOFTNESSES: [f32; 3] = [0.0, 0.5, 1.0];
const ASPECTS: [f32; 3] = [1.0, 0.3, 0.05];
/// 0 and a tiny non-zero angle take the unrotated fast path; 0.0115 deg (0.0002 rad) is the smallest rotated one.
const ANGLES_DEG: [f32; 7] = [0.0, 0.001, 0.0115, 17.0, 90.0, 200.0, 359.0];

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
const LEVELS: [usize; 13] = [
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
    2, // scatter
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
    scatter: bool,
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
            scatter: row[11] == 1,
            input: INPUTS[row[12]],
        }
    }

    fn describe(&self, tip: TipConfig) -> String {
        format!(
            "{} d={} soft={} aspect={} angle={} aa={} place={:?} dyn={} flow_op={} colour={} stroke={:?} texture={} scatter={} input={:?}",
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
            self.scatter,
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
    fn expects_paint(&self, tip: TipConfig) -> bool {
        self.placement != Placement::FullyOutside && self.input == Input::Normal && tip.paints()
    }
}

/// The brush config a row describes, for one tip.
fn config_for(tip: TipConfig, case: &Case) -> BrushConfig {
    let (flow, opacity) = if case.flow_opacity { (0.6, 0.7) } else { (1.0, 1.0) };
    let color = if case.colour { [200, 40, 120, 255] } else { [0, 0, 0, 255] };
    let aspect_ratio = if case.input == Input::ZeroAspect { 0.0 } else { case.aspect };
    let angle = if case.input == Input::NanAngle { f32::NAN } else { case.angle_deg.to_radians() };
    let tip_type = match tip {
        TipConfig::Auto(_) => BrushTipType::Auto { aspect_ratio, angle_radians: angle },
        TipConfig::Image(kind) => BrushTipType::Predefined { tip_data: Arc::new(kind.data()), scale: 1.0, angle_radians: angle },
    };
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
        tip_type,
        ..BrushConfig::default()
    };
    if let TipConfig::Auto(shape) = tip {
        config.auto_mask = shape;
    }
    config.size_by_pressure = case.dynamics;
    config.opacity_by_pressure = case.dynamics;
    if case.dynamics {
        config.dynamics.set_mapping("angle", Some(SensorDynamicsMapping::new(SensorType::Pressure, 0.0, 0.5)));
    }
    if case.scatter {
        config.scatter = ScatterConfig { enabled: true, strength: 0.8, ..ScatterConfig::default() };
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
    let texture = config.texture.as_ref().zip(lut).zip(offset).map(|((texture, lut), offset)| StrokeTexture { pattern: texture.pattern.as_ref(), offset, scale: texture.scale, mode: texture.mode, soft: texture.use_soft_texturing, lut });
    let image_tip = match &config.tip_type {
        BrushTipType::Predefined { tip_data, .. } => Some(tip_data.as_ref()),
        BrushTipType::Auto { .. } => None,
    };
    renderer.begin_stroke(&StrokeSettings { opacity: config.opacity, color: config.color, texture, image_tip }).expect("begin stroke");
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

/// Worst channel difference over all pixels, and the number of CPU pixels with paint. Alpha is compared raw. Colour is
/// compared raw where both sides have alpha of at least 2. Below that the stored colour is 8-bit noise (the CPU and the
/// GPU keep different RGB when alpha rounds to 0 or 1), so it is compared premultiplied by alpha, which is what composites.
/// A pixel with alpha 0 on both sides compares alpha only.
fn compare_layers(cpu: &[u8], gpu: &[u8]) -> RowResult {
    let mut max_diff = 0u8;
    let mut painted = 0;
    for (a, b) in cpu.chunks_exact(4).zip(gpu.chunks_exact(4)) {
        if a[3] != 0 {
            painted += 1;
        }
        max_diff = max_diff.max(a[3].abs_diff(b[3]));
        if a[3] == 0 && b[3] == 0 {
            continue;
        }
        let raw = a[3] >= 2 && b[3] >= 2;
        for channel in 0..3 {
            let (left, right) = if raw { (a[channel] as u32, b[channel] as u32) } else { (premul(a[channel], a[3]), premul(b[channel], b[3])) };
            max_diff = max_diff.max(left.abs_diff(right).min(255) as u8);
        }
    }
    RowResult { max_diff, painted }
}

/// Colour times alpha, rounded, for the premultiplied comparison.
fn premul(colour: u8, alpha: u8) -> u32 {
    (colour as u32 * alpha as u32 + 127) / 255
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
        if case.expects_paint(tip) && result.painted == 0 {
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

#[test]
fn image_wide_matrix_matches_cpu() {
    run_matrix(TipConfig::Image(ImageTip::Wide));
}

#[test]
fn image_tall_matrix_matches_cpu() {
    run_matrix(TipConfig::Image(ImageTip::Tall));
}

#[test]
fn image_one_pixel_matrix_matches_cpu() {
    run_matrix(TipConfig::Image(ImageTip::OnePixel));
}

#[test]
fn image_two_by_one_matrix_matches_cpu() {
    run_matrix(TipConfig::Image(ImageTip::TwoByOne));
}

#[test]
fn image_two_by_two_matrix_matches_cpu() {
    run_matrix(TipConfig::Image(ImageTip::TwoByTwo));
}

#[test]
fn image_checker_matrix_matches_cpu() {
    run_matrix(TipConfig::Image(ImageTip::Checker));
}

#[test]
fn image_gradient_matrix_matches_cpu() {
    run_matrix(TipConfig::Image(ImageTip::Gradient));
}

#[test]
fn image_large_matrix_matches_cpu() {
    run_matrix(TipConfig::Image(ImageTip::Large));
}

#[test]
fn image_bundled_gbr_matrix_matches_cpu() {
    run_matrix(TipConfig::Image(ImageTip::BundledGbr));
}

#[test]
fn image_bundled_png_matrix_matches_cpu() {
    run_matrix(TipConfig::Image(ImageTip::BundledPng));
}


/// Paper texture blend modes, all nine in `TextureBlendMode` order.
const TEXTURE_MODES: [TextureBlendMode; 9] = [
    TextureBlendMode::Multiply,
    TextureBlendMode::Subtract,
    TextureBlendMode::Add,
    TextureBlendMode::Screen,
    TextureBlendMode::Overlay,
    TextureBlendMode::Divide,
    TextureBlendMode::Darken,
    TextureBlendMode::Lighten,
    TextureBlendMode::Parallel,
];
/// Texture strengths: off, a mid value that is not a byte step, and full. Zero erases under the non-soft Multiply and Subtract.
const TEXTURE_STRENGTHS: [f32; 3] = [0.0, 0.45, 1.0];
/// One circle, one gauss and one image tip, so the texture runs on every falloff kind the GPU paints.
const TEXTURE_TIPS: [TipConfig; 3] = [TipConfig::Auto(AutoMaskShape::Circle), TipConfig::Auto(AutoMaskShape::Gauss), TipConfig::Image(ImageTip::Wide)];

/// The texture for one matrix row. `loaded` turns on every other knob: scale, offsets (fixed and random), brightness,
/// contrast, invert, neutral point and a cutoff. The plain row keeps the defaults.
fn texture_for(mode: TextureBlendMode, soft: bool, strength: f32, loaded: bool) -> TextureConfig {
    let bytes: Vec<u8> = (0..16 * 16).map(|i: u32| ((i * 37 + (i / 16) * 91) % 256) as u8).collect();
    let mut texture = TextureConfig { pattern: Arc::new(PatternData::from_grayscale(16, 16, bytes)), mode, use_soft_texturing: soft, strength, ..TextureConfig::default() };
    if loaded {
        texture.scale = 1.7;
        texture.offset_x = 5;
        texture.offset_y = -3;
        texture.random_offset_x = true;
        texture.brightness = -0.1;
        texture.contrast = 1.6;
        texture.invert = true;
        texture.neutral_point = 0.3;
        texture.cutoff_left = 0.1;
        texture.cutoff_right = 0.9;
        texture.cutoff_policy = TextureCutoffPolicy::Opaque;
    }
    texture
}

/// The stroke every texture row paints: a long, pressure-driven, coloured stroke at 20 px, so strength dynamics act.
fn texture_case() -> Case {
    Case {
        diameter: 20.0,
        softness: 0.5,
        aspect: 1.0,
        angle_deg: 17.0,
        antialias: true,
        placement: Placement::Centred,
        dynamics: true,
        flow_opacity: false,
        colour: true,
        stroke: Stroke::Long,
        texture: true,
        scatter: false,
        input: Input::Normal,
    }
}

/// The brush config for one texture row. `loaded` also makes the strength follow pressure, as a texture-strength curve.
fn texture_config_for(tip: TipConfig, texture: TextureConfig, loaded: bool) -> BrushConfig {
    let mut config = config_for(tip, &texture_case());
    config.texture = Some(texture);
    config.texture_by_pressure = loaded;
    if loaded {
        config.dynamics.set_mapping("texture_strength", Some(SensorDynamicsMapping::new(SensorType::Pressure, 0.0, 0.5)));
    }
    config
}

/// Every texture mode x soft x strength x knob set, on the circle, gauss and image tips. Each row must match within
/// `MAX_CHANNEL_DIFF`, and must paint unless the texture erases everything (non-soft Multiply or Subtract at zero).
#[test]
fn texture_modes_match_cpu() {
    let case = texture_case();
    let events = stroke_events(&case);
    let mut failures = Vec::new();
    let mut rows = 0;
    let mut worst: Option<(u8, String)> = None;
    for tip in TEXTURE_TIPS {
        for mode in TEXTURE_MODES {
            for soft in [false, true] {
                for strength in TEXTURE_STRENGTHS {
                    for loaded in [false, true] {
                        rows += 1;
                        let config = texture_config_for(tip, texture_for(mode, soft, strength, loaded), loaded);
                        let side = case.side();
                        let cpu = cpu_layer(&config, &events, side);
                        let (gpu, _) = gpu_layer(&config, &events, side);
                        let result = compare_layers(&cpu, &gpu);
                        let label = format!("{} {mode:?} soft={soft} strength={strength} loaded={loaded}", tip.label());
                        if worst.as_ref().is_none_or(|(diff, _)| result.max_diff > *diff) {
                            worst = Some((result.max_diff, label.clone()));
                        }
                        if result.max_diff > MAX_CHANNEL_DIFF {
                            failures.push(format!("{label}: max diff {}/255 (bound {MAX_CHANNEL_DIFF})", result.max_diff));
                        }
                        let erases_all = !soft && strength == 0.0 && matches!(mode, TextureBlendMode::Multiply | TextureBlendMode::Subtract);
                        if !erases_all && result.painted == 0 {
                            failures.push(format!("{label}: expected paint, CPU layer is empty"));
                        }
                    }
                }
            }
        }
    }
    let (diff, label) = worst.expect("at least one row");
    eprintln!("[texture matrix] {rows} rows; worst diff {diff}/255 at {label}");
    assert!(failures.is_empty(), "{} of {rows} texture rows failed:\n{}", failures.len(), failures.join("\n"));
}
