//! Headless wgpu renderer for one wash stroke on one canvas layer.
//!
//! Per input event the renderer receives the core's dab list, runs one instanced dab pass into the
//! coverage target (blending does the wash accumulation), then one scissored composite pass over the
//! dirty rectangle that writes the layer and the paper-composited display. Textures never leave the GPU
//! during a stroke. Nothing here is platform specific: wgpu picks the backend (Metal on macOS).

use std::ops::Range;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{mpsc, Arc};

use bytemuck::{Pod, Zeroable};
use sketch_core::brush::tip::PredefinedTipData;
use sketch_core::brush::{ColorBlendMode, PaintingMode, PatternData, TextureBlendMode};

use crate::dab::{check_image_tip_size, GpuDab};
use sketch_core::brush::krita_gauss_mask::erf_table;

/// Coverage is stored as f16: the smallest blendable float format with the right accumulation behaviour.
const COVERAGE_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::R16Float;
const CANVAS_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;
const DAB_STRIDE: u64 = std::mem::size_of::<GpuDab>() as u64;
/// Buildup copies each dab's box before painting it. These bound how many copied bytes may be in flight on the GPU at
/// once (submitted, not yet finished), and how many one frame may add. Over the cap, dabs wait in `pending` for a later
/// frame, so memory stays bounded and the main thread never waits for the GPU.
pub const BUILDUP_INFLIGHT_CAP: u64 = 64 << 20;
const BUILDUP_CHUNK_BYTES: u64 = 16 << 20;
/// Most buildup dabs in one submission. Each dab is a box copy plus a render pass, and one command buffer holding about
/// 1400 of them lost the device on Apple M4 (see `batch_flush_stress`; 1024 was fine). 256 leaves a 4x margin, and the
/// submissions run in order on one queue, so the pixels are the same as one big buffer.
pub const BUILDUP_DABS_PER_SUBMIT: usize = 256;

/// Bytes a buildup dab copies: its whole box, 4 bytes per RGBA8 pixel.
/// A submission this big is logged before it is sent, so a device loss can be matched to it. Thresholds are well above
/// what a normal event produces (a thin brush gives a few hundred dabs per event).
pub const LARGE_SUBMISSION_DABS: usize = 2000;
pub const LARGE_SUBMISSION_COPY_BYTES: u64 = 8 << 20;

/// Diagnostics only: a one-line description of the last submission the renderer made. The device-lost handler in
/// `present.rs` prints it, so a loss can be matched to the work in flight. Never read by drawing code.
static LAST_SUBMISSION: std::sync::Mutex<String> = std::sync::Mutex::new(String::new());

fn set_last_submission(description: String) {
    if let Ok(mut last) = LAST_SUBMISSION.lock() {
        *last = description;
    }
}

/// The description of the last flush submitted by any renderer, or an empty string before the first one.
pub fn last_submission() -> String {
    LAST_SUBMISSION.lock().map(|last| last.clone()).unwrap_or_default()
}

/// True when one submission carries enough dabs or copied bytes to be worth logging.
pub fn is_large_submission(dabs: usize, copied_bytes: u64) -> bool {
    dabs > LARGE_SUBMISSION_DABS || copied_bytes > LARGE_SUBMISSION_COPY_BYTES
}

/// Splits a dab range into consecutive ranges of at most `BUILDUP_DABS_PER_SUBMIT` dabs. An empty range gives none.
fn buildup_submission_ranges(range: Range<usize>) -> impl Iterator<Item = Range<usize>> {
    range.clone().step_by(BUILDUP_DABS_PER_SUBMIT).map(move |start| start..(start + BUILDUP_DABS_PER_SUBMIT).min(range.end))
}

fn dab_copy_bytes(dab: &GpuDab) -> u64 {
    dab.size_x as u64 * dab.size_y as u64 * 4
}

/// Buildup tile edge in pixels: one workgroup per tile, so each tile's dab list is read by 8x8 invocations.
pub const BUILDUP_TILE: u32 = 8;

/// Uniform for one buildup dispatch: the chunk's box on the canvas and its tile grid. 32 bytes, matching `BuildupRange`
/// in `shaders/dab.wgsl`.
#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
struct BuildupRangeUniform {
    tiles_x: u32,
    tiles_y: u32,
    origin_x: i32,
    origin_y: i32,
    extent_x: u32,
    extent_y: u32,
    _pad: [u32; 2],
}

/// Per-tile lists of the dabs that touch each tile of one chunk's box, in dab order. `offsets` has one entry per tile
/// plus one: tile `t` owns `dabs[offsets[t]..offsets[t + 1]]`, which holds absolute dab-buffer indices.
#[derive(Debug, Clone, PartialEq, Eq)]
struct TileBins {
    offsets: Vec<u32>,
    dabs: Vec<u32>,
}

/// The tile columns and rows (inclusive) a dab's box covers inside `rect`, or `None` when it misses `rect`.
fn dab_tile_span(dab: &GpuDab, rect: DirtyRect) -> Option<[usize; 4]> {
    let x0 = (dab.blit_x as i64).max(rect.x as i64);
    let y0 = (dab.blit_y as i64).max(rect.y as i64);
    let x1 = (dab.blit_x as i64 + dab.size_x as i64).min(rect.x as i64 + rect.w as i64);
    let y1 = (dab.blit_y as i64 + dab.size_y as i64).min(rect.y as i64 + rect.h as i64);
    if x1 <= x0 || y1 <= y0 {
        return None;
    }
    let tile = BUILDUP_TILE as i64;
    let (lx0, ly0) = (x0 - rect.x as i64, y0 - rect.y as i64);
    let (lx1, ly1) = (x1 - 1 - rect.x as i64, y1 - 1 - rect.y as i64);
    Some([(lx0 / tile) as usize, (lx1 / tile) as usize, (ly0 / tile) as usize, (ly1 / tile) as usize])
}

/// Bins the dabs of `range` by the tiles of `rect`, in one counting pass and one fill pass. Dabs that miss `rect` are
/// left out. Each tile's list keeps dab order, which is what makes the per-pixel result match the CPU.
fn tile_bins(dabs: &[GpuDab], range: Range<usize>, rect: DirtyRect) -> TileBins {
    let tiles_x = rect.w.div_ceil(BUILDUP_TILE) as usize;
    let tiles_y = rect.h.div_ceil(BUILDUP_TILE) as usize;
    let tile_count = tiles_x * tiles_y;
    let spans: Vec<(usize, [usize; 4])> = range.filter_map(|index| dab_tile_span(&dabs[index], rect).map(|span| (index, span))).collect();
    let mut offsets = vec![0u32; tile_count + 1];
    for (_, [x0, x1, y0, y1]) in &spans {
        for ty in *y0..=*y1 {
            for tx in *x0..=*x1 {
                offsets[ty * tiles_x + tx + 1] += 1;
            }
        }
    }
    for tile in 0..tile_count {
        offsets[tile + 1] += offsets[tile];
    }
    let mut cursor = offsets.clone();
    let mut tile_dabs = vec![0u32; offsets[tile_count] as usize];
    for (index, [x0, x1, y0, y1]) in &spans {
        for ty in *y0..=*y1 {
            for tx in *x0..=*x1 {
                let tile = ty * tiles_x + tx;
                tile_dabs[cursor[tile] as usize] = *index as u32;
                cursor[tile] += 1;
            }
        }
    }
    TileBins { offsets, dabs: tile_dabs }
}

/// Uniform for the dab pass. Scalars only, 68 bytes, matching `struct Frame` in `shaders/dab.wgsl`.
#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
struct FrameUniform {
    canvas_w: u32,
    canvas_h: u32,
    pattern_w: u32,
    pattern_h: u32,
    offset_x: i32,
    offset_y: i32,
    inv_scale: f32,
    cap: f32,
    texture_mode: u32,
    texture_soft: u32,
    /// Stroke colour as bytes (buildup) and the erase flag. Read only by the buildup shader.
    color_r: u32,
    color_g: u32,
    color_b: u32,
    color_a: u32,
    erase: u32,
    /// `ColorBlendMode` discriminant for the colour over the layer (buildup and wash). Read only when not erasing.
    blend: u32,
    /// 1 when the active layer has Alpha Lock. Read by the buildup shader.
    alpha_lock: u32,
}

/// Uniform for the composite pass, matching `struct Composite` in `shaders/composite.wgsl`.
#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
struct CompositeUniform {
    color: [f32; 4],
    paper: [f32; 4],
    /// `[0]`: 1 when the stroke erases. `[1]`: the `ColorBlendMode` discriminant used when not erasing.
    flags: [u32; 4],
}

/// Which canvas texture the display is rebuilt from. Wash rebuilds it from coverage over the pre-stroke layer. Buildup
/// rebuilds it from the layer itself, which already holds the finished pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DisplaySource {
    Coverage,
    Layer,
    /// The buildup release tail: a copy of the layer's rect with the tail's dabs painted on it.
    Tail,
}

/// Stroke-level settings, fixed for the whole stroke.
pub struct StrokeSettings<'a> {
    /// Stroke opacity: the cap every coverage approaches and never passes. Buildup uses it per dab (flow x opacity).
    pub opacity: f32,
    /// Brush colour, RGBA8.
    pub color: [u8; 4],
    /// Wash accumulates coverage and composites once. Buildup composites every dab onto the layer in order.
    pub painting: PaintingMode,
    /// Erase (destination-out) instead of the colour over the layer.
    pub erase: bool,
    /// Alpha Lock on the active layer: the colour changes RGB only, and transparent pixels stay as they are.
    pub alpha_locked: bool,
    /// Colour blend mode for the colour over the layer, as `composite_pixel` applies it. Ignored when `erase` is set.
    pub blend_mode: ColorBlendMode,
    /// Paper texture, if the brush has one. `lut` comes from `dab::texture_mask_lut`.
    pub texture: Option<StrokeTexture<'a>>,
    /// Image tip mask, if the brush uses a predefined tip. Uploaded once here, read by every dab of the stroke.
    pub image_tip: Option<&'a PredefinedTipData>,
}

/// Paper texture settings for one stroke.
pub struct StrokeTexture<'a> {
    pub pattern: &'a PatternData,
    pub offset: (i32, i32),
    pub scale: f32,
    /// Blend mode and UseSoftTexturing, as `TextureConfig::mode` and `use_soft_texturing`.
    pub mode: TextureBlendMode,
    pub soft: bool,
    pub lut: [u32; 256],
}

/// Pattern scale to the shader's multiplier, as `apply_texture_to_dab` uses it. A scale within 0.001 of 1 takes the
/// CPU's unit path, which ignores the scale, so it maps to 1 here too.
fn texture_inv_scale(scale: f32) -> f32 {
    if (scale - 1.0).abs() < 0.001 {
        1.0
    } else {
        1.0 / scale.max(0.01)
    }
}

/// Dirty rectangle in canvas pixels, already clipped to the canvas.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DirtyRect {
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
}

/// The GPU, its canvas textures and both pipelines. One instance paints one canvas.
pub struct GpuBrushRenderer {
    device: wgpu::Device,
    queue: wgpu::Queue,
    width: u32,
    height: u32,
    /// Layer pixels: the stroke's output after each event.
    layer: wgpu::Texture,
    /// Layer pixels before the current stroke. The wash is always rebuilt from this, as `WashStroke` does.
    original: wgpu::Texture,
    /// Layer over paper: what the screen shows.
    display: wgpu::Texture,
    /// Per-pixel stroke coverage, in `[0, cap]`.
    coverage: wgpu::Texture,
    /// Coverage saved under the release tail's rect while the tail is painted, then put back. Same size as `coverage`.
    coverage_backup: wgpu::Texture,
    /// Buildup: the layer's pixels under the dab being painted, copied before each dab so the dab reads what earlier dabs
    /// left. Canvas-sized, RGBA8 like the layer.
    before_dab: wgpu::Texture,
    /// Buildup: the layer's rect with the release tail painted on it, shown on the display and never written to the layer.
    tail_layer: wgpu::Texture,
    /// The current stroke is buildup (`PaintingMode::Buildup`). Set by `begin_stroke`.
    buildup: bool,
    pattern: wgpu::Texture,
    /// Image tip mask of the current stroke (R8Unorm). A 1x1 dummy when the stroke has no image tip.
    image_tip: wgpu::Texture,
    frame_buffer: wgpu::Buffer,
    composite_buffer: wgpu::Buffer,
    lut_buffer: wgpu::Buffer,
    /// `erf` sampled on the core's table grid, for the gauss falloff. Uploaded once in `new`.
    erf_buffer: wgpu::Buffer,
    dab_buffer: wgpu::Buffer,
    dab_capacity: u64,
    dab_pipeline: wgpu::RenderPipeline,
    composite_pipeline: wgpu::RenderPipeline,
    /// Display-only composite (`fs_display`), used for the transient release tail.
    display_pipeline: wgpu::RenderPipeline,
    /// Buildup: a chunk of dabs applied in order per pixel, from `before_dab` into the layer or the tail layer (`cs_buildup`).
    buildup_pipeline: wgpu::ComputePipeline,
    buildup_layout: wgpu::BindGroupLayout,
    /// Buildup per-dispatch resources, persistent so a chunk costs two writes and a submit, not new objects: the range
    /// uniform, the tile offsets (sized for a full-canvas tile grid), the tile dab lists (grown by doubling), and the
    /// bind groups over them, one per target.
    buildup_range: wgpu::Buffer,
    buildup_offsets: wgpu::Buffer,
    buildup_tile_dabs: wgpu::Buffer,
    buildup_tile_dab_capacity: u64,
    buildup_layer_bind: wgpu::BindGroup,
    buildup_tail_bind: wgpu::BindGroup,
    /// Buildup display: a finished canvas texture over paper (`fs_layer_display`).
    layer_display_pipeline: wgpu::RenderPipeline,
    /// Wash tail, layer output into `tail_layer` (`fs_tail_layer`), so the tail can be composited over other layers.
    tail_layer_pipeline: wgpu::RenderPipeline,
    /// Dabs queued since the last `flush_frame`. They are painted in one pass, so one submit covers a frame. Buildup
    /// paints only a budgeted prefix per frame (see `BUILDUP_INFLIGHT_CAP`), so the rest waits here, in order.
    pending: Vec<GpuDab>,
    /// Buildup: copied bytes submitted but not yet finished on the GPU. Decremented by `on_submitted_work_done`.
    inflight: Arc<AtomicU64>,
    /// Highest value `inflight` reached, for tests and benches.
    inflight_peak: u64,
    /// The release tail to show. Replaced, never added to: only the latest tail is kept. It stays on the display across
    /// flushes until `queue_tail_dabs` replaces it or a flush recomposites its rect.
    tail: Vec<GpuDab>,
    /// Set by `queue_tail_dabs`, cleared by `flush_frame`: the tail must be redrawn on the next flush.
    tail_changed: bool,
    /// Canvas rect whose display currently shows a tail. The next flush recomposites it from the real coverage.
    tail_shown: Option<DirtyRect>,
    dab_layout: wgpu::BindGroupLayout,
    composite_layout: wgpu::BindGroupLayout,
    dab_bind: wgpu::BindGroup,
    composite_bind: wgpu::BindGroup,
    /// Buildup display, reading the layer and the tail layer (binding 1 of the composite layout).
    layer_display_bind: wgpu::BindGroup,
    tail_display_bind: wgpu::BindGroup,
    frame: FrameUniform,
}

/// Creates a headless device on the best available backend (Metal on macOS). Errors are human-readable.
pub fn request_device() -> Result<(wgpu::Device, wgpu::Queue, String), String> {
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
    let options = wgpu::RequestAdapterOptions { power_preference: wgpu::PowerPreference::HighPerformance, force_fallback_adapter: false, compatible_surface: None, apply_limit_buckets: false };
    let adapter = pollster::block_on(instance.request_adapter(&options)).map_err(|error| format!("no GPU adapter: {error}"))?;
    let info = adapter.get_info();
    let description = format!("{} ({:?})", info.name, info.backend);
    let descriptor = wgpu::DeviceDescriptor { label: Some("sketch_gpu"), ..Default::default() };
    let (device, queue) = pollster::block_on(adapter.request_device(&descriptor)).map_err(|error| format!("no GPU device: {error}"))?;
    Ok((device, queue, description))
}

fn canvas_texture(device: &wgpu::Device, width: u32, height: u32, label: &str, usage: wgpu::TextureUsages) -> wgpu::Texture {
    device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: CANVAS_FORMAT,
        usage,
        view_formats: &[],
        texture_binding_view_dimension: None,
    })
}

fn texture_entry(binding: u32, visibility: wgpu::ShaderStages) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility,
        ty: wgpu::BindingType::Texture { sample_type: wgpu::TextureSampleType::Float { filterable: false }, view_dimension: wgpu::TextureViewDimension::D2, multisampled: false },
        count: None,
    }
}

fn buffer_entry(binding: u32, visibility: wgpu::ShaderStages, ty: wgpu::BufferBindingType) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry { binding, visibility, ty: wgpu::BindingType::Buffer { ty, has_dynamic_offset: false, min_binding_size: None }, count: None }
}

fn blend_over() -> wgpu::BlendState {
    // src is (step * cap, 0, 0, step): out = src + dst * (1 - step).
    let component = wgpu::BlendComponent { src_factor: wgpu::BlendFactor::One, dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha, operation: wgpu::BlendOperation::Add };
    wgpu::BlendState { color: component, alpha: component }
}

impl GpuBrushRenderer {
    /// Creates the canvas textures and pipelines for a `width` x `height` layer, cleared to transparent
    /// with white paper on the display.
    pub fn new(device: wgpu::Device, queue: wgpu::Queue, width: u32, height: u32) -> Self {
        let canvas_usage = wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_SRC | wgpu::TextureUsages::COPY_DST;
        // The layer and the tail layer are written by the buildup compute pass, so they also need storage usage.
        let layer_usage = canvas_usage | wgpu::TextureUsages::STORAGE_BINDING;
        let layer = canvas_texture(&device, width, height, "layer", layer_usage);
        let original = canvas_texture(&device, width, height, "original", canvas_usage);
        let display = canvas_texture(&device, width, height, "display", canvas_usage);
        let coverage = coverage_texture(&device, width, height, "coverage");
        let coverage_backup = coverage_texture(&device, width, height, "coverage backup");
        let before_dab = canvas_texture(&device, width, height, "before dab", canvas_usage);
        let tail_layer = canvas_texture(&device, width, height, "tail layer", layer_usage);
        let pattern = pattern_texture(&device, &queue, &PatternData::from_grayscale(1, 1, vec![255]));
        let image_tip = mask_texture(&device, &queue, "image tip", 1, 1, &[0]);
        let frame_buffer = uniform_buffer(&device, std::mem::size_of::<FrameUniform>() as u64, "frame");
        let composite_buffer = uniform_buffer(&device, std::mem::size_of::<CompositeUniform>() as u64, "composite");
        let lut_buffer = device.create_buffer(&wgpu::BufferDescriptor { label: Some("mask lut"), size: 256 * 4, usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false });
        let erf = erf_table();
        let erf_buffer = device.create_buffer(&wgpu::BufferDescriptor { label: Some("erf table"), size: (erf.len() * 4) as u64, usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false });
        queue.write_buffer(&erf_buffer, 0, bytemuck::cast_slice(&erf));
        let dab_capacity = 256;
        let dab_buffer = dab_storage(&device, dab_capacity);

        let dab_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("dab layout"),
            entries: &[
                buffer_entry(0, wgpu::ShaderStages::VERTEX_FRAGMENT, wgpu::BufferBindingType::Uniform),
                buffer_entry(1, wgpu::ShaderStages::VERTEX_FRAGMENT, wgpu::BufferBindingType::Storage { read_only: true }),
                buffer_entry(2, wgpu::ShaderStages::FRAGMENT, wgpu::BufferBindingType::Storage { read_only: true }),
                texture_entry(3, wgpu::ShaderStages::FRAGMENT),
                buffer_entry(4, wgpu::ShaderStages::FRAGMENT, wgpu::BufferBindingType::Storage { read_only: true }),
                texture_entry(5, wgpu::ShaderStages::FRAGMENT),
                texture_entry(6, wgpu::ShaderStages::FRAGMENT),
            ],
        });
        let composite_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("composite layout"),
            entries: &[
                buffer_entry(0, wgpu::ShaderStages::FRAGMENT, wgpu::BufferBindingType::Uniform),
                texture_entry(1, wgpu::ShaderStages::FRAGMENT),
                texture_entry(2, wgpu::ShaderStages::FRAGMENT),
            ],
        });
        let buildup_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("buildup layout"),
            entries: &[
                buffer_entry(0, wgpu::ShaderStages::COMPUTE, wgpu::BufferBindingType::Uniform),
                buffer_entry(1, wgpu::ShaderStages::COMPUTE, wgpu::BufferBindingType::Storage { read_only: true }),
                buffer_entry(2, wgpu::ShaderStages::COMPUTE, wgpu::BufferBindingType::Storage { read_only: true }),
                texture_entry(3, wgpu::ShaderStages::COMPUTE),
                buffer_entry(4, wgpu::ShaderStages::COMPUTE, wgpu::BufferBindingType::Storage { read_only: true }),
                texture_entry(5, wgpu::ShaderStages::COMPUTE),
                texture_entry(6, wgpu::ShaderStages::COMPUTE),
                wgpu::BindGroupLayoutEntry { binding: 7, visibility: wgpu::ShaderStages::COMPUTE, ty: wgpu::BindingType::StorageTexture { access: wgpu::StorageTextureAccess::WriteOnly, format: CANVAS_FORMAT, view_dimension: wgpu::TextureViewDimension::D2 }, count: None },
                buffer_entry(8, wgpu::ShaderStages::COMPUTE, wgpu::BufferBindingType::Uniform),
                buffer_entry(9, wgpu::ShaderStages::COMPUTE, wgpu::BufferBindingType::Storage { read_only: true }),
                buffer_entry(10, wgpu::ShaderStages::COMPUTE, wgpu::BufferBindingType::Storage { read_only: true }),
            ],
        });
        let wash_pipeline = dab_pipeline(&device, &dab_layout, "fs_dab", COVERAGE_FORMAT, Some(blend_over()));
        let buildup_pipeline = buildup_compute_pipeline(&device, &buildup_layout);
        let buildup_range = uniform_buffer(&device, std::mem::size_of::<BuildupRangeUniform>() as u64, "buildup range");
        let tile_count = width.div_ceil(BUILDUP_TILE) as u64 * height.div_ceil(BUILDUP_TILE) as u64;
        let buildup_offsets = u32_storage_with_capacity(&device, "buildup tile offsets", tile_count + 1);
        let buildup_tile_dab_capacity = BUILDUP_TILE_DAB_CAPACITY;
        let buildup_tile_dabs = u32_storage_with_capacity(&device, "buildup tile dabs", buildup_tile_dab_capacity);
        let layer_and_display = [Some(canvas_target()), Some(canvas_target())];
        let composite_pipeline = composite_pipeline_for(&device, &composite_layout, "fs_composite", &layer_and_display);
        let display_pipeline = composite_pipeline_for(&device, &composite_layout, "fs_display", &[Some(canvas_target())]);
        let layer_display_pipeline = composite_pipeline_for(&device, &composite_layout, "fs_layer_display", &[Some(canvas_target())]);
        let tail_layer_pipeline = composite_pipeline_for(&device, &composite_layout, "fs_tail_layer", &[Some(canvas_target())]);
        let bindings = Bindings { frame: &frame_buffer, dabs: &dab_buffer, lut: &lut_buffer, erf: &erf_buffer, composite: &composite_buffer, pattern: &pattern, image_tip: &image_tip, original: &original, coverage: &coverage, before_dab: &before_dab, layer: &layer, tail_layer: &tail_layer };
        let groups = make_bind_groups(&device, &dab_layout, &composite_layout, &bindings);
        let (buildup_layer_bind, buildup_tail_bind) = make_buildup_binds(&device, &buildup_layout, &bindings, &buildup_range, &buildup_offsets, &buildup_tile_dabs);
        let mut renderer = Self {
            device,
            queue,
            width,
            height,
            layer,
            original,
            display,
            coverage,
            coverage_backup,
            before_dab,
            tail_layer,
            buildup: false,
            pattern,
            image_tip,
            frame_buffer,
            composite_buffer,
            lut_buffer,
            erf_buffer,
            dab_buffer,
            dab_capacity,
            dab_pipeline: wash_pipeline,
            composite_pipeline,
            display_pipeline,
            buildup_pipeline,
            layer_display_pipeline,
            tail_layer_pipeline,
            pending: Vec::new(),
            inflight: Arc::new(AtomicU64::new(0)),
            inflight_peak: 0,
            tail: Vec::new(),
            tail_changed: false,
            tail_shown: None,
            dab_layout,
            composite_layout,
            dab_bind: groups.dab,
            composite_bind: groups.composite,
            layer_display_bind: groups.layer_display,
            tail_display_bind: groups.tail_display,
            buildup_layout,
            buildup_range,
            buildup_offsets,
            buildup_tile_dabs,
            buildup_tile_dab_capacity,
            buildup_layer_bind,
            buildup_tail_bind,
            frame: FrameUniform { canvas_w: width, canvas_h: height, pattern_w: 1, pattern_h: 1, offset_x: 0, offset_y: 0, inv_scale: 1.0, cap: 1.0, texture_mode: 0, texture_soft: 0, color_r: 0, color_g: 0, color_b: 0, color_a: 0, erase: 0, blend: 0, alpha_lock: 0 },
        };
        // Paper is opaque white from the start, so a layer upload before any stroke composites over white, as the CPU does.
        let paper = CompositeUniform { color: [0.0; 4], paper: [1.0; 4], flags: [0; 4] };
        renderer.queue.write_buffer(&renderer.composite_buffer, 0, bytemuck::bytes_of(&paper));
        renderer.reset();
        renderer
    }

    /// Clears the layer to transparent and the display to paper, as a new canvas.
    pub fn reset(&mut self) {
        let mut encoder = self.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("reset") });
        clear_texture(&mut encoder, &self.layer, [0.0; 4]);
        clear_texture(&mut encoder, &self.display, [1.0; 4]);
        self.queue.submit([encoder.finish()]);
        self.tail.clear();
        self.tail_changed = false;
        self.tail_shown = None;
        self.wait();
    }

    /// Starts a stroke: copies the layer to `original`, clears coverage, and uploads the stroke settings and the image
    /// tip. Errors (before anything is changed) when the image tip does not fit one device texture, so the caller runs
    /// the stroke on CPU.
    pub fn begin_stroke(&mut self, settings: &StrokeSettings) -> Result<(), String> {
        if let Some(tip) = settings.image_tip {
            check_image_tip_size(tip, self.device.limits().max_texture_dimension_2d)?;
        }
        self.buildup = settings.painting == PaintingMode::Buildup;
        self.tail.clear();
        self.tail_changed = false;
        let mut encoder = self.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("begin stroke") });
        encoder.copy_texture_to_texture(self.layer.as_image_copy(), self.original.as_image_copy(), wgpu::Extent3d { width: self.width, height: self.height, depth_or_array_layers: 1 });
        clear_texture(&mut encoder, &self.coverage, [0.0; 4]);
        self.queue.submit([encoder.finish()]);
        let color = settings.color.map(|channel| channel as f32 / 255.0);
        let blend = settings.blend_mode as u32;
        let composite = CompositeUniform { color, paper: [1.0; 4], flags: [settings.erase as u32, blend, settings.alpha_locked as u32, 0] };
        self.queue.write_buffer(&self.composite_buffer, 0, bytemuck::bytes_of(&composite));
        self.frame.color_r = settings.color[0] as u32;
        self.frame.color_g = settings.color[1] as u32;
        self.frame.color_b = settings.color[2] as u32;
        self.frame.color_a = settings.color[3] as u32;
        self.frame.erase = settings.erase as u32;
        self.frame.blend = blend;
        self.frame.alpha_lock = settings.alpha_locked as u32;
        self.frame.cap = settings.opacity.clamp(0.0, 1.0);
        self.frame.pattern_w = 1;
        self.frame.pattern_h = 1;
        self.frame.inv_scale = 1.0;
        if let Some(texture) = &settings.texture {
            self.pattern = pattern_texture(&self.device, &self.queue, texture.pattern);
            self.frame.pattern_w = texture.pattern.width;
            self.frame.pattern_h = texture.pattern.height;
            self.frame.offset_x = texture.offset.0;
            self.frame.offset_y = texture.offset.1;
            self.frame.inv_scale = texture_inv_scale(texture.scale);
            self.frame.texture_mode = texture.mode as u32;
            self.frame.texture_soft = texture.soft as u32;
            self.queue.write_buffer(&self.lut_buffer, 0, bytemuck::cast_slice(&texture.lut));
        }
        self.queue.write_buffer(&self.frame_buffer, 0, bytemuck::bytes_of(&self.frame));
        // Replaced every stroke, so a stroke never reads the previous stroke's tip.
        self.image_tip = match settings.image_tip {
            Some(tip) => mask_texture(&self.device, &self.queue, "image tip", tip.width, tip.height, &tip.mask),
            None => mask_texture(&self.device, &self.queue, "image tip", 1, 1, &[0]),
        };
        self.rebuild_bind_groups();
        // Zero coverage leaves the layer as it is and rebuilds the display from it, so the first frame matches the CPU.
        self.composite_full();
        Ok(())
    }

    /// Writes CPU layer bytes for one canvas rect into the GPU layer (tightly packed, `rect.w * 4` bytes per row). The
    /// rest of the layer is untouched. Queued, not waited for. The next `begin_stroke` copies the whole layer to
    /// `original` on the GPU, so this rect is all the CPU has to send for a stroke.
    pub fn upload_rect(&mut self, pixels: &[u8], rect: DirtyRect) -> Result<(), String> {
        let inside = rect.w > 0 && rect.h > 0 && rect.x + rect.w <= self.width && rect.y + rect.h <= self.height;
        if !inside {
            return Err(format!("upload rect {rect:?} is empty or leaves the {}x{} layer", self.width, self.height));
        }
        let row_bytes = rect.w as usize * 4;
        let needed = row_bytes * rect.h as usize;
        if pixels.len() != needed {
            return Err(format!("rect upload needs {needed} bytes, got {}", pixels.len()));
        }
        self.queue.write_texture(
            wgpu::TexelCopyTextureInfo { texture: &self.layer, mip_level: 0, origin: wgpu::Origin3d { x: rect.x, y: rect.y, z: 0 }, aspect: wgpu::TextureAspect::All },
            pixels,
            wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(row_bytes as u32), rows_per_image: Some(rect.h) },
            wgpu::Extent3d { width: rect.w, height: rect.h, depth_or_array_layers: 1 },
        );
        Ok(())
    }

    /// Replaces the GPU layer with CPU layer bytes (straight RGBA8, `stride` bytes per row) and rebuilds the display over
    /// paper for the whole canvas. Call before a stroke when the GPU layer is out of date. Queued, not waited for.
    pub fn upload_layer(&mut self, pixels: &[u8], stride: usize) -> Result<(), String> {
        let row_bytes = self.width as usize * 4;
        if stride < row_bytes {
            return Err(format!("stride {stride} smaller than canvas row {row_bytes}"));
        }
        let needed = stride * (self.height as usize - 1) + row_bytes;
        if pixels.len() < needed {
            return Err(format!("layer upload needs {needed} bytes, got {}", pixels.len()));
        }
        self.queue.write_texture(
            wgpu::TexelCopyTextureInfo { texture: &self.layer, mip_level: 0, origin: wgpu::Origin3d::ZERO, aspect: wgpu::TextureAspect::All },
            &pixels[..needed],
            wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(stride as u32), rows_per_image: Some(self.height) },
            wgpu::Extent3d { width: self.width, height: self.height, depth_or_array_layers: 1 },
        );
        // The composite reads `original` and `coverage`, not `layer`: make both match the new layer with no stroke on it.
        let mut encoder = self.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("upload layer") });
        encoder.copy_texture_to_texture(self.layer.as_image_copy(), self.original.as_image_copy(), wgpu::Extent3d { width: self.width, height: self.height, depth_or_array_layers: 1 });
        clear_texture(&mut encoder, &self.coverage, [0.0; 4]);
        self.queue.submit([encoder.finish()]);
        self.composite_full();
        Ok(())
    }

    /// The device's queue, for compositing on the renderer's device.
    pub fn queue(&self) -> &wgpu::Queue {
        &self.queue
    }

    /// The active layer's pixels after the stroke so far (wash and buildup). Valid wherever the layer is final.
    pub fn layer_texture(&self) -> &wgpu::Texture {
        &self.layer
    }

    /// The release tail's layer pixels: valid inside `tail_shown_rect`, where they differ from `layer_texture`.
    pub fn tail_layer_texture(&self) -> &wgpu::Texture {
        &self.tail_layer
    }

    /// The canvas rect whose display currently shows a release tail, if any.
    pub fn tail_shown_rect(&self) -> Option<DirtyRect> {
        self.tail_shown
    }

    /// The display texture (layer over paper, RGBA8). The presenter copies from it on the same device.
    pub fn display_texture(&self) -> &wgpu::Texture {
        &self.display
    }

    /// Recomposites the whole display. Used after a stroke starts or the layer is replaced.
    fn composite_full(&mut self) {
        let mut encoder = self.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("composite full") });
        let full = DirtyRect { x: 0, y: 0, w: self.width, h: self.height };
        if self.buildup {
            self.display_pass(&mut encoder, full, DisplaySource::Layer);
        } else {
            self.composite_pass(&mut encoder, full);
        }
        self.queue.submit([encoder.finish()]);
        // The whole display was rebuilt from the real coverage, so any tail on it is gone.
        self.tail.clear();
        self.tail_shown = None;
    }

    /// The device this renderer draws on. Readbacks are polled on it.
    pub fn device(&self) -> &wgpu::Device {
        &self.device
    }

    /// Queues one event's dabs for the next `flush_frame`. No GPU work happens here, so it is cheap on the main thread.
    pub fn queue_dabs(&mut self, dabs: &[GpuDab]) {
        self.pending.extend_from_slice(dabs);
    }

    /// Replaces the release tail shown by the next `flush_frame`. An empty list removes the tail from the display.
    /// Only the latest tail is kept, so call it once per frame with the tail for the current engine state.
    pub fn queue_tail_dabs(&mut self, dabs: &[GpuDab]) {
        self.tail.clear();
        self.tail.extend_from_slice(dabs);
        self.tail_changed = true;
    }

    /// Paints every queued dab in one pass, then recomposites the union dirty rectangle, and submits without waiting.
    /// Returns the rectangle that changed on the display (the real dirty rect, the last tail's rect and the new tail's
    /// rect), or `None` when nothing changed. Painting a frame's events together gives the same pixels as painting them
    /// one by one, because the composite reads only the final coverage.
    pub fn flush_frame(&mut self) -> Option<DirtyRect> {
        // Fires the callbacks of work the GPU has finished. Never waits.
        if self.buildup {
            let _ = self.device.poll(wgpu::PollType::Poll);
        }
        // Buildup: the tail is copied again on every flush, so its copies count against the cap too. Over the cap it waits
        // for a later frame (it is a preview), and the real dabs get what is left.
        let tail_bytes: u64 = self.tail.iter().map(dab_copy_bytes).sum();
        let draw_tail = !self.buildup || self.buildup_inflight_bytes() + tail_bytes <= BUILDUP_INFLIGHT_CAP;
        let reserved = if self.buildup && draw_tail { tail_bytes } else { 0 };
        let dabs = if self.buildup { self.take_buildup_chunk(reserved) } else { std::mem::take(&mut self.pending) };
        let tail_changed = std::mem::take(&mut self.tail_changed);
        if !draw_tail {
            // Skipped for now: keep it pending, so the next frame under the cap draws it.
            self.tail_changed = true;
        }
        let real_dirty = self.dirty_rect(&dabs);
        // Nothing new: the shown tail stays as it is, so an idle flush does no GPU work.
        if real_dirty.is_none() && !tail_changed {
            return None;
        }
        // New real dabs recomposite their rect, which can wipe the tail there, so the tail is drawn again after them.
        let stale_tail = self.tail_shown.take();
        let tail_dirty = if draw_tail { self.dirty_rect(&self.tail) } else { None };
        if real_dirty.is_none() && tail_dirty.is_none() && stale_tail.is_none() {
            return None;
        }
        // Real dabs first, then the tail's dabs, in one buffer: the tail is drawn by an instance range after them.
        let real_count = dabs.len();
        let mut all = dabs;
        all.extend_from_slice(&self.tail);
        self.ensure_dab_capacity(all.len());
        self.queue.write_buffer(&self.dab_buffer, 0, bytemuck::cast_slice(&all));
        let copied: u64 = if self.buildup { all[..real_count].iter().map(dab_copy_bytes).sum::<u64>() + if tail_dirty.is_some() { self.tail.iter().map(dab_copy_bytes).sum::<u64>() } else { 0 } } else { 0 };
        let description = format!("dabs {} (real {real_count}, tail {}), copied {copied} B, dirty {real_dirty:?}, tail dirty {tail_dirty:?}, buildup {}, dab buffer {} dabs, inflight {} B", all.len(), self.tail.len(), self.buildup, self.dab_capacity, self.buildup_inflight_bytes());
        if is_large_submission(all.len(), copied) {
            eprintln!("[GPU submit] large: {description}");
        }
        set_last_submission(description);
        if self.buildup {
            self.submit_buildup_frame(&all, real_count, real_dirty, stale_tail, tail_dirty);
        } else {
            self.submit_wash_frame(&all, real_count, real_dirty, stale_tail, tail_dirty);
        }
        if let Some(rect) = tail_dirty {
            self.tail_shown = Some(rect);
        }
        if copied > 0 {
            self.track_inflight(copied);
        }
        [real_dirty, stale_tail, tail_dirty].into_iter().flatten().reduce(union_rects)
    }

    /// Buildup: takes the leading dabs of `pending` whose box copies fit this frame's budget. The budget is the room left
    /// under `BUILDUP_INFLIGHT_CAP` (at most one chunk). With nothing in flight the first dab always goes, so one large
    /// dab cannot stall the stroke.
    fn take_buildup_chunk(&mut self, reserved: u64) -> Vec<GpuDab> {
        let inflight = self.inflight.load(Ordering::Acquire);
        let budget = BUILDUP_INFLIGHT_CAP.saturating_sub(inflight + reserved).min(BUILDUP_CHUNK_BYTES);
        let mut taken = 0u64;
        let mut count = 0;
        for dab in &self.pending {
            let bytes = dab_copy_bytes(dab);
            if taken + bytes > budget && !(count == 0 && inflight == 0) {
                break;
            }
            taken += bytes;
            count += 1;
        }
        self.pending.drain(..count).collect()
    }

    /// Counts `bytes` as in flight until the GPU has finished the submission just made.
    fn track_inflight(&mut self, bytes: u64) {
        let now = self.inflight.fetch_add(bytes, Ordering::AcqRel) + bytes;
        self.inflight_peak = self.inflight_peak.max(now);
        let counter = Arc::clone(&self.inflight);
        self.queue.on_submitted_work_done(move || {
            counter.fetch_sub(bytes, Ordering::AcqRel);
        });
    }

    /// Copied bytes currently in flight on the GPU (buildup). Zero when nothing is in flight.
    pub fn buildup_inflight_bytes(&self) -> u64 {
        self.inflight.load(Ordering::Acquire)
    }

    /// The largest value `buildup_inflight_bytes` has reached since the renderer was created.
    pub fn buildup_inflight_peak_bytes(&self) -> u64 {
        self.inflight_peak
    }

    /// Paints every queued dab, waiting for the GPU only when the in-flight cap holds dabs back, and returns the union
    /// of what changed. Stroke end and settle use it, so every dab of a stroke is on the layer before its readback.
    pub fn drain(&mut self) -> Option<DirtyRect> {
        let mut dirty = None;
        loop {
            let flushed = self.flush_frame();
            dirty = [dirty, flushed].into_iter().flatten().reduce(union_rects);
            if self.pending.is_empty() {
                return dirty;
            }
            // Over the cap: let the in-flight work finish so the next chunk has room.
            self.wait();
        }
    }

    /// Queues one event's dabs and flushes them now, waiting for the GPU. Used by tests and benches that need the
    /// pixels right away. The app path uses `queue_dabs` and `flush_frame` instead.
    pub fn paint_dabs(&mut self, dabs: &[GpuDab]) -> Option<DirtyRect> {
        self.queue_dabs(dabs);
        self.drain()
    }

    /// Starts copying the whole layer (straight RGBA8, the CPU layer's bytes) into a mappable buffer. Returns at once.
    /// Finish it with `PendingReadback::try_take` on a later frame, so the main thread never waits on the GPU.
    pub fn start_layer_readback(&self) -> PendingReadback {
        self.start_readback(&self.layer, DirtyRect { x: 0, y: 0, w: self.width, h: self.height })
    }

    /// Like `start_layer_readback`, for one rect only. The result is tightly packed (`rect.w * 4` bytes per row).
    pub fn start_layer_readback_rect(&self, rect: DirtyRect) -> PendingReadback {
        self.start_readback(&self.layer, rect)
    }

    /// Reads the display back as RGBA8, row-major, full canvas. Waits for the GPU; not part of the per-event path.
    pub fn read_display(&self) -> Vec<u8> {
        let mut pending = self.start_readback(&self.display, DirtyRect { x: 0, y: 0, w: self.width, h: self.height });
        loop {
            if let Some(result) = pending.try_take(&self.device) {
                return result.expect("display readback");
            }
        }
    }

    /// Copies `rect` of `texture` into a new mappable buffer. The rect must lie inside the canvas; callers pass canvas rects.
    fn start_readback(&self, texture: &wgpu::Texture, rect: DirtyRect) -> PendingReadback {
        let row_bytes = rect.w * 4;
        let padded = row_bytes.div_ceil(256) * 256;
        let buffer = self.device.create_buffer(&wgpu::BufferDescriptor { label: Some("readback"), size: (padded * rect.h) as u64, usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ, mapped_at_creation: false });
        let mut encoder = self.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("readback copy") });
        encoder.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo { texture, mip_level: 0, origin: wgpu::Origin3d { x: rect.x, y: rect.y, z: 0 }, aspect: wgpu::TextureAspect::All },
            wgpu::TexelCopyBufferInfo { buffer: &buffer, layout: wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(padded), rows_per_image: Some(rect.h) } },
            wgpu::Extent3d { width: rect.w, height: rect.h, depth_or_array_layers: 1 },
        );
        self.queue.submit([encoder.finish()]);
        let (sender, receiver) = mpsc::channel();
        buffer.slice(..).map_async(wgpu::MapMode::Read, move |result| {
            let _ = sender.send(result);
        });
        PendingReadback { buffer, receiver, width: rect.w, height: rect.h, padded_row: padded }
    }

    fn wait(&self) {
        self.device.poll(wgpu::PollType::wait_indefinitely()).expect("GPU poll");
    }

    /// Blocks until the GPU has finished every submitted frame. Timing benches use it; the app never waits.
    pub fn wait_for_gpu(&self) {
        self.wait();
    }

    /// Union of the dab boxes, clipped to the canvas. `None` when nothing lands on the canvas.
    fn dirty_rect(&self, dabs: &[GpuDab]) -> Option<DirtyRect> {
        let mut bounds: Option<(i64, i64, i64, i64)> = None;
        for dab in dabs {
            let x0 = (dab.blit_x as i64).max(0);
            let y0 = (dab.blit_y as i64).max(0);
            let x1 = (dab.blit_x as i64 + dab.size_x as i64).min(self.width as i64);
            let y1 = (dab.blit_y as i64 + dab.size_y as i64).min(self.height as i64);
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

    fn ensure_dab_capacity(&mut self, count: usize) {
        let needed = count.max(1) as u64;
        if needed <= self.dab_capacity {
            return;
        }
        self.dab_capacity = needed.next_power_of_two();
        self.dab_buffer = dab_storage(&self.device, self.dab_capacity);
        self.rebuild_bind_groups();
    }

    fn rebuild_bind_groups(&mut self) {
        let bindings = Bindings { frame: &self.frame_buffer, dabs: &self.dab_buffer, lut: &self.lut_buffer, erf: &self.erf_buffer, composite: &self.composite_buffer, pattern: &self.pattern, image_tip: &self.image_tip, original: &self.original, coverage: &self.coverage, before_dab: &self.before_dab, layer: &self.layer, tail_layer: &self.tail_layer };
        let groups = make_bind_groups(&self.device, &self.dab_layout, &self.composite_layout, &bindings);
        self.dab_bind = groups.dab;
        self.composite_bind = groups.composite;
        self.layer_display_bind = groups.layer_display;
        self.tail_display_bind = groups.tail_display;
        self.rebuild_buildup_binds();
    }

    /// Rebuilds the buildup bind groups after a resource they point at was replaced (the dab buffer, the tile dab list).
    fn rebuild_buildup_binds(&mut self) {
        let (layer, tail) = make_buildup_binds(&self.device, &self.buildup_layout, &self.bindings(), &self.buildup_range, &self.buildup_offsets, &self.buildup_tile_dabs);
        self.buildup_layer_bind = layer;
        self.buildup_tail_bind = tail;
    }

    /// Grows the tile dab list to hold `count` entries, doubling, and rebinds it. Nothing is allocated when it fits.
    fn ensure_tile_dab_capacity(&mut self, count: usize) {
        let needed = (count as u64).max(1);
        if needed <= self.buildup_tile_dab_capacity {
            return;
        }
        self.buildup_tile_dab_capacity = needed.next_power_of_two();
        self.buildup_tile_dabs = u32_storage_with_capacity(&self.device, "buildup tile dabs", self.buildup_tile_dab_capacity);
        self.rebuild_buildup_binds();
    }

    /// Which texture the display is rebuilt from for the real (non-tail) dabs of the current stroke.
    fn real_source(&self) -> DisplaySource {
        if self.buildup { DisplaySource::Layer } else { DisplaySource::Coverage }
    }

    /// Buildup: paints `dabs[range]` into `target`, in order, one dispatch per chunk. The chunk's box is copied from
    /// `target` into `before_dab` once. Each tile of the box gets the list of dabs touching it (`tile_bins`), and one
    /// workgroup per tile applies those dabs in order to each of its pixels, with the CPU's rounding. Chunks with no dab
    /// on the canvas are skipped.
    fn buildup_dabs(&mut self, dabs: &[GpuDab], range: Range<usize>, tail: bool) {
        for chunk in buildup_submission_ranges(range) {
            let Some(rect) = self.dirty_rect(&dabs[chunk.clone()]) else {
                continue;
            };
            let bins = tile_bins(dabs, chunk, rect);
            self.ensure_tile_dab_capacity(bins.dabs.len());
            let uniform = BuildupRangeUniform { tiles_x: rect.w.div_ceil(BUILDUP_TILE), tiles_y: rect.h.div_ceil(BUILDUP_TILE), origin_x: rect.x as i32, origin_y: rect.y as i32, extent_x: rect.w, extent_y: rect.h, _pad: [0; 2] };
            self.queue.write_buffer(&self.buildup_range, 0, bytemuck::bytes_of(&uniform));
            self.queue.write_buffer(&self.buildup_offsets, 0, bytemuck::cast_slice(&bins.offsets));
            if !bins.dabs.is_empty() {
                self.queue.write_buffer(&self.buildup_tile_dabs, 0, bytemuck::cast_slice(&bins.dabs));
            }
            let (target, bind) = if tail { (&self.tail_layer, &self.buildup_tail_bind) } else { (&self.layer, &self.buildup_layer_bind) };
            let mut encoder = self.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("buildup dabs") });
            copy_rect(&mut encoder, target, &self.before_dab, rect);
            self.buildup_dispatch(&mut encoder, bind, rect);
            self.queue.submit([encoder.finish()]);
        }
    }

    /// One buildup dispatch over `rect`: one workgroup per tile, each pixel running its tile's dabs in order.
    fn buildup_dispatch(&self, encoder: &mut wgpu::CommandEncoder, bind: &wgpu::BindGroup, rect: DirtyRect) {
        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor { label: Some("buildup dabs pass"), timestamp_writes: None });
        pass.set_pipeline(&self.buildup_pipeline);
        pass.set_bind_group(0, bind, &[]);
        pass.dispatch_workgroups(rect.w.div_ceil(BUILDUP_TILE), rect.h.div_ceil(BUILDUP_TILE), 1);
    }

    /// The resources the bind groups point at, borrowed from this renderer.
    fn bindings(&self) -> Bindings<'_> {
        Bindings { frame: &self.frame_buffer, dabs: &self.dab_buffer, lut: &self.lut_buffer, erf: &self.erf_buffer, composite: &self.composite_buffer, pattern: &self.pattern, image_tip: &self.image_tip, original: &self.original, coverage: &self.coverage, before_dab: &self.before_dab, layer: &self.layer, tail_layer: &self.tail_layer }
    }

    /// Wash: the frame's dabs, the recomposite, the stale tail's removal and the tail, in one submission.
    fn submit_wash_frame(&self, all: &[GpuDab], real_count: usize, real_dirty: Option<DirtyRect>, stale_tail: Option<DirtyRect>, tail_dirty: Option<DirtyRect>) {
        let mut encoder = self.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("flush frame") });
        if let Some(dirty) = real_dirty {
            self.dab_pass(&mut encoder, 0..real_count as u32);
            self.composite_pass(&mut encoder, dirty);
        }
        if let Some(rect) = stale_tail {
            self.display_pass(&mut encoder, rect, self.real_source());
        }
        if let Some(rect) = tail_dirty {
            self.tail_pass(&mut encoder, rect, real_count as u32..all.len() as u32);
        }
        self.queue.submit([encoder.finish()]);
    }

    /// Buildup: the real dabs go in chunked submissions, then the display of the real dabs and the stale tail's removal,
    /// then the release tail: its copy of the layer, its dabs (chunked), and its display. Each step is ordered after
    /// the one before it on the queue, so the pixels match a single submission.
    fn submit_buildup_frame(&mut self, all: &[GpuDab], real_count: usize, real_dirty: Option<DirtyRect>, stale_tail: Option<DirtyRect>, tail_dirty: Option<DirtyRect>) {
        if real_dirty.is_some() {
            self.buildup_dabs(all, 0..real_count, false);
        }
        let mut encoder = self.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("buildup display") });
        if let Some(dirty) = real_dirty {
            self.display_pass(&mut encoder, dirty, DisplaySource::Layer);
        }
        if let Some(rect) = stale_tail {
            self.display_pass(&mut encoder, rect, self.real_source());
        }
        if let Some(rect) = tail_dirty {
            copy_rect(&mut encoder, &self.layer, &self.tail_layer, rect);
        }
        self.queue.submit([encoder.finish()]);
        if let Some(rect) = tail_dirty {
            self.buildup_dabs(all, real_count..all.len(), true);
            let mut encoder = self.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("buildup tail display") });
            self.display_pass(&mut encoder, rect, DisplaySource::Tail);
            self.queue.submit([encoder.finish()]);
        }
    }

    fn dab_pass(&self, encoder: &mut wgpu::CommandEncoder, instances: Range<u32>) {
        let coverage_view = self.coverage.create_view(&Default::default());
        let attachment = Some(wgpu::RenderPassColorAttachment {
            view: &coverage_view,
            depth_slice: None,
            resolve_target: None,
            ops: wgpu::Operations { load: wgpu::LoadOp::Load, store: wgpu::StoreOp::Store },
        });
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("dab pass"),
            color_attachments: &[attachment],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        pass.set_pipeline(&self.dab_pipeline);
        pass.set_bind_group(0, &self.dab_bind, &[]);
        pass.draw(0..6, instances);
    }

    /// Shows a tail on the display only. Its dabs go into coverage, `rect` of the display is composited from that, and
    /// the saved coverage is put back. The layer is never written, and the next flush sees the real coverage again.
    fn tail_pass(&self, encoder: &mut wgpu::CommandEncoder, rect: DirtyRect, instances: Range<u32>) {
        copy_rect(encoder, &self.coverage, &self.coverage_backup, rect);
        self.dab_pass(encoder, instances);
        self.tail_layer_pass(encoder, rect);
        self.display_pass(encoder, rect, DisplaySource::Coverage);
        copy_rect(encoder, &self.coverage_backup, &self.coverage, rect);
    }

    /// Recomposites `rect` of the display from `source`. The layer is not written.
    fn display_pass(&self, encoder: &mut wgpu::CommandEncoder, rect: DirtyRect, source: DisplaySource) {
        let (pipeline, bind) = match source {
            DisplaySource::Coverage => (&self.display_pipeline, &self.composite_bind),
            DisplaySource::Layer => (&self.layer_display_pipeline, &self.layer_display_bind),
            DisplaySource::Tail => (&self.layer_display_pipeline, &self.tail_display_bind),
        };
        let display_view = self.display.create_view(&Default::default());
        let attachments = [Some(wgpu::RenderPassColorAttachment { view: &display_view, depth_slice: None, resolve_target: None, ops: wgpu::Operations { load: wgpu::LoadOp::Load, store: wgpu::StoreOp::Store } })];
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("display pass"),
            color_attachments: &attachments,
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        pass.set_scissor_rect(rect.x, rect.y, rect.w, rect.h);
        pass.set_pipeline(pipeline);
        pass.set_bind_group(0, bind, &[]);
        pass.draw(0..3, 0..1);
    }

    /// Wash tail: `rect` of `tail_layer` gets the layer's pixels with the tail's coverage (`fs_tail_layer`). The layer is
    /// not written. Must run before the saved coverage is put back.
    fn tail_layer_pass(&self, encoder: &mut wgpu::CommandEncoder, rect: DirtyRect) {
        let view = self.tail_layer.create_view(&Default::default());
        let attachments = [Some(wgpu::RenderPassColorAttachment { view: &view, depth_slice: None, resolve_target: None, ops: wgpu::Operations { load: wgpu::LoadOp::Load, store: wgpu::StoreOp::Store } })];
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("tail layer pass"),
            color_attachments: &attachments,
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        pass.set_scissor_rect(rect.x, rect.y, rect.w, rect.h);
        pass.set_pipeline(&self.tail_layer_pipeline);
        pass.set_bind_group(0, &self.composite_bind, &[]);
        pass.draw(0..3, 0..1);
    }

    fn composite_pass(&self, encoder: &mut wgpu::CommandEncoder, dirty: DirtyRect) {
        let layer_view = self.layer.create_view(&Default::default());
        let display_view = self.display.create_view(&Default::default());
        let attachments = [
            Some(wgpu::RenderPassColorAttachment { view: &layer_view, depth_slice: None, resolve_target: None, ops: wgpu::Operations { load: wgpu::LoadOp::Load, store: wgpu::StoreOp::Store } }),
            Some(wgpu::RenderPassColorAttachment { view: &display_view, depth_slice: None, resolve_target: None, ops: wgpu::Operations { load: wgpu::LoadOp::Load, store: wgpu::StoreOp::Store } }),
        ];
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("composite pass"),
            color_attachments: &attachments,
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        pass.set_scissor_rect(dirty.x, dirty.y, dirty.w, dirty.h);
        pass.set_pipeline(&self.composite_pipeline);
        pass.set_bind_group(0, &self.composite_bind, &[]);
        pass.draw(0..3, 0..1);
    }
}

/// The resources the two bind groups point at, borrowed for one rebuild.
struct Bindings<'a> {
    frame: &'a wgpu::Buffer,
    dabs: &'a wgpu::Buffer,
    lut: &'a wgpu::Buffer,
    erf: &'a wgpu::Buffer,
    composite: &'a wgpu::Buffer,
    pattern: &'a wgpu::Texture,
    image_tip: &'a wgpu::Texture,
    original: &'a wgpu::Texture,
    coverage: &'a wgpu::Texture,
    before_dab: &'a wgpu::Texture,
    layer: &'a wgpu::Texture,
    tail_layer: &'a wgpu::Texture,
}

/// The four bind groups the passes use: dab, wash composite, and the two buildup displays.
struct BindGroups {
    dab: wgpu::BindGroup,
    composite: wgpu::BindGroup,
    layer_display: wgpu::BindGroup,
    tail_display: wgpu::BindGroup,
}

/// Builds the bind groups from the current resources.
/// A texture copy in flight. `try_take` polls the device without blocking and returns the unpadded RGBA8 rows once
/// the copy is mapped. `Some(Err)` means the map failed (for example a lost device) and the caller must fall back.
pub struct PendingReadback {
    buffer: wgpu::Buffer,
    receiver: mpsc::Receiver<Result<(), wgpu::BufferAsyncError>>,
    width: u32,
    height: u32,
    padded_row: u32,
}

impl PendingReadback {
    pub fn try_take(&mut self, device: &wgpu::Device) -> Option<Result<Vec<u8>, String>> {
        let _ = device.poll(wgpu::PollType::Poll);
        let mapped = match self.receiver.try_recv() {
            Ok(result) => result,
            Err(mpsc::TryRecvError::Empty) => return None,
            Err(mpsc::TryRecvError::Disconnected) => return Some(Err("readback callback dropped".into())),
        };
        if let Err(error) = mapped {
            return Some(Err(format!("readback map failed: {error}")));
        }
        let row_bytes = (self.width * 4) as usize;
        let padded = self.padded_row as usize;
        let data = match self.buffer.slice(..).get_mapped_range() {
            Ok(data) => data,
            Err(error) => return Some(Err(format!("readback range failed: {error}"))),
        };
        let mut out = Vec::with_capacity(row_bytes * self.height as usize);
        for row in 0..self.height as usize {
            out.extend_from_slice(&data[row * padded..row * padded + row_bytes]);
        }
        drop(data);
        self.buffer.unmap();
        Some(Ok(out))
    }
}

/// Buildup bind groups, one per target (the layer and the tail layer). Same resources as the dab group, plus the target
/// as storage, the range uniform and the tile lists.
fn make_buildup_binds(device: &wgpu::Device, layout: &wgpu::BindGroupLayout, bindings: &Bindings, range: &wgpu::Buffer, offsets: &wgpu::Buffer, tile_dabs: &wgpu::Buffer) -> (wgpu::BindGroup, wgpu::BindGroup) {
    let pattern_view = bindings.pattern.create_view(&Default::default());
    let tip_view = bindings.image_tip.create_view(&Default::default());
    let before_view = bindings.before_dab.create_view(&Default::default());
    let layer_view = bindings.layer.create_view(&Default::default());
    let tail_view = bindings.tail_layer.create_view(&Default::default());
    let make = |target: &wgpu::TextureView, label: &str| {
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some(label),
            layout,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: bindings.frame.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 1, resource: bindings.dabs.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 2, resource: bindings.lut.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 3, resource: wgpu::BindingResource::TextureView(&pattern_view) },
                wgpu::BindGroupEntry { binding: 4, resource: bindings.erf.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 5, resource: wgpu::BindingResource::TextureView(&tip_view) },
                wgpu::BindGroupEntry { binding: 6, resource: wgpu::BindingResource::TextureView(&before_view) },
                wgpu::BindGroupEntry { binding: 7, resource: wgpu::BindingResource::TextureView(target) },
                wgpu::BindGroupEntry { binding: 8, resource: range.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 9, resource: offsets.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 10, resource: tile_dabs.as_entire_binding() },
            ],
        })
    };
    (make(&layer_view, "buildup layer bind"), make(&tail_view, "buildup tail bind"))
}

/// Tile dab list capacity at the start, in entries. It doubles when a chunk needs more.
const BUILDUP_TILE_DAB_CAPACITY: u64 = 4096;

/// A read-only storage buffer of `capacity` u32 entries, written with `queue.write_buffer`.
fn u32_storage_with_capacity(device: &wgpu::Device, label: &str, capacity: u64) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor { label: Some(label), size: capacity.max(1) * 4, usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false })
}

fn make_bind_groups(device: &wgpu::Device, dab_layout: &wgpu::BindGroupLayout, composite_layout: &wgpu::BindGroupLayout, bindings: &Bindings) -> BindGroups {
    let pattern_view = bindings.pattern.create_view(&Default::default());
    let tip_view = bindings.image_tip.create_view(&Default::default());
    let before_view = bindings.before_dab.create_view(&Default::default());
    let dab = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("dab bind"),
        layout: dab_layout,
        entries: &[
            wgpu::BindGroupEntry { binding: 0, resource: bindings.frame.as_entire_binding() },
            wgpu::BindGroupEntry { binding: 1, resource: bindings.dabs.as_entire_binding() },
            wgpu::BindGroupEntry { binding: 2, resource: bindings.lut.as_entire_binding() },
            wgpu::BindGroupEntry { binding: 3, resource: wgpu::BindingResource::TextureView(&pattern_view) },
            wgpu::BindGroupEntry { binding: 4, resource: bindings.erf.as_entire_binding() },
            wgpu::BindGroupEntry { binding: 5, resource: wgpu::BindingResource::TextureView(&tip_view) },
            wgpu::BindGroupEntry { binding: 6, resource: wgpu::BindingResource::TextureView(&before_view) },
        ],
    });
    let original_view = bindings.original.create_view(&Default::default());
    let coverage_view = bindings.coverage.create_view(&Default::default());
    let composite = display_bind(device, composite_layout, bindings.composite, &original_view, &coverage_view, "composite bind");
    let layer_view = bindings.layer.create_view(&Default::default());
    let tail_view = bindings.tail_layer.create_view(&Default::default());
    let layer_display = display_bind(device, composite_layout, bindings.composite, &layer_view, &coverage_view, "layer display bind");
    let tail_display = display_bind(device, composite_layout, bindings.composite, &tail_view, &coverage_view, "tail display bind");
    BindGroups { dab, composite, layer_display, tail_display }
}

/// A composite-layout bind group: the composite uniform, the texture at binding 1 and the coverage texture at binding 2.
fn display_bind(device: &wgpu::Device, layout: &wgpu::BindGroupLayout, composite: &wgpu::Buffer, source: &wgpu::TextureView, coverage: &wgpu::TextureView, label: &str) -> wgpu::BindGroup {
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some(label),
        layout,
        entries: &[
            wgpu::BindGroupEntry { binding: 0, resource: composite.as_entire_binding() },
            wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(source) },
            wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::TextureView(coverage) },
        ],
    })
}

fn clear_texture(encoder: &mut wgpu::CommandEncoder, texture: &wgpu::Texture, color: [f64; 4]) {
    let view = texture.create_view(&Default::default());
    let color = wgpu::Color { r: color[0], g: color[1], b: color[2], a: color[3] };
    let attachment = Some(wgpu::RenderPassColorAttachment { view: &view, depth_slice: None, resolve_target: None, ops: wgpu::Operations { load: wgpu::LoadOp::Clear(color), store: wgpu::StoreOp::Store } });
    let _pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some("clear"),
        color_attachments: &[attachment],
        depth_stencil_attachment: None,
        timestamp_writes: None,
        occlusion_query_set: None,
        multiview_mask: None,
    });
}

fn uniform_buffer(device: &wgpu::Device, size: u64, label: &str) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor { label: Some(label), size, usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false })
}

fn dab_storage(device: &wgpu::Device, capacity: u64) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor { label: Some("dabs"), size: capacity * DAB_STRIDE, usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false })
}

/// Uploads a grayscale pattern as R8Unorm. Values are read with `textureLoad`, so no sampler is needed.
fn pattern_texture(device: &wgpu::Device, queue: &wgpu::Queue, pattern: &PatternData) -> wgpu::Texture {
    mask_texture(device, queue, "pattern", pattern.width, pattern.height, &pattern.bytes)
}

/// Uploads `width` x `height` bytes as an R8Unorm texture (one byte per texel, row-major). `bytes` must hold exactly
/// that many. Read with `textureLoad`.
fn mask_texture(device: &wgpu::Device, queue: &wgpu::Queue, label: &str, width: u32, height: u32, bytes: &[u8]) -> wgpu::Texture {
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::R8Unorm,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    queue.write_texture(
        wgpu::TexelCopyTextureInfo { texture: &texture, mip_level: 0, origin: wgpu::Origin3d::ZERO, aspect: wgpu::TextureAspect::All },
        bytes,
        wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(width), rows_per_image: Some(height) },
        wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
    );
    texture
}

/// Buildup compute pipeline (`cs_buildup` in `dab.wgsl`): the chunk's dabs applied in order, per pixel.
fn buildup_compute_pipeline(device: &wgpu::Device, layout: &wgpu::BindGroupLayout) -> wgpu::ComputePipeline {
    let source = format!("{}\n{}", include_str!("shaders/blend_modes.wgsl"), include_str!("shaders/dab.wgsl"));
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor { label: Some("dab"), source: wgpu::ShaderSource::Wgsl(source.into()) });
    let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: Some("buildup"), bind_group_layouts: &[Some(layout)], immediate_size: 0 });
    device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
        label: Some("buildup"),
        layout: Some(&pipeline_layout),
        module: &shader,
        entry_point: Some("cs_buildup"),
        compilation_options: Default::default(),
        cache: None,
    })
}

/// Dab pipeline for one fragment entry of `dab.wgsl`: `fs_dab` writes coverage (wash, with `blend`).
fn dab_pipeline(device: &wgpu::Device, layout: &wgpu::BindGroupLayout, entry: &str, format: wgpu::TextureFormat, blend: Option<wgpu::BlendState>) -> wgpu::RenderPipeline {
    let source = format!("{}\n{}", include_str!("shaders/blend_modes.wgsl"), include_str!("shaders/dab.wgsl"));
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor { label: Some("dab"), source: wgpu::ShaderSource::Wgsl(source.into()) });
    let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: Some("dab"), bind_group_layouts: &[Some(layout)], immediate_size: 0 });
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some(entry),
        layout: Some(&pipeline_layout),
        vertex: wgpu::VertexState { module: &shader, entry_point: Some("vs_dab"), compilation_options: Default::default(), buffers: &[] },
        primitive: wgpu::PrimitiveState::default(),
        depth_stencil: None,
        multisample: wgpu::MultisampleState::default(),
        fragment: Some(wgpu::FragmentState {
            module: &shader,
            entry_point: Some(entry),
            compilation_options: Default::default(),
            targets: &[Some(wgpu::ColorTargetState { format, blend, write_mask: wgpu::ColorWrites::ALL })],
        }),
        multiview_mask: None,
        cache: None,
    })
}

/// Composite pipeline for one fragment entry point of `composite.wgsl`, writing `targets` in order.
fn composite_pipeline_for(device: &wgpu::Device, layout: &wgpu::BindGroupLayout, entry: &str, targets: &[Option<wgpu::ColorTargetState>]) -> wgpu::RenderPipeline {
    let source = format!("{}\n{}", include_str!("shaders/blend_modes.wgsl"), include_str!("shaders/composite.wgsl"));
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor { label: Some("composite"), source: wgpu::ShaderSource::Wgsl(source.into()) });
    let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: Some("composite"), bind_group_layouts: &[Some(layout)], immediate_size: 0 });
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some(entry),
        layout: Some(&pipeline_layout),
        vertex: wgpu::VertexState { module: &shader, entry_point: Some("vs_full"), compilation_options: Default::default(), buffers: &[] },
        primitive: wgpu::PrimitiveState::default(),
        depth_stencil: None,
        multisample: wgpu::MultisampleState::default(),
        fragment: Some(wgpu::FragmentState { module: &shader, entry_point: Some(entry), compilation_options: Default::default(), targets }),
        multiview_mask: None,
        cache: None,
    })
}

/// Colour target for the canvas format (layer or display), no blending.
fn canvas_target() -> wgpu::ColorTargetState {
    wgpu::ColorTargetState { format: CANVAS_FORMAT, blend: None, write_mask: wgpu::ColorWrites::ALL }
}

/// Coverage texture: f16, and copyable so a rect of it can be saved and restored around a tail.
fn coverage_texture(device: &wgpu::Device, width: u32, height: u32, label: &str) -> wgpu::Texture {
    device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: COVERAGE_FORMAT,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_SRC | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
        texture_binding_view_dimension: None,
    })
}

/// Copies `rect` from `from` to the same place in `to`. Both are coverage textures of the same size.
fn copy_rect(encoder: &mut wgpu::CommandEncoder, from: &wgpu::Texture, to: &wgpu::Texture, rect: DirtyRect) {
    let origin = wgpu::Origin3d { x: rect.x, y: rect.y, z: 0 };
    encoder.copy_texture_to_texture(
        wgpu::TexelCopyTextureInfo { texture: from, mip_level: 0, origin, aspect: wgpu::TextureAspect::All },
        wgpu::TexelCopyTextureInfo { texture: to, mip_level: 0, origin, aspect: wgpu::TextureAspect::All },
        wgpu::Extent3d { width: rect.w, height: rect.h, depth_or_array_layers: 1 },
    );
}

/// Smallest rect covering both.
fn union_rects(a: DirtyRect, b: DirtyRect) -> DirtyRect {
    let x0 = a.x.min(b.x);
    let y0 = a.y.min(b.y);
    let x1 = (a.x + a.w).max(b.x + b.w);
    let y1 = (a.y + a.h).max(b.y + b.h);
    DirtyRect { x: x0, y: y0, w: x1 - x0, h: y1 - y0 }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_dab(x: i32, y: i32, size: u32) -> GpuDab {
        let mut dab = GpuDab::zeroed();
        dab.blit_x = x;
        dab.blit_y = y;
        dab.size_x = size;
        dab.size_y = size;
        dab
    }

    #[test]
    fn tile_bins_list_each_dab_in_every_tile_it_touches_in_order() {
        let rect = DirtyRect { x: 0, y: 0, w: 16, h: 8 };
        // Dab 0 covers both tiles of the row, dab 1 only the right tile, dab 2 misses the rect entirely.
        let dabs = [test_dab(2, 0, 10), test_dab(9, 0, 4), test_dab(40, 0, 4)];
        let bins = tile_bins(&dabs, 0..3, rect);
        assert_eq!(bins.offsets, vec![0, 1, 3]);
        assert_eq!(bins.dabs, vec![0, 0, 1]);
    }

    #[test]
    fn tile_bins_clip_to_the_rect_and_handle_empty_input() {
        let rect = DirtyRect { x: 8, y: 8, w: 8, h: 8 };
        // Starts before the rect and covers one tile; the zero-size dab covers nothing.
        let dabs = [test_dab(0, 0, 10), test_dab(12, 12, 0)];
        let bins = tile_bins(&dabs, 0..2, rect);
        assert_eq!(bins.offsets, vec![0, 1]);
        assert_eq!(bins.dabs, vec![0]);
        assert_eq!(tile_bins(&dabs, 1..1, rect), TileBins { offsets: vec![0, 0], dabs: vec![] });
    }

    #[test]
    fn buildup_range_uniform_matches_the_wgsl_struct() {
        assert_eq!(std::mem::size_of::<BuildupRangeUniform>(), 32);
    }

    #[test]
    fn buildup_submission_ranges_cover_the_range_in_order() {
        assert_eq!(buildup_submission_ranges(0..0).count(), 0);
        assert_eq!(buildup_submission_ranges(5..5).count(), 0);
        assert_eq!(buildup_submission_ranges(3..4).collect::<Vec<_>>(), vec![3..4]);
        assert_eq!(buildup_submission_ranges(0..BUILDUP_DABS_PER_SUBMIT).collect::<Vec<_>>(), vec![0..BUILDUP_DABS_PER_SUBMIT]);
        let split: Vec<_> = buildup_submission_ranges(10..10 + 2 * BUILDUP_DABS_PER_SUBMIT + 1).collect();
        assert_eq!(split.len(), 3);
        assert_eq!(split.first().map(|r| r.start), Some(10));
        assert_eq!(split.last().map(|r| r.end), Some(10 + 2 * BUILDUP_DABS_PER_SUBMIT + 1));
        assert!(split.iter().all(|r| !r.is_empty() && r.len() <= BUILDUP_DABS_PER_SUBMIT));
        assert!(split.windows(2).all(|pair| pair[0].end == pair[1].start));
    }

    #[test]
    fn normal_event_is_not_logged_as_large() {
        assert!(!is_large_submission(0, 0));
        assert!(!is_large_submission(431, 431 * 400));
        assert!(!is_large_submission(LARGE_SUBMISSION_DABS, LARGE_SUBMISSION_COPY_BYTES));
    }

    #[test]
    fn huge_dab_count_or_copy_volume_is_logged() {
        assert!(is_large_submission(LARGE_SUBMISSION_DABS + 1, 0));
        assert!(is_large_submission(1, LARGE_SUBMISSION_COPY_BYTES + 1));
    }
}
