// Reusable WGSL port of rust/engine/core/src/brush/blend.rs (CPU is the reference).
//
// Pure functions only: no bindings, no entry points. Concatenate this file in front of a kernel
// that calls `bm_composite_pixel` (layer compositing) or `bm_blend_rgb` (brush blend).
//
// Conventions (same as the CPU reference):
// - Colour channels are f32 holding integers in [0, 255]; alpha is the same scale.
// - `mode` is the ColorBlendMode discriminant (see the MODE_* constants below).
// - Every blend result is rounded to an integer and clamped, as `blend_rgb` does, before it
//   enters the composite, so GPU and CPU round at the same points.
// - Division guards mirror the CPU branches exactly; WGSL has no "safe" division.

const BM_NORMAL: u32 = 0u;
const BM_MULTIPLY: u32 = 1u;
const BM_SCREEN: u32 = 2u;
const BM_OVERLAY: u32 = 3u;
const BM_DARKEN: u32 = 4u;
const BM_LIGHTEN: u32 = 5u;
const BM_COLOR_DODGE: u32 = 6u;
const BM_COLOR_BURN: u32 = 7u;
const BM_ADD: u32 = 8u;
const BM_LINEAR_BURN: u32 = 9u;
const BM_SUBTRACT: u32 = 10u;
const BM_HARD_LIGHT: u32 = 11u;
const BM_SOFT_LIGHT: u32 = 12u;
const BM_DIFFERENCE: u32 = 13u;
const BM_EXCLUSION: u32 = 14u;
const BM_DIVIDE: u32 = 15u;
const BM_VIVID_LIGHT: u32 = 16u;
const BM_LINEAR_LIGHT: u32 = 17u;
const BM_PIN_LIGHT: u32 = 18u;
const BM_HARD_MIX: u32 = 19u;
const BM_BEHIND: u32 = 20u;
const BM_ERASE: u32 = 21u;
const BM_PARALLEL: u32 = 22u;

// Round half away from zero (Rust `f32::round`) then clamp to [0, 255].
// Inputs are clamped first, so `floor(x + 0.5)` matches Rust for every value that survives the clamp.
fn bm_round_u8(x: f32) -> f32 {
    return clamp(floor(x + 0.5), 0.0, 255.0);
}

fn bm_round_u8_vec3(v: vec3<f32>) -> vec3<f32> {
    return vec3<f32>(bm_round_u8(v.x), bm_round_u8(v.y), bm_round_u8(v.z));
}

// Single-channel blend functions, one per CPU `blend_channel_*`.

fn bm_multiply(d: f32, s: f32) -> f32 {
    return (d * s) / 255.0;
}

fn bm_screen(d: f32, s: f32) -> f32 {
    return 255.0 - ((255.0 - d) * (255.0 - s)) / 255.0;
}

fn bm_overlay(d: f32, s: f32) -> f32 {
    if (d < 128.0) {
        return (2.0 * d * s) / 255.0;
    }
    return 255.0 - (2.0 * (255.0 - d) * (255.0 - s)) / 255.0;
}

fn bm_hard_light(d: f32, s: f32) -> f32 {
    if (s < 128.0) {
        return (2.0 * d * s) / 255.0;
    }
    return 255.0 - (2.0 * (255.0 - d) * (255.0 - s)) / 255.0;
}

fn bm_soft_light(d0: f32, s0: f32) -> f32 {
    let d = d0 / 255.0;
    let s = s0 / 255.0;
    var res: f32;
    if (s <= 0.5) {
        res = d - (1.0 - 2.0 * s) * d * (1.0 - d);
    } else {
        var factor_d: f32;
        if (d <= 0.25) {
            factor_d = ((16.0 * d - 12.0) * d + 4.0) * d;
        } else {
            factor_d = sqrt(d);
        }
        res = d + (2.0 * s - 1.0) * (factor_d - d);
    }
    return res * 255.0;
}

fn bm_darken(d: f32, s: f32) -> f32 {
    return min(d, s);
}

fn bm_lighten(d: f32, s: f32) -> f32 {
    return max(d, s);
}

fn bm_color_dodge(d: f32, s: f32) -> f32 {
    if (s >= 255.0) {
        return 255.0;
    }
    return min((d * 255.0) / (255.0 - s), 255.0);
}

fn bm_color_burn(d: f32, s: f32) -> f32 {
    if (s <= 0.0) {
        return 0.0;
    }
    return max(255.0 - ((255.0 - d) * 255.0) / s, 0.0);
}

fn bm_add(d: f32, s: f32) -> f32 {
    return min(d + s, 255.0);
}

fn bm_linear_burn(d: f32, s: f32) -> f32 {
    return max(d + s - 255.0, 0.0);
}

fn bm_subtract(d: f32, s: f32) -> f32 {
    return max(d - s, 0.0);
}

fn bm_divide(d: f32, s: f32) -> f32 {
    if (s <= 0.0) {
        return 255.0;
    }
    return min((d * 255.0) / s, 255.0);
}

fn bm_vivid_light(d: f32, s: f32) -> f32 {
    if (s < 128.0) {
        return bm_color_burn(d, 2.0 * s);
    }
    return bm_color_dodge(d, 2.0 * (s - 128.0));
}

fn bm_linear_light(d: f32, s: f32) -> f32 {
    return clamp(d + 2.0 * s - 255.0, 0.0, 255.0);
}

fn bm_pin_light(d: f32, s: f32) -> f32 {
    if (s < 128.0) {
        return min(d, 2.0 * s);
    }
    return max(d, 2.0 * (s - 128.0));
}

fn bm_hard_mix(d: f32, s: f32) -> f32 {
    if (d + s >= 255.0) {
        return 255.0;
    }
    return 0.0;
}

fn bm_difference(d: f32, s: f32) -> f32 {
    return abs(d - s);
}

fn bm_exclusion(d: f32, s: f32) -> f32 {
    return d + s - (2.0 * d * s) / 255.0;
}

fn bm_parallel(d: f32, s: f32) -> f32 {
    let sum = d + s;
    if (sum <= 0.0) {
        return 0.0;
    }
    return clamp((2.0 * d * s) / sum, 0.0, 255.0);
}

// Dispatch one channel by mode. Normal, Behind and Erase use the source colour, as the CPU does.
fn bm_channel(d: f32, s: f32, mode: u32) -> f32 {
    switch mode {
        case 1u: { return bm_multiply(d, s); }
        case 2u: { return bm_screen(d, s); }
        case 3u: { return bm_overlay(d, s); }
        case 4u: { return bm_darken(d, s); }
        case 5u: { return bm_lighten(d, s); }
        case 6u: { return bm_color_dodge(d, s); }
        case 7u: { return bm_color_burn(d, s); }
        case 8u: { return bm_add(d, s); }
        case 9u: { return bm_linear_burn(d, s); }
        case 10u: { return bm_subtract(d, s); }
        case 11u: { return bm_hard_light(d, s); }
        case 12u: { return bm_soft_light(d, s); }
        case 13u: { return bm_difference(d, s); }
        case 14u: { return bm_exclusion(d, s); }
        case 15u: { return bm_divide(d, s); }
        case 16u: { return bm_vivid_light(d, s); }
        case 17u: { return bm_linear_light(d, s); }
        case 18u: { return bm_pin_light(d, s); }
        case 19u: { return bm_hard_mix(d, s); }
        case 22u: { return bm_parallel(d, s); }
        default: { return s; }
    }
}

// CPU `blend_rgb`: per-channel blend, rounded and clamped to integers. Inputs are [0, 255] floats.
fn bm_blend_rgb(dst: vec3<f32>, src: vec3<f32>, mode: u32) -> vec3<f32> {
    let raw = vec3<f32>(
        bm_channel(dst.x, src.x, mode),
        bm_channel(dst.y, src.y, mode),
        bm_channel(dst.z, src.z, mode),
    );
    return bm_round_u8_vec3(raw);
}

// CPU `composite_pixel`. `dst` and `src` are RGBA in [0, 255]; `opacity` is in [0, 1].
// Returns RGBA in [0, 255], already rounded like the CPU u8 output.
fn bm_composite_pixel(dst: vec4<f32>, src: vec4<f32>, opacity: f32, mode: u32) -> vec4<f32> {
    let src_a = (src.w / 255.0) * clamp(opacity, 0.0, 1.0);
    if (src_a <= 0.0001) {
        return dst;
    }
    let dst_a = dst.w / 255.0;

    if (mode == BM_ERASE) {
        let factor = max(1.0 - src_a, 0.0);
        let out_a_erase = dst_a * factor;
        return vec4<f32>(
            round(dst.x * factor),
            round(dst.y * factor),
            round(dst.z * factor),
            bm_round_u8(out_a_erase * 255.0),
        );
    }

    if (mode == BM_BEHIND) {
        let out_a_behind = dst_a + src_a * (1.0 - dst_a);
        if (out_a_behind <= 0.0001) {
            return vec4<f32>(0.0, 0.0, 0.0, 0.0);
        }
        let inv_dst_a = 1.0 - dst_a;
        let rgb_behind = (dst.xyz * dst_a + src.xyz * src_a * inv_dst_a) / out_a_behind;
        return vec4<f32>(bm_round_u8_vec3(rgb_behind), bm_round_u8(out_a_behind * 255.0));
    }

    let out_a = src_a + dst_a * (1.0 - src_a);
    if (out_a <= 0.0001) {
        return vec4<f32>(0.0, 0.0, 0.0, 0.0);
    }
    if (dst_a <= 0.0001) {
        return vec4<f32>(src.xyz, bm_round_u8(out_a * 255.0));
    }

    // B(dst, src), already rounded to integers as the CPU does.
    let blended = bm_blend_rgb(dst.xyz, src.xyz, mode);
    // C_out = (src_a(1 - dst_a) src + dst_a(1 - src_a) dst + src_a dst_a B) / out_a
    let factor_src = src_a * (1.0 - dst_a);
    let factor_dst = dst_a * (1.0 - src_a);
    let factor_both = src_a * dst_a;
    let rgb_out = (factor_src * src.xyz + factor_dst * dst.xyz + factor_both * blended) / out_a;
    return vec4<f32>(bm_round_u8_vec3(rgb_out), bm_round_u8(out_a * 255.0));
}
