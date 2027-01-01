// Dab pass: one instanced quad per dab. Each fragment computes the core's auto circle mask
// (KritaCircleMask::transparency_at, supersampled) or an image tip sample (render_predefined_tip, bilinear from the
// stroke's tip texture), applies the paper texture (every TextureBlendMode, soft or not), and writes the
// wash coverage step. Blending into the coverage target does the accumulation:
//   out = src * 1 + dst * (1 - src.a) with src = (step * cap, 0, 0, step)
//   => coverage' = step * cap + (1 - step) * coverage, which is accumulate_coverage in wash.rs.

struct Frame {
    canvas_w: u32,
    canvas_h: u32,
    pattern_w: u32,
    pattern_h: u32,
    offset_x: i32,
    offset_y: i32,
    inv_scale: f32,
    cap: f32,
    // TextureBlendMode discriminant (0 Multiply .. 8 Parallel) and UseSoftTexturing, for the paper texture.
    texture_mode: u32,
    texture_soft: u32,
    // Buildup only: the stroke colour as bytes, and 1 when the stroke erases.
    color_r: u32,
    color_g: u32,
    color_b: u32,
    color_a: u32,
    erase: u32,
    // ColorBlendMode discriminant for the colour over the layer. Read only when the stroke does not erase.
    blend: u32,
    // 1 when the active layer has Alpha Lock: buildup keeps each pixel's alpha and never paints a transparent one.
    alpha_lock: u32,
};

// Field order and types must match `GpuDab` in src/dab.rs (116 bytes).
struct Dab {
    blit_x: i32,
    blit_y: i32,
    size_x: u32,
    size_y: u32,
    sub_x: f32,
    sub_y: f32,
    x_coef: f32,
    y_coef: f32,
    x_fade_coef: f32,
    y_fade_coef: f32,
    cos_a: f32,
    sin_a: f32,
    dab_alpha: f32,
    texture_strength: f32,
    flags: u32,
    supersample: u32,
    tex_x: i32,
    tex_y: i32,
    gauss_radius: f32,
    gauss_y_coef: f32,
    gauss_fade_start: f32,
    gauss_fade_start_value: f32,
    gauss_fade_coeff: f32,
    gauss_center: f32,
    gauss_alpha_factor: f32,
    gauss_distance_factor: f32,
    tip_w: u32,
    tip_h: u32,
    tip_inv_scale: f32,
};

const FLAG_EMPTY: u32 = 1u;
const FLAG_ANTIALIAS: u32 = 2u;
const FLAG_TEXTURE: u32 = 4u;
const FLAG_GAUSS: u32 = 8u;
const FLAG_IMAGE: u32 = 16u;

// Must match `ERF_TABLE_LIMIT` and `ERF_TABLE_INTERVALS` in core krita_gauss_mask.rs. The table has
// ERF_TABLE_INTERVALS + 1 entries, erf sampled from -ERF_LIMIT to +ERF_LIMIT.
const ERF_LIMIT: f32 = 6.0;
const ERF_INTERVALS: f32 = 4096.0;

@group(0) @binding(0) var<uniform> frame: Frame;
@group(0) @binding(1) var<storage, read> dabs: array<Dab>;
@group(0) @binding(2) var<storage, read> mask_lut: array<u32>;
@group(0) @binding(3) var pattern: texture_2d<f32>;
@group(0) @binding(4) var<storage, read> erf_table: array<f32>;
// The stroke's image tip as R8Unorm, read with textureLoad. Unused (1x1 dummy) when the stroke has no image tip.
@group(0) @binding(5) var image_tip: texture_2d<f32>;
// Buildup only: a copy of the layer box before the current dab, so the dab reads what earlier dabs left.
@group(0) @binding(6) var before_dab: texture_2d<f32>;
// Buildup compute only: the chunk's tile grid and box (`BuildupRange` in renderer.rs), the layer it writes, and the
// per-tile dab lists (`TileBins`): tile t's dabs are tile_dabs[tile_offsets[t]..tile_offsets[t + 1]].
struct BuildupRange {
    tiles: vec2<u32>,
    origin: vec2<i32>,
    extent: vec2<u32>,
    _pad: vec2<u32>,
};
@group(0) @binding(7) var buildup_out: texture_storage_2d<rgba8unorm, write>;
@group(0) @binding(8) var<uniform> buildup_range: BuildupRange;
@group(0) @binding(9) var<storage, read> tile_offsets: array<u32>;
@group(0) @binding(10) var<storage, read> tile_dabs: array<u32>;

struct VsOut {
    @builtin(position) position: vec4<f32>,
    @location(0) @interpolate(flat) dab_index: u32,
};

@vertex
fn vs_dab(@builtin(vertex_index) vertex: u32, @builtin(instance_index) instance: u32) -> VsOut {
    let dab = dabs[instance];
    var corners = array<vec2<f32>, 6>(
        vec2<f32>(0.0, 0.0), vec2<f32>(1.0, 0.0), vec2<f32>(0.0, 1.0),
        vec2<f32>(0.0, 1.0), vec2<f32>(1.0, 0.0), vec2<f32>(1.0, 1.0),
    );
    let box_size = vec2<f32>(f32(dab.size_x), f32(dab.size_y));
    let pixel = vec2<f32>(f32(dab.blit_x), f32(dab.blit_y)) + corners[vertex] * box_size;
    let canvas = vec2<f32>(f32(frame.canvas_w), f32(frame.canvas_h));
    var out: VsOut;
    out.position = vec4<f32>(pixel.x / canvas.x * 2.0 - 1.0, 1.0 - pixel.y / canvas.y * 2.0, 0.0, 1.0);
    out.dab_index = instance;
    return out;
}

fn squared_norm(a: f32, b: f32) -> f32 {
    return a * a + b * b;
}

// erf(x) by linear interpolation in the uploaded table. Beyond +-ERF_LIMIT erf is +-1 to f32 precision.
fn erf_lookup(x: f32) -> f32 {
    if x >= ERF_LIMIT {
        return 1.0;
    }
    if x <= -ERF_LIMIT {
        return -1.0;
    }
    let position = (x + ERF_LIMIT) / (2.0 * ERF_LIMIT) * ERF_INTERVALS;
    let cell = floor(position);
    let index = u32(cell);
    return mix(erf_table[index], erf_table[index + 1u], position - cell);
}

// GaussProfile::transparency: alpha = alpha_factor * (erf(s + c) - erf(s - c)) with s = dist * distance_factor,
// truncated to an integer and clamped, then transparency = 255 - alpha.
fn gauss_profile_transparency(dab: Dab, dist: f32) -> u32 {
    let scaled = dist * dab.gauss_distance_factor;
    let alpha = dab.gauss_alpha_factor * (erf_lookup(scaled + dab.gauss_center) - erf_lookup(scaled - dab.gauss_center));
    return 255u - u32(clamp(alpha, 0.0, 255.0));
}

// KritaGaussMask::transparency_at: clear outside the radius, a linear 1 px ramp inside the AA fade start,
// otherwise the erf profile.
fn gauss_transparency_at(dab: Dab, point: vec2<f32>) -> u32 {
    let dist = sqrt(squared_norm(point.x, point.y * dab.gauss_y_coef));
    if dist > dab.gauss_radius {
        return 255u;
    }
    if (dab.flags & FLAG_ANTIALIAS) != 0u && dist > dab.gauss_fade_start {
        let ramp = dab.gauss_fade_start_value + (dist - dab.gauss_fade_start) * dab.gauss_fade_coeff;
        return u32(clamp(ramp, 0.0, 255.0));
    }
    return gauss_profile_transparency(dab, dist);
}

// KritaCircleMask::transparency_at: integer transparency (0 opaque, 255 clear) at a brush-local point.
fn circle_transparency_at(dab: Dab, point: vec2<f32>) -> u32 {
    let n = squared_norm(point.x * dab.x_coef, point.y * dab.y_coef);
    if n > 1.0 {
        return 255u;
    }
    var fade_x = point.x;
    var fade_y = point.y;
    if (dab.flags & FLAG_ANTIALIAS) != 0u {
        fade_x = abs(point.x) + 1.0;
        fade_y = abs(point.y) + 1.0;
    }
    let nf = squared_norm(fade_x * dab.x_fade_coef, fade_y * dab.y_fade_coef);
    if nf <= 1.0 {
        return 0u;
    }
    let denominator = nf - n;
    // `!(x > 0)` also catches NaN, as the core's guard does.
    if !(denominator > 0.0) {
        return 255u;
    }
    let transparency = 255.0 * n * (nf - 1.0) / denominator;
    return u32(clamp(transparency, 0.0, 255.0));
}

// Integer transparency at a brush-local point, for the dab's falloff.
fn transparency_at(dab: Dab, point: vec2<f32>) -> u32 {
    if (dab.flags & FLAG_GAUSS) != 0u {
        return gauss_transparency_at(dab, point);
    }
    return circle_transparency_at(dab, point);
}

// Canvas offset -> brush-local point: x_r = dx cos + dy sin, y_r = -dx sin + dy cos.
fn rotate_to_local(dab: Dab, dx: f32, dy: f32) -> vec2<f32> {
    return vec2<f32>(dx * dab.cos_a + dy * dab.sin_a, -dx * dab.sin_a + dy * dab.cos_a);
}

// dab_mask_alpha: alpha (255 opaque) at mask index `local`, averaged over the supersample grid with
// integer division, as supersampled_alpha does.
fn dab_mask_alpha(dab: Dab, local: vec2<i32>) -> u32 {
    if (dab.flags & FLAG_IMAGE) != 0u {
        return image_alpha(dab, local);
    }
    if (dab.flags & FLAG_EMPTY) != 0u {
        return 0u;
    }
    let grid = dab.supersample;
    var transparency_sum: u32 = 0u;
    for (var sy: u32 = 0u; sy < grid; sy = sy + 1u) {
        for (var sx: u32 = 0u; sx < grid; sx = sx + 1u) {
            let offset = vec2<f32>(f32(sx), f32(sy)) / f32(grid);
            let dx = (f32(local.x) + 0.5 - dab.sub_x) + offset.x;
            let dy = (f32(local.y) + 0.5 - dab.sub_y) + offset.y;
            transparency_sum = transparency_sum + transparency_at(dab, rotate_to_local(dab, dx, dy));
        }
    }
    return 255u - transparency_sum / (grid * grid);
}

// Pattern index with Euclidean wrap, as rem_euclid in texture.rs.
fn wrap_index(value: f32, size: u32) -> u32 {
    let s = i32(size);
    var index = i32(value) % s;
    if index < 0 {
        index = index + s;
    }
    return u32(index);
}

// TextureBlendMode discriminants, as in core blend.rs.
const MODE_MULTIPLY: u32 = 0u;
const MODE_SUBTRACT: u32 = 1u;
const MODE_ADD: u32 = 2u;
const MODE_SCREEN: u32 = 3u;
const MODE_OVERLAY: u32 = 4u;
const MODE_DIVIDE: u32 = 5u;
const MODE_DARKEN: u32 = 6u;
const MODE_LIGHTEN: u32 = 7u;
const MODE_PARALLEL: u32 = 8u;

// The per-gray table value, as core texture.rs `mode_lut`: Multiply and Subtract fold the strength into the table
// (non-soft and soft forms); the other modes use the mask byte itself. `mask_byte` is the 8-bit mask value for the
// pattern gray, `strength` the dab's texture strength. Returns a byte as f32.
fn texture_table_byte(mode: u32, soft: bool, mask_byte: f32, strength: f32) -> f32 {
    let m = mask_byte / 255.0;
    let s = round(strength * 255.0) / 255.0;
    var value = m;
    if mode == MODE_MULTIPLY {
        if soft {
            value = m + (1.0 - s) - m * (1.0 - s);
        } else {
            value = m * s;
        }
    } else if mode == MODE_SUBTRACT {
        if soft {
            value = m * s;
        } else {
            value = m + (1.0 - s);
        }
    }
    return round(clamp(value * 255.0, 0.0, 255.0));
}

// Krita channel blends, as core blend.rs (dst = dab alpha, src = table byte).
fn overlay_blend(dst: f32, src: f32) -> f32 {
    if dst < 128.0 {
        return (2.0 * dst * src) / 255.0;
    }
    return 255.0 - (2.0 * (255.0 - dst) * (255.0 - src)) / 255.0;
}

fn divide_blend(dst: f32, src: f32) -> f32 {
    if src <= 0.0 {
        return 255.0;
    }
    return min((dst * 255.0) / src, 255.0);
}

fn parallel_blend(dst: f32, src: f32) -> f32 {
    let sum = dst + src;
    if sum <= 0.0 {
        return 0.0;
    }
    return clamp((2.0 * dst * src) / sum, 0.0, 255.0);
}

// Core `modulate_texture_alpha` for a non-zero dab alpha, before rounding. Multiply and Subtract read the table
// byte; Add..Parallel blend the alpha with it, weighted by the dab's strength.
fn modulate_alpha(mode: u32, alpha: f32, sample: f32, strength: f32) -> f32 {
    if mode == MODE_MULTIPLY {
        return alpha * sample / 255.0;
    }
    if mode == MODE_SUBTRACT {
        return max(alpha - sample, 0.0);
    }
    if mode == MODE_ADD {
        return min(alpha + sample * strength, 255.0);
    }
    if mode == MODE_SCREEN {
        return 255.0 - (255.0 - alpha) * (1.0 - strength * (sample / 255.0));
    }
    var blended = sample;
    if mode == MODE_OVERLAY {
        blended = overlay_blend(alpha, sample);
    } else if mode == MODE_DIVIDE {
        blended = divide_blend(alpha, sample);
    } else if mode == MODE_DARKEN {
        blended = min(alpha, sample);
    } else if mode == MODE_LIGHTEN {
        blended = max(alpha, sample);
    } else if mode == MODE_PARALLEL {
        blended = parallel_blend(alpha, sample);
    }
    return alpha + (blended - alpha) * strength;
}

// One tip byte. R8Unorm reads back as byte / 255, so scaling by 255 and rounding recovers the byte exactly.
fn image_tip_byte(x: i32, y: i32) -> f32 {
    return round(textureLoad(image_tip, vec2<i32>(x, y), 0).r * 255.0);
}

// Must equal `IMAGE_TIP_CUT_EPS` in core tip.rs.
const IMAGE_TIP_CUT_EPS: f32 = 0.0009765625;

// Same as core `image_tip_weight`: 1 inside, a linear fade to 0 across the EPS band at each edge, 0 for a 1 px side.
fn image_tip_weight(coord: f32, src_len: f32) -> f32 {
    if src_len <= 1.0 {
        return 0.0;
    }
    let from_low_edge = (coord + IMAGE_TIP_CUT_EPS) * (1.0 / IMAGE_TIP_CUT_EPS);
    let from_high_edge = (src_len - 1.0 - coord) * (1.0 / IMAGE_TIP_CUT_EPS);
    return clamp(min(from_low_edge, from_high_edge), 0.0, 1.0);
}

// render_predefined_tip for one mask pixel, with the same closed-form expressions in the same order. The row origin is
// the source point at x = 0 (rotated by cos/sin; an axis dab has cos = 1, sin = 0), and each pixel adds x * step.
// The sample is bilinear on the source grid, rounded as floor(sample + 0.5), the CPU's `(sample + 0.5) as u8`.
fn image_alpha(dab: Dab, local: vec2<i32>) -> u32 {
    let src_w = f32(dab.tip_w);
    let src_h = f32(dab.tip_h);
    let inv = dab.tip_inv_scale;
    let start_dx = 0.5 - dab.sub_x;
    let dy = (f32(local.y) + 0.5) - dab.sub_y;
    let row_xr = (start_dx * dab.cos_a - dy * dab.sin_a) * inv + src_w * 0.5;
    let row_yr = (start_dx * dab.sin_a + dy * dab.cos_a) * inv + src_h * 0.5;
    let x = f32(local.x);
    let xr = row_xr + x * (dab.cos_a * inv);
    let yr = row_yr + x * (dab.sin_a * inv);
    let weight = image_tip_weight(xr, src_w) * image_tip_weight(yr, src_h);
    if weight <= 0.0 {
        return 0u;
    }
    let xk = max(xr, 0.0);
    let yk = max(yr, 0.0);
    let x0 = floor(xk);
    let y0 = floor(yk);
    let x0i = i32(x0);
    let y0i = i32(y0);
    let x1i = min(x0i + 1, i32(dab.tip_w) - 1);
    let y1i = min(y0i + 1, i32(dab.tip_h) - 1);
    let fx = xk - x0;
    let fy = yk - y0;
    let p00 = image_tip_byte(x0i, y0i);
    let p10 = image_tip_byte(x1i, y0i);
    let p01 = image_tip_byte(x0i, y1i);
    let p11 = image_tip_byte(x1i, y1i);
    let top = p00 + (p10 - p00) * fx;
    let bottom = p01 + (p11 - p01) * fx;
    let sample = top * (1.0 - fy) + bottom * fy;
    return u32(clamp(floor(sample * weight + 0.5), 0.0, 255.0));
}

// Dab alpha after the paper texture (core apply_texture_to_dab): pattern gray -> table byte -> modulate.
fn textured_alpha(dab: Dab, local: vec2<i32>, alpha: u32) -> u32 {
    if alpha == 0u {
        return 0u;
    }
    let world = vec2<i32>(dab.tex_x, dab.tex_y) + local;
    let u = wrap_index(floor(f32(world.x - frame.offset_x) * frame.inv_scale), frame.pattern_w);
    let v = wrap_index(floor(f32(world.y - frame.offset_y) * frame.inv_scale), frame.pattern_h);
    let gray = u32(round(textureLoad(pattern, vec2<i32>(i32(u), i32(v)), 0).r * 255.0));
    let sample = texture_table_byte(frame.texture_mode, frame.texture_soft != 0u, f32(mask_lut[gray]), dab.texture_strength);
    let value = modulate_alpha(frame.texture_mode, f32(alpha), sample, dab.texture_strength);
    return u32(clamp(round(value), 0.0, 255.0));
}

// Byte value of a unit float that came from an 8-bit texel: exact, since the texel is byte / 255.
fn unit_to_byte(unit: f32) -> u32 {
    return u32(floor(clamp(unit, 0.0, 1.0) * 255.0 + 0.5));
}

// Buildup, Normal (core blitter `normal_over`, integer math): the colour is composited over the pixel once per dab, so
// every dab rounds to bytes before the next one. `flow_opacity` is the dab's flow x opacity (`dab.dab_alpha`).
fn buildup_normal(before: vec4<f32>, alpha: u32, flow_opacity: f32) -> vec4<f32> {
    // flow_alpha_scale = (colour alpha / 255) * flow_opacity, then in 1/256 units, rounded half up as the CPU's round().
    let flow_alpha_scale = (f32(frame.color_a) / 255.0) * flow_opacity;
    let flow_scale_256 = u32(floor(clamp(flow_alpha_scale * 256.0, 0.0, 256.0) + 0.5));
    let sa = min((alpha * flow_scale_256) >> 8u, 255u);
    if sa == 0u {
        return before;
    }
    let dst = vec4<u32>(unit_to_byte(before.r), unit_to_byte(before.g), unit_to_byte(before.b), unit_to_byte(before.a));
    let color = vec3<u32>(frame.color_r, frame.color_g, frame.color_b);
    // Transparent destination takes the colour at alpha sa; a full-alpha dab replaces the colour outright.
    if dst.a == 0u {
        return vec4<f32>(vec3<f32>(color), f32(sa)) / 255.0;
    }
    if sa == 255u {
        return vec4<f32>(vec3<f32>(color), 255.0) / 255.0;
    }
    // out_a = sa + (da * (255 - sa) + 127) / 255, and each colour is (colour * sa + dst * factor) / out_a, integer.
    let inv_sa = 255u - sa;
    let factor_dst = (dst.a * inv_sa + 127u) / 255u;
    let out_a = sa + factor_dst;
    let out_rgb = min((color * vec3<u32>(sa) + dst.rgb * vec3<u32>(factor_dst)) / vec3<u32>(out_a), vec3<u32>(255u));
    return vec4<f32>(vec3<f32>(out_rgb), f32(out_a)) / 255.0;
}

// Buildup, Erase (core `composite_pixel`, destination-out): the pixel keeps (1 - src_a) of its colour and alpha, rounded
// to bytes. `src_a = (alpha / 255) * flow_opacity`, as composite_pixel computes it.
fn buildup_erase(before: vec4<f32>, alpha: u32, flow_opacity: f32) -> vec4<f32> {
    let src_a = clamp((f32(alpha) / 255.0) * clamp(flow_opacity, 0.0, 1.0), 0.0, 1.0);
    if src_a <= 0.0001 {
        return before;
    }
    let factor = max(1.0 - src_a, 0.0);
    let rgb = floor(before.rgb * 255.0 * factor + 0.5);
    let out_a = floor(before.a * factor * 255.0 + 0.5);
    return vec4<f32>(rgb, out_a) / 255.0;
}

// Buildup, any colour blend mode (core `composite_pixel`): src = the stroke colour at the dab's alpha, opacity =
// (colour alpha / 255) x flow_opacity, as `blit_dab_locked` passes `flow_alpha_scale`. Inputs are rounded to bytes first.
fn buildup_blend(before: vec4<f32>, alpha: u32, flow_opacity: f32) -> vec4<f32> {
    let flow_alpha_scale = (f32(frame.color_a) / 255.0) * flow_opacity;
    let dst = round(before * 255.0);
    let src = vec4<f32>(f32(frame.color_r), f32(frame.color_g), f32(frame.color_b), f32(alpha));
    return bm_composite_pixel(dst, src, flow_alpha_scale, frame.blend) / 255.0;
}

// Buildup, Alpha Lock (core `dab_pixel_out`): the dab's strength `sa` (integer, as the CPU computes it), from the alpha
// byte and the flow. Erase takes the flow alone; colour modes and Normal also take the colour's alpha.
fn buildup_strength(alpha: u32, flow_opacity: f32) -> u32 {
    let flow_alpha_scale = select(f32(frame.color_a) / 255.0, 1.0, frame.erase != 0u) * flow_opacity;
    let flow_scale_256 = u32(floor(clamp(flow_alpha_scale * 256.0, 0.0, 256.0) + 0.5));
    return min((alpha * flow_scale_256) >> 8u, 255u);
}

// Buildup, Alpha Lock: the colour moves RGB and the destination alpha stays. Normal uses the CPU's locked mix
// `(colour * sa + dst * (255 - sa) + 127) / 255`; erase and colour modes take the unlocked result's RGB. A transparent
// destination or a zero strength keeps the pixel, as the CPU returns no change there.
fn buildup_locked(before: vec4<f32>, alpha: u32, flow_opacity: f32) -> vec4<f32> {
    let sa = buildup_strength(alpha, flow_opacity);
    let dst = vec4<u32>(unit_to_byte(before.r), unit_to_byte(before.g), unit_to_byte(before.b), unit_to_byte(before.a));
    if dst.a == 0u || sa == 0u {
        return before;
    }
    var rgb: vec3<f32>;
    if frame.erase == 0u && frame.blend == 0u {
        let color = vec3<u32>(frame.color_r, frame.color_g, frame.color_b);
        let mixed = (color * vec3<u32>(sa) + dst.rgb * vec3<u32>(255u - sa) + vec3<u32>(127u)) / vec3<u32>(255u);
        rgb = vec3<f32>(min(mixed, vec3<u32>(255u))) / 255.0;
    } else if frame.erase != 0u {
        rgb = buildup_erase(before, alpha, flow_opacity).rgb;
    } else {
        rgb = buildup_blend(before, alpha, flow_opacity).rgb;
    }
    return vec4<f32>(rgb, before.a);
}

// Buildup, one dab over `before` at `pixel`: the dab composited onto the pixel's value after the earlier dabs. Erase, a
// colour blend mode, or Normal, by the stroke. Outside the dab's box or a zero alpha keeps the pixel, as the CPU skips it.
fn buildup_pixel(dab: Dab, pixel: vec2<i32>, before: vec4<f32>) -> vec4<f32> {
    let local = pixel - vec2<i32>(dab.blit_x, dab.blit_y);
    if local.x < 0 || local.y < 0 || local.x >= i32(dab.size_x) || local.y >= i32(dab.size_y) {
        return before;
    }
    var alpha = dab_mask_alpha(dab, local);
    if (dab.flags & FLAG_TEXTURE) != 0u {
        alpha = textured_alpha(dab, local, alpha);
    }
    if alpha == 0u {
        return before;
    }
    if frame.alpha_lock != 0u {
        return buildup_locked(before, alpha, dab.dab_alpha);
    }
    if frame.erase != 0u {
        return buildup_erase(before, alpha, dab.dab_alpha);
    }
    if frame.blend != 0u {
        return buildup_blend(before, alpha, dab.dab_alpha);
    }
    return buildup_normal(before, alpha, dab.dab_alpha);
}

// Buildup compute: one workgroup per 8x8 tile, one invocation per pixel. A pixel's value before the chunk comes from
// `before_dab` once, then the dabs listed for its tile are applied in order in a register and the result is stored
// once. Dabs that miss the pixel keep it (`buildup_pixel`), so each pixel sees the same sequence as the CPU.
@compute @workgroup_size(8, 8)
fn cs_buildup(@builtin(workgroup_id) tile: vec3<u32>, @builtin(local_invocation_id) local: vec3<u32>) {
    let in_rect = tile.xy * 8u + local.xy;
    if in_rect.x >= buildup_range.extent.x || in_rect.y >= buildup_range.extent.y {
        return;
    }
    let pixel = buildup_range.origin + vec2<i32>(in_rect);
    let tile_index = tile.y * buildup_range.tiles.x + tile.x;
    var value = textureLoad(before_dab, pixel, 0);
    for (var slot = tile_offsets[tile_index]; slot < tile_offsets[tile_index + 1u]; slot++) {
        value = buildup_pixel(dabs[tile_dabs[slot]], pixel, value);
    }
    textureStore(buildup_out, pixel, value);
}

@fragment
fn fs_dab(input: VsOut) -> @location(0) vec4<f32> {
    let dab = dabs[input.dab_index];
    let pixel = vec2<i32>(floor(input.position.xy));
    let local = pixel - vec2<i32>(dab.blit_x, dab.blit_y);
    var alpha = dab_mask_alpha(dab, local);
    if (dab.flags & FLAG_TEXTURE) != 0u {
        alpha = textured_alpha(dab, local, alpha);
    }
    // dab_coverage_step: (alpha / 255) * dab alpha, clamped. Zero steps leave the coverage alone.
    let step = clamp(f32(alpha) / 255.0 * dab.dab_alpha, 0.0, 1.0);
    if step <= 0.0 {
        discard;
    }
    return vec4<f32>(step * frame.cap, 0.0, 0.0, step);
}
