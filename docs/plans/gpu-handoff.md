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

## Next, in order
1. Build-up.
2. Eraser.
3. Blend modes.
4. Layers.
5. Delete CPU painting.
6. Undo (tiles).
7. Krita accuracy and gaps (mirroring, .gih, airbrush, masked brush; later sharpness, darken, mix, ribbon).
8. Vector layers.
9. Then Brush Studio.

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
