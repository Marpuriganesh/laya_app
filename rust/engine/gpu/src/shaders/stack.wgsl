// One layer pass of the GPU stack compositor (`stack_compositor.rs`). Concatenated after `blend_modes.wgsl`.
//
// Mirrors CPU `composite_pixel_stack` in core `composite/stack.rs`, for one layer at a time:
// - Reads the accumulator (colour) and the clip base alpha from the previous pass, writes both.
// - Hidden or near-zero-opacity layers leave the colour alone. They reset the clip base only when not clipped.
// - Mask and clip products use the CPU's integer rounding `(a * b + 127) / 255`.
// - Normal layers at opacity >= 0.999 over an opaque pixel take the CPU integer fast path.

struct LayerParams {
    origin: vec2<u32>,
    opacity: f32,
    mode: u32,
    visible: u32,
    clipped: u32,
    has_mask: u32,
    inverted: u32,
}

@group(0) @binding(0) var<uniform> params: LayerParams;
@group(0) @binding(1) var accum_tex: texture_2d<f32>;
@group(0) @binding(2) var base_tex: texture_2d<f32>;
@group(0) @binding(3) var layer_tex: texture_2d<f32>;
@group(0) @binding(4) var mask_tex: texture_2d<f32>;

// Fragment outputs. Unorm targets take 0..1, so the integer-valued results of `layer_step` are divided by 255.
struct StackOut {
    @location(0) color: vec4<f32>,
    @location(1) base: vec4<f32>,
}

// Integer-valued (0..255) colour and clip base for one pixel.
struct StackStep {
    color: vec4<f32>,
    base: f32,
}

// Unorm texel (k / 255) back to the integer k. Exact for every texel value.
fn stk_u8(v: f32) -> f32 {
    return floor(v * 255.0 + 0.5);
}

fn stk_u8_vec4(v: vec4<f32>) -> vec4<f32> {
    return floor(v * 255.0 + vec4<f32>(0.5));
}

// CPU `(a * b + 127) / 255` with integer division. Inputs are integers in [0, 255].
fn stk_mul_u8(a: f32, b: f32) -> f32 {
    return floor((a * b + 127.0) / 255.0);
}

// Full-screen triangle over the rect-sized render targets.
@vertex
fn vs_main(@builtin(vertex_index) index: u32) -> @builtin(position) vec4<f32> {
    let corner = vec2<f32>(f32((index << 1u) & 2u), f32(index & 2u));
    return vec4<f32>(corner * 2.0 - 1.0, 0.0, 1.0);
}

@fragment
fn fs_main(@builtin(position) frag: vec4<f32>) -> StackOut {
    let step = layer_step(frag);
    var out: StackOut;
    out.color = step.color / 255.0;
    out.base = vec4<f32>(step.base / 255.0, 0.0, 0.0, 1.0);
    return out;
}

// One layer's effect on one pixel, in 0..255 units.
fn layer_step(frag: vec4<f32>) -> StackStep {
    let local = vec2<i32>(floor(frag.xy));
    let canvas = local + vec2<i32>(params.origin);
    let dst = stk_u8_vec4(textureLoad(accum_tex, local, 0));
    let base_in = stk_u8(textureLoad(base_tex, local, 0).x);

    var out: StackStep;
    out.color = dst;
    out.base = base_in;

    if (params.visible == 0u || params.opacity <= 0.0001) {
        // CPU: an inactive layer resets the clip base only when it is a base (not clipped) layer.
        if (params.clipped == 0u) {
            out.base = 0.0;
        }
        return out;
    }

    let px = stk_u8_vec4(textureLoad(layer_tex, canvas, 0));
    var src_a = px.w;
    if (params.has_mask == 1u) {
        var mask_val = stk_u8(textureLoad(mask_tex, canvas, 0).x);
        if (params.inverted == 1u) {
            mask_val = 255.0 - mask_val;
        }
        src_a = stk_mul_u8(src_a, mask_val);
    }

    if (params.clipped == 0u) {
        // Base layer: its effective alpha becomes the clip base for the clipped layers above it.
        out.base = src_a;
    } else {
        // Clipped layer: silhouette of the base. No base alpha means nothing to clip to.
        if (base_in == 0.0) {
            return out;
        }
        src_a = stk_mul_u8(src_a, base_in);
    }

    if (src_a == 0.0) {
        return out;
    }

    if (params.mode == 0u && params.opacity >= 0.999 && dst.w == 255.0) {
        // CPU fast path: integer Normal over opaque paper.
        if (src_a == 255.0) {
            out.color = vec4<f32>(px.xyz, 255.0);
        } else {
            let inv_a = 255.0 - src_a;
            out.color = vec4<f32>(floor((px.xyz * src_a + dst.xyz * inv_a + vec3<f32>(127.0)) / 255.0), 255.0);
        }
        return out;
    }

    out.color = bm_composite_pixel(dst, vec4<f32>(px.xyz, src_a), params.opacity, params.mode);
    return out;
}
