# Plan: Tiled Layers (Krita-style)

## Goal
Krita-style 64x64 tiled layers. Allocate only the tiles that have been painted, so empty canvas costs no memory and strokes touch only the tiles they cover.

## Steps

1. **Tiled canvas data type** (`crates/sketch_core/src/brush/tiled_canvas.rs`, new)
   - `Option<Tile>` per 64x64 slot; unallocated slots share one default (transparent) tile.
   - `get_pixel`, `set_pixel`, `to_flat()`.
   - Before designing, check Krita's `libs/image/tiles3` in `/Users/ganeshmarpuri/development/krita-brush-engine-extraction` (reference only).
   - Tests: zero, negative and out-of-range coordinates, plus tile-boundary pixels.

2. **Pixel-access trait** for `blitter.rs` and `wash.rs`
   - Trait abstracts get/set so both work on the existing flat `CanvasView` and on the tiled canvas.
   - Keep the `CanvasView` impl unchanged in behavior.
   - Measure stroke-speed before and after on the same input.
   - Note: `wash.rs` currently caches a full bounding box; replace it with per-tile bounds.

3. **Layer buffer becomes tiled** (`composite/layer.rs`, `Layer.buffer`)
   - Verify tail-preview equality tests still pass.
   - Verify `brush_lab` replay of `test-brushes/_recordings` is pixel-identical to the baseline.

4. **Copy-on-write tiles for undo** (later)
   - Store tiles as `Arc<Tile>`; clone-on-write when a tile is mutated.
   - Undo keeps old `Arc` handles instead of full-layer snapshots.

## Display constraints
- `display_framebuffer` stays flat.
- `native_overlay.m` holds an unowned pointer to it: never reallocate the framebuffer.
- After each stroke, pass the touched tile rects to `setNeedsDisplayInRect` instead of redrawing the whole view.

## Verification (every step)
- `cargo test --manifest-path crates/sketch_core/Cargo.toml` passes.
- `cargo check --manifest-path src-tauri/Cargo.toml` passes with 0 warnings.
- New Rust functions have unit tests covering zero, negative and out-of-range inputs.

## Risks
- Pixel-access trait may add overhead in the hot blit loop; step 2 measures it.
- Tile-rect invalidation must cover brush spacing overlap at tile edges.
