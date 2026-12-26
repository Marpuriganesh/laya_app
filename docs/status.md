# Status

Last updated: 2026-12-26.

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
