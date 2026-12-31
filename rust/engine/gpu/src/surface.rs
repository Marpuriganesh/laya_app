//! Stage 0 spike: a presentable wgpu surface that clears to one colour. It owns the instance, device, queue and
//! swapchain. The platform layer (app `gpu_canvas.rs`) builds the `SurfaceTargetUnsafe` from its own native view,
//! so nothing here knows about AppKit. Nothing is created until `ClearSurface::new` is called.

/// Clamps to 0..=1. NaN and infinities become 0, because `clamp` keeps NaN.
fn clamp_unit(value: f32) -> f32 {
    if value.is_finite() { value.clamp(0.0, 1.0) } else { 0.0 }
}

/// Premultiplies a straight-alpha RGBA colour, the form a `PostMultiplied` swapchain expects.
pub fn premultiply(rgba: [f32; 4]) -> [f64; 4] {
    let alpha = clamp_unit(rgba[3]);
    [
        (clamp_unit(rgba[0]) * alpha) as f64,
        (clamp_unit(rgba[1]) * alpha) as f64,
        (clamp_unit(rgba[2]) * alpha) as f64,
        alpha as f64,
    ]
}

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
/// handler panics. A zoomed-in artboard is larger than that, so the swapchain is clamped and the layer scales it.
/// The result is never zero, even when the limit is zero.
pub fn clamp_extent(pixels: u32, max_dimension: u32) -> u32 {
    pixels.min(max_dimension.max(1)).max(1)
}

/// Prefers a composite mode that honours the surface's alpha, so the clear colour shows through the view.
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

pub struct ClearSurface {
    device: wgpu::Device,
    queue: wgpu::Queue,
    surface: wgpu::Surface<'static>,
    config: wgpu::SurfaceConfiguration,
    max_dimension: u32,
    clear: wgpu::Color,
    pub adapter_name: String,
}

impl ClearSurface {
    /// Creates the instance, adapter, device and swapchain for `target`, sized `width` x `height` pixels, clearing
    /// to `clear_rgba` (straight alpha). Errors are human-readable and leave nothing half-created.
    ///
    /// # Safety
    /// The native window or view behind `target` must stay alive for as long as the returned surface.
    pub unsafe fn new(target: wgpu::SurfaceTargetUnsafe, width: u32, height: u32, clear_rgba: [f32; 4]) -> Result<Self, String> {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
        let surface = unsafe { instance.create_surface_unsafe(target) }.map_err(|error| format!("surface: {error}"))?;
        let options = wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            force_fallback_adapter: false,
            compatible_surface: Some(&surface),
            apply_limit_buckets: false,
        };
        let adapter = pollster::block_on(instance.request_adapter(&options)).map_err(|error| format!("no GPU adapter: {error}"))?;
        let capabilities = surface.get_capabilities(&adapter);
        let format = pick_format(&capabilities.formats).ok_or("surface has no formats")?;
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor { label: Some("sketch_gpu_canvas"), ..Default::default() }))
            .map_err(|error| format!("no GPU device: {error}"))?;
        let max_dimension = device.limits().max_texture_dimension_2d;
        let config = wgpu::SurfaceConfiguration {
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            format,
            width: clamp_extent(width, max_dimension),
            height: clamp_extent(height, max_dimension),
            present_mode: wgpu::PresentMode::Fifo,
            desired_maximum_frame_latency: 2,
            alpha_mode: pick_alpha_mode(&capabilities.alpha_modes),
            view_formats: vec![],
            color_space: wgpu::SurfaceColorSpace::Auto,
        };
        surface.configure(&device, &config);
        let [r, g, b, a] = premultiply(clear_rgba);
        let clear = wgpu::Color { r, g, b, a };
        let adapter_name = adapter.get_info().name;
        Ok(Self { device, queue, surface, config, max_dimension, clear, adapter_name })
    }

    /// Reconfigures the swapchain when the pixel size changes. Same size is a no-op.
    pub fn resize(&mut self, width: u32, height: u32) {
        let (width, height) = (clamp_extent(width, self.max_dimension), clamp_extent(height, self.max_dimension));
        if self.config.width == width && self.config.height == height {
            return;
        }
        self.config.width = width;
        self.config.height = height;
        self.surface.configure(&self.device, &self.config);
    }

    /// Acquires the next frame, clears it and presents. Timeouts and occlusion skip the frame. A lost or outdated
    /// swapchain is reconfigured and the frame is skipped, so the next call draws.
    pub fn render(&mut self) -> Result<(), String> {
        let frame = match self.surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(frame) | wgpu::CurrentSurfaceTexture::Suboptimal(frame) => frame,
            wgpu::CurrentSurfaceTexture::Timeout | wgpu::CurrentSurfaceTexture::Occluded => return Ok(()),
            wgpu::CurrentSurfaceTexture::Outdated | wgpu::CurrentSurfaceTexture::Lost => {
                self.surface.configure(&self.device, &self.config);
                return Ok(());
            }
            wgpu::CurrentSurfaceTexture::Validation => return Err("surface validation error".to_string()),
        };
        let view = frame.texture.create_view(&wgpu::TextureViewDescriptor::default());
        let mut encoder = self.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("sketch_gpu_clear") });
        {
            let _pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("sketch_gpu_clear_pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations { load: wgpu::LoadOp::Clear(self.clear), store: wgpu::StoreOp::Store },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
        }
        self.queue.submit(Some(encoder.finish()));
        self.queue.present(frame);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn premultiply_scales_colour_by_alpha() {
        assert_eq!(premultiply([1.0, 0.5, 0.0, 0.5]), [0.5, 0.25, 0.0, 0.5]);
    }

    #[test]
    fn premultiply_clamps_out_of_range_and_nan_alpha() {
        assert_eq!(premultiply([2.0, -1.0, 0.5, 3.0]), [1.0, 0.0, 0.5, 1.0]);
        assert_eq!(premultiply([1.0, 1.0, 1.0, f32::NAN]), [0.0, 0.0, 0.0, 0.0]);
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
