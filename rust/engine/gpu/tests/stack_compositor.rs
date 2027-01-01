//! Checks the GPU layer-stack compositor (`stack_compositor.rs`, `shaders/stack.wgsl`) against the CPU reference
//! `CompositeStack::composite_rect` in core `composite/stack.rs`. Layers are real CPU layers (pixels, masks, blend
//! modes, opacity, visibility, clipping) uploaded through the tile store. Needs a wgpu adapter; panics if none.

use std::ops::Range;
use std::sync::mpsc;

use sketch_core::brush::blend::ColorBlendMode;
use sketch_core::composite::stack::CompositeStack;
use sketch_gpu::{layer_texture_from_tiles, request_device, StackCompositor, StackError, StackLayer, StackMask, TileRect, TileStore};

/// Every ColorBlendMode variant, in discriminant order.
const MODES: [ColorBlendMode; 23] = [
    ColorBlendMode::Normal,
    ColorBlendMode::Multiply,
    ColorBlendMode::Screen,
    ColorBlendMode::Overlay,
    ColorBlendMode::Darken,
    ColorBlendMode::Lighten,
    ColorBlendMode::ColorDodge,
    ColorBlendMode::ColorBurn,
    ColorBlendMode::Add,
    ColorBlendMode::LinearBurn,
    ColorBlendMode::Subtract,
    ColorBlendMode::HardLight,
    ColorBlendMode::SoftLight,
    ColorBlendMode::Difference,
    ColorBlendMode::Exclusion,
    ColorBlendMode::Divide,
    ColorBlendMode::VividLight,
    ColorBlendMode::LinearLight,
    ColorBlendMode::PinLight,
    ColorBlendMode::HardMix,
    ColorBlendMode::Behind,
    ColorBlendMode::Erase,
    ColorBlendMode::Parallel,
];

/// Maximum allowed per-channel difference, in 8-bit steps. Never loosen.
const MAX_DIFF: i32 = 4;
/// Target texels outside the dirty rect must keep this value exactly.
const SENTINEL: [u8; 4] = [7, 8, 9, 10];
const EDGE_COLORS: [u8; 6] = [0, 1, 127, 128, 254, 255];
const EDGE_ALPHAS: [u8; 5] = [0, 1, 128, 254, 255];
/// Canvas sizes: one inside a single tile, one crossing core and tile-store tile boundaries.
const SIZES: [(u32, u32); 2] = [(70, 50), (300, 140)];

/// Small deterministic generator, so failures reproduce exactly.
struct Lcg(u64);

impl Lcg {
    fn next(&mut self) -> u32 {
        self.0 = self.0.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
        (self.0 >> 33) as u32
    }

    fn byte(&mut self) -> u8 {
        (self.next() % 256) as u8
    }

    /// Colour channel: a quarter edge values (0, 1, 127, 128, 254, 255).
    fn colour(&mut self) -> u8 {
        if self.next() % 4 == 0 { EDGE_COLORS[(self.next() % EDGE_COLORS.len() as u32) as usize] } else { self.byte() }
    }

    /// Pixel: about 30% fully transparent, the rest colour with edge alphas mixed in.
    fn pixel(&mut self) -> [u8; 4] {
        if self.next() % 10 < 3 {
            return [0, 0, 0, 0];
        }
        let alpha = if self.next() % 5 == 0 { EDGE_ALPHAS[(self.next() % EDGE_ALPHAS.len() as u32) as usize] } else { self.byte() };
        [self.colour(), self.colour(), self.colour(), alpha]
    }

    /// Layer opacity: a third are the edge values 0 and 1.
    fn opacity(&mut self) -> f32 {
        match self.next() % 6 {
            0 => 0.0,
            1 => 1.0,
            2 => 0.5,
            _ => self.next() as f32 / (1u64 << 31) as f32,
        }
    }
}

/// Random CPU stack with `count` layers on a `width` x `height` canvas. Covers hidden layers, masks, inverted masks,
/// clipping and every blend mode across the layers.
fn random_stack(rng: &mut Lcg, width: u32, height: u32, count: usize) -> CompositeStack {
    let background = [rng.byte(), rng.byte(), rng.byte(), 255];
    let mut stack = CompositeStack::with_background(width, height, background, rng.next() % 4 != 0);
    for index in 0..count {
        let id = format!("layer-{}", index + 1);
        if index > 0 {
            stack.add_layer(id.clone(), id.clone()).unwrap();
        }
        let layer = stack.get_layer_mut(&id).unwrap();
        for y in 0..height {
            for x in 0..width {
                layer.buffer.set_pixel(x, y, rng.pixel());
            }
        }
        layer.blend_mode = MODES[(index + rng.next() as usize) % MODES.len()];
        layer.opacity = rng.opacity();
        layer.visible = rng.next() % 100 >= 15;
        layer.is_clipped = rng.next() % 100 < 30;
        if rng.next() % 100 < 30 {
            layer.add_mask();
            let mask = layer.mask.as_mut().unwrap();
            for y in 0..height {
                for x in 0..width {
                    let value = rng.byte();
                    mask.buffer.set_pixel(x, y, [value, value, value, 255]);
                }
            }
            mask.enabled = true;
            mask.inverted = rng.next() % 2 == 0;
        }
    }
    stack
}

/// Layer pixels and masks copied to GPU textures, in CPU layer order.
struct UploadedStack {
    _textures: Vec<wgpu::Texture>,
    pixels: Vec<wgpu::TextureView>,
    masks: Vec<Option<wgpu::TextureView>>,
}

fn upload_stack(device: &wgpu::Device, queue: &wgpu::Queue, stack: &CompositeStack) -> UploadedStack {
    let (width, height) = (stack.width, stack.height);
    let mut textures = Vec::new();
    let mut pixels = Vec::new();
    let mut masks = Vec::new();
    for layer in &stack.layers {
        let bytes = layer.buffer.copy_rgba_rect(0, 0, width, height).unwrap();
        let mut store = TileStore::new(device, queue, width, height).unwrap();
        store.upload_rect(TileRect { x: 0, y: 0, width, height }, &bytes).unwrap();
        let texture = layer_texture_from_tiles(device, &store, width, height).unwrap();
        pixels.push(texture.create_view(&wgpu::TextureViewDescriptor::default()));
        textures.push(texture);

        let mask_view = layer.mask.as_ref().map(|mask| {
            let red: Vec<u8> = mask.buffer.as_slice().chunks_exact(4).map(|pixel| pixel[0]).collect();
            let texture = device.create_texture(&wgpu::TextureDescriptor {
                label: Some("test_mask"),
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
                &red,
                wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(width), rows_per_image: Some(height) },
                wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
            );
            let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
            textures.push(texture);
            view
        });
        masks.push(mask_view);
    }
    UploadedStack { _textures: textures, pixels, masks }
}

/// Builds GPU layer inputs for `range` from the CPU layers' state. A disabled mask counts as no mask.
fn gpu_layers<'a>(uploaded: &'a UploadedStack, stack: &CompositeStack, range: Range<usize>) -> Vec<StackLayer<'a>> {
    range
        .map(|index| {
            let layer = &stack.layers[index];
            StackLayer {
                pixels: &uploaded.pixels[index],
                opacity: layer.opacity,
                blend_mode: layer.blend_mode,
                visible: layer.visible,
                clipped: layer.is_clipped,
                mask: layer.mask.as_ref().filter(|mask| mask.enabled).map(|mask| StackMask {
                    view: uploaded.masks[index].as_ref().unwrap(),
                    inverted: mask.inverted,
                }),
            }
        })
        .collect()
}

fn create_target(device: &wgpu::Device, queue: &wgpu::Queue, width: u32, height: u32) -> wgpu::Texture {
    let target = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("test_target"),
        size: wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::COPY_SRC | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    let sentinel: Vec<u8> = SENTINEL.repeat((width * height) as usize);
    queue.write_texture(
        wgpu::TexelCopyTextureInfo { texture: &target, mip_level: 0, origin: wgpu::Origin3d::ZERO, aspect: wgpu::TextureAspect::All },
        &sentinel,
        wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(width * 4), rows_per_image: Some(height) },
        wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
    );
    target
}

/// Copies an RGBA8 texture back to the CPU (tightly packed rows).
fn read_texture(device: &wgpu::Device, queue: &wgpu::Queue, texture: &wgpu::Texture, width: u32, height: u32) -> Vec<u8> {
    let padded_row = (width * 4).div_ceil(256) * 256;
    let buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("test_readback"),
        size: u64::from(padded_row) * u64::from(height),
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("test_readback") });
    encoder.copy_texture_to_buffer(
        wgpu::TexelCopyTextureInfo { texture, mip_level: 0, origin: wgpu::Origin3d::ZERO, aspect: wgpu::TextureAspect::All },
        wgpu::TexelCopyBufferInfo {
            buffer: &buffer,
            layout: wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(padded_row), rows_per_image: Some(height) },
        },
        wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
    );
    queue.submit(Some(encoder.finish()));
    let slice = buffer.slice(..);
    let (sender, receiver) = mpsc::channel();
    slice.map_async(wgpu::MapMode::Read, move |result| {
        let _ = sender.send(result);
    });
    device.poll(wgpu::PollType::wait_indefinitely()).expect("GPU poll");
    receiver.recv().unwrap().expect("map readback");
    let data = slice.get_mapped_range().expect("mapped range").to_vec();
    let mut out = Vec::with_capacity((width * height * 4) as usize);
    for row in 0..height as usize {
        let start = row * padded_row as usize;
        out.extend_from_slice(&data[start..start + (width * 4) as usize]);
    }
    drop(data);
    buffer.unmap();
    out
}

/// Clips `rect` to the canvas as `[x0, y0, x1, y1)`. Empty when nothing is left.
fn clipped_bounds(rect: TileRect, width: u32, height: u32) -> (u32, u32, u32, u32) {
    let x0 = i64::from(rect.x).max(0);
    let y0 = i64::from(rect.y).max(0);
    let x1 = (i64::from(rect.x) + i64::from(rect.width)).min(i64::from(width)).max(x0);
    let y1 = (i64::from(rect.y) + i64::from(rect.height)).min(i64::from(height)).max(y0);
    (x0 as u32, y0 as u32, x1 as u32, y1 as u32)
}

/// Composites `range` of `stack` on the GPU over `rect` and checks it against the CPU reference.
/// Inside the rect every channel is within `MAX_DIFF`. Outside it the sentinel must survive. Returns the max diff.
fn check_case(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    compositor: &StackCompositor,
    stack: &CompositeStack,
    range: Range<usize>,
    rect: TileRect,
) -> i32 {
    let (width, height) = (stack.width, stack.height);
    let mut cpu_reference = stack.clone();
    cpu_reference.layers = stack.layers[range.clone()].to_vec();
    cpu_reference.composite_all();

    let uploaded = upload_stack(device, queue, stack);
    let target = create_target(device, queue, width, height);
    compositor
        .composite_rect(&target, rect, stack.background_color, stack.background_visible, &gpu_layers(&uploaded, stack, range.clone()))
        .expect("composite_rect");
    let gpu = read_texture(device, queue, &target, width, height);
    let cpu = cpu_reference.display_framebuffer.as_slice();

    let (x0, y0, x1, y1) = clipped_bounds(rect, width, height);
    let mut max_diff = 0;
    for y in 0..height {
        for x in 0..width {
            let index = ((y * width + x) * 4) as usize;
            let inside = x >= x0 && x < x1 && y >= y0 && y < y1;
            if !inside {
                assert_eq!(&gpu[index..index + 4], &SENTINEL, "texel ({x},{y}) outside rect {rect:?} was changed");
                continue;
            }
            for channel in 0..4 {
                let diff = (i32::from(gpu[index + channel]) - i32::from(cpu[index + channel])).abs();
                max_diff = max_diff.max(diff);
                assert!(
                    diff <= MAX_DIFF,
                    "pixel ({x},{y}) channel {channel}: gpu {:?} cpu {:?} (rect {rect:?}, layers {:?})",
                    &gpu[index..index + 4],
                    &cpu[index..index + 4],
                    range
                );
            }
        }
    }
    max_diff
}

fn full_rect(width: u32, height: u32) -> TileRect {
    TileRect { x: 0, y: 0, width, height }
}

#[test]
fn every_blend_mode_and_opacity_matches_cpu() {
    let (device, queue, _) = request_device().expect("GPU adapter required");
    let compositor = StackCompositor::new(&device, &queue);
    let mut rng = Lcg(0xB1E4D);
    let (width, height) = (70, 50);
    for mode in MODES {
        for opacity in [0.0, 0.5, 1.0] {
            let mut stack = random_stack(&mut rng, width, height, 2);
            let top = &mut stack.layers[1];
            top.blend_mode = mode;
            top.opacity = opacity;
            top.visible = true;
            top.is_clipped = false;
            top.mask = None;
            check_case(&device, &queue, &compositor, &stack, 0..2, full_rect(width, height));
        }
    }
}

#[test]
fn random_stacks_match_cpu_over_rects_and_sub_ranges() {
    let (device, queue, _) = request_device().expect("GPU adapter required");
    let compositor = StackCompositor::new(&device, &queue);
    let mut worst = 0;
    for seed in 0..40u64 {
        let mut rng = Lcg(0x5EED ^ seed.wrapping_mul(0x9E37_79B9));
        let (width, height) = SIZES[(seed % 2) as usize];
        let count = 1 + (seed % 10) as usize;
        let stack = random_stack(&mut rng, width, height, count);
        let rect = TileRect {
            x: (rng.next() % width) as i32,
            y: (rng.next() % height) as i32,
            width: 1 + rng.next() % width,
            height: 1 + rng.next() % height,
        };
        let start = rng.next() as usize % count;
        let end = start + rng.next() as usize % (count - start + 1);
        worst = worst.max(check_case(&device, &queue, &compositor, &stack, 0..count, full_rect(width, height)));
        worst = worst.max(check_case(&device, &queue, &compositor, &stack, 0..count, rect));
        worst = worst.max(check_case(&device, &queue, &compositor, &stack, start..end, rect));
    }
    eprintln!("stack compositor worst diff over random stacks: {worst}/255");
}

#[test]
fn clipping_chain_with_hidden_base_and_inverted_mask_matches_cpu() {
    let (device, queue, _) = request_device().expect("GPU adapter required");
    let compositor = StackCompositor::new(&device, &queue);
    let mut rng = Lcg(0xC11B);
    let (width, height) = (300, 140);
    let mut stack = random_stack(&mut rng, width, height, 5);
    // Base (visible, masked), clipped, hidden base, clipped over the hidden base, clipped over a masked base.
    for (index, clipped, visible) in [(0, false, true), (1, true, true), (2, false, false), (3, true, true), (4, false, true)] {
        stack.layers[index].is_clipped = clipped;
        stack.layers[index].visible = visible;
        stack.layers[index].opacity = 1.0;
    }
    stack.layers[0].blend_mode = ColorBlendMode::Normal;
    stack.layers[3].blend_mode = ColorBlendMode::Multiply;
    check_case(&device, &queue, &compositor, &stack, 0..5, full_rect(width, height));
}

#[test]
fn rects_outside_empty_and_out_of_range_leave_the_canvas_correct() {
    let (device, queue, _) = request_device().expect("GPU adapter required");
    let compositor = StackCompositor::new(&device, &queue);
    let mut rng = Lcg(0xED6E);
    let (width, height) = (70, 50);
    let stack = random_stack(&mut rng, width, height, 4);
    let rects = [
        TileRect { x: 5, y: 5, width: 7, height: 9 },
        TileRect { x: 0, y: 0, width: 0, height: 9 },
        TileRect { x: 3, y: 3, width: 9, height: 0 },
        TileRect { x: width as i32 + 5, y: 0, width: 10, height: 10 },
        TileRect { x: -4, y: -4, width: 10, height: 10 },
        TileRect { x: -40, y: -40, width: 10, height: 10 },
        TileRect { x: -4, y: 40, width: 200, height: 200 },
    ];
    for rect in rects {
        check_case(&device, &queue, &compositor, &stack, 0..4, rect);
    }
    // An empty sub-range is the paper alone.
    check_case(&device, &queue, &compositor, &stack, 2..2, full_rect(width, height));
}

#[test]
fn non_rgba8_target_is_rejected() {
    let (device, queue, _) = request_device().expect("GPU adapter required");
    let compositor = StackCompositor::new(&device, &queue);
    let target = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("test_bad_target"),
        size: wgpu::Extent3d { width: 8, height: 8, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::R8Unorm,
        usage: wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    let result = compositor.composite_rect(&target, full_rect(8, 8), [0, 0, 0, 255], true, &[]);
    assert_eq!(result, Err(StackError::TargetFormat));
}
