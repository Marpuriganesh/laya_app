# GPU handoff

State (as of this commit):
- main: pushed, matches origin/main. Has StreamLine range, drawing-angle fix, layer tiles.
- feat/gpu-proto: local only, unmerged. Has the GPU prototype, render thread, timing.
- Undo (tiles) moved to branch feat/undo. Not part of this branch.
- Run: plain `pnpm tauri dev` = normal app. `SKETCH_GPU=1` = GPU path (`SKETCH_TIMING=1`, `SKETCH_PRESENT=fifo|immediate`).
- On-screen check (Ganesh, 2027-01-01): Parallel blend layer over a painted layer under `SKETCH_GPU=1` looks right. Terminal showed engine=GPU.

## Direction
- GPU-first. Never build a feature on CPU and port it later. Park stubborn items instead of forcing them.
- CPU painting speed does not matter: that code is deleted once the GPU does the job. Do not benchmark or optimise it.

## Done on GPU (offscreen tests)
- Tips: round, gauss, image tips (bundled and synthetic), release tail, one-surface display.
- Textures: all nine blend modes, soft and non-soft, strength dynamics, invert, brightness, contrast, neutral point, cutoff, offsets, scale. Parity matrix worst 2/255 (bound 4/255).
- Buildup: every dab composited in order; copied dab bytes in flight capped at 64 MB (`BUILDUP_INFLIGHT_CAP`). Nothing blocks on the GPU in the frame path.
- Erase: wash and buildup over existing paint. Parity worst 3/255 (bound 4/255).
- Colour blend modes: all 22 `ColorBlendMode`s except Erase, in wash and buildup. Worst 1/255 wash, 3/255 buildup (bound 4/255).
- Alpha lock on the active layer (wash and buildup, tail included).
- Layers: opacity, visibility, blend modes, masks, clipping (including a clipped active layer, which clips to its run base, and clipped layers below it). Above layers are one texture each.
- Layer edits with no stroke call `gpu_stroke::layers_changed`: settle, upload the active layer, drop the cache. Cost: a layer edit uploads the whole active layer, so opacity drags send one upload per event.
- Zoom offset fix.
- Preset sweep (`gpu_preset_sweep`, `/tmp/laya_gpu_sweep.txt`) was last run before the blend-mode and layer work. Its refused counts are stale; re-run before quoting them.

## Open
- CPU painting is not deleted yet. Previews, studio, scratch pad and recording still use CPU.
- GPU is still opt-in (`SKETCH_GPU=1`).
- Layer attribute changes rebuild the stack cache on each event.
- Log shows "renderer ready" built 4 times at startup. Cause not checked.
- Vector layers and mask editing stay on CPU.
- Above layers: not merged into one texture; empty-layer skip not done; bind groups still created per pass.
- Drawing tablet: untested.
- Ribbing on SK2-06: cause unproven (docs/known-issues.md).
- One-surface shadow is an approximation.
- Fallback path: not tried live. Under `SKETCH_GPU=1`, strokes that fall back to CPU show no release tail. Must be gone before merge.
- CPU rotated image tips are slower on this branch. Goes away with CPU painting deletion.

## Next, in order
1. Delete CPU painting.
2. Krita accuracy and gaps (mirroring, .gih, airbrush, masked brush; later sharpness, darken, mix, ribbon).
3. Vector layers.
4. Then Brush Studio.

## Rules
- Cheap subagents do edits. No merge or push without Ganesh's OK.
- Verify on screen before asking Ganesh to test.
- App auto-relaunches under tauri dev while workers edit; ask Ganesh to close it first.
