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

## 8. Screen consistency, merge gate, stroke edges (added after code read)
Code facts: canvas is `CGImageCreate` RGBA8 straight alpha (`kCGImageAlphaLast`) in `DeviceRGB` (`native_overlay.m:192`),
drawn with `kCGInterpolationHigh` (`:209`). Paper is white over a calibrated-RGB theme fill (`:501-507`, `:521-541`).
`isFlipped` is NO (`:215`), no rotation or mirror in the view transform (`:296-302`). Backing scale is read only for
pen logging (`:359`). The Metal layer must match all of this.
- **Colour and alpha.** CG writes the 8-bit values as-is into DeviceRGB, straight alpha, over white paper. The Metal
  surface must be BGRA8Unorm (not `_sRGB`), no colour conversion, straight-alpha blend over white paper. Theme colours
  come from the same calibrated values. **Stage 1 exit:** screenshots of the live app, GPU on vs off, light and dark
  theme, a stroke with soft edges and a semi-transparent layer. Max diff ≤4/255, no halo at the paper edge.
- **Downscale and upscale filter.** CG high is an area-averaging downscale and a smooth upscale. GPU sampling without
  mips aliases when zoomed out. Plan: box-average downscale (or mips with trilinear) and linear upscale. **Stage 1
  exit:** GPU on vs off screenshots at 10%, 25%, 50%, 100%, 400% zoom, with a fine hatch test pattern. Max diff ≤4/255
  at 100%, and at other zooms no visible moiré in the compare image.
- **Retina scale.** CG renders at the window backing scale. The Metal layer needs `contentsScale` set from
  `backingScaleFactor` and drawable size = bounds × scale, and it must follow display changes. **Stage 1 exit:**
  screenshot compare on a 1x and a 2x display (or the 1x/2x mode switch), GPU on vs off, same zoom, max diff ≤4/255.
- **Rotation and flip.** None today: unflipped view, row 0 is the artboard top. The Metal path must flip only once in
  the vertex/UV step. **Stage 1 exit:** an asymmetric test recording (letter or arrow in a corner) compared GPU on vs
  off, both at 100% and after a pan. No mirror or upside-down image.
- **Merge gate (before any merge).** Release benchmark, CPU painting unchanged. Method: `rust/engine/core/examples/dab_bench.rs`,
  built with `cargo build --release --example dab_bench`, baseline `0a473e9` (= `65c792b~1` = main) vs `3e955e3`
  (contains `6dba83d`). Three runs each, Apple M4.
  - Baseline: r4 34.3 / 34.7 ms (first cold run 64.0), r20 23.8 / 23.3, r100 24.7 / 24.4.
  - After 6dba83d: r4 34.3 / 34.4 ms (first cold run 64.7), r20 23.7 / 25.5, r100 24.0 / 24.5.
  - Result: no measurable slowdown. Limit: this exercises brush tip rendering only, not the full
    `paint_to_stack` + recomposite path. The full path needs a bench before merge (open item).
- **Stroke start and end (Stage 2 exit).** No hitch or flash at stroke start (first dab) or at stroke end (readback
  and tile flush). Check: 240 fps screen capture or signpost trace over 20 strokes, GPU on, with no frame over 16.7 ms
  and no frame where the stroke disappears or changes colour (compare the frame before and after the pen-up).

## 9. Stage 1 progress (present-only, behind SKETCH_GPU=1)
Implemented: `sketch_gpu::present` (mirror texture with 12 mips, dirty-rect upload with mip update, shader draw with
exact area-average downscale up to 16 texels per pixel, bilinear upscale, rounded-corner coverage, straight alpha, no
sRGB). `gpu_canvas.rs` and `brush_commands::rust_overlay_gpu_upload` glue it in. Metal view covers the visible artboard
only and reconfigures its swapchain only when the view's pixel size changes. CG skips the canvas and tail when on.
Tail and cursor draw in the overlay above the Metal view. The magenta tint is gone. Any upload or present error logs to
stderr and falls back to CPU paint.
- Offscreen parity (`rust/engine/gpu/tests/canvas_present.rs`, vs CPU resample references): 100% exact, 50% <=1,
  25% <=4, 10% 1/255, 400% bilinear <=4, partial view, corner clip, dirty upload mips, padded stride, bad-input errors.
- Bench (`examples/present_bench.rs`, Apple M4, offscreen): dab upload CPU 0.4-0.6 ms per call (64-1000 px rect incl.
  mips); pan/zoom present encode 0.03-0.06 ms per step; mip chain 46 MB; CPU framebuffer 34 MB (unchanged).
- **Not verified yet** (needs a live run on Ganesh's machine): GPU-on vs CG screenshots at 10-400%, light and dark,
  1x and 2x, asymmetric recording, `test-brushes/_recordings/1798709587073` replay, stroke start/end flash, device-lost
  fallback in the app, and the WKWebView transparency check.

## 10. Stage 2 progress (GPU paint, SK2-04 and SK2-06): engine side only
Done (`rust/engine/gpu`):
- Renderer is frame-batched: `queue_dabs` (no GPU work), `flush_frame` (one dab pass and one composite over the union
  dirty rect, submit, no wait). `paint_dabs` keeps the synchronous form for tests. Frame batches match per-event
  painting exactly (0/255 on both presets at 500 px).
- Async readback: `start_layer_readback` copies the layer (straight RGBA8, the CPU layer's bytes) and returns a
  `PendingReadback`. `try_take` polls without blocking and returns `Err` on a failed map (device lost, dropped callback).
- Parity (`tests/preset_parity.rs`, real loaded SK2-04 and SK2-06 with the Graphite grain, dab list from the core):
  max diff 1-3/255 at 100, 500 and 1000 px (bound 4). GPU layer readback vs CPU layer: 2/255 at 500 px.
- Bench (`examples/stroke_bench.rs`, release, Apple M4, 2480x2480 square canvas, 500 px, 240 events): CPU
  `paint_to_stack` median 1.5 ms (SK2-04) / 2.4 ms (SK2-06). GPU queue on main thread 0.7 / 1.2 ms, flush 0.03 ms,
  flush+wait 0.4 / 0.6 ms, full layer readback take 3.5 / 2.8 ms. Most of the remaining GPU-path cost is core dab
  generation and dab conversion, not the GPU.
Not done:
- App wiring: no per-stroke capability/log path in `rust/app`, no live GPU stroke, no CPU fallback switch, no
  stroke-start/end handling, no device-lost handling in the app, no tail/smoothing integration. Live verification on the
  app is outstanding.
- Plan unknown: the old 10.79 ms SK2-04 figure in `test-brushes/_sweep/perf.md` is not reproduced by this release
  bench (1.5 ms per event). Whether the app's lag comes from the engine, the composite, or the display path is unproven.

### 10a Stage 2 app wiring (SKETCH_GPU=1, macOS): landed, live check outstanding
Commits: dev profile (`6e5f367`), shared device (`d8fef1d`), TiledCanvas rect write (`9856577`), app wiring (this commit).
- Shared device: the presenter and the stroke renderer use one wgpu device. The presenter copies the display rect
  (GPU to GPU, `copy_rect_from`) into its mips. No per-frame CPU copy.
- Per stroke (`gpu_stroke::begin_stroke`): refused on CPU unless the GPU canvas runs, and the active layer is the only
  visible raster layer (Normal, opacity 100%, no mask, clip or alpha lock), the background is white paper, and the brush
  is in the ported subset (`check_supported`). One log line: `[GPU stroke] engine=GPU|CPU reason=...`.
- Geometry-only dabs: the engine runs stabilisers, spacing and dynamics, and logs every dab with no CPU raster. Dabs are
  queued on the renderer.
- Frame (`rust_gpu_stroke_frame` from `sync_gpu_canvas_frame`): one flush, a copy of the changed display rect, and a
  poll of the readback. Never waits. A timer re-ticks while a stroke or readback is in flight.
- Stroke end: final dabs, flush, readback started. Readbacks queue (a second stroke does not drop the first). They are
  applied to the CPU layer with `write_rgba_rect` and composited, on a later frame.
- Blocking `settle` only for clear, record, and a CPU stroke that follows a GPU stroke. A new canvas drops the renderer.
- Failure (present, copy, readback): the stroke is replayed on CPU from its recorded events, the CPU stroke stays open,
  and the GPU path stays off for the session. The native side drops the Metal view with no UI change.
- Tests (`rust/app/src/gpu_stroke.rs`, SK2-06 grain, 600 px, real GPU): one stroke vs CPU, two quick strokes without
  waiting, clear between strokes, mid-stroke fallback (exact, 0/255), refusal reasons, union of rects. All within the
  4/255 bound except the fallback, which is exact.
Not verified:
- Live app on Ganesh's Mac: no screen compare, no signpost, no 240 fps check, no stroke-start/end flash check.
- Replay of a real recording (`test-brushes/_recordings/...`): the test uses a synthetic stroke. The lab replay parses
  recordings in a separate crate.
- Stroke start: fixed. `TiledCanvas` marks dirty tiles on every write (core), and `gpu_stroke::sync_layer` uploads only
  those rects; a whole-layer upload happens once per canvas or layer switch. Bench (2048 px, `bench_stroke_start_end`,
  release build): start 3.5-4.7 ms before, 0.12-0.18 ms after (first stroke on a canvas still 3.9 ms).
  Stroke end (`end`): 0.3-0.6 ms before, 0.07-0.3 ms after. Live-app numbers still unmeasured.
- Readback: only the stroke's dirty rect is read back (`start_layer_readback_rect`), not the full layer.
- CPU pixel readers and writers settle first: clear (`rust_layer_clear_active`, `rust_brush_clear`), `rust_overlay_get_pixels`,
  `rust_overlay_copy_display_rect`. No canvas export or thumbnail reader exists in the Rust app.
- Tail preview, cursor, smoothing and pan/zoom during a GPU stroke: the engine state is unchanged, but not checked live.
- Brush or preset change mid-stroke: the dab conversion uses the config captured at stroke start. Not tested.
- Device lost: only simulated (a fallback call in a test). Real loss is not tested.
- Flag off: code paths are gated by `requested()` or by an empty GPU slot. Not measured with signposts.


### 10b Present off the main thread (SKETCH_GPU=1): landed, live check outstanding
- Measured by Ganesh before this change: GPU present on main median 12.5 ms, p95 17 ms (drawable wait inside
  `get_current_texture`); input_to_present median 30 ms, p95 53, max 111; handler max 47 ms on the first stroke.
- Metal (wgpu-hal 31.0.1): `nextDrawable` blocks with no timeout here (`allowsNextDrawableTimeout` false). Fifo is
  `displaySyncEnabled` = true. Only Fifo and Immediate are offered on macOS (no Mailbox). `desired_maximum_frame_latency`
  L gives `maximumDrawableCount` = L + 1. Now L = 1 (two drawables).
- Design: a render thread (`gpu-present`) owns the `Swapchain`. It acquires, takes the newest request, draws under
  `GPU_CANVAS`, and presents outside that lock. The main thread's present call only stores the newest request in
  `PresentSlot` (no wait). Uploads stay queued writes on the main thread.
- Timing kinds: `present` is the main-thread handoff; `acquire` and `submit` are the render thread's wait and work;
  `input_to_present` is the render thread's present call (GPU) or the end of the workspace drawRect (CPU).
- First-stroke handler cost (hypothesis, unproven): `GpuBrushRenderer::new` compiles the dab and composite pipelines
  inside the first stroke's handler. Now `gpu_stroke::warm_up` builds it when the document size or canvas is set.
Not verified: the live app on Ganesh's Mac. Run with `SKETCH_GPU=1 SKETCH_TIMING=1` and compare `acquire`,
`submit`, `input_to_present` and `handler max` with the CPU path.

### 10c Present mode and timing comparability (SKETCH_GPU=1): landed, live check outstanding
- `SKETCH_PRESENT=fifo|immediate` picks the swapchain present mode. Default `fifo` (display-synced). `immediate` sets
  Metal `displaySyncEnabled` = NO and may tear. Unknown values log and use fifo. A surface that lacks the mode falls back to fifo.
- Immediate is paced by the render thread: at least 8 ms between frames, and it sleeps only while a request is pending.
- Freshness: the render thread acquires first, then takes the newest request. Canvas uploads are queued on the same queue
  before the draw submit, so the frame reads the state as of submit.
- `frame_input_age` (new) is the age of the newest input in each frame when its draw is submitted (GPU) or when drawRect
  starts (CPU). `input_to_present` on CPU is now the completion of the CATransaction that commits the paint, not the end of
  drawRect. Both paths still stop before scanout; neither is a photon-to-glass number.
- Cursor and tail overlay vs the Metal canvas: the Metal layer presents on its own drawable and is not in the CA transaction
  (`presentsWithTransaction` is not set). The overlay commits with the main thread's transaction. They can differ by up to
  one refresh. Not verified on screen.
