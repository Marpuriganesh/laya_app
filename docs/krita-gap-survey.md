# Krita gap survey (paintbrush engine)

Survey only: no source code changed. Generated from the local bundles in `test-brushes/` (git-ignored).

## Status after the fuzzy and texture-strength change

Rows marked **done** below were applied in `crates/sketch_core` (fuzzy per dab and per stroke on size, rotation, ratio, spacing, opacity, flow, softness and texture strength; texture strength curve per dab). The counts in the table are the survey's original numbers. Only 3 brushes were re-run after the change (`d)_Ink-4_Pen_Rough`, `c) SK2-05`, `c) SK2-01`): their ignored settings dropped from 1, 3 and 2 to 0, 1 and 1. The other brushes were not re-surveyed.

## Method

- Imported all 7 inputs (4 bundles, 3 `.kpp`) with the app's `preset_import::import_file`, through a survey-only harness at `test-brushes/_survey/harness`.
- Result: 177 presets, 91 brushes, 88 patterns imported. 0 import warnings, 0 import errors.
- Ran every preset through `brush_lab` with `strokes/line_ramp.json` (pressure ramp 0.1 to 1.0).
- 134 presets use `paintbrush` and ran. 43 use unsupported engines and were refused (not painted).
- 0 runtime errors or stderr output.
- **39 of 134 paintbrush presets (29%) load with nothing ignored.**
- Counts come from `ignored_settings` in each `report.json`, grouped by normalised message family. A brush can appear in several rows.

## Gap table (sorted by brushes affected)

| Brushes | Normalised message | Examples | Bundles | Effort | Where in sketch_core |
|---:|---|---|---|---|---|
| 43 | Engine not supported (refused, not run): colorsmudge 20, spraybrush 5, deformbrush 3, filter 2, mypaintbrush 2, sketchbrush 2, and 9 singles | c) SK2-11 Stump 01 Grain; c) SK2-12 Stump 02 Fibers; c) SK2-15 Waxy ColPen | all | hard (per engine) | new engine module; `brush/preset_load.rs` `unsupported_engine` path |
| 31 | Tip `.gih` not supported (shown as round) | c) SK2-01 2B Details; c)_Pencil-4_Soft; inkP 04 Dip Pen Big | Ink_Pro, Krita_4, Sketch_V2, inkT | hard (GIH multi-tip/selection decoder) | `brush/preset_files.rs` tip loading; `brush/preset_load.rs` `apply_image_tip` |
| 0 | **done.** Texture strength curve applied per dab (was 28 ignored) | c) SK2-01; c) SK2-02; c) SK2-03 | Ink_Pro, Krita_4, Sketch_V2, inkT, j) WaterC | done (`BrushDynamicsConfig::texture_strength`, `engine.rs` texture block) | `brush/preset_load.rs` `build_dynamics`; `brush/engine.rs` |
| 0 | **done.** Rotation: fuzzy sensor (was 24) | d)_Ink-4_Pen_Rough; inkP 03; inkT 02 | Ink_Pro, Krita_4, inkT | done (`brush/fuzzy.rs`, `PropertyDynamicsConfig::evaluate_rotation_turns`) | `brush/preset_load.rs` `engine_sensor` |
| 0 | **done.** Size: fuzzy sensor (was 23) | c) SK2-05; c) SK2-13; inkP 01 | Ink_Pro, Krita_4, Sketch_V2, inkT, j) WaterC | done (`brush/fuzzy.rs`) | `brush/preset_load.rs` `engine_sensor` |
| 16 | Scatter option not implemented | c)_Pencil-1_Hard; c)_Pencil-2; inkP 01 | Ink_Pro, Krita_4, inkT, j) Spread | hard (jitter + random seed) | `brush/engine.rs` dab placement; `preset_load.rs` `note_unapplied` |
| 10 | Airbrush mode not implemented | c) SK2-09; c) SK2-10; inkT 02 | Krita_4, Sketch_V2, inkT, j) WaterC x3 | medium (rate-based dab emission) | `brush/engine.rs`; flag read in `brush/kpp/read.rs` |
| 8 | Texture blend mode not supported: Krita 2, 3, 6-15 (lightness, gradient, dodge/burn, hard mix, height). Krita 0, 1, 4, 5 now mapped (numbering verified, KisTextureOptionData.h:29-45) | inkP 17; inkP 18; inkP 20 | Ink_Pro, inkT | hard for the rest (no engine mode); 2 and 3 are lightness/gradient maps | `brush/preset_load.rs` `texture_blend_mode` |
| 5 | Pattern file missing from bundles (not an engine gap) | f)_Dry_Roller; g)_Dry_Brushing | Krita_4 | n/a (asset not in the bundles) | none |
| 4 | Tip `.svg` not supported (shown as round) | inkT 14; inkT 15; inkT 16 | Krita_4, inkT | hard (no SVG rasteriser) | `brush/preset_files.rs` tip loading |
| 0 | **done.** Rotation: fuzzystroke sensor (was 3) | c) SK2-03; c) SK2-06; c) SK2-07 | Sketch_V2 | done (`FuzzyDab::per_stroke`) | `brush/preset_load.rs` `engine_sensor` |
| 3 | Ratio curve on image tip: Krita applies it (`kis_qimage_pyramid.cpp:136`, `kis_dab_shape.h:37`); engine still does not | c) SK2-08; inkP 17; inkT 02 | Ink_Pro, Sketch_V2, inkT | medium (stretch image tip by ratio) | `brush/preset_load.rs` `build_dynamics` |
| 0 | **done.** Ratio: fuzzy sensor (was 2) | inkP 11 Gaps; t)_Shapes_Square | Ink_Pro, Krita_4 | done | `brush/preset_load.rs` `engine_sensor` |
| 2 | Tip file missing from bundles (not an engine gap) | inkP 23; inkT 04 | Ink_Pro, inkT | n/a | none |
| 0 | **done.** Spacing: fuzzy sensor (was 2) | inkT 05; y)_Texture_Spray | Krita_4, inkT | done (spacing reads the same dab index as the dab it leads to) | `brush/preset_load.rs` `engine_sensor` |
| 1 | Size: pressurein sensor not supported | c) SK2-05 | Sketch_V2 | medium (define pressure-in mapping) | `brush/preset_load.rs` `engine_sensor` |
| 0 | Ratio curve strength 0.52 (now the property constant, as Krita does) | c) SK2-14 | Sketch_V2 | done | `brush/preset_load.rs` `apply_curve_strength` |
| 1 | Size combine mode 4 (difference) not supported | inkP 18 | Ink_Pro | medium | `brush/preset_load.rs` `combine_mode` |
| 1 | Softness: time sensor not supported | j)_Waterpaint_Hard_Edges | Krita_4 | medium (needs elapsed-time input) | `brush/preset_load.rs` `engine_sensor` |
| 0 | Rotation curve strength 0.19 (now the property constant, so 2+ sensors also work) | j)_Waterpaint_Soft_Edges | Krita_4 | done | `brush/preset_load.rs` `apply_curve_strength`; `brush/dynamics.rs` `evaluate_rotation_turns` |

## False or doubtful warnings

- **Fixed: `inkP 03 Dip Pen Small`** reported "scatter 0.00 is not supported". Krita scatter jitter is diameter × strength (`KisScatterOption.cpp:34-40`), so 0 scatters nothing. `note_unapplied` now skips strength 0. Unit test: `checked_scatter_with_zero_strength_is_not_reported`.
- **Checked and real (not false):** the 7 texture-strength cases with an empty `Texture/Strength/Sensor` (e.g. inkP 01, c)_Pencil-5). `UseSameCurve=true` means Krita uses `commonCurve`, so the warning is correct.
- **Wrong reason, now corrected:** "ratio curve is not applied: image tips have no aspect ratio" (3 brushes). Krita does apply ratio to image tips (`kis_qimage_pyramid.cpp:136` uses `scaleY = scale × ratio`, `kis_dab_shape.h:37`). The engine still does not apply it, so the warning now says that. Fix is medium (image tip stretching), not done.

## Krita source

Read-only tree: `/Users/ganeshmarpuri/development/krita-brush-engine-extraction/.krita-ref`. Used for the corrections above: `KisCurveOption.cpp`, `KisRotationOption.cpp`, `KisScatterOption.cpp`, `KisTextureOptionData.h`, `kis_qimage_pyramid.cpp`. `/Users/ganeshmarpuri/krita` holds brush files, not source.

## Reproduce

Harness and outputs: `test-brushes/_survey/` (harness, `import_log.txt`, `out/`, `aggregate.py`, `group.py`, `check.py`).
