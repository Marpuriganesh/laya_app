//! GPU brush prototype (wgpu) and the stage 1 canvas presenter.
//!
//! The core stays the source of truth for stroke and dab maths. `dab` reshapes the core's dab log into GPU instances,
//! `renderer` owns the prototype's device, textures and passes. `present` mirrors the CPU display framebuffer into a
//! texture and draws the visible artboard into a surface. Not used by the app's CPU paint path.

pub mod cursor;
pub mod dab;
pub mod present;
pub mod renderer;
pub mod scene;
pub mod scene_pass;
pub mod stack_compositor;
pub mod surface;
pub mod tile_store;

pub use dab::{check_supported, check_tip_fits, erases, gpu_dab_from_record, stroke_texture_offset, texture_mask_lut, GpuDab};
pub use cursor::{cursor_strokes, CursorFrame, CursorShape};
pub use present::{AcquiredFrame, CanvasPresenter, Swapchain, ViewUniform};
pub use scene::{SceneFrame, SceneLayout, SceneUniform};
pub use renderer::{request_device, DirtyRect, BUILDUP_DABS_PER_SUBMIT, GpuBrushRenderer, PendingReadback, StrokeSettings, StrokeTexture};
pub use stack_compositor::{layer_texture_from_tiles, stack_mask_texture, stack_texture, stack_texture_from_rgba, StackCompositor, StackError, StackLayer, StackMask};
pub use tile_store::{Rect as TileRect, TileGrid, TileSnapshot, TileStore, TileStoreError};
