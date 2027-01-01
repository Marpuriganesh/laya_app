//! GPU layer-stack compositor: the GPU twin of core `composite/stack.rs` (`composite_rect` / `composite_pixel_stack`).
//!
//! Composites an ordered list of layers over a paper colour into a target RGBA8 texture, for one rect at a time.
//! Pass model: one render pass per layer over rect-sized targets, ping-ponging the colour accumulator. A second
//! R8 attachment carries the clip base alpha (the CPU's `current_base_alpha`) from the last base layer to the
//! clipped layers above it, since that value is sequential state rather than a pixel-local input.
//!
//! Sub-range composition: pass a sub-slice of layers. It composites as a standalone stack over the paper.
//! Work targets and per-pass uniform buffers are kept between calls and grown only when a larger rect arrives, so a
//! frame does not allocate them again.

use std::cell::RefCell;

use sketch_core::brush::blend::ColorBlendMode;

use crate::tile_store::{Rect, TileStore, TileStoreError, TILE_FORMAT};

/// Clip base alpha carrier. One channel, 0..255 as unorm.
const BASE_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::R8Unorm;

/// Errors from `StackCompositor::composite_rect`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StackError {
    /// The target must be a 2D `TILE_FORMAT` (RGBA8) texture.
    TargetFormat,
}

impl std::fmt::Display for StackError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::TargetFormat => write!(f, "stack target must be {TILE_FORMAT:?} and 2D"),
        }
    }
}

impl std::error::Error for StackError {}

/// Optional R8 mask for a layer. `inverted` flips the mask value, as the CPU does (`255 - value`).
#[derive(Clone, Copy)]
pub struct StackMask<'a> {
    pub view: &'a wgpu::TextureView,
    pub inverted: bool,
}

/// One layer as the compositor reads it. `pixels` is a canvas-sized RGBA8 texture view.
/// `mask: None` means no mask (the CPU's disabled mask).
#[derive(Clone, Copy)]
pub struct StackLayer<'a> {
    pub pixels: &'a wgpu::TextureView,
    pub opacity: f32,
    pub blend_mode: ColorBlendMode,
    pub visible: bool,
    pub clipped: bool,
    pub mask: Option<StackMask<'a>>,
}

/// Uniform for one layer pass. Field order matches `LayerParams` in `shaders/stack.wgsl` (32 bytes).
#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct LayerParams {
    origin: [u32; 2],
    opacity: f32,
    mode: u32,
    visible: u32,
    clipped: u32,
    has_mask: u32,
    inverted: u32,
}

/// Compositor bound to one device. Holds the pipeline, a 1x1 placeholder mask, and the reused targets and uniforms.
pub struct StackCompositor {
    device: wgpu::Device,
    queue: wgpu::Queue,
    layout: wgpu::BindGroupLayout,
    pipeline: wgpu::RenderPipeline,
    no_mask: wgpu::TextureView,
    /// Ping-pong targets, grown to the largest rect seen and then reused.
    work: RefCell<Option<WorkTargets>>,
    /// One uniform buffer per layer pass index. Queue writes land before the submit that reads them, and each pass of one
    /// call needs its own buffer, so the buffers are indexed by pass.
    params: RefCell<Vec<wgpu::Buffer>>,
}

/// Ping-pong targets for one call. `size` is the texture size, at least the rect the caller asked for.
struct WorkTargets {
    size: [u32; 2],
    accum: [wgpu::Texture; 2],
    accum_view: [wgpu::TextureView; 2],
    base_view: [wgpu::TextureView; 2],
}

impl StackCompositor {
    pub fn new(device: &wgpu::Device, queue: &wgpu::Queue) -> Self {
        let source = format!("{}\n{}", include_str!("shaders/blend_modes.wgsl"), include_str!("shaders/stack.wgsl"));
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("stack_compositor"),
            source: wgpu::ShaderSource::Wgsl(source.into()),
        });
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("stack_compositor"),
            entries: &[
                layout_entry(0, wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Uniform, has_dynamic_offset: false, min_binding_size: None }),
                layout_entry(1, texture_type()),
                layout_entry(2, texture_type()),
                layout_entry(3, texture_type()),
                layout_entry(4, texture_type()),
            ],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("stack_compositor"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("stack_compositor"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState { module: &module, entry_point: Some("vs_main"), compilation_options: Default::default(), buffers: &[] },
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            fragment: Some(wgpu::FragmentState {
                module: &module,
                entry_point: Some("fs_main"),
                compilation_options: Default::default(),
                targets: &[
                    Some(wgpu::ColorTargetState { format: TILE_FORMAT, blend: None, write_mask: wgpu::ColorWrites::ALL }),
                    Some(wgpu::ColorTargetState { format: BASE_FORMAT, blend: None, write_mask: wgpu::ColorWrites::ALL }),
                ],
            }),
            multiview_mask: None,
            cache: None,
        });
        let no_mask = device
            .create_texture(&wgpu::TextureDescriptor {
                label: Some("stack_no_mask"),
                size: wgpu::Extent3d { width: 1, height: 1, depth_or_array_layers: 1 },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: BASE_FORMAT,
                usage: wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
                texture_binding_view_dimension: None,
            })
            .create_view(&wgpu::TextureViewDescriptor::default());
        Self {
            device: device.clone(),
            queue: queue.clone(),
            layout,
            pipeline,
            no_mask,
            work: RefCell::new(None),
            params: RefCell::new(Vec::new()),
        }
    }

    /// Composites `layers` (bottom to top) over the paper into `rect` of `target`. Pixels outside the rect are
    /// untouched. The rect is clipped to the target like the CPU; an empty clipped rect is a no-op.
    /// The paper is `background` when `background_visible`, otherwise transparent, as in the CPU stack.
    pub fn composite_rect(
        &self,
        target: &wgpu::Texture,
        rect: Rect,
        background: [u8; 4],
        background_visible: bool,
        layers: &[StackLayer],
    ) -> Result<(), StackError> {
        if target.format() != TILE_FORMAT || target.dimension() != wgpu::TextureDimension::D2 {
            return Err(StackError::TargetFormat);
        }
        let size = target.size();
        let Some((origin, extent)) = clip_rect(rect, size.width, size.height) else {
            return Ok(());
        };
        let paper = if background_visible { background } else { [0, 0, 0, 0] };
        let mut slot = self.work.borrow_mut();
        let work = self.ensure_work(&mut slot, extent);
        let mut encoder = self.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("stack_compositor") });
        clear_work(&mut encoder, work, paper);
        let mut current = 0;
        for (index, layer) in layers.iter().enumerate() {
            let next = 1 - current;
            let params = self.layer_params_buffer(index, layer, origin);
            self.encode_layer(&mut encoder, work, current, next, extent, layer, &params);
            current = next;
        }
        encoder.copy_texture_to_texture(
            wgpu::TexelCopyTextureInfo { texture: &work.accum[current], mip_level: 0, origin: wgpu::Origin3d::ZERO, aspect: wgpu::TextureAspect::All },
            wgpu::TexelCopyTextureInfo {
                texture: target,
                mip_level: 0,
                origin: wgpu::Origin3d { x: origin[0], y: origin[1], z: 0 },
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::Extent3d { width: extent[0], height: extent[1], depth_or_array_layers: 1 },
        );
        self.queue.submit(Some(encoder.finish()));
        Ok(())
    }

    /// The reused targets, created or grown so they hold `extent`.
    fn ensure_work<'a>(&self, slot: &'a mut Option<WorkTargets>, extent: [u32; 2]) -> &'a WorkTargets {
        let fits = slot.as_ref().is_some_and(|work| work.size[0] >= extent[0] && work.size[1] >= extent[1]);
        if !fits {
            *slot = Some(self.make_work(extent));
        }
        slot.as_ref().expect("targets were just ensured")
    }

    /// The uniform buffer for pass `index`, written with that pass's values. Created only when a call has more passes
    /// than any before it.
    fn layer_params_buffer(&self, index: usize, layer: &StackLayer, origin: [u32; 2]) -> wgpu::Buffer {
        let mut buffers = self.params.borrow_mut();
        while buffers.len() <= index {
            buffers.push(self.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("stack_layer_params"),
                size: std::mem::size_of::<LayerParams>() as u64,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }));
        }
        self.queue.write_buffer(&buffers[index], 0, bytemuck::bytes_of(&layer_params(layer, origin)));
        buffers[index].clone()
    }

    fn make_work(&self, extent: [u32; 2]) -> WorkTargets {
        let size = wgpu::Extent3d { width: extent[0], height: extent[1], depth_or_array_layers: 1 };
        let accum_texture = |label| {
            self.device.create_texture(&wgpu::TextureDescriptor {
                label: Some(label),
                size,
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: TILE_FORMAT,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_SRC,
                view_formats: &[],
                texture_binding_view_dimension: None,
            })
        };
        let base_texture = |label| {
            self.device.create_texture(&wgpu::TextureDescriptor {
                label: Some(label),
                size,
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: BASE_FORMAT,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
                texture_binding_view_dimension: None,
            })
        };
        let accum = [accum_texture("stack_accum_a"), accum_texture("stack_accum_b")];
        let base = [base_texture("stack_base_a"), base_texture("stack_base_b")];
        WorkTargets {
            size: extent,
            accum_view: accum.each_ref().map(|texture| texture.create_view(&wgpu::TextureViewDescriptor::default())),
            base_view: base.each_ref().map(|texture| texture.create_view(&wgpu::TextureViewDescriptor::default())),
            accum,
        }
    }

    /// Runs one layer pass, reading ping-pong slot `from` and writing slot `to`. Only the `extent` corner is written.
    #[allow(clippy::too_many_arguments)]
    fn encode_layer(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        work: &WorkTargets,
        from: usize,
        to: usize,
        extent: [u32; 2],
        layer: &StackLayer,
        uniform: &wgpu::Buffer,
    ) {
        let mask_view = layer.mask.as_ref().map_or(&self.no_mask, |mask| mask.view);
        let bind_group = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("stack_layer"),
            layout: &self.layout,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: uniform.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(&work.accum_view[from]) },
                wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::TextureView(&work.base_view[from]) },
                wgpu::BindGroupEntry { binding: 3, resource: wgpu::BindingResource::TextureView(layer.pixels) },
                wgpu::BindGroupEntry { binding: 4, resource: wgpu::BindingResource::TextureView(mask_view) },
            ],
        });
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("stack_layer_pass"),
            color_attachments: &[
                Some(wgpu::RenderPassColorAttachment {
                    view: &work.accum_view[to],
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT), store: wgpu::StoreOp::Store },
                }),
                Some(wgpu::RenderPassColorAttachment {
                    view: &work.base_view[to],
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT), store: wgpu::StoreOp::Store },
                }),
            ],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        pass.set_scissor_rect(0, 0, extent[0], extent[1]);
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, &bind_group, &[]);
        pass.draw(0..3, 0..1);
    }
}

/// An RGBA8 canvas texture for stack layers and composite targets. Copy-in and copy-out, sampled as a layer.
pub fn stack_texture(device: &wgpu::Device, width: u32, height: u32, label: &str) -> wgpu::Texture {
    device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: TILE_FORMAT,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
        texture_binding_view_dimension: None,
    })
}

/// A stack texture filled from tightly packed RGBA8 CPU bytes (`width * 4` bytes per row). Queued, not waited for.
pub fn stack_texture_from_rgba(device: &wgpu::Device, queue: &wgpu::Queue, width: u32, height: u32, pixels: &[u8]) -> Result<wgpu::Texture, String> {
    let needed = width as usize * height as usize * 4;
    if pixels.len() != needed {
        return Err(format!("layer upload needs {needed} bytes, got {}", pixels.len()));
    }
    let texture = stack_texture(device, width, height, "stack_layer_upload");
    queue.write_texture(
        wgpu::TexelCopyTextureInfo { texture: &texture, mip_level: 0, origin: wgpu::Origin3d::ZERO, aspect: wgpu::TextureAspect::All },
        pixels,
        wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(width * 4), rows_per_image: Some(height) },
        wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
    );
    Ok(texture)
}

/// An R8 mask texture from one value per pixel, row-major, `width` bytes per row (the mask's red channel). Queued, not
/// waited for. Sampled as `StackMask::view`.
pub fn stack_mask_texture(device: &wgpu::Device, queue: &wgpu::Queue, width: u32, height: u32, values: &[u8]) -> Result<wgpu::Texture, String> {
    let needed = width as usize * height as usize;
    if values.len() != needed {
        return Err(format!("mask upload needs {needed} bytes, got {}", values.len()));
    }
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("stack_mask_upload"),
        size: wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: BASE_FORMAT,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    queue.write_texture(
        wgpu::TexelCopyTextureInfo { texture: &texture, mip_level: 0, origin: wgpu::Origin3d::ZERO, aspect: wgpu::TextureAspect::All },
        values,
        wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(width), rows_per_image: Some(height) },
        wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
    );
    Ok(texture)
}

/// Creates a canvas-sized RGBA8 layer texture filled from `store` on the GPU. Absent tiles read as transparent.
pub fn layer_texture_from_tiles(device: &wgpu::Device, store: &TileStore, width: u32, height: u32) -> Result<wgpu::Texture, TileStoreError> {
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("stack_layer_pixels"),
        size: wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: TILE_FORMAT,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    store.copy_to_texture(&texture, Rect { x: 0, y: 0, width, height })?;
    Ok(texture)
}

/// Clips `rect` to a `width` x `height` canvas. Returns `(origin, extent)`, or `None` when nothing is left.
fn clip_rect(rect: Rect, width: u32, height: u32) -> Option<([u32; 2], [u32; 2])> {
    let x0 = i64::from(rect.x).max(0);
    let y0 = i64::from(rect.y).max(0);
    let x1 = (i64::from(rect.x) + i64::from(rect.width)).min(i64::from(width));
    let y1 = (i64::from(rect.y) + i64::from(rect.height)).min(i64::from(height));
    if x1 <= x0 || y1 <= y0 {
        return None;
    }
    Some(([x0 as u32, y0 as u32], [(x1 - x0) as u32, (y1 - y0) as u32]))
}

/// Uniform values for one layer pass.
fn layer_params(layer: &StackLayer, origin: [u32; 2]) -> LayerParams {
    LayerParams {
        origin,
        opacity: layer.opacity,
        mode: layer.blend_mode as u32,
        visible: u32::from(layer.visible),
        clipped: u32::from(layer.clipped),
        has_mask: u32::from(layer.mask.is_some()),
        inverted: u32::from(layer.mask.is_some_and(|mask| mask.inverted)),
    }
}

/// Clears both accumulator slot 0 to the paper and the clip base slot 0 to 0. Every later pass overwrites its slot.
fn clear_work(encoder: &mut wgpu::CommandEncoder, work: &WorkTargets, paper: [u8; 4]) {
    let paper_color = wgpu::Color {
        r: f64::from(paper[0]) / 255.0,
        g: f64::from(paper[1]) / 255.0,
        b: f64::from(paper[2]) / 255.0,
        a: f64::from(paper[3]) / 255.0,
    };
    let _pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some("stack_clear"),
        color_attachments: &[
            Some(wgpu::RenderPassColorAttachment {
                view: &work.accum_view[0],
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations { load: wgpu::LoadOp::Clear(paper_color), store: wgpu::StoreOp::Store },
            }),
            Some(wgpu::RenderPassColorAttachment {
                view: &work.base_view[0],
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT), store: wgpu::StoreOp::Store },
            }),
        ],
        depth_stencil_attachment: None,
        timestamp_writes: None,
        occlusion_query_set: None,
        multiview_mask: None,
    });
}

fn layout_entry(binding: u32, ty: wgpu::BindingType) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry { binding, visibility: wgpu::ShaderStages::FRAGMENT, ty, count: None }
}

fn texture_type() -> wgpu::BindingType {
    wgpu::BindingType::Texture { sample_type: wgpu::TextureSampleType::Float { filterable: false }, view_dimension: wgpu::TextureViewDimension::D2, multisampled: false }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clip_rect_keeps_inside_part_and_rejects_empty() {
        let canvas = (10, 10);
        assert_eq!(clip_rect(Rect { x: 2, y: 3, width: 4, height: 5 }, canvas.0, canvas.1), Some(([2, 3], [4, 5])));
        assert_eq!(clip_rect(Rect { x: -3, y: -2, width: 5, height: 4 }, canvas.0, canvas.1), Some(([0, 0], [2, 2])));
        assert_eq!(clip_rect(Rect { x: 8, y: 8, width: 50, height: 50 }, canvas.0, canvas.1), Some(([8, 8], [2, 2])));
        assert_eq!(clip_rect(Rect { x: 0, y: 0, width: 0, height: 5 }, canvas.0, canvas.1), None);
        assert_eq!(clip_rect(Rect { x: 10, y: 0, width: 5, height: 5 }, canvas.0, canvas.1), None);
        assert_eq!(clip_rect(Rect { x: -9, y: 0, width: 5, height: 5 }, canvas.0, canvas.1), None);
        assert_eq!(clip_rect(Rect { x: i32::MAX, y: 0, width: u32::MAX, height: 5 }, canvas.0, canvas.1), None);
    }
}
