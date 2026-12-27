# Status

Last updated: 2026-12-26.

## Start here next session
1. Brush Studio is not built from the loaded .kpp brush. Two sources of truth: TS preset listing vs Rust engine.
   Tip shape shows "auto" for image tips; textures and many Krita settings are missing or not reflected.
   Plan: Studio reads ALL settings for a kpp from a Rust DTO of the loaded file, writes edits back only through Rust,
   and shows Krita's names (Texture, not Grain).
2. Stabilizer UI: replace the controls with one dropdown: Off / Moving average / Pull string (exclusive modes).
   Moving average window (~1050 ms) shrinks loops badly; lift-off catch-up draws straight spikes
   (recording `test-brushes/_recordings/1798300666358`). Lower range and default; review release tail against Krita.
   Saved-as-new brush may lack the stabilizer: verify.
3. Cursor sometimes differs or disappears. Not investigated.
4. Canvas: tiles were removed (6e4adde). Proper fix: one Metal texture with dirty-rect updates. Verify on screen.
5. Verify every UI fix by clicking in the running app, not only with unit tests.

## Fixed today
- Erase presets (`CompositeOp=erase`) load as the Erase blend: the eraser removes paint.
- Brush Studio Dynamics section no longer goes blank for presets with partial sensors.
- Pressure smoothing defaults to 0. The stabilizer survives Studio Done and app restart.
- Tile seams: each tile image has a 2 px gutter; frames snap to device pixels.
- Sub-pixel dabs paint a one-pixel footprint (Krita minimum brush), not dots.
- Pattern from RGBA composites over white with Krita gray weights (fixes blank Dithering).
- Krita Scatter ported: per-dab seeded offset, X/Y axes, sensor curves.
- Canvas is a grid of 256 px tile layers; pan and zoom move the paper layer, not the pixels.
- Speed sensor ports Krita's speed smoother. Speed is in window points, with Krita's 30 px/ms max.
- src-tauri test fixtures compile again (missing `erase` field).

## Unverified on screen
- Brush Studio blank Dynamics section: fixed in code, not checked in the running app.
- Tile seams: gutter fix not checked at high zoom.
- Dots: sub-pixel footprint not checked on a real stroke.
- Stabilizer reopen: survives Studio Done and restart, not checked by hand.
- Pan and zoom: layer-based move, not checked for smoothness.
- Speed sensor: replays of Ink-1 and Ink-2 look different (Ink-2 no longer breaks into dashes).
  No Krita render to compare against, so "matches Krita" is unproven.
- Replay window-to-canvas check fails on every event in the two takes checked (about 600–800 px).
  Pre-existing; not investigated.

## Known open gaps
- Masking brush: not implemented.
- Airbrush: not implemented.
- Animated tips: not implemented.
- Tiling: steps 1–2 done; step 3 onward open (`docs/plans/tiled-layers.md`).
- Credits: third-party brush fixtures in `test-brushes/` (Ink Pro Artist, Krita default resources,
  inkT, WaterC) need attribution before release.

## Open items
- Tilt check for 'SK2-14 Flat ColPen TILT' (file not yet imported). Plan: import, verify Studio curves, record upright and tilted strokes and log tilt/size/ratio/angle, fix only the wrong stage, replay, user pen test.
- User reports rotation looks wrong after commit 37e7963. Offer to revert; need details.
- Missing texture modes.
- Procreate-style tilt later.
- Moving average tuning.
- Grab/pan lag: measure first, then one Metal texture with dirty rects.
- Tiled layer storage: step 3 onward (`docs/plans/tiled-layers.md`).
- Krita stroke recorder plugin (idea).
- Brush folders with tag subfolders (agreed, after Studio test). Verify bundle tags are saved.
- UI to add/remove tips and textures later.
- Blend modes: see `docs/plans/blend-modes.md`.
- Selection and transform (after Brush Studio, create/delete + tag subfolders, and tiles; design for tiled layers). Priority: 1 Brush Studio, 2 create/delete + tag subfolders, 3 tiles, then selection and transform. Source idea: PhotoCraft (https://github.com/storytold/photocraft, MIT OR Apache-2.0; compatible with our GPL-3.0-or-later if copyright/license notices and the Apache NOTICE are kept, and their name/logo are not used). Their code is CPU Rust (`crates/algo/src/selection*`, `transform*`) tied to their internal crates, so port the math into `crates/sketch_core` and write our own layer/UI glue. Not built or tested by us.
