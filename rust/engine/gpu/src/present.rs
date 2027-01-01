//! Stage 1 canvas presenter (wgpu). The CPU keeps painting `display_framebuffer`. This module mirrors that buffer into a
//! sampled RGBA8 texture with a full mip chain, uploading only the dirty rects, and draws the visible part of the artboard
//! into a surface. Nothing here waits on the GPU: uploads and draws are encoded and submitted, and only the offscreen
//! readback used by tests and benches blocks.
//!
//! Colour: the texture is non-sRGB and the shader does no colour conversion, so the 8-bit values pass through unchanged,
//! as CoreGraphics draws them. Filtering: trilinear mips. Each mip is a 2x2 box average of the level above, so a zoomed-out
//! page averages source pixels like CG's high-quality downscale. Upscaling is bilinear.

use crate::cursor::{capsule_vertices, cursor_strokes, CursorFrame};
use crate::scene::SceneFrame;
use crate::scene_pass::{scene_pipeline, ScenePasses};
use bytemuck::{Pod, Zeroable};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

/// Texel format of the canvas mirror. Non-sRGB, so sampled values equal the CPU bytes.
pub const CANVAS_TEXTURE_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;

/// Mip levels from the full canvas down to 1 px. wgpu allows at most floor(log2(largest side)) + 1 levels.
/// Zero sides count as 1 px.
pub fn mip_level_count(width: u32, height: u32) -> u32 {
    let largest = width.max(height).max(1);
    u32::BITS - largest.leading_zeros()
}

/// Size of mip `level`: floor(side / 2^level), never zero. This is wgpu's mip size, so an odd side drops its last texel
/// at each level. The dirty-rect math clips to these sizes.
pub fn mip_extent(width: u32, height: u32, level: u32) -> (u32, u32) {
    let shrink = |side: u32| (side >> level.min(31)).max(1);
    (shrink(width), shrink(height))
}

/// Dirty rect on the next (half-size) level that depends on `rect` ([x, y, w, h] on this level). Texel j of the next
/// level averages texels 2j and 2j+1, so the touched range is [x / 2, (x + w + 1) / 2), clipped to the next level's size.
pub fn parent_rect(rect: [u32; 4], next_width: u32, next_height: u32) -> [u32; 4] {
    let [x, y, w, h] = rect;
    let x0 = (x / 2).min(next_width);
    let y0 = (y / 2).min(next_height);
    let x1 = ((x + w + 1) / 2).min(next_width);
    let y1 = ((y + h + 1) / 2).min(next_height);
    [x0, y0, x1.saturating_sub(x0), y1.saturating_sub(y0)]
}

/// Clips `rect` ([x, y, w, h] in canvas px) to a `width` x `height` canvas. None when nothing is left, including zero or
/// negative sizes and rects fully outside.
pub fn clamp_rect(rect: [i32; 4], width: u32, height: u32) -> Option<[u32; 4]> {
    let [x, y, w, h] = rect.map(i64::from);
    let x0 = x.max(0);
    let y0 = y.max(0);
    let x1 = (x + w).min(i64::from(width));
    let y1 = (y + h).min(i64::from(height));
    if x1 <= x0 || y1 <= y0 {
        return None;
    }
    Some([x0 as u32, y0 as u32, (x1 - x0) as u32, (y1 - y0) as u32])
}

/// Where the artboard sits in the drawable, in device pixels, and how its corners are rounded. Origin is the artboard's
/// top-left (y down, as the drawable's row 0 is the top). The origin may be negative when the artboard is partly off view.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Pod, Zeroable)]
pub struct ViewUniform {
    pub origin_px: [f32; 2],
    pub size_px: [f32; 2],
    /// Canvas size in texels. The presenter fills this in from its texture, so callers pass [0, 0].
    pub canvas_px: [f32; 2],
    pub corner_radius_px: f32,
    pub pad: f32,
}

impl ViewUniform {
    pub fn new(origin_px: [f32; 2], size_px: [f32; 2], corner_radius_px: f32) -> Self {
        Self { origin_px, size_px, canvas_px: [0.0; 2], corner_radius_px, pad: 0.0 }
    }
}

// One oversized triangle covers the target. Fragment coords are pixel centres with y down, which matches the drawable.
// Outside the artboard the output is transparent. Inside, the colour is picked by how many canvas texels one view pixel
// covers (`texels_per_pixel`):
//   - magnified (<= 1 texel per pixel): bilinear from level 0, like CG's smooth upscale.
//   - reduced up to MAX_TAPS: the mean of the texels under the pixel's footprint, sampled on a grid, which is CG's area
//     average. Mips are not used here, so a fine hatch does not blur differently from CG.
//   - reduced further: trilinear from the mip chain (the taps would be too many, and the mips are box averages).
// The corner coverage is an anti-aliased rounded-rect distance.
pub(crate) const PRESENT_SHADER: &str = r#"
const MAX_TAPS: f32 = 16.0;

struct View {
    origin: vec2<f32>,
    size: vec2<f32>,
    canvas: vec2<f32>,
    radius: f32,
    pad: f32,
};
@group(0) @binding(0) var<uniform> view: View;
@group(0) @binding(1) var canvas: texture_2d<f32>;
@group(0) @binding(2) var canvas_sampler: sampler;

@vertex
fn vs_main(@builtin(vertex_index) index: u32) -> @builtin(position) vec4<f32> {
    let x = f32((index << 1u) & 2u);
    let y = f32(index & 2u);
    return vec4<f32>(x * 2.0 - 1.0, 1.0 - y * 2.0, 0.0, 1.0);
}

// Mean of the texels under one view pixel. `footprint_min` is the footprint's top-left in canvas texels.
fn area_average(footprint_min: vec2<f32>, texels_per_pixel: vec2<f32>) -> vec4<f32> {
    let taps = vec2<u32>(ceil(texels_per_pixel));
    let step = texels_per_pixel / vec2<f32>(taps);
    let last = vec2<i32>(textureDimensions(canvas, 0)) - vec2<i32>(1);
    var sum = vec4<f32>(0.0);
    for (var j = 0u; j < taps.y; j = j + 1u) {
        for (var i = 0u; i < taps.x; i = i + 1u) {
            let at = footprint_min + (vec2<f32>(f32(i), f32(j)) + 0.5) * step;
            sum = sum + textureLoad(canvas, clamp(vec2<i32>(floor(at)), vec2<i32>(0), last), 0);
        }
    }
    return sum / f32(taps.x * taps.y);
}

@fragment
fn fs_main(@builtin(position) frag: vec4<f32>) -> @location(0) vec4<f32> {
    let local = (frag.xy - view.origin) / view.size;
    let inside = select(0.0, 1.0, all(local >= vec2<f32>(0.0)) && all(local <= vec2<f32>(1.0)));
    let uv = clamp(local, vec2<f32>(0.0), vec2<f32>(1.0));
    let texels_per_pixel = view.canvas / view.size;
    let footprint_min = (frag.xy - view.origin - 0.5) * texels_per_pixel;
    let largest = max(texels_per_pixel.x, texels_per_pixel.y);
    var texel: vec4<f32>;
    if (largest <= 1.0) {
        texel = textureSampleLevel(canvas, canvas_sampler, uv, 0.0);
    } else if (largest <= MAX_TAPS) {
        texel = area_average(footprint_min, texels_per_pixel);
    } else {
        texel = textureSampleLevel(canvas, canvas_sampler, uv, log2(largest));
    }
    let half_size = view.size * 0.5;
    let q = abs(frag.xy - (view.origin + half_size)) - (half_size - vec2<f32>(view.radius));
    let distance = length(max(q, vec2<f32>(0.0))) + min(max(q.x, q.y), 0.0) - view.radius;
    let coverage = clamp(0.5 - distance, 0.0, 1.0);
    return vec4<f32>(texel.rgb, texel.a * inside * coverage);
}
"#;

// Each mip texel is the mean of the 2x2 texels above it. Coordinates are clamped to the source edge for odd sizes.
const DOWNSAMPLE_SHADER: &str = r#"
@group(0) @binding(0) var source: texture_2d<f32>;

fn load_clamped(p: vec2<i32>, max_p: vec2<i32>) -> vec4<f32> {
    return textureLoad(source, clamp(p, vec2<i32>(0), max_p), 0);
}

@vertex
fn vs_main(@builtin(vertex_index) index: u32) -> @builtin(position) vec4<f32> {
    let x = f32((index << 1u) & 2u);
    let y = f32(index & 2u);
    return vec4<f32>(x * 2.0 - 1.0, 1.0 - y * 2.0, 0.0, 1.0);
}

@fragment
fn fs_main(@builtin(position) frag: vec4<f32>) -> @location(0) vec4<f32> {
    let destination = vec2<i32>(floor(frag.xy));
    let max_p = vec2<i32>(textureDimensions(source)) - vec2<i32>(1);
    let base = destination * 2;
    let sum = load_clamped(base, max_p) + load_clamped(base + vec2<i32>(1, 0), max_p)
        + load_clamped(base + vec2<i32>(0, 1), max_p) + load_clamped(base + vec2<i32>(1, 1), max_p);
    return sum * 0.25;
}
"#;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PresentError {
    Failed,
}

/// The swapchain of a window. It is not part of `CanvasPresenter`'s lock domain: `acquire` can block until a drawable is
/// free (Metal's `nextDrawable` has no timeout here), so the app moves it onto a render thread that holds no lock while
/// it waits. The device and queue are clones of the presenter's.
pub struct Swapchain {
    device: wgpu::Device,
    queue: wgpu::Queue,
    surface: wgpu::Surface<'static>,
    config: wgpu::SurfaceConfiguration,
    max_dimension: u32,
}

/// One drawable from `Swapchain::acquire`, with its view. Dropping it unpresented discards the frame.
pub struct AcquiredFrame {
    texture: wgpu::SurfaceTexture,
    view: wgpu::TextureView,
}

impl AcquiredFrame {
    pub fn size(&self) -> (u32, u32) {
        (self.texture.texture.width(), self.texture.texture.height())
    }
}

impl Swapchain {
    /// Waits for the next drawable. `Ok(None)` means skip this frame: the window is occluded or the swapchain was
    /// outdated and has just been reconfigured. `Err` means the surface is broken and the caller must drop it.
    pub fn acquire(&mut self) -> Result<Option<AcquiredFrame>, String> {
        let texture = match self.surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(frame) | wgpu::CurrentSurfaceTexture::Suboptimal(frame) => frame,
            wgpu::CurrentSurfaceTexture::Timeout | wgpu::CurrentSurfaceTexture::Occluded => return Ok(None),
            wgpu::CurrentSurfaceTexture::Outdated | wgpu::CurrentSurfaceTexture::Lost => {
                self.surface.configure(&self.device, &self.config);
                return Ok(None);
            }
            wgpu::CurrentSurfaceTexture::Validation => return Err("surface validation error".to_string()),
        };
        let view = texture.texture.create_view(&wgpu::TextureViewDescriptor::default());
        Ok(Some(AcquiredFrame { texture, view }))
    }

    /// Current swapchain size in pixels.
    pub fn size(&self) -> (u32, u32) {
        (self.config.width, self.config.height)
    }

    /// The present mode in use (after any fallback to Fifo).
    pub fn present_mode(&self) -> wgpu::PresentMode {
        self.config.present_mode
    }

    /// Reconfigures to `width` x `height` pixels (clamped to the device limit). Same size is a no-op. Must not be called
    /// while a frame from `acquire` is alive.
    pub fn resize(&mut self, width: u32, height: u32) {
        let (width, height) = (crate::surface::clamp_extent(width, self.max_dimension), crate::surface::clamp_extent(height, self.max_dimension));
        if self.config.width == width && self.config.height == height {
            return;
        }
        self.config.width = width;
        self.config.height = height;
        self.surface.configure(&self.device, &self.config);
    }

    /// Queues the frame for display at the next refresh. Non-blocking.
    pub fn present(&self, frame: AcquiredFrame) {
        self.queue.present(frame.texture);
    }
}

/// The canvas mirror. `level_views[i]` is mip i alone, used as a render target. `downsample_binds[i]` reads mip i and is
/// used to write mip i+1. `present_bind` reads the whole chain.
struct CanvasTexture {
    width: u32,
    height: u32,
    levels: u32,
    texture: wgpu::Texture,
    level_views: Vec<wgpu::TextureView>,
    downsample_binds: Vec<wgpu::BindGroup>,
    present_bind: wgpu::BindGroup,
}

pub struct CanvasPresenter {
    device: wgpu::Device,
    queue: wgpu::Queue,
    pub adapter_name: String,
    format: wgpu::TextureFormat,
    failed: Arc<AtomicBool>,
    present_layout: wgpu::BindGroupLayout,
    present_pipeline: wgpu::RenderPipeline,
    downsample_layout: wgpu::BindGroupLayout,
    downsample_pipeline: wgpu::RenderPipeline,
    /// Canvas pass for the one-surface scene: the present shader, alpha-blended over the background.
    canvas_over: wgpu::RenderPipeline,
    scene: ScenePasses,
    sampler: wgpu::Sampler,
    uniform: wgpu::Buffer,
    canvas: Option<CanvasTexture>,
    target: Option<Swapchain>,
}

fn request_adapter(instance: &wgpu::Instance, surface: Option<&wgpu::Surface<'_>>) -> Result<wgpu::Adapter, String> {
    let options = wgpu::RequestAdapterOptions {
        power_preference: wgpu::PowerPreference::HighPerformance,
        force_fallback_adapter: false,
        compatible_surface: surface,
        apply_limit_buckets: false,
    };
    pollster::block_on(instance.request_adapter(&options)).map_err(|error| format!("no GPU adapter: {error}"))
}

fn request_device(adapter: &wgpu::Adapter) -> Result<(wgpu::Device, wgpu::Queue), String> {
    let descriptor = wgpu::DeviceDescriptor { label: Some("sketch_gpu_canvas"), ..Default::default() };
    pollster::block_on(adapter.request_device(&descriptor)).map_err(|error| format!("no GPU device: {error}"))
}

fn bind_layout_entry(binding: u32, ty: wgpu::BindingType) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry { binding, visibility: wgpu::ShaderStages::FRAGMENT, ty, count: None }
}

pub(crate) fn present_layout(device: &wgpu::Device) -> wgpu::BindGroupLayout {
    let entries = [
        bind_layout_entry(0, wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Uniform, has_dynamic_offset: false, min_binding_size: None }),
        bind_layout_entry(1, wgpu::BindingType::Texture { sample_type: wgpu::TextureSampleType::Float { filterable: true }, view_dimension: wgpu::TextureViewDimension::D2, multisampled: false }),
        bind_layout_entry(2, wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering)),
    ];
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor { label: Some("canvas_present_layout"), entries: &entries })
}

fn downsample_layout(device: &wgpu::Device) -> wgpu::BindGroupLayout {
    let entries = [bind_layout_entry(0, wgpu::BindingType::Texture { sample_type: wgpu::TextureSampleType::Float { filterable: false }, view_dimension: wgpu::TextureViewDimension::D2, multisampled: false })];
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor { label: Some("canvas_downsample_layout"), entries: &entries })
}

fn full_screen_pipeline(
    device: &wgpu::Device,
    label: &str,
    layout: &wgpu::BindGroupLayout,
    source: &str,
    format: wgpu::TextureFormat,
) -> wgpu::RenderPipeline {
    let module = device.create_shader_module(wgpu::ShaderModuleDescriptor { label: Some(label), source: wgpu::ShaderSource::Wgsl(source.into()) });
    let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some(label),
        bind_group_layouts: &[Some(layout)],
        immediate_size: 0,
    });
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some(label),
        layout: Some(&pipeline_layout),
        vertex: wgpu::VertexState { module: &module, entry_point: Some("vs_main"), compilation_options: Default::default(), buffers: &[] },
        primitive: wgpu::PrimitiveState::default(),
        depth_stencil: None,
        multisample: wgpu::MultisampleState::default(),
        fragment: Some(wgpu::FragmentState {
            module: &module,
            entry_point: Some("fs_main"),
            compilation_options: Default::default(),
            targets: &[Some(wgpu::ColorTargetState { format, blend: None, write_mask: wgpu::ColorWrites::ALL })],
        }),
        multiview_mask: None,
        cache: None,
    })
}

impl CanvasPresenter {
    /// Builds the device-side objects. `failed` is set by wgpu's error callbacks, so later calls return `Err`
    /// instead of letting wgpu's default handler panic.
    fn build(device: wgpu::Device, queue: wgpu::Queue, adapter_name: String, format: wgpu::TextureFormat) -> Self {
        let failed = Arc::new(AtomicBool::new(false));
        let uncaptured_flag = Arc::clone(&failed);
        device.on_uncaptured_error(Arc::new(move |error: wgpu::Error| {
            eprintln!("[GPU canvas] uncaptured GPU error: {error:?}\n[GPU canvas] last submission: {}", crate::renderer::last_submission());
            uncaptured_flag.store(true, Ordering::SeqCst);
        }));
        let lost_flag = Arc::clone(&failed);
        device.set_device_lost_callback(move |reason, message| {
            eprintln!("[GPU canvas] device lost ({reason:?}): {message}\n[GPU canvas] last submission: {}", crate::renderer::last_submission());
            lost_flag.store(true, Ordering::SeqCst);
        });
        let present_layout = present_layout(&device);
        let downsample_layout = downsample_layout(&device);
        let present_pipeline = full_screen_pipeline(&device, "canvas_present", &present_layout, PRESENT_SHADER, format);
        let downsample_pipeline = full_screen_pipeline(&device, "canvas_downsample", &downsample_layout, DOWNSAMPLE_SHADER, CANVAS_TEXTURE_FORMAT);
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("canvas_sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            ..Default::default()
        });
        let canvas_over = scene_pipeline(
            &device,
            "canvas_over",
            &present_layout,
            PRESENT_SHADER,
            ("vs_main", "fs_main"),
            &[],
            wgpu::ColorTargetState { format, blend: Some(wgpu::BlendState::ALPHA_BLENDING), write_mask: wgpu::ColorWrites::ALL },
        );
        let scene = ScenePasses::new(&device, format);
        let uniform = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("canvas_view_uniform"),
            size: std::mem::size_of::<ViewUniform>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        Self {
            device,
            queue,
            adapter_name,
            format,
            failed,
            present_layout,
            present_pipeline,
            downsample_layout,
            downsample_pipeline,
            canvas_over,
            scene,
            sampler,
            uniform,
            canvas: None,
            target: None,
        }
    }

    /// Offscreen presenter for tests and benches. Renders into a BGRA8 target, the same format as the surface.
    pub fn new_offscreen() -> Result<Self, String> {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
        let adapter = request_adapter(&instance, None)?;
        let (device, queue) = request_device(&adapter)?;
        Ok(Self::build(device, queue, adapter.get_info().name, wgpu::TextureFormat::Bgra8Unorm))
    }

    /// Presenter with a swapchain on `target`, sized `width` x `height` pixels. `present_mode` is used when the surface
    /// supports it, else Fifo (see `surface::pick_present_mode`).
    ///
    /// # Safety
    /// The native view behind `target` must stay alive for as long as the presenter exists.
    pub unsafe fn new_for_surface(target: wgpu::SurfaceTargetUnsafe, width: u32, height: u32, present_mode: wgpu::PresentMode) -> Result<Self, String> {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
        let surface = unsafe { instance.create_surface_unsafe(target) }.map_err(|error| format!("surface: {error}"))?;
        let adapter = request_adapter(&instance, Some(&surface))?;
        let capabilities = surface.get_capabilities(&adapter);
        let format = crate::surface::pick_format(&capabilities.formats).ok_or("surface has no formats")?;
        let (device, queue) = request_device(&adapter)?;
        let max_dimension = device.limits().max_texture_dimension_2d;
        // Fifo is display-synced: one drawable per refresh. Latency 1 gives two drawables (Metal maximumDrawableCount =
        // latency + 1), so the newest frame waits at most one refresh for a free drawable instead of two. Immediate keeps
        // the same drawable count but does not wait for the refresh.
        let config = wgpu::SurfaceConfiguration {
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            format,
            width: crate::surface::clamp_extent(width, max_dimension),
            height: crate::surface::clamp_extent(height, max_dimension),
            present_mode: crate::surface::pick_present_mode(present_mode, &capabilities.present_modes),
            desired_maximum_frame_latency: 1,
            alpha_mode: crate::surface::pick_alpha_mode(&capabilities.alpha_modes),
            view_formats: vec![],
            color_space: wgpu::SurfaceColorSpace::Auto,
        };
        surface.configure(&device, &config);
        let swapchain = Swapchain { device: device.clone(), queue: queue.clone(), surface, config, max_dimension };
        let mut presenter = Self::build(device, queue, adapter.get_info().name, format);
        presenter.target = Some(swapchain);
        Ok(presenter)
    }

    /// Errors once a device-lost or uncaptured GPU error has been reported. The caller then drops the presenter.
    pub fn check_healthy(&self) -> Result<(), String> {
        if self.failed.load(Ordering::SeqCst) {
            return Err("GPU device failed (see log above)".to_string());
        }
        Ok(())
    }

    /// Creates the mip chain for a `width` x `height` canvas. Same size is a no-op. A new size replaces the old texture.
    pub fn ensure_canvas_size(&mut self, width: u32, height: u32) {
        if self.canvas.as_ref().is_some_and(|canvas| canvas.width == width && canvas.height == height) {
            return;
        }
        self.canvas = Some(self.create_canvas(width.max(1), height.max(1)));
    }

    fn create_canvas(&self, width: u32, height: u32) -> CanvasTexture {
        let levels = mip_level_count(width, height);
        let texture = self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("canvas_mips"),
            size: wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
            mip_level_count: levels,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: CANVAS_TEXTURE_FORMAT,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST | wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let level_views: Vec<wgpu::TextureView> = (0..levels)
            .map(|level| texture.create_view(&wgpu::TextureViewDescriptor { base_mip_level: level, mip_level_count: Some(1), ..Default::default() }))
            .collect();
        let downsample_binds = (0..levels.saturating_sub(1) as usize)
            .map(|source| {
                self.device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("canvas_downsample"),
                    layout: &self.downsample_layout,
                    entries: &[wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(&level_views[source]) }],
                })
            })
            .collect();
        let sampled_view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let present_bind = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("canvas_present"),
            layout: &self.present_layout,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: self.uniform.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(&sampled_view) },
                wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::Sampler(&self.sampler) },
            ],
        });
        CanvasTexture { width, height, levels, texture, level_views, downsample_binds, present_bind }
    }

    /// Uploads `rect` ([x, y, w, h], canvas px) from a CPU buffer with `stride` bytes per row, then rebuilds the mips for
    /// that area only. Only the rect's bytes are read. The buffer is read starting at `rect`'s first pixel.
    pub fn upload_rect(&mut self, pixels: &[u8], stride: usize, rect: [u32; 4]) -> Result<(), String> {
        self.check_healthy()?;
        let canvas = self.canvas.as_ref().ok_or("canvas texture not created")?;
        let [x, y, w, h] = rect;
        if w == 0 || h == 0 || x + w > canvas.width || y + h > canvas.height {
            return Err(format!("upload rect {rect:?} outside {}x{} canvas", canvas.width, canvas.height));
        }
        if stride < canvas.width as usize * 4 {
            return Err(format!("stride {stride} smaller than canvas row"));
        }
        let start = y as usize * stride + x as usize * 4;
        let length = (h as usize - 1) * stride + w as usize * 4;
        let data = pixels.get(start..start + length).ok_or("pixel buffer too short for upload rect")?;
        self.queue.write_texture(
            wgpu::TexelCopyTextureInfo { texture: &canvas.texture, mip_level: 0, origin: wgpu::Origin3d { x, y, z: 0 }, aspect: wgpu::TextureAspect::All },
            data,
            wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(stride as u32), rows_per_image: Some(h) },
            wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
        );
        let mut encoder = self.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("canvas_mip_update") });
        self.update_mips(&mut encoder, canvas, rect);
        self.queue.submit(Some(encoder.finish()));
        Ok(())
    }

    /// Copies `rect` ([x, y, w, h], canvas px) of `source` into mip 0 and rebuilds the mips for that area. `source` must be
    /// a canvas-sized RGBA8 texture on this presenter's device, so nothing goes through the CPU. Queued, not waited for.
    pub fn copy_rect_from(&mut self, source: &wgpu::Texture, rect: [u32; 4]) -> Result<(), String> {
        self.check_healthy()?;
        let canvas = self.canvas.as_ref().ok_or("canvas texture not created")?;
        let [x, y, w, h] = rect;
        if w == 0 || h == 0 || x + w > canvas.width || y + h > canvas.height {
            return Err(format!("copy rect {rect:?} outside {}x{} canvas", canvas.width, canvas.height));
        }
        if source.width() != canvas.width || source.height() != canvas.height {
            return Err(format!("copy source {}x{} does not match {}x{} canvas", source.width(), source.height(), canvas.width, canvas.height));
        }
        let origin = wgpu::Origin3d { x, y, z: 0 };
        let mut encoder = self.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("canvas_copy_rect") });
        encoder.copy_texture_to_texture(
            wgpu::TexelCopyTextureInfo { texture: source, mip_level: 0, origin, aspect: wgpu::TextureAspect::All },
            wgpu::TexelCopyTextureInfo { texture: &canvas.texture, mip_level: 0, origin, aspect: wgpu::TextureAspect::All },
            wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
        );
        self.update_mips(&mut encoder, canvas, rect);
        self.queue.submit(Some(encoder.finish()));
        Ok(())
    }

    /// Rebuilds mips 1.. for `rect` of mip 0, each level from the one above, over the parent rectangle at each level.
    fn update_mips(&self, encoder: &mut wgpu::CommandEncoder, canvas: &CanvasTexture, rect: [u32; 4]) {
        let mut level_rect = rect;
        for level in 1..canvas.levels {
            let (next_width, next_height) = mip_extent(canvas.width, canvas.height, level);
            level_rect = parent_rect(level_rect, next_width, next_height);
            if level_rect[2] == 0 || level_rect[3] == 0 {
                break;
            }
            self.downsample_pass(encoder, canvas, level, level_rect);
        }
    }

    /// The device and queue this presenter draws with. A renderer built on them shares textures with the presenter.
    pub fn shared_device(&self) -> (wgpu::Device, wgpu::Queue) {
        (self.device.clone(), self.queue.clone())
    }

    fn downsample_pass(&self, encoder: &mut wgpu::CommandEncoder, canvas: &CanvasTexture, level: u32, rect: [u32; 4]) {
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("canvas_downsample_pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &canvas.level_views[level as usize],
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations { load: wgpu::LoadOp::Load, store: wgpu::StoreOp::Store },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        pass.set_scissor_rect(rect[0], rect[1], rect[2], rect[3]);
        pass.set_pipeline(&self.downsample_pipeline);
        pass.set_bind_group(0, &canvas.downsample_binds[level as usize - 1], &[]);
        pass.draw(0..3, 0..1);
    }

    /// Encodes one canvas draw into `target_view`, cleared to transparent first. With no canvas yet, only the clear.
    fn draw_canvas(&self, encoder: &mut wgpu::CommandEncoder, target_view: &wgpu::TextureView) {
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("canvas_present_pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: target_view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT), store: wgpu::StoreOp::Store },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        if let Some(canvas) = &self.canvas {
            pass.set_pipeline(&self.present_pipeline);
            pass.set_bind_group(0, &canvas.present_bind, &[]);
            pass.draw(0..3, 0..1);
        }
    }

    /// The uniform as the shader reads it: the caller's view plus the canvas size from the texture.
    fn uniform_for(&self, view: &ViewUniform) -> ViewUniform {
        let canvas_px = self.canvas.as_ref().map_or([0.0, 0.0], |canvas| [canvas.width as f32, canvas.height as f32]);
        ViewUniform { canvas_px, ..*view }
    }

    fn write_uniform(&self, view: &ViewUniform) {
        self.queue.write_buffer(&self.uniform, 0, bytemuck::bytes_of(&self.uniform_for(view)));
    }

    /// Moves the swapchain out, for the render thread. `None` after the first call, or for offscreen presenters.
    pub fn take_swapchain(&mut self) -> Option<Swapchain> {
        self.target.take()
    }

    /// Records the whole scene (backdrop, shadow, paper, canvas, cursor) into `frame` and submits it. Only the submit
    /// and the uniform and vertex writes touch this presenter; the caller presents the frame afterwards, outside any lock.
    pub fn draw_frame(&mut self, frame: &AcquiredFrame, scene: &SceneFrame) -> Result<(), String> {
        self.check_healthy()?;
        let cursor = self.prepare_scene(scene, frame.size());
        let mut encoder = self.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("scene_present") });
        self.record_scene(&mut encoder, &frame.view, cursor);
        self.queue.submit(Some(encoder.finish()));
        Ok(())
    }

    /// Writes this frame's uniforms and cursor vertices. Returns the cursor's vertex counts (dark, total) when a cursor
    /// is drawn, else None.
    fn prepare_scene(&mut self, scene: &SceneFrame, size: (u32, u32)) -> Option<(u32, u32)> {
        self.scene.write_uniform(&self.queue, &scene.layout.uniform());
        self.write_uniform(&scene.layout.canvas_view());
        self.upload_cursor(scene.cursor.as_ref(), size)
    }

    /// Builds the cursor's capsules for this frame and uploads them. Dark capsules come first in the buffer.
    fn upload_cursor(&mut self, cursor: Option<&CursorFrame>, size: (u32, u32)) -> Option<(u32, u32)> {
        let strokes = cursor_strokes(cursor?);
        let mut vertices = capsule_vertices(&strokes.dark);
        let dark_count = vertices.len() as u32;
        vertices.extend(capsule_vertices(&strokes.light));
        if vertices.is_empty() {
            return None;
        }
        self.scene.ensure_mask(&self.device, size.0, size.1);
        self.scene.upload_vertices(&self.device, &self.queue, &vertices);
        Some((dark_count, vertices.len() as u32))
    }

    /// Records the cursor mask (when there is a cursor) and the frame pass: backdrop, canvas, then cursor.
    fn record_scene(&self, encoder: &mut wgpu::CommandEncoder, target_view: &wgpu::TextureView, cursor: Option<(u32, u32)>) {
        if let Some((dark_count, total)) = cursor {
            self.scene.record_mask(encoder, dark_count, total);
        }
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("scene_frame_pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: target_view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT), store: wgpu::StoreOp::Store },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        self.scene.draw_background(&mut pass);
        if let Some(canvas) = &self.canvas {
            pass.set_pipeline(&self.canvas_over);
            pass.set_bind_group(0, &canvas.present_bind, &[]);
            pass.draw(0..3, 0..1);
        }
        if cursor.is_some() {
            self.scene.draw_cursor(&mut pass);
        }
    }

    /// Renders the whole scene into an offscreen BGRA8 target the size of `scene.layout.surface_px` and reads it back.
    /// Blocks on the GPU, so it is for tests and the PNG example only.
    pub fn render_scene_offscreen(&mut self, scene: &SceneFrame) -> Result<Vec<u8>, String> {
        self.check_healthy()?;
        let [width, height] = scene.layout.surface_px;
        let texture = self.create_target(width, height);
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let cursor = self.prepare_scene(scene, (width, height));
        let mut encoder = self.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("scene_offscreen") });
        self.record_scene(&mut encoder, &view, cursor);
        self.queue.submit(Some(encoder.finish()));
        self.read_back(&texture, width, height)
    }

    /// A `width` x `height` BGRA8 render target that can be copied out of.
    fn create_target(&self, width: u32, height: u32) -> wgpu::Texture {
        self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("canvas_offscreen_target"),
            size: wgpu::Extent3d { width: width.max(1), height: height.max(1), depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: self.format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
            texture_binding_view_dimension: None,
        })
    }

    /// Encodes and submits one draw into a new `width` x `height` BGRA8 texture, without waiting. Benches time this.
    pub fn draw_to_texture(&mut self, width: u32, height: u32, view: &ViewUniform) -> Result<wgpu::Texture, String> {
        self.check_healthy()?;
        self.write_uniform(view);
        let texture = self.create_target(width, height);
        let target_view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let mut encoder = self.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("canvas_offscreen_draw") });
        self.draw_canvas(&mut encoder, &target_view);
        self.queue.submit(Some(encoder.finish()));
        Ok(texture)
    }

    /// Draws into an offscreen target and reads the BGRA8 bytes back (`width * height * 4`). Blocks on the GPU, so it is
    /// for tests and benches only, never the app's present path.
    pub fn render_offscreen(&mut self, width: u32, height: u32, view: &ViewUniform) -> Result<Vec<u8>, String> {
        let texture = self.draw_to_texture(width, height, view)?;
        self.read_back(&texture, width, height)
    }

    /// Copies `texture` (BGRA8, `width` x `height`) to the CPU and returns its rows tightly packed. Blocks on the GPU.
    fn read_back(&self, texture: &wgpu::Texture, width: u32, height: u32) -> Result<Vec<u8>, String> {
        let row_bytes = width as usize * 4;
        let padded_row = row_bytes.div_ceil(256) * 256;
        let buffer = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("canvas_readback"),
            size: (padded_row * height as usize) as u64,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder = self.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("canvas_readback_copy") });
        encoder.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo { texture: &texture, mip_level: 0, origin: wgpu::Origin3d::ZERO, aspect: wgpu::TextureAspect::All },
            wgpu::TexelCopyBufferInfo {
                buffer: &buffer,
                layout: wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(padded_row as u32), rows_per_image: Some(height) },
            },
            wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
        );
        self.queue.submit(Some(encoder.finish()));
        let slice = buffer.slice(..);
        let (sender, receiver) = std::sync::mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |result| {
            let _ = sender.send(result);
        });
        self.device.poll(wgpu::PollType::wait_indefinitely()).map_err(|error| format!("poll: {error}"))?;
        receiver.recv().map_err(|error| format!("map callback: {error}"))?.map_err(|error| format!("map: {error}"))?;
        let mapped = slice.get_mapped_range().map_err(|error| format!("mapped range: {error}"))?;
        let mut out = Vec::with_capacity(row_bytes * height as usize);
        for row in 0..height as usize {
            out.extend_from_slice(&mapped[row * padded_row..row * padded_row + row_bytes]);
        }
        drop(mapped);
        buffer.unmap();
        Ok(out)
    }

    /// Blocks until queued GPU work completes. For benches and tests only; the app never calls it.
    pub fn wait_for_gpu(&self) -> Result<(), String> {
        self.device.poll(wgpu::PollType::wait_indefinitely()).map(|_| ()).map_err(|error| format!("poll: {error}"))
    }

    /// Bytes held by the canvas mirror (all mips), or 0 before the texture exists.
    pub fn canvas_bytes(&self) -> u64 {
        self.canvas.as_ref().map_or(0, |canvas| {
            (0..canvas.levels)
                .map(|level| {
                    let (w, h) = mip_extent(canvas.width, canvas.height, level);
                    u64::from(w) * u64::from(h) * 4
                })
                .sum()
        })
    }

}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mip_level_count_covers_down_to_one_pixel() {
        assert_eq!(mip_level_count(1, 1), 1);
        assert_eq!(mip_level_count(2, 1), 2);
        assert_eq!(mip_level_count(3, 3), 2);
        assert_eq!(mip_level_count(240, 160), 8);
        assert_eq!(mip_level_count(2480, 3508), 12);
        assert_eq!(mip_level_count(0, 0), 1);
    }

    #[test]
    fn mip_extent_uses_floor_and_never_zero() {
        assert_eq!(mip_extent(2480, 3508, 0), (2480, 3508));
        assert_eq!(mip_extent(155, 9, 1), (77, 4));
        assert_eq!(mip_extent(240, 160, 5), (7, 5));
        assert_eq!(mip_extent(2480, 3508, 40), (1, 1));
        assert_eq!(mip_extent(0, 0, 3), (1, 1));
    }

    #[test]
    fn parent_rect_covers_the_texels_that_feed_the_dirty_area() {
        // Texel 5 feeds parent texel 2 only.
        assert_eq!(parent_rect([5, 5, 1, 1], 8, 8), [2, 2, 1, 1]);
        // Texels 3..=4 feed parent texels 1 and 2.
        assert_eq!(parent_rect([3, 0, 2, 2], 8, 8), [1, 0, 2, 1]);
        // An odd level drops its last texel, so the parent range is clipped to the next level's size.
        assert_eq!(parent_rect([154, 0, 2, 1], 77, 1), [77, 0, 0, 1]);
        assert_eq!(parent_rect([152, 0, 3, 1], 77, 1), [76, 0, 1, 1]);
    }

    #[test]
    fn parent_rect_zero_size_stays_empty() {
        assert_eq!(parent_rect([4, 4, 0, 0], 8, 8)[2], 0);
    }

    #[test]
    fn clamp_rect_clips_to_canvas() {
        assert_eq!(clamp_rect([-5, -5, 20, 20], 10, 10), Some([0, 0, 10, 10]));
        assert_eq!(clamp_rect([8, 2, 10, 3], 10, 10), Some([8, 2, 2, 3]));
    }

    #[test]
    fn clamp_rect_rejects_empty_negative_and_outside_rects() {
        assert_eq!(clamp_rect([0, 0, 0, 5], 10, 10), None);
        assert_eq!(clamp_rect([0, 0, -3, 5], 10, 10), None);
        assert_eq!(clamp_rect([10, 0, 4, 4], 10, 10), None);
        assert_eq!(clamp_rect([i32::MIN, 0, 4, 4], 10, 10), None);
    }

    #[test]
    fn view_uniform_is_32_bytes_as_the_shader_expects() {
        assert_eq!(std::mem::size_of::<ViewUniform>(), 32);
    }
}
