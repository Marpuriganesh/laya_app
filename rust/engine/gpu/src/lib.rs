//! Stage 1 GPU brush prototype (wgpu). Renders the CPU core's dab list for the SK2-06 wash brush.
//!
//! The core stays the source of truth for stroke and dab maths. `dab` reshapes the core's dab log into
//! GPU instances, `renderer` owns the device, textures and passes. Not wired into the app.

pub mod dab;
pub mod renderer;
pub mod surface;

pub use dab::{check_supported, gpu_dab_from_record, stroke_texture_offset, texture_mask_lut, GpuDab};
pub use renderer::{request_device, DirtyRect, GpuBrushRenderer, StrokeSettings, StrokeTexture};
