# GPU handoff

State (as of this commit):
- main: pushed, matches origin/main. Has StreamLine range, drawing-angle fix, layer tiles.
- feat/gpu-proto: local only, unmerged. Has the GPU prototype (stages 0-2), render thread, timing.
- Run: plain `pnpm tauri dev` = normal app. `SKETCH_GPU=1` = GPU path (`SKETCH_TIMING=1`, `SKETCH_PRESENT=fifo|immediate`).

## One-surface experiment: PASSED
- Ganesh, by feel: almost the same as the normal app. With Moving Average on, it works as expected. Blink fix confirmed: "flying colors".
- Cause of the earlier bad smoothing: `geometry_only` made the release tail preview None, so the GPU path drew no tail (fixed in 27466f9).
- Blinking tail: idle 8 ms frames erased it (fixed in 1ef5a66).
- One surface (background, paper, canvas, cursor, tail in one GPU frame): 3c44a77.
- Not isolated: which of the tail fix vs one surface mattered for feel.
- `SKETCH_HIDE_WEBVIEW=1` diagnostic exists. Not needed, not run.

## Direction
- GPU-first. Never build a feature on CPU and port it later. Park stubborn items instead of forcing them.
- CPU painting speed does not matter: that code is deleted once the GPU does the job. Do not benchmark or optimise it.

## Done on GPU
- Round (circle) and gauss tips, image tips (bundled and synthetic), one-surface, release tail.
- Paper texture: all nine blend modes, soft and non-soft, strength dynamics, invert, brightness, contrast, neutral point,
  cutoff, fixed and random offsets, scale. Parity matrix: 324 texture rows, worst 2/255 (bound 4/255).
- Preset sweep (`gpu_preset_sweep`, output `/tmp/laya_gpu_sweep.txt`): 222 eligible, 106 refused (82 engine not supported by the loader, 14 Buildup, 10 erase).

## Build-up and eraser: on GPU
- Buildup: every dab is composited onto the layer in order (copy of the dab's box, then one pass). Integer Normal
  math matches the CPU blitter. Works with circle, gauss and image tips, all texture modes, the release tail (with texture on)
  and batched frames (same layer as one flush per event).
- Erase: wash (destination-out in the composite) and buildup, over existing paint. The display shows the paper through erased pixels.
- Parity: buildup and both erases on all 12 tips (pairwise rows), texture matrices for buildup and erase (324 rows each),
  low-flow self-overlapping strokes. Worst 3/255 (bound 4/255). Never loosened.
- Preset sweep: 246 eligible, 82 refused (all "engine not supported" by the loader). Erase presets set `blend_mode = Erase`
  and leave `is_erase` off; `sketch_gpu::erases` mirrors the engine's choice.
- Cap: buildup copies dab boxes, and copied bytes in flight are capped at 64 MB (`BUILDUP_INFLIGHT_CAP`). Over the cap, dabs and the
  tail wait for a later frame. Nothing blocks on the GPU in the frame path. Stroke end and settle drain every dab.
  A 2048 px buildup stroke with 1000 px dabs peaks at 61 MB in flight and matches the CPU.
- Memory: the parity binary peaked at 14.6 GB, cause = unbounded in-flight copies of dab boxes (no wait between
  events in the harness). Fixed in the harness (wait per event) and in the app (cap). Full parity run now 1.3 GB.

## Colour blend modes: on GPU (wash and buildup)
- All 22 `ColorBlendMode`s except Erase (the erase path) run on GPU in wash and buildup, with the erase flag taking precedence.
  Shader: `blend_modes.wgsl` is concatenated in front of `composite.wgsl` (wash) and `dab.wgsl` (buildup).
- Parity: 22 modes x wash/buildup x circle, gauss, Wide image tip over existing coloured paint. Worst 1/255 wash, 3/255 buildup
  (bound 4/255). Also a Multiply erase row, and app-path two-stroke rows and a mid-stroke Multiply release tail.
- Mutation check: dropping the blend in the composite uniform fails the wash matrix.
- Alpha lock on the active layer: done in wash (layer pixel keeps its alpha, transparent stays) and buildup (RGB only, Normal mixes as the CPU's locked mix), tail included. Parity: wash and buildup, Normal, Multiply, erase, over half-transparent paint; mid-stroke tail. Mutation (flag dropped) fails.
- Parked, cannot match yet: layer-level blend modes (refused until Layers).
- The preset sweep was not re-run after this change, so its refused counts are stale.

## Layers on GPU (in progress)
- Done: the display composites the layers around the active one over any paper colour (opacity, visibility, blend modes,
  masks, clipping spanning the active layer). Per stroke: below layers folded one at a time into a cache, layers above
  kept as views. Renderer display stays the fast path for one visible white Normal layer at full opacity.
- Tests: mid-stroke with tail and final layer pixels vs CPU (max 4/255), blend modes, masks and clip, restyle and mask
  edits between strokes.
- Clipped layers below the active one: done. Below layers fold in runs (a base layer and the clipped layers above it, one call per run), so the clip base stays inside the run. Test vs CPU mid-stroke and at end.
- Layer edits with no stroke (add, delete, duplicate, reorder, active switch, visibility, opacity, blend, clip, masks) call
  `gpu_stroke::layers_changed`: settle, upload the active CPU layer (`upload_layer`, rebuilds the display), drop the cache.
  Before this, the GPU display did not update until the next stroke. Tests: add, reorder and active switch between strokes;
  delete of the painted layer right after a stroke. Mutation: cache kept at stroke start fails its test; no-op `layers_changed` fails the delete test.
  Cost: a layer edit uploads the whole active layer (opacity drags send one upload per event).
- Not done: above layers are one texture each (spec allows one texture for Normal, unclipped layers); empty-layer skip;
  bind groups still created per pass.

## Next, in order
1. Layers (finish: clipped below the active layer, above-layer texture merge).
2. Delete CPU painting.
3. Undo (tiles).
4. Krita accuracy and gaps (mirroring, .gih, airbrush, masked brush; later sharpness, darken, mix, ribbon).
5. Vector layers.
6. Then Brush Studio.

## Open
- Drawing tablet: untested.
- GPU paints only one visible layer on white paper (SK2-04/06).
- Ribbing on SK2-06: cause unproven (docs/known-issues.md).
- One-surface shadow is an approximation.
- Fallback path: not tried live.

## Parked / merge blockers
- Under `SKETCH_GPU=1`, strokes that fall back to CPU show no release tail. Goes away as features are ported; must be gone before merge.
- CPU rotated image tips are slower on this branch. Not tracked here: it goes away with CPU painting deletion.

## Rules
- Cheap subagents do edits. No merge or push without Ganesh's OK.
- Verify on screen before asking Ganesh to test. Screen recording permission is missing for screencapture.
- App auto-relaunches under tauri dev while workers edit; ask Ganesh to close it first.
