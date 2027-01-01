//! Checks the WGSL blend port (`shaders/blend_modes.wgsl`) against the CPU reference `composite_pixel` in core
//! `brush/blend.rs`. Every colour mode and the Behind/Erase compositors run over deterministic colour, alpha and
//! opacity combinations on a small test pipeline. Needs a wgpu adapter; panics with the reason if none.

use std::borrow::Cow;
use std::sync::mpsc;

use sketch_core::brush::blend::{composite_pixel, ColorBlendMode};
use sketch_gpu::request_device;
use wgpu::util::DeviceExt;

/// Every ColorBlendMode variant, in discriminant order (the WGSL `BM_*` constants use the same numbers).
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

/// Random combinations per mode, on top of the fixed edge values mixed in by `Sampler`.
const CASES_PER_MODE: usize = 1500;
/// Maximum allowed per-channel difference, in 8-bit steps. Never loosen.
const MAX_DIFF: i32 = 4;
const WORKGROUP_SIZE: u32 = 64;

const EDGE_COLORS: [u8; 6] = [0, 1, 127, 128, 254, 255];
const EDGE_ALPHAS: [u8; 5] = [0, 1, 128, 254, 255];
const EDGE_OPACITIES: [f32; 3] = [0.0, 0.5, 1.0];

/// One input row, as the shader reads it. Layout matches `Case` in `KERNEL` (48 bytes, std430-style).
#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct GpuCase {
    dst: [f32; 4],
    src: [f32; 4],
    opacity: f32,
    mode: u32,
    _pad: [f32; 2],
}

/// CPU-side record kept next to its GPU row, so the comparison has the original inputs.
struct Sample {
    mode_index: usize,
    dst: [u8; 4],
    src: [u8; 4],
    opacity: f32,
}

/// Small deterministic generator (LCG), so failures reproduce exactly.
struct Sampler(u64);

impl Sampler {
    fn next(&mut self) -> u32 {
        self.0 = self.0.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
        (self.0 >> 33) as u32
    }

    fn byte(&mut self) -> u8 {
        (self.next() % 256) as u8
    }

    fn unit(&mut self) -> f32 {
        self.next() as f32 / (1u64 << 31) as f32
    }

    /// Colour channel: a quarter of the draws are edge values (0, 1, 127, 128, 254, 255).
    fn colour(&mut self) -> u8 {
        if self.next() % 4 == 0 { EDGE_COLORS[(self.next() % EDGE_COLORS.len() as u32) as usize] } else { self.byte() }
    }

    /// Alpha channel: a fifth of the draws are edge values, so fully transparent and opaque pixels are covered.
    fn alpha(&mut self) -> u8 {
        if self.next() % 5 == 0 { EDGE_ALPHAS[(self.next() % EDGE_ALPHAS.len() as u32) as usize] } else { self.byte() }
    }

    /// Stroke opacity in [0, 1]: a fifth of the draws are 0, 0.5 or 1.
    fn opacity(&mut self) -> f32 {
        if self.next() % 5 == 0 { EDGE_OPACITIES[(self.next() % EDGE_OPACITIES.len() as u32) as usize] } else { self.unit() }
    }

    fn rgba(&mut self) -> [u8; 4] {
        [self.colour(), self.colour(), self.colour(), self.alpha()]
    }
}

fn build_samples() -> Vec<Sample> {
    let mut sampler = Sampler(0x5EED_B1E4D);
    let mut samples = Vec::with_capacity(MODES.len() * CASES_PER_MODE);
    for mode_index in 0..MODES.len() {
        for _ in 0..CASES_PER_MODE {
            let dst = sampler.rgba();
            let src = sampler.rgba();
            let opacity = sampler.opacity();
            samples.push(Sample { mode_index, dst, src, opacity });
        }
    }
    samples
}

fn to_gpu_case(sample: &Sample) -> GpuCase {
    let as_f32 = |rgba: [u8; 4]| rgba.map(f32::from);
    GpuCase { dst: as_f32(sample.dst), src: as_f32(sample.src), opacity: sample.opacity, mode: MODES[sample.mode_index] as u32, _pad: [0.0; 2] }
}

/// Test kernel: one invocation per case, calling the snippet's `bm_composite_pixel`. Bindings live here, not in the snippet.
const KERNEL: &str = r#"
struct Case {
    dst: vec4<f32>,
    src: vec4<f32>,
    opacity: f32,
    mode: u32,
    pad: vec2<f32>,
}

@group(0) @binding(0) var<storage, read> cases: array<Case>;
@group(0) @binding(1) var<storage, read_write> outputs: array<vec4<f32>>;

@compute @workgroup_size(64)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
    let index = id.x;
    if (index >= arrayLength(&cases)) {
        return;
    }
    let c = cases[index];
    outputs[index] = bm_composite_pixel(c.dst, c.src, c.opacity, c.mode);
}
"#;

/// Runs every case through the WGSL snippet and returns the RGBA rows the shader wrote.
fn run_gpu(device: &wgpu::Device, queue: &wgpu::Queue, cases: &[GpuCase]) -> Vec<[f32; 4]> {
    let source = format!("{}\n{}", include_str!("../src/shaders/blend_modes.wgsl"), KERNEL);
    let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("blend_modes_test"),
        source: wgpu::ShaderSource::Wgsl(Cow::Owned(source)),
    });
    let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
        label: Some("blend_modes_test"),
        layout: None,
        module: &module,
        entry_point: Some("main"),
        compilation_options: Default::default(),
        cache: None,
    });
    let bind_layout = pipeline.get_bind_group_layout(0);

    let input = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("blend_modes_input"),
        contents: bytemuck::cast_slice(cases),
        usage: wgpu::BufferUsages::STORAGE,
    });
    let output_size = (cases.len() * std::mem::size_of::<[f32; 4]>()) as u64;
    let output = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("blend_modes_output"),
        size: output_size,
        usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
        mapped_at_creation: false,
    });
    let staging = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("blend_modes_staging"),
        size: output_size,
        usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("blend_modes_bind"),
        layout: &bind_layout,
        entries: &[
            wgpu::BindGroupEntry { binding: 0, resource: input.as_entire_binding() },
            wgpu::BindGroupEntry { binding: 1, resource: output.as_entire_binding() },
        ],
    });

    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("blend_modes_encoder") });
    {
        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor { label: Some("blend_modes_pass"), timestamp_writes: None });
        pass.set_pipeline(&pipeline);
        pass.set_bind_group(0, &bind_group, &[]);
        pass.dispatch_workgroups((cases.len() as u32).div_ceil(WORKGROUP_SIZE), 1, 1);
    }
    encoder.copy_buffer_to_buffer(&output, 0, &staging, 0, output_size);
    queue.submit([encoder.finish()]);

    let (sender, receiver) = mpsc::channel();
    staging.slice(..).map_async(wgpu::MapMode::Read, move |result| {
        let _ = sender.send(result);
    });
    device.poll(wgpu::PollType::wait_indefinitely()).expect("GPU poll");
    receiver.recv().expect("map callback").expect("map readback");
    let rows: Vec<[f32; 4]> = {
        let data = staging.slice(..).get_mapped_range().expect("mapped range");
        bytemuck::cast_slice(&data).to_vec()
    };
    staging.unmap();
    rows
}

#[test]
fn gpu_blend_modes_match_cpu_composite() {
    let (device, queue, _) = request_device().expect("a GPU adapter is needed for this test");
    let samples = build_samples();
    let gpu_cases: Vec<GpuCase> = samples.iter().map(to_gpu_case).collect();
    let gpu_rows = run_gpu(&device, &queue, &gpu_cases);
    assert_eq!(gpu_rows.len(), samples.len());

    let mut worst = vec![0i32; MODES.len()];
    let mut worst_sample: Vec<Option<usize>> = vec![None; MODES.len()];
    for (index, sample) in samples.iter().enumerate() {
        let cpu = composite_pixel(sample.dst, sample.src, sample.opacity, MODES[sample.mode_index]);
        for channel in 0..4 {
            let diff = (i32::from(cpu[channel]) - gpu_rows[index][channel].round() as i32).abs();
            if diff > worst[sample.mode_index] {
                worst[sample.mode_index] = diff;
                worst_sample[sample.mode_index] = Some(index);
            }
        }
    }

    let mut failures = Vec::new();
    for (mode_index, mode) in MODES.iter().enumerate() {
        eprintln!("blend {:?}: worst diff {}/255", mode, worst[mode_index]);
        if worst[mode_index] > MAX_DIFF {
            let sample = &samples[worst_sample[mode_index].expect("a worst sample exists")];
            failures.push(format!(
                "{mode:?}: diff {} (dst {:?}, src {:?}, opacity {}, gpu {:?})",
                worst[mode_index],
                sample.dst,
                sample.src,
                sample.opacity,
                gpu_rows[worst_sample[mode_index].unwrap()]
            ));
        }
    }
    assert!(failures.is_empty(), "GPU blend differs from CPU beyond {MAX_DIFF}/255:\n{}", failures.join("\n"));
}
