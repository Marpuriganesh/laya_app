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
| Rotation, fuzzy, scatter, airbrush partial or missing | Set these options and compare with Krita. | Open, being worked. |
| Texture modes 2, 3, 6-15 unsupported; DARKEN and OVERLAY formulas not verified | Use a texture with a Krita mode 2, 3 or 6-15 and compare with Krita. Numbering is verified (`KisTextureOptionData.h:29-45`). | Partly fixed. |
| Rotation curve unit verified only at strength 1 with one sensor | Compare a rotation curve at strength below 1 and with two sensors against Krita. | Partly fixed. |
| Undo (parked: needs proper planning) | Undo is not designed yet. Do not start it without a plan. | Parked. |
| Non-square image tips sized differently from Krita | Use a non-square image tip and compare the dab size with Krita. | Open, being worked. |
| Never image-compared with Krita | Headless Krita scripting failed. HOME override is not honoured by Krita on macOS, so do not run Krita against the real profile. | Not done. |
