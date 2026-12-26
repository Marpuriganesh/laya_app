# Krita parity status (native brush engine)

Reference: Krita v6.0.5, commit 1706bc8 (the installed Krita 5.3.5 reports this commit).
"Ported" means the Rust code follows the Krita source. It does not mean the output has been
compared against Krita images. Krita claims are "visually close", not pixel-exact.

| Behaviour | Ours | Status |
|---|---|---|
| Tip edge falloff (auto brush) | `brush/krita_mask.rs`: `KritaCircleMask` (id `default`), ports `valueAt` / `setScale`. `fade = 1 - softness`, no softness scalar. `brush/krita_gauss_mask.rs`: `KritaGaussMask` (id `gauss`), erf profile with the 1 px AA fade. Preset `antialiasEdges` is honoured. | Ported. Not yet image-compared against Krita. Curve mask (id `soft`) is not ported: drawn as a circle and reported as ignored. Rect shape (`type="rect"`) is not ported. |
| AA sample placement | Krita scalar applicator: sub-samples at offsets `s / n` from the pixel centre (not centred, so a 3x3 AA dab's coverage sits ~1/3 px up-left). 3x3 for dabs under 10 px, 6x6 under 1 px. | Ported from `kis_brush_mask_scalar_applicator.h`. Not image-compared. |
| Opacity / flow accumulation | Applied per dab. | Differs. Krita wash mode uses alpha-darken, not ported. |
| Spacing | Minimum 0.5 px (`MIN_DISTANCE_SPACING`), applied in the trajectory stepper. Dynamic size floors at 0.01 px (`checkSizeTooSmall`), not 1 px. Circular only. | Ported for the minimums. Per-axis (non-isotropic) spacing not ported. |
| Sensor curves | Present in `brush/dynamics.rs`. | Not audited in detail. |
| Texture strength, Multiply / Subtract | Per the v5.2.16 reading. | Differs. Must be rechecked against v6.0.5. |
| Softness sensor semantics | No softness scalar on the fade coefficient. | Differs. Krita divides the fade coefficient by `max(0.01, softness)`. Not ported. |

Notes:
- Krita stores transparency and alpha is `255 - transparency`. We match that.
- The 6x6 supersample branch is reached by dabs under 1 px wide. Krita does not floor the ellipse at 1 px,
  so sub-pixel dabs keep their size. A 0.5 px dab is covered by a unit test.
- Tip falloff, AA and supersampling have unit tests in `krita_mask.rs`. Nothing else is claimed verified.
