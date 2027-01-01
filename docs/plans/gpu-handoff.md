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

## Next, in order
1. Port round and image tips to GPU.
2. Then textures, build-up, eraser, blending, layers.
3. Delete CPU pixel painting only after all of the above work.
4. Then undo (tiles).
5. Then Krita gaps: mirroring, .gih, airbrush, small blend/texture/sensor gaps, masked brush. Later: sharpness, darken, mix, ribbon.
6. Then Brush Studio.

## Open
- Drawing tablet: untested.
- GPU paints only one visible layer on white paper (SK2-04/06).
- Ribbing on SK2-06: cause unproven (docs/known-issues.md).
- Full CPU painting path benchmark: required before merge.
- One-surface shadow is an approximation.
- Fallback path: not tried live.

## Rules
- Cheap subagents do edits. No merge or push without Ganesh's OK.
- Verify on screen before asking Ganesh to test. Screen recording permission is missing for screencapture.
- App auto-relaunches under tauri dev while workers edit; ask Ganesh to close it first.
