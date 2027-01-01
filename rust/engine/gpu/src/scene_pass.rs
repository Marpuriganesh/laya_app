//! GPU passes for the one-surface scene. The background pass draws the backdrop, paper shadow, paper and border. The
//! cursor is two passes: the mask pass rasterises capsules into an RG8 coverage texture (dark in R, light in G) with a
//! max blend, and the composite pass colours that mask over the frame. The canvas is drawn by `present.rs` between them.
//! Nothing here waits on the GPU.

use crate::cursor::{CursorVertex, CURSOR_VERTEX_STRIDE};
use crate::scene::SceneUniform;

/// Coverage texture format for the cursor mask: dark coverage in red, light coverage in green.
pub const MASK_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rg8Unorm;

/// Uniform block shared by every scene shader. Must match `SceneUniform` field for field.
const SCENE_STRUCT: &str = r#"
struct Scene {
    artboard: vec4<f32>,
    surface_radii: vec4<f32>,
    shadow: vec4<f32>,
    backdrop: vec4<f32>,
    border: vec4<f32>,
    dark_stroke: vec4<f32>,
    light_stroke: vec4<f32>,
};
@group(0) @binding(0) var<uniform> scene: Scene;
"#;

// One oversized triangle covers the target. Fragment coords are pixel centres with y down, as in present.rs.
const FULLSCREEN_VERTEX: &str = r#"
@vertex
fn vs_main(@builtin(vertex_index) index: u32) -> @builtin(position) vec4<f32> {
    let x = f32((index << 1u) & 2u);
    let y = f32(index & 2u);
    return vec4<f32>(x * 2.0 - 1.0, 1.0 - y * 2.0, 0.0, 1.0);
}
"#;

// Backdrop, then the paper shadow (darkens the backdrop), the paper, and the border stroke on the paper's edge. The
// window's rounded corners go in alpha, so the corners are transparent as the CoreGraphics window is.
// Distances are in px. The shadow is the paper rect blurred by a gaussian: its coverage is a product of two blurred
// spans, each the difference of two gaussian CDFs, approximated by logistic curves (1.702 t), which is within about 1%.
const BACKGROUND_FRAGMENT: &str = r#"
// Signed distance to a rounded rectangle: negative inside, zero on the edge.
fn rounded_distance(p: vec2<f32>, centre: vec2<f32>, half_size: vec2<f32>, radius: f32) -> f32 {
    let q = abs(p - centre) - (half_size - vec2<f32>(radius));
    return length(max(q, vec2<f32>(0.0))) + min(max(q.x, q.y), 0.0) - radius;
}

// Gaussian CDF as a logistic curve.
fn cdf(t: f32) -> f32 {
    return 1.0 / (1.0 + exp(-1.702 * t));
}

// Coverage of the span [lo, hi] after a gaussian blur with `sigma`, at position x.
fn blurred_span(x: f32, lo: f32, hi: f32, sigma: f32) -> f32 {
    return cdf((x - lo) / sigma) - cdf((x - hi) / sigma);
}

@fragment
fn fs_main(@builtin(position) frag: vec4<f32>) -> @location(0) vec4<f32> {
    let p = frag.xy;
    let surface = scene.surface_radii.xy;
    let window_cov = clamp(0.5 - rounded_distance(p, surface * 0.5, surface * 0.5, scene.surface_radii.z), 0.0, 1.0);
    let lo = scene.artboard.xy;
    let hi = scene.artboard.zw;
    // A zero-size artboard draws no paper, shadow or border.
    let has_area = select(0.0, 1.0, hi.x > lo.x && hi.y > lo.y);
    let sigma = scene.shadow.y;
    let drop = scene.shadow.x;
    let shadow_cov = blurred_span(p.x, lo.x, hi.x, sigma) * blurred_span(p.y, lo.y + drop, hi.y + drop, sigma);
    var colour = scene.backdrop.rgb * (1.0 - scene.shadow.z * shadow_cov * has_area);
    let centre = (lo + hi) * 0.5;
    let half_size = (hi - lo) * 0.5;
    let paper_d = rounded_distance(p, centre, half_size, scene.surface_radii.w);
    let paper_cov = clamp(0.5 - paper_d, 0.0, 1.0) * has_area;
    colour = mix(colour, vec3<f32>(1.0), paper_cov);
    // The stroke is centred on the edge: its coverage is 1 at |distance| <= half width, falling off over one px.
    let border_cov = clamp(scene.shadow.w * 0.5 + 0.5 - abs(paper_d), 0.0, 1.0) * scene.border.a * has_area;
    colour = mix(colour, scene.border.rgb, border_cov);
    return vec4<f32>(colour, window_cov);
}
"#;

// Capsule coverage into the mask. The vertex shader turns the quad's corner into a device px position. The fragment
// writes the same coverage to both channels; the pipeline's write mask keeps only one (red for dark, green for light).
const MASK_SHADER_TAIL: &str = r#"
struct CapsuleIn {
    @location(0) corner: vec2<f32>,
    @location(1) bbox: vec4<f32>,
    @location(2) a: vec2<f32>,
    @location(3) b: vec2<f32>,
    @location(4) half_width: f32,
};

struct CapsuleOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) a: vec2<f32>,
    @location(1) b: vec2<f32>,
    @location(2) half_width: f32,
};

@vertex
fn vs_capsule(vertex_in: CapsuleIn) -> CapsuleOut {
    let px = mix(vertex_in.bbox.xy, vertex_in.bbox.zw, vertex_in.corner);
    let surface = scene.surface_radii.xy;
    var vertex_out: CapsuleOut;
    vertex_out.pos = vec4<f32>(px.x / surface.x * 2.0 - 1.0, 1.0 - px.y / surface.y * 2.0, 0.0, 1.0);
    vertex_out.a = vertex_in.a;
    vertex_out.b = vertex_in.b;
    vertex_out.half_width = vertex_in.half_width;
    return vertex_out;
}

// Coverage of a capsule at p: 1 inside, falling off over one px at the edge.
fn capsule_coverage(p: vec2<f32>, a: vec2<f32>, b: vec2<f32>, half_width: f32) -> f32 {
    let pa = p - a;
    let ba = b - a;
    let along = clamp(dot(pa, ba) / max(dot(ba, ba), 1e-6), 0.0, 1.0);
    let distance_to_segment = length(pa - ba * along);
    return clamp(half_width + 0.5 - distance_to_segment, 0.0, 1.0);
}

@fragment
fn fs_capsule(fragment_in: CapsuleOut) -> @location(0) vec4<f32> {
    let coverage = capsule_coverage(fragment_in.pos.xy, fragment_in.a, fragment_in.b, fragment_in.half_width);
    return vec4<f32>(coverage, coverage, 0.0, 0.0);
}
"#;

// Over-composites the dark then light stroke onto the frame. Both strokes go into one premultiplied colour and alpha,
// so the blend pipeline applies them once: A = light + dark * (1 - light), P = light*light_a + dark*dark_a*(1 - light_a).
const COMPOSITE_TAIL: &str = r#"
@group(0) @binding(1) var mask: texture_2d<f32>;

@fragment
fn fs_composite(@builtin(position) frag: vec4<f32>) -> @location(0) vec4<f32> {
    let coverage = textureLoad(mask, vec2<i32>(frag.xy), 0);
    let dark_a = scene.dark_stroke.a * coverage.r;
    let light_a = scene.light_stroke.a * coverage.g;
    let alpha = light_a + dark_a * (1.0 - light_a);
    if (alpha <= 0.0) {
        return vec4<f32>(0.0);
    }
    let premultiplied = scene.light_stroke.rgb * light_a + scene.dark_stroke.rgb * dark_a * (1.0 - light_a);
    return vec4<f32>(premultiplied / alpha, alpha);
}
"#;

const CURSOR_ATTRIBUTES: [wgpu::VertexAttribute; 5] = [
    wgpu::VertexAttribute { format: wgpu::VertexFormat::Float32x2, offset: 0, shader_location: 0 },
    wgpu::VertexAttribute { format: wgpu::VertexFormat::Float32x4, offset: 8, shader_location: 1 },
    wgpu::VertexAttribute { format: wgpu::VertexFormat::Float32x2, offset: 24, shader_location: 2 },
    wgpu::VertexAttribute { format: wgpu::VertexFormat::Float32x2, offset: 32, shader_location: 3 },
    wgpu::VertexAttribute { format: wgpu::VertexFormat::Float32, offset: 40, shader_location: 4 },
];

const UNION_BLEND: wgpu::BlendComponent = wgpu::BlendComponent {
    src_factor: wgpu::BlendFactor::One,
    dst_factor: wgpu::BlendFactor::One,
    operation: wgpu::BlendOperation::Max,
};

/// The cursor coverage texture, sized like the drawable, and the bind group that reads it in the composite pass.
struct CursorMask {
    width: u32,
    height: u32,
    view: wgpu::TextureView,
    composite_bind: wgpu::BindGroup,
}

/// Pipelines, the scene uniform and the cursor buffers. One per presenter, built once.
pub struct ScenePasses {
    composite_layout: wgpu::BindGroupLayout,
    background: wgpu::RenderPipeline,
    composite: wgpu::RenderPipeline,
    mask_dark: wgpu::RenderPipeline,
    mask_light: wgpu::RenderPipeline,
    uniform: wgpu::Buffer,
    scene_bind: wgpu::BindGroup,
    /// Cursor vertex buffer and its capacity in vertices. Grows, never shrinks.
    capsules: Option<(wgpu::Buffer, u32)>,
    mask: Option<CursorMask>,
}

fn scene_layout(device: &wgpu::Device) -> wgpu::BindGroupLayout {
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("scene_layout"),
        entries: &[wgpu::BindGroupLayoutEntry {
            binding: 0,
            visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
            ty: wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Uniform, has_dynamic_offset: false, min_binding_size: None },
            count: None,
        }],
    })
}

fn composite_layout(device: &wgpu::Device) -> wgpu::BindGroupLayout {
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("scene_composite_layout"),
        entries: &[
            wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Uniform, has_dynamic_offset: false, min_binding_size: None },
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: 1,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Float { filterable: false },
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled: false,
                },
                count: None,
            },
        ],
    })
}

/// Pipeline for one of the scene's shader modules. Vertex and fragment entry points are named, so the capsule shader and
/// the full-screen shaders share this builder.
pub fn scene_pipeline(
    device: &wgpu::Device,
    label: &str,
    layout: &wgpu::BindGroupLayout,
    source: &str,
    entries: (&str, &str),
    buffers: &[Option<wgpu::VertexBufferLayout<'_>>],
    target: wgpu::ColorTargetState,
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
        vertex: wgpu::VertexState { module: &module, entry_point: Some(entries.0), compilation_options: Default::default(), buffers },
        primitive: wgpu::PrimitiveState::default(),
        depth_stencil: None,
        multisample: wgpu::MultisampleState::default(),
        fragment: Some(wgpu::FragmentState {
            module: &module,
            entry_point: Some(entries.1),
            compilation_options: Default::default(),
            targets: &[Some(target)],
        }),
        multiview_mask: None,
        cache: None,
    })
}

fn target(format: wgpu::TextureFormat, blend: Option<wgpu::BlendState>, write_mask: wgpu::ColorWrites) -> wgpu::ColorTargetState {
    wgpu::ColorTargetState { format, blend, write_mask }
}

fn mask_target(write_mask: wgpu::ColorWrites) -> wgpu::ColorTargetState {
    target(MASK_FORMAT, Some(wgpu::BlendState { color: UNION_BLEND, alpha: UNION_BLEND }), write_mask)
}

fn cursor_buffer_layout() -> wgpu::VertexBufferLayout<'static> {
    wgpu::VertexBufferLayout {
        array_stride: CURSOR_VERTEX_STRIDE,
        step_mode: wgpu::VertexStepMode::Vertex,
        attributes: &CURSOR_ATTRIBUTES,
    }
}

impl ScenePasses {
    /// Builds the scene pipelines for a surface of `format`. Their fragment output is non-sRGB, as the canvas is.
    pub fn new(device: &wgpu::Device, format: wgpu::TextureFormat) -> Self {
        let scene_layout = scene_layout(device);
        let composite_layout = composite_layout(device);
        let uniform = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("scene_uniform"),
            size: std::mem::size_of::<SceneUniform>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let scene_bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("scene_bind"),
            layout: &scene_layout,
            entries: &[wgpu::BindGroupEntry { binding: 0, resource: uniform.as_entire_binding() }],
        });
        let background_source = format!("{SCENE_STRUCT}{FULLSCREEN_VERTEX}{BACKGROUND_FRAGMENT}");
        let background = scene_pipeline(
            device,
            "scene_background",
            &scene_layout,
            &background_source,
            ("vs_main", "fs_main"),
            &[],
            target(format, None, wgpu::ColorWrites::ALL),
        );
        let mask_source = format!("{SCENE_STRUCT}{MASK_SHADER_TAIL}");
        let capsule_buffers = [Some(cursor_buffer_layout())];
        let mask_dark = scene_pipeline(device, "cursor_mask_dark", &scene_layout, &mask_source, ("vs_capsule", "fs_capsule"), &capsule_buffers, mask_target(wgpu::ColorWrites::RED));
        let mask_light = scene_pipeline(device, "cursor_mask_light", &scene_layout, &mask_source, ("vs_capsule", "fs_capsule"), &capsule_buffers, mask_target(wgpu::ColorWrites::GREEN));
        let composite_source = format!("{SCENE_STRUCT}{FULLSCREEN_VERTEX}{COMPOSITE_TAIL}");
        let composite = scene_pipeline(
            device,
            "cursor_composite",
            &composite_layout,
            &composite_source,
            ("vs_main", "fs_composite"),
            &[],
            target(format, Some(wgpu::BlendState::ALPHA_BLENDING), wgpu::ColorWrites::ALL),
        );
        Self { composite_layout, background, composite, mask_dark, mask_light, uniform, scene_bind, capsules: None, mask: None }
    }

    /// Writes the scene uniform for this frame.
    pub fn write_uniform(&self, queue: &wgpu::Queue, uniform: &SceneUniform) {
        queue.write_buffer(&self.uniform, 0, bytemuck::bytes_of(uniform));
    }

    /// Makes sure the cursor mask matches a `width` x `height` drawable. Same size is a no-op.
    pub fn ensure_mask(&mut self, device: &wgpu::Device, width: u32, height: u32) {
        let (width, height) = (width.max(1), height.max(1));
        if self.mask.as_ref().is_some_and(|mask| mask.width == width && mask.height == height) {
            return;
        }
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("cursor_mask"),
            size: wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: MASK_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let composite_bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("cursor_composite_bind"),
            layout: &self.composite_layout,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: self.uniform.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(&view) },
            ],
        });
        self.mask = Some(CursorMask { width, height, view, composite_bind });
    }

    /// Uploads the cursor's vertices, dark capsules first. Grows the buffer (doubling) when needed.
    pub fn upload_vertices(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, vertices: &[CursorVertex]) {
        let needed = vertices.len() as u32;
        let capacity = self.capsules.as_ref().map_or(0, |(_, capacity)| *capacity);
        if needed > capacity {
            let new_capacity = needed.next_power_of_two().max(6 * 64);
            let buffer = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("cursor_vertices"),
                size: u64::from(new_capacity) * CURSOR_VERTEX_STRIDE,
                usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            self.capsules = Some((buffer, new_capacity));
        }
        if let Some((buffer, _)) = &self.capsules {
            queue.write_buffer(buffer, 0, bytemuck::cast_slice(vertices));
        }
    }

    /// Records the mask pass: clears the coverage, then draws the first `dark_vertices` vertices into red and the rest,
    /// up to `total_vertices`, into green. Needs `ensure_mask` and `upload_vertices` first, and does nothing if either is
    /// missing.
    pub fn record_mask(&self, encoder: &mut wgpu::CommandEncoder, dark_vertices: u32, total_vertices: u32) {
        let (Some(mask), Some((buffer, _))) = (&self.mask, &self.capsules) else {
            return;
        };
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("cursor_mask_pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &mask.view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT), store: wgpu::StoreOp::Store },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        pass.set_vertex_buffer(0, buffer.slice(..));
        pass.set_bind_group(0, &self.scene_bind, &[]);
        if dark_vertices > 0 {
            pass.set_pipeline(&self.mask_dark);
            pass.draw(0..dark_vertices, 0..1);
        }
        if total_vertices > dark_vertices {
            pass.set_pipeline(&self.mask_light);
            pass.draw(dark_vertices..total_vertices, 0..1);
        }
    }

    /// Draws the background into an open frame pass.
    pub fn draw_background(&self, pass: &mut wgpu::RenderPass<'_>) {
        pass.set_pipeline(&self.background);
        pass.set_bind_group(0, &self.scene_bind, &[]);
        pass.draw(0..3, 0..1);
    }

    /// Composites the cursor over the frame. Does nothing when no cursor mask exists.
    pub fn draw_cursor(&self, pass: &mut wgpu::RenderPass<'_>) {
        let Some(mask) = &self.mask else {
            return;
        };
        pass.set_pipeline(&self.composite);
        pass.set_bind_group(0, &mask.composite_bind, &[]);
        pass.draw(0..3, 0..1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shader_struct_matches_the_uniform_the_rust_side_writes() {
        // Seven vec4 fields, the same order as `SceneUniform`.
        assert_eq!(SCENE_STRUCT.matches("vec4<f32>").count(), 7);
        assert_eq!(std::mem::size_of::<SceneUniform>(), 7 * 16);
    }

    #[test]
    fn union_blend_is_a_max_not_a_sum() {
        assert_eq!(UNION_BLEND.operation, wgpu::BlendOperation::Max);
        assert_eq!(UNION_BLEND.src_factor, wgpu::BlendFactor::One);
    }
}
