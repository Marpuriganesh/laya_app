# Status

Last updated: 2026-12-26.

## Start here next session
START HERE, in order (one thing at a time; deliver the user's UI asks first; no engine extras or undo unless asked):
1. Brush Studio.
2. Create/delete + tag subfolders in brush folders.
3. Tiled layers step 3+ (memory): `docs/plans/tiled-layers.md`.

First thing: the user's one test.
- Studio > Brush Tip > switch to Predefined, pick another tip, drag size, draw on pad (use Save New).
- Check SK2-01 2B Details shows 15 px. If it still shows 30, trace it (cause unknown).
- Check the Texture page on SK2-10.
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
DONE (unverified in app):
- Rust owns size, opacity, flow, spacing, all curve options, texture, and brush tip for .kpp (UI <-> Rust, save).
- Brush/Procreate sidebar split; drag sliders; tip and pattern pickers.
- Pad and previews painted by Rust.
- Independent stabilizers.
- Krita curve (flat ends, corners), tilt, drawing-angle offset, texture Multiply/Subtract math.
- .gih size.

NOT DONE:
- Name/tags still use the TS path.
- TS copy of the brush not yet deleted, so not yet one source of truth.
- Non-disk brushes still TS.
- Not painted yet: .gih, square/soft tips, spikes, density, randomness, vertical fade, image-tip colour options, 12 texturing modes.
- Brush blending mode not read from kpp.
- User says rotation looks wrong after 37e7963: get details, offer revert.
- SK2-14 TILT is in ~/Library/Application Support/krita/Sketch_V2_with_TILT.bundle. Ours is the plain one, which is the correct import.
- Precision and image-option Krita defaults and ranges unverified.

Older checks still not confirmed by hand:
- Brush Studio blank Dynamics section: fixed in code, not checked in the running app.
- Tile seams: gutter fix not checked at high zoom.
- Dots: sub-pixel footprint not checked on a real stroke.
- Stabilizer reopen: survives Studio Done and restart, not checked by hand.
- Pan and zoom: layer-based move, not checked for smoothness.
- Speed sensor: replays of Ink-1 and Ink-2 look different (Ink-2 no longer breaks into dashes). No Krita render to compare against, so "matches Krita" is unproven.
- Replay window-to-canvas check fails on every event in the two takes checked (about 600–800 px). Pre-existing; not investigated.
## Known open gaps
- Masking brush: not implemented.
- Airbrush: not implemented.
- Animated tips: not implemented.
- Tiling: steps 1–2 done; step 3 onward open (`docs/plans/tiled-layers.md`).
- Credits: third-party brush fixtures in `test-brushes/` (Ink Pro Artist, Krita default resources,
  inkT, WaterC) need attribution before release.

## Open items
- Moving average tuning.
- Cursor sometimes differs or disappears. Not investigated.
- Grab/pan lag: measure first, then one Metal texture with dirty rects.
- Krita stroke recorder plugin (idea).
- UI to add/remove tips and textures later.
- Blend modes: see `docs/plans/blend-modes.md`.
- Selection and transform (after the START HERE items; design for tiled layers). Source idea: PhotoCraft (https://github.com/storytold/photocraft, MIT OR Apache-2.0; compatible with our GPL-3.0-or-later if copyright/license notices and the Apache NOTICE are kept, and their name/logo are not used). Their code is CPU Rust (`crates/algo/src/selection*`, `transform*`) tied to their internal crates, so port the math into `crates/sketch_core` and write our own layer/UI glue. Not built or tested by us.
