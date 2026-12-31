# Known issues (sketch_app)

Minor items are fixed later. Compatibility gaps are being worked on. Krita comparison has never been done by image (see last row).

| Issue | How to see it | Status |
|---|---|---|
| Technical Pencil with Moving Average + opacity leaves some dots | Draw a stroke with Technical Pencil, Moving Average and opacity below 100%. Reported by Ganesh. | Not reproduced. Dab spacing checked, uniform. |
| ~~Moving Average stroke stops short of lift-off (~27 px)~~ | Fixed. On release the average is stepped forward with the pen held at the lift point, so the stroke ends on the pen position. Check with `crates/brush_lab/strokes/loops_120hz.json` (outputs in `test-brushes/_survey/stabilizer_release/`). Unit test: `release_reaches_lift_off_point`. | Fixed. |
| Pressure curve applied twice when size or opacity by pressure is on | Enable size/opacity by pressure on a built-in or Brush Studio brush. The curve is applied in `native_overlay.m` and again in engine `map_pressure`. | Open, minor. |
| Editing tip, curves or toggles in Brush Studio drops tilt/speed/distance sensors of a loaded `.kpp` | Load a `.kpp` with those sensors, change the tip or a curve in Brush Studio, then check the saved sensors. | Open, minor. |
| `native_overlay.m` duplicates the LUT index formula | Compare the LUT index code in `native_overlay.m` with the Rust side. | Open, minor (cleanup). |
| Stroke drawn while a picked brush is still loading uses the previous brush | Pick a brush and draw before loading finishes. | Open, minor. |
| Wash mode not ported | Turn on wash mode and compare with Krita. | Open, being worked. |
| Spacing minimum/axes and softness sensor differ from Krita | Compare spacing and softness sensor settings with Krita. See `docs/krita-parity.md`. | Open, being worked. |
| Fuzzy sensors (`fuzzy`, `fuzzystroke`) random values differ from Krita's | Set fuzzy on size or rotation and compare the spread of dabs with Krita. Distribution follows Krita (uniform in [-1, 1], additive, `KisDynamicSensorFuzzy.cpp:25-37`); exact values do not, because Krita draws from one sequential stream and this engine hashes (stroke seed, dab index, option). Stroke seed is the timestamp in `brush_commands.rs`; `sketch_native` and `brush_lab` default to 0 unless the stroke file sets `seed`. Not image-compared. | Partly fixed. |
| Rotation, scatter, airbrush partial or missing | Set these options and compare with Krita. Fuzzy is applied (see the fuzzy row). | Open, being worked. |
| Texture strength curve applied per dab | Use a brush with a texture strength curve (e.g. `c) SK2-05`) and compare the texture density with Krita. Not image-compared. | Partly fixed. |
| Curve evaluation rounds to 256 steps | Previously rounded to the nearest of 256 entries. Now interpolates linearly, as Krita does (`KisDynamicSensor.cpp:43`). Affects all curves by at most 1/255. | Fixed. |
| Texture modes 2, 3, 6-15 unsupported; DARKEN and OVERLAY formulas not verified | Use a texture with a Krita mode 2, 3 or 6-15 and compare with Krita. Numbering is verified (`KisTextureOptionData.h:29-45`). | Partly fixed. |
| Rotation curve unit verified only at strength 1 with one sensor | Compare a rotation curve at strength below 1 and with two sensors against Krita. Strength is now the constant of the whole result (`KisCurveOption.cpp:70`), unit-tested, not image-compared. | Partly fixed. |
| Add combine mode clamps the scaling result to [0, 1] | Krita does not clamp the sum; it clamps only to the strength min/max (default 0 to 1, `KisCurveOptionDataCommon.h:56-57`), which the loader does not carry. Matches Krita only while the sum stays at or below 1. | Open, minor. |
| Undo (parked: needs proper planning) | Undo is not designed yet. Do not start it without a plan. | Parked. |
| Non-square image tips sized differently from Krita | Use a non-square image tip and compare the dab size with Krita. | Open, being worked. |
| Never image-compared with Krita | Headless Krita scripting failed. HOME override is not honoured by Krita on macOS, so do not run Krita against the real profile. | Not done. |
| Size-by-direction brush (`y)_Texture_Splat.kpp`) leaves a dab-free gap at direction changes (brush_lab sweep, zigzag strokes) | Harness: `test-brushes/_tmp` sweep, xhatch scenario (zigzag, 12.5 px per event). Dab log: dab at 59 has diameter 1.0, next dab is 38.9 px away at event 62, which equals spacing 0.33 x the next dab's diameter 117.8. Likely cause: `stroke/trajectory.rs` `add_event` takes spacing from `spacing_fn(current_dab)` at each loop start, with the current call's direction (`engine.rs:210`), while `stroke/stepper.rs` carries the unused distance over. Not confirmed visually (scatter hides it) and no fix test yet. | Open, found by brush_lab sweep. Cause likely. |
| Single dab of 600 px costs 10 to 24 ms in release (`l)_Adjust_Color.kpp`, `b)_Airbrush_Soft.kpp`, `l)_Adjust_Dodge.kpp`) | Use the preset's own size (600 px) with any stroke; per-call time above the 8 ms budget only on those dabs. Cost looks proportional to dab area (unverified). Evidence `test-brushes/_evidence/adjust_color_xhatch_600px.png`. | Open, perf, low. Only very large brushes. |
