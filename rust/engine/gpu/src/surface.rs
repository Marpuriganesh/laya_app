//! Surface helpers for the GPU canvas. Pure functions only, so they are unit-tested without a device. The presenter
//! (`present.rs`) owns the wgpu objects and calls these to pick sizes and formats.

/// Pixel size of a view that is `points` wide or high at `scale` pixels per point. Never zero, because a zero-size
/// surface cannot be configured. Invalid scales (zero, negative, NaN) count as 1x.
pub fn surface_pixels(points: f32, scale: f32) -> u32 {
    let scale = if scale.is_finite() && scale > 0.0 { scale } else { 1.0 };
    if !points.is_finite() || points <= 0.0 {
        return 1;
    }
    ((points * scale).round() as u32).max(1)
}

/// Caps a swapchain side at the device's largest 2D texture. Past that, `configure` fails and wgpu's default error
/// handler panics. The swapchain only covers the visible part of the artboard, so this is a last-resort guard.
/// The result is never zero, even when the limit is zero.
pub fn clamp_extent(pixels: u32, max_dimension: u32) -> u32 {
    pixels.min(max_dimension.max(1)).max(1)
}

/// Prefers a composite mode that honours the surface's alpha, so the canvas edges blend over the paper beneath.
pub fn pick_alpha_mode(modes: &[wgpu::CompositeAlphaMode]) -> wgpu::CompositeAlphaMode {
    let preferred = [
        wgpu::CompositeAlphaMode::PostMultiplied,
        wgpu::CompositeAlphaMode::PreMultiplied,
    ];
    preferred.into_iter().find(|mode| modes.contains(mode)).unwrap_or(modes.first().copied().unwrap_or(wgpu::CompositeAlphaMode::Auto))
}

/// Prefers the non-sRGB 8-bit BGRA format, matching the CPU path's byte values with no colour conversion.
pub fn pick_format(formats: &[wgpu::TextureFormat]) -> Option<wgpu::TextureFormat> {
    if formats.contains(&wgpu::TextureFormat::Bgra8Unorm) {
        return Some(wgpu::TextureFormat::Bgra8Unorm);
    }
    formats.first().copied()
}

/// The present mode to configure: `wanted` when the surface lists it, else Fifo, which every surface supports. Immediate
/// maps to CAMetalLayer's displaySyncEnabled = NO (wgpu-hal): a frame shows as soon as it is queued and may tear. Fifo
/// waits for the refresh.
pub fn pick_present_mode(wanted: wgpu::PresentMode, supported: &[wgpu::PresentMode]) -> wgpu::PresentMode {
    if supported.contains(&wanted) { wanted } else { wgpu::PresentMode::Fifo }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pick_present_mode_keeps_a_supported_mode_and_falls_back_to_fifo() {
        use wgpu::PresentMode as P;
        assert_eq!(pick_present_mode(P::Immediate, &[P::Fifo, P::Immediate]), P::Immediate);
        assert_eq!(pick_present_mode(P::Fifo, &[P::Fifo]), P::Fifo);
        assert_eq!(pick_present_mode(P::Immediate, &[P::Fifo]), P::Fifo);
        assert_eq!(pick_present_mode(P::Immediate, &[]), P::Fifo);
    }

    #[test]
    fn surface_pixels_scales_by_retina_factor() {
        assert_eq!(surface_pixels(100.0, 2.0), 200);
        assert_eq!(surface_pixels(100.5, 1.0), 101);
    }

    #[test]
    fn surface_pixels_never_zero_and_handles_bad_input() {
        assert_eq!(surface_pixels(0.0, 2.0), 1);
        assert_eq!(surface_pixels(-40.0, 2.0), 1);
        assert_eq!(surface_pixels(f32::NAN, 2.0), 1);
        assert_eq!(surface_pixels(100.0, 0.0), 100);
        assert_eq!(surface_pixels(100.0, -2.0), 100);
        assert_eq!(surface_pixels(100.0, f32::INFINITY), 100);
    }

    #[test]
    fn clamp_extent_caps_at_device_limit() {
        assert_eq!(clamp_extent(30720, 8192), 8192);
        assert_eq!(clamp_extent(100, 8192), 100);
        assert_eq!(clamp_extent(8192, 8192), 8192);
    }

    #[test]
    fn clamp_extent_never_zero_and_handles_zero_limit() {
        assert_eq!(clamp_extent(0, 8192), 1);
        assert_eq!(clamp_extent(100, 0), 1);
        assert_eq!(clamp_extent(0, 0), 1);
    }

    #[test]
    fn pick_alpha_mode_prefers_post_multiplied_then_pre() {
        use wgpu::CompositeAlphaMode as M;
        assert_eq!(pick_alpha_mode(&[M::Opaque, M::PreMultiplied, M::PostMultiplied]), M::PostMultiplied);
        assert_eq!(pick_alpha_mode(&[M::Opaque, M::PreMultiplied]), M::PreMultiplied);
        assert_eq!(pick_alpha_mode(&[M::Opaque]), M::Opaque);
        assert_eq!(pick_alpha_mode(&[]), M::Auto);
    }

    #[test]
    fn pick_format_prefers_bgra8_unorm() {
        use wgpu::TextureFormat as F;
        assert_eq!(pick_format(&[F::Rgba8UnormSrgb, F::Bgra8Unorm]), Some(F::Bgra8Unorm));
        assert_eq!(pick_format(&[F::Rgba16Float]), Some(F::Rgba16Float));
        assert_eq!(pick_format(&[]), None);
    }
}
