# Krita parity status (native brush engine)

Reference: Krita v6.0.5, commit 1706bc8 (the installed Krita 5.3.5 reports this commit).
"Ported" means the Rust code follows the Krita source. It does not mean the output has been
compared against Krita images. Krita claims are "visually close", not pixel-exact.

| Behaviour | Ours | Status |
|---|---|---|
| Tip edge falloff (auto brush) | `brush/krita_mask.rs`: `KritaCircleMask`, ports `valueAt` / `setScale`. `fade = 1 - softness`, no softness scalar. | Ported. Not yet image-compared against Krita. |
| AA sample placement | Supersample grid centred on the pixel: offsets `(s + 0.5) / n - 0.5`, 3x3 for dabs under 10 px. | Assumption. Krita's centre convention is not verified. |
| Opacity / flow accumulation | Applied per dab. | Differs. Krita wash mode uses alpha-darken, not ported. |
| Spacing | Minimum 1 px, circular. | Differs. Krita uses a 0.5 px minimum and per-axis spacing when not isotropic. Not ported. |
| Sensor curves | Present in `brush/dynamics.rs`. | Not audited in detail. |
| Texture strength, Multiply / Subtract | Per the v5.2.16 reading. | Differs. Must be rechecked against v6.0.5. |
| Softness sensor semantics | No softness scalar on the fade coefficient. | Differs. Krita divides the fade coefficient by `max(0.01, softness)`. Not ported. |

Notes:
- Krita stores transparency and alpha is `255 - transparency`. We match that.
- The 6x6 supersample branch is unreachable from `render_auto_brush`, because the radius clamp
  keeps `w >= 1`. It is kept to match Krita and covered by a unit test of `supersample_factor`.
- Tip falloff, AA and supersampling have unit tests in `krita_mask.rs`. Nothing else is claimed verified.
