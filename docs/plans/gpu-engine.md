# Plan: GPU engine in the native app (behind a toggle)

Status: DRAFT for review. No code changed yet. Branch `feat/gpu-proto`.
Scope: native macOS only (Tauri + AppKit). Evidence: `/tmp/gpuproto/RESULTS.md`, `/tmp/gpuproto/after/bench.txt`.

## 1. What the code does today (cited)
- **Input.** A local `NSEvent` monitor (`native_overlay.m:737`) sees mouse down/drag/up, tablet and move events. It
  routes them by hit area: UI rects (`is_point_in_ui`, `:784`), modal/pan (`:790`), outside artboard (pass to
  WebKit), and on-artboard down (`:803`). Drags and ups go to `handleMouseDragged` / `handleMouseUp` while
  `g_is_drawing`. Each event calls Rust synchronously on the main thread
  (`rust_overlay_paint_event_tilt_dirty`, `brush_commands.rs:201`). Coalescing is off (`:734`), so every sample arrives.
- **Repaint.** Every event ends in `setNeedsDisplayInRect` (`native_overlay.m:310`). AppKit runs `drawRect` on its own
  cycle, not at 8 ms. There is no CADisplayLink.
- **drawRect** (`:496`) paints, in order: theme backdrop, paper shadow and white fill (`:521-541`), then canvas via
  `drawCanvasPixelsInDirtyRect` (`:163`, `:544`), then release tail preview (`:553`), then the cursor (`:560+`).
  Canvas pixels come from `rust_overlay_copy_display_rect` (`:187`) into a malloc'd CGImage.
- **View stacking.** `workspaceView` is added `NSWindowBelow` the WKWebView (`:707`). WKWebView has
  `drawsBackground=NO` (`:713`). `hitTest:` returns nil (`:223`), so clicks reach the webview. Panels are DOM; their
  rects are pushed by `set_ui_blocking_rects` (`:623`).
- **View transform.** JS pushes the artboard rect (`rust_update_artboard_rect`, `brush_commands.rs:467` →
  `update_canvas_artboard_rect`, `native_overlay.m:605`). Window↔canvas maps are at `:246-300`. Canvas is 2480x3508
  (`brush_commands.rs:15`), shown at artboard scale.
- **Threading.** One global `GLOBAL_SESSION: Mutex<Option<BrushSession>>` (`brush_commands.rs:55`). About 68 lock sites.
  Tauri commands run off-main and share it. Paint and drawRect run on main. `rust_overlay_get_pixels` (`:291`)
  returns a raw pointer after the guard drops. That is an existing hazard. The GPU path must not add more.
- **Pixels.** Layers are sparse 64x64 `TiledCanvas` (`composite/layer.rs:50`). `display_framebuffer` is a full
  `CanvasView` (`composite/stack.rs:17`, 34.8 MB at 2480x3508). Dirty recomposite is CPU (`stack.rs:459`).
- **Readers of pixels.** drawRect/CGImage, tail preview (`rust_overlay_get_tail_preview`), `rust_overlay_copy_display_rect`,
  recording snapshot/PNG (`brush_record.rs:298`, `:369`), layer export/thumbnail, replay compare (`lab/replay.rs`).
- **Prototype** (`rust/engine/gpu`, not in app). Dab list from core geometry mode, wgpu wash shader.
  Per 8 ms frame at 1000 px: CPU frame 34.98 ms median (p95 64.4) vs GPU frame 1.18 ms (p95 1.92). Diff max 3/255.
  Prototype covers SK2-06 wash only. Texture, tips, blend modes and masks are not measured.

## 2. Chosen integration
**CAMetalLayer in a new NSView between `workspaceView` and the WKWebView, driven by a wgpu surface.** Stacking:
`workspaceView` (backdrop, paper, shadow) < `MetalCanvasView` (artboard rect only) < `overlayView` (cursor, tail,
hitTest nil) < WKWebView.
- Why: no webview rewrite and no IOSurface copy per frame. Panels stay DOM and keep their hit testing.
- Alternatives rejected: (a) keep CG and upload CGImage each frame, which is the current cost; (b) a second NSWindow,
  which breaks floating panels and window z-order; (c) a Tauri-owned wgpu window, which needs the webview redone.
- **Risks:** WKWebView transparency over a Metal sublayer (unverified in wry/Tauri v2). Paper corner radius 2 px
  (CAMetalLayer is rect-clipped; accept or mask). Cursor and tail must move to `overlayView` or they hide under Metal.
  Panel rects are unchanged, but the Metal view must never take clicks (hitTest nil, verify).

## 3. Where pixels live and sync
- **CPU stays truth** (TiledCanvas + display_framebuffer) through stage 2. Undo (later), export, recording and replay
  keep reading CPU. Fallback then produces today's bytes.
- **GPU mirror:** a display texture (RGBA8, 2480x3508, ~35 MB, private) plus a 64x64 tile pool per raster layer.
- **Upload:** CPU dirty rect (`paint_to_stack` returns `Rect`, `engine.rs:487`) → `write_texture` on that rect only.
- **Readback:** not per event. At stroke end, dirty tiles of the active layer are read back async (`map_async`) into
  TiledCanvas. Worst case is a full canvas (34.8 MB). Cost **unverified**; target ≤16 ms on M4, measured in stage 2.
  Any CPU consumer (export, record, tail, get_pixels) calls `flush_readback()` first, which blocks.
- **Threads:** paint, encode and present stay on main, inside the existing event path. Lock `GLOBAL_SESSION` only
  for the dab batch, never across GPU waits.

## 4. Event and frame batching, latency
- Each event appends dabs to a per-frame batch (no submit per event). A CADisplayLink on main submits at 120 Hz and
  presents. Expected added latency: ≤1 frame (≤8.3 ms), same order as today's `setNeedsDisplay`.
- Frame budget: 8 ms, measured with os_signpost around encode, submit and present. Over budget is a failing
  measurement, not a silent skip.

## 5. Capability check and fallback
- **Startup:** Metal adapter present; `max_texture_dimension_2d ≥ 3508`; surface create OK. Failure disables GPU for
  the session with a log line.
- **Per stroke** (decided at `begin_stroke`, never mid-stroke): brush kind, tip, texture, blend mode, dynamics,
  layer kind (raster only), mask/edit target, and `paint_blocked`. Any unsupported item → CPU stroke. Output must be
  byte-identical to today's CPU path, checked in tests.
- **Device lost / surface error:** flush readback, drop GPU state, continue on CPU, show no UI change.
- **Kill switch:** setting `gpu_paint` (default off until stage 5) plus env `SKETCH_GPU=0`. Off means no Metal view,
  no wgpu instance, and no CADisplayLink. Code paths are identical to today's app.

## 6. Stages (each small, each testable by Ganesh)
**Step 0, spike (must pass first):** a CAMetalLayer view between workspace and webview, clearing to a color behind the
flag. Exit: color shows under the canvas area, under panels and in the dark theme. Clicks on all panels, the zoom pill
and the sidebar still work (manual check list). Pan/zoom/cursor identical (screen recording compare). Flag off:
no visible or timing change (signpost count = 0). Kill if WKWebView transparency breaks.

**Stage 1, present-only:** upload CPU display dirty rects to the texture and draw them. CPU keeps painting.
Exit: `gpu_proto` replay of `test-brushes/_recordings/1798709587073` gives max diff ≤4/255 vs CPU drawRect output.
Present p95 ≤2 ms at 1000 px. Flag off = today.

**Stage 2, GPU paint for SK2-06 wash:** core dab list → GPU, frame-batched, readback at stroke end, CPU fallback for
everything else. Exit: SK2-06 1000 px frame p95 ≤8 ms (prototype 1.9 ms). 100 px event not slower than CPU
(prototype median 0.41 vs 0.59 ms). Parity max diff ≤4/255. Readback ≤16 ms for a full canvas. Unsupported brush
falls back with zero byte difference.

**Stage 3..N, one feature per stage:** texture, round/custom tip, each blend mode group, eraser, layer masks,
multi-layer composite. Each stage: parity fixture set (≤4/255), fallback test, bench row, and the kill switch working.

**Stage N+1, soak and default:** flip the default after a week of recordings with zero fallback surprises. CPU stays
as fallback.

Undo is out of scope here. It will use the CPU truth copy, which this plan keeps.

## 7. Open risks and unknowns (unverified)
- WKWebView transparency over a sibling Metal layer in wry/Tauri v2. Step 0 decides.
- Prototype dab geometry (`0.00 ms` gen) skips per-dab pixel work. Whether that equals the app's dab set for
  textures and tips is **unverified**.
- Stroke-end readback cost for a full 2480x3508 canvas is **unverified**.
- Parity in the prototype is ~8% of pixels differing (max 2-3). The ≤4 bound holds for wash only.
- `rust_overlay_get_pixels` raw-pointer hazard and the global mutex (`brush_commands.rs:291`) are existing risks.
  Stage 2 may need a session split. Not decided here.
- Cursor and tail move to a new overlay view. Visual compare needed.
- Binary size: prototype adds ~5 MB (lab/prototype, not app). Whether the app size grows is **unverified**.
- Metal on Intel Macs and older GPUs: unknown. Fallback covers it, but it has not been run.
