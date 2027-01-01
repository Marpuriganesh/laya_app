// Composite pass over the dirty rectangle (scissored). Two outputs:
//  layer:   wash_pixel(original, color, coverage), the layer after this stroke (composite_pixel, with the stroke's mode).
//           blend_modes.wgsl is concatenated in front of this file.
//  display: that layer over opaque paper, using the integer path of composite_pixel_stack.
//  fs_display: the display output alone, so a transient layer can be shown without changing the layer.
//  fs_layer_display: buildup, the layer is already final, so only the display is written.

struct Composite {
    color: vec4<f32>,
    paper: vec4<f32>,
    // x = 1 when the stroke erases (wash erase, destination-out), else 0. y = ColorBlendMode discriminant, used when not erasing.
    // z = 1 when the active layer has Alpha Lock.
    flags: vec4<u32>,
};

// Binding 1 is the wash's pre-stroke layer, or the layer itself for `fs_layer_display` (buildup, which has no coverage).
@group(0) @binding(0) var<uniform> composite: Composite;
@group(0) @binding(1) var original: texture_2d<f32>;
@group(0) @binding(2) var coverage: texture_2d<f32>;

struct FsOut {
    @location(0) layer: vec4<f32>,
    @location(1) display: vec4<f32>,
};

// Covering triangle, clipped to the scissor rectangle.
@vertex
fn vs_full(@builtin(vertex_index) vertex: u32) -> @builtin(position) vec4<f32> {
    let x = f32(i32(vertex & 1u) * 4 - 1);
    let y = f32(i32(vertex >> 1u) * 4 - 1);
    return vec4<f32>(x, y, 0.0, 1.0);
}

// composite_pixel, erase (destination-out): the pixel keeps (1 - src_a) of its colour and alpha, rounded to bytes.
fn erase_over(dst: vec4<f32>, color: vec4<f32>, coverage: f32) -> vec4<f32> {
    let src_a = color.a * clamp(coverage, 0.0, 1.0);
    if src_a <= 0.0001 {
        return dst;
    }
    let factor = max(1.0 - src_a, 0.0);
    let rgb = floor(dst.rgb * 255.0 * factor + 0.5) / 255.0;
    let out_a = floor(dst.a * factor * 255.0 + 0.5) / 255.0;
    return vec4<f32>(rgb, out_a);
}

// composite_pixel with the stroke's colour blend mode, source colour `color` at opacity `coverage`. Values are 0..1.
// The inputs are rounded back to whole bytes first, so the blend's own rounding sees the same values as the CPU.
fn mode_over(dst: vec4<f32>, color: vec4<f32>, coverage: f32) -> vec4<f32> {
    let dst_bytes = round(dst * 255.0);
    let src_bytes = round(color * 255.0);
    return bm_composite_pixel(dst_bytes, src_bytes, coverage, composite.flags.y) / 255.0;
}

// composite_pixel, Normal mode, source colour `color` at opacity `coverage`. Values are 0..1 (u8 / 255).
fn wash_over(dst: vec4<f32>, color: vec4<f32>, coverage: f32) -> vec4<f32> {
    if composite.flags.x != 0u {
        return erase_over(dst, color, coverage);
    }
    if composite.flags.y != 0u {
        return mode_over(dst, color, coverage);
    }
    let src_a = color.a * clamp(coverage, 0.0, 1.0);
    if src_a <= 0.0001 {
        return dst;
    }
    let dst_a = dst.a;
    let out_a = src_a + dst_a * (1.0 - src_a);
    if out_a <= 0.0001 {
        return vec4<f32>(0.0);
    }
    if dst_a <= 0.0001 {
        return vec4<f32>(color.rgb, out_a);
    }
    // Normal blend: B(dst, src) = src, so the blend term uses the source colour.
    let factor_src = src_a * (1.0 - dst_a);
    let factor_dst = dst_a * (1.0 - src_a);
    let factor_both = src_a * dst_a;
    let rgb = (factor_src * color.rgb + factor_dst * dst.rgb + factor_both * color.rgb) / out_a;
    return vec4<f32>(rgb, out_a);
}

// Integer over-paper path of composite_pixel_stack: (src * a + paper * (255 - a) + 127) / 255.
// The layer is rounded to u8 first, as the CPU stores it.
fn paper_over(layer: vec4<f32>, paper: vec4<f32>) -> vec4<f32> {
    let a = u32(round(layer.a * 255.0));
    let src = vec3<u32>(round(layer.rgb * 255.0));
    let back = vec3<u32>(round(paper.rgb * 255.0));
    let out_rgb = (src * vec3<u32>(a) + back * vec3<u32>(255u - a) + vec3<u32>(127u)) / vec3<u32>(255u);
    return vec4<f32>(vec3<f32>(out_rgb) / 255.0, 1.0);
}

// Wash, Alpha Lock (core `wash_pixel`): the painted RGB with the pre-stroke alpha. A transparent pre-stroke pixel stays.
fn alpha_locked_over(before: vec4<f32>, painted: vec4<f32>) -> vec4<f32> {
    if before.a == 0.0 {
        return before;
    }
    return vec4<f32>(painted.rgb, before.a);
}

// The layer pixel at `position`, rounded to u8 as the CPU stores it. Shared by both entry points so they agree exactly.
fn layer_at(position: vec4<f32>) -> vec4<f32> {
    let pixel = vec2<i32>(floor(position.xy));
    let before = textureLoad(original, pixel, 0);
    let amount = textureLoad(coverage, pixel, 0).r;
    var painted = wash_over(before, composite.color, amount);
    if composite.flags.z != 0u {
        painted = alpha_locked_over(before, painted);
    }
    return round(painted * 255.0) / 255.0;
}

@fragment
fn fs_composite(@builtin(position) position: vec4<f32>) -> FsOut {
    let layer_u8 = layer_at(position);
    var out: FsOut;
    out.layer = layer_u8;
    out.display = paper_over(layer_u8, composite.paper);
    return out;
}

// Display only, for the transient release tail: the same display as fs_composite, and the layer target is not written.
@fragment
fn fs_display(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    return paper_over(layer_at(position), composite.paper);
}

// Buildup display: binding 1 is the finished layer (or the tail's copy of it), already final, so it is only put over paper.
@fragment
fn fs_layer_display(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    let pixel = vec2<i32>(floor(position.xy));
    return paper_over(textureLoad(original, pixel, 0), composite.paper);
}

// Wash release tail, layer output: the layer as it would be with the tail's coverage, written to `tail_layer` so the app can
// composite the tail over other layers. Same value as the tail's display pixel before paper.
@fragment
fn fs_tail_layer(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    return layer_at(position);
}
