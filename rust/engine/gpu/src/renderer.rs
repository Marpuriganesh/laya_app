//! Headless wgpu renderer for one wash stroke on one canvas layer.
//!
//! Per input event the renderer receives the core's dab list, runs one instanced dab pass into the
//! coverage target (blending does the wash accumulation), then one scissored composite pass over the
//! dirty rectangle that writes the layer and the paper-composited display. Textures never leave the GPU
//! during a stroke. Nothing here is platform specific: wgpu picks the backend (Metal on macOS).

use std::ops::Range;
use std::sync::mpsc;

use bytemuck::{Pod, Zeroable};
use sketch_core::brush::tip::PredefinedTipData;
use sketch_core::brush::{PatternData, TextureBlendMode};

use crate::dab::{check_image_tip_size, GpuDab};
use sketch_core::brush::krita_gauss_mask::erf_table;

/// Coverage is stored as f16: the smallest blendable float format with the right accumulation behaviour.
const COVERAGE_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::R16Float;
const CANVAS_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;
const DAB_STRIDE: u64 = std::mem::size_of::<GpuDab>() as u64;

/// Uniform for the dab pass. Scalars only, 40 bytes, matching `struct Frame` in `shaders/dab.wgsl`.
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
}

/// Uniform for the composite pass, matching `struct Composite` in `shaders/composite.wgsl`.
#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
struct CompositeUniform {
    color: [f32; 4],
    paper: [f32; 4],
}

/// Stroke-level settings, fixed for the whole stroke.
pub struct StrokeSettings<'a> {
    /// Stroke opacity: the cap every coverage approaches and never passes.
    pub opacity: f32,
    /// Brush colour, RGBA8.
    pub color: [u8; 4],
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
    /// Dabs queued since the last `flush_frame`. They are painted in one pass, so one submit covers a frame.
    pending: Vec<GpuDab>,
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
        let layer = canvas_texture(&device, width, height, "layer", canvas_usage);
        let original = canvas_texture(&device, width, height, "original", canvas_usage);
        let display = canvas_texture(&device, width, height, "display", canvas_usage);
        let coverage = coverage_texture(&device, width, height, "coverage");
        let coverage_backup = coverage_texture(&device, width, height, "coverage backup");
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
        let dab_pipeline = dab_pipeline(&device, &dab_layout);
        let layer_and_display = [Some(canvas_target()), Some(canvas_target())];
        let composite_pipeline = composite_pipeline_for(&device, &composite_layout, "fs_composite", &layer_and_display);
        let display_pipeline = composite_pipeline_for(&device, &composite_layout, "fs_display", &[Some(canvas_target())]);
        let bindings = Bindings { frame: &frame_buffer, dabs: &dab_buffer, lut: &lut_buffer, erf: &erf_buffer, composite: &composite_buffer, pattern: &pattern, image_tip: &image_tip, original: &original, coverage: &coverage };
        let (dab_bind, composite_bind) = make_bind_groups(&device, &dab_layout, &composite_layout, &bindings);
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
            pattern,
            image_tip,
            frame_buffer,
            composite_buffer,
            lut_buffer,
            erf_buffer,
            dab_buffer,
            dab_capacity,
            dab_pipeline,
            composite_pipeline,
            display_pipeline,
            pending: Vec::new(),
            tail: Vec::new(),
            tail_changed: false,
            tail_shown: None,
            dab_layout,
            composite_layout,
            dab_bind,
            composite_bind,
            frame: FrameUniform { canvas_w: width, canvas_h: height, pattern_w: 1, pattern_h: 1, offset_x: 0, offset_y: 0, inv_scale: 1.0, cap: 1.0, texture_mode: 0, texture_soft: 0 },
        };
        // Paper is opaque white from the start, so a layer upload before any stroke composites over white, as the CPU does.
        let paper = CompositeUniform { color: [0.0; 4], paper: [1.0; 4] };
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
        self.tail.clear();
        self.tail_changed = false;
        let mut encoder = self.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("begin stroke") });
        encoder.copy_texture_to_texture(self.layer.as_image_copy(), self.original.as_image_copy(), wgpu::Extent3d { width: self.width, height: self.height, depth_or_array_layers: 1 });
        clear_texture(&mut encoder, &self.coverage, [0.0; 4]);
        self.queue.submit([encoder.finish()]);
        let color = settings.color.map(|channel| channel as f32 / 255.0);
        let composite = CompositeUniform { color, paper: [1.0; 4] };
        self.queue.write_buffer(&self.composite_buffer, 0, bytemuck::bytes_of(&composite));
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

    /// The display texture (layer over paper, RGBA8). The presenter copies from it on the same device.
    pub fn display_texture(&self) -> &wgpu::Texture {
        &self.display
    }

    /// Recomposites the whole canvas with the current coverage. Used after a stroke starts or the layer is replaced.
    fn composite_full(&mut self) {
        let mut encoder = self.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("composite full") });
        self.composite_pass(&mut encoder, DirtyRect { x: 0, y: 0, w: self.width, h: self.height });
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
        let dabs = std::mem::take(&mut self.pending);
        let tail_changed = std::mem::take(&mut self.tail_changed);
        let real_dirty = self.dirty_rect(&dabs);
        // Nothing new: the shown tail stays as it is, so an idle flush does no GPU work.
        if real_dirty.is_none() && !tail_changed {
            return None;
        }
        // New real dabs recomposite their rect, which can wipe the tail there, so the tail is drawn again after them.
        let stale_tail = self.tail_shown.take();
        let tail_dirty = self.dirty_rect(&self.tail);
        if real_dirty.is_none() && tail_dirty.is_none() && stale_tail.is_none() {
            return None;
        }
        // Real dabs first, then the tail's dabs, in one buffer: the tail is drawn by an instance range after them.
        let real_count = dabs.len() as u32;
        let mut all = dabs;
        all.extend_from_slice(&self.tail);
        self.ensure_dab_capacity(all.len());
        self.queue.write_buffer(&self.dab_buffer, 0, bytemuck::cast_slice(&all));
        let mut encoder = self.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("flush frame") });
        if let Some(dirty) = real_dirty {
            self.dab_pass(&mut encoder, 0..real_count);
            self.composite_pass(&mut encoder, dirty);
        }
        // The last tail is still on the display. Its rect is recomposited from the real coverage, which removes it.
        if let Some(rect) = stale_tail {
            self.display_pass(&mut encoder, rect);
        }
        if let Some(rect) = tail_dirty {
            self.tail_pass(&mut encoder, rect, real_count..all.len() as u32);
            self.tail_shown = Some(rect);
        }
        self.queue.submit([encoder.finish()]);
        [real_dirty, stale_tail, tail_dirty].into_iter().flatten().reduce(union_rects)
    }

    /// Queues one event's dabs and flushes them now, waiting for the GPU. Used by tests and benches that need the
    /// pixels right away. The app path uses `queue_dabs` and `flush_frame` instead.
    pub fn paint_dabs(&mut self, dabs: &[GpuDab]) -> Option<DirtyRect> {
        self.queue_dabs(dabs);
        let dirty = self.flush_frame();
        self.wait();
        dirty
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
        let bindings = Bindings { frame: &self.frame_buffer, dabs: &self.dab_buffer, lut: &self.lut_buffer, erf: &self.erf_buffer, composite: &self.composite_buffer, pattern: &self.pattern, image_tip: &self.image_tip, original: &self.original, coverage: &self.coverage };
        (self.dab_bind, self.composite_bind) = make_bind_groups(&self.device, &self.dab_layout, &self.composite_layout, &bindings);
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
        self.display_pass(encoder, rect);
        copy_rect(encoder, &self.coverage_backup, &self.coverage, rect);
    }

    /// Recomposites `rect` of the display from the current coverage. The layer is not written.
    fn display_pass(&self, encoder: &mut wgpu::CommandEncoder, rect: DirtyRect) {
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
        pass.set_pipeline(&self.display_pipeline);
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
}

/// Builds the dab and composite bind groups. Returns `(dab, composite)`.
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

fn make_bind_groups(device: &wgpu::Device, dab_layout: &wgpu::BindGroupLayout, composite_layout: &wgpu::BindGroupLayout, bindings: &Bindings) -> (wgpu::BindGroup, wgpu::BindGroup) {
    let pattern_view = bindings.pattern.create_view(&Default::default());
    let tip_view = bindings.image_tip.create_view(&Default::default());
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
        ],
    });
    let original_view = bindings.original.create_view(&Default::default());
    let coverage_view = bindings.coverage.create_view(&Default::default());
    let composite = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("composite bind"),
        layout: composite_layout,
        entries: &[
            wgpu::BindGroupEntry { binding: 0, resource: bindings.composite.as_entire_binding() },
            wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(&original_view) },
            wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::TextureView(&coverage_view) },
        ],
    });
    (dab, composite)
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

fn dab_pipeline(device: &wgpu::Device, layout: &wgpu::BindGroupLayout) -> wgpu::RenderPipeline {
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor { label: Some("dab"), source: wgpu::ShaderSource::Wgsl(include_str!("shaders/dab.wgsl").into()) });
    let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: Some("dab"), bind_group_layouts: &[Some(layout)], immediate_size: 0 });
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("dab"),
        layout: Some(&pipeline_layout),
        vertex: wgpu::VertexState { module: &shader, entry_point: Some("vs_dab"), compilation_options: Default::default(), buffers: &[] },
        primitive: wgpu::PrimitiveState::default(),
        depth_stencil: None,
        multisample: wgpu::MultisampleState::default(),
        fragment: Some(wgpu::FragmentState {
            module: &shader,
            entry_point: Some("fs_dab"),
            compilation_options: Default::default(),
            targets: &[Some(wgpu::ColorTargetState { format: COVERAGE_FORMAT, blend: Some(blend_over()), write_mask: wgpu::ColorWrites::ALL })],
        }),
        multiview_mask: None,
        cache: None,
    })
}

/// Composite pipeline for one fragment entry point of `composite.wgsl`, writing `targets` in order.
fn composite_pipeline_for(device: &wgpu::Device, layout: &wgpu::BindGroupLayout, entry: &str, targets: &[Option<wgpu::ColorTargetState>]) -> wgpu::RenderPipeline {
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor { label: Some("composite"), source: wgpu::ShaderSource::Wgsl(include_str!("shaders/composite.wgsl").into()) });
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
