# Brush recording and replay (dev only)

## Record in the app (debug builds)
1. Open the brush debug panel (Brush Input Debugger). The Recorder section is at the top.
2. Press **Record**, draw, press **Stop**. Closing the panel does not stop recording.
3. Each take is written to `test-brushes/_recordings/<unix-ms>/` (git-ignored):
   - `strokes.json`: compact JSON, version 2. Pen events, views, brush configs and preset references.
   - `app.png`: the canvas at Stop, cropped to the painted area. `app_offset` and `app_size` in `strokes.json` place it.
   - `snapshot/<n>/`: each preset used in the take (`preset.kpp`) with its tip (`brushes/`) and pattern (`patterns/`).
4. A take is self-contained. Presets are read when loaded and copied once per take, so editing or deleting a
   library preset during or after a take does not change replay.
5. **Re-record** starts a new take that replaces the old folder when you press Stop. **Delete** removes one folder.

### Size limits
- Each distinct brush config, preset and view is stored once. Strokes refer to them by index.
- A view is logged only when the artboard rect or backing scale changes (zoom, pan, window resize).
- Each event carries its window point, canvas point, raw pressure, tilt and view index.
- A take stops itself at **5 minutes** or about **20 MB**. The list shows a notice for those takes.
- The list shows each take's total size.

### strokes.json (version 2)
- `event_fields`: the order of values in each event array: `phase, t, window_x, window_y, canvas_x, canvas_y,
  pressure_raw, tilt_x, tilt_y, view`.
- `views`: `[[artboard_x, artboard_y, artboard_w, artboard_h], backing_scale]`, in window points.
- `configs`: full effective engine brush config at pen-down (`config_to_json` in `sketch_core/src/brush/config_json.rs`).
  Scalars, enums, LUTs, stabilizers, tip/texture numbers and all dynamics curves are included.
  Tip and pattern pixels are not. They come from `snapshot/<n>/`.
- `presets`: `{id, name, file}`. `strokes`: `{seed, preset, config, events}`.

## Replay with brush_lab
The crate is `rust/engine/lab` (binary `brush_lab`). Run all commands from the repo root.

### Replay every recording (regression check)
```sh
# Render all takes and save the baseline once (local, git-ignored):
cargo run --manifest-path rust/engine/lab/Cargo.toml -- --replay-all --out test-brushes/_replay/baseline
# Later: replay again and compare each render.png with the baseline:
cargo run --manifest-path rust/engine/lab/Cargo.toml -- --replay-all --baseline test-brushes/_replay/baseline
```
- Arguments: `--replay-all [ROOT]` (default `test-brushes/_recordings`), `--out DIR` (default `test-brushes/_replay`),
  `--baseline DIR`. Output per take: `DIR/<unix-ms>/render.png`, `replay_report.json`, and `diff.png` when the
  render differs from the baseline (differing pixels red, the rest faded).
- Stdout lists one line per take: `N differ, max channel diff M`. The command exits 1 if any take fails to
  replay or differs from the baseline, and still prints every take.
- The compare is exact (no tolerance). Replay is deterministic: two runs give 0 differing pixels.
- Diff logic (`batch.rs`): sizes must match; `replay.rs::compare_pixels` counts pixels and max channel difference.

### Replay one take
```sh
cargo run --manifest-path rust/engine/lab/Cargo.toml -- --replay test-brushes/_recordings/<unix-ms>
```

Output goes to `<recording>/replay/` (or `--out DIR`): `render.png`, `replay_report.json`, and a stdout summary.
The summary has per-stroke pressure, dab count and dab range, the pixel difference from `app.png`, and the
window -> canvas check.

- Version 2 replays only from the take's own `snapshot/` and `configs`. The library is never read.
- The window -> canvas check uses the same formula as `native_overlay.m`, with each event's recorded view.
  An event whose canvas point is more than 0.05 px away, or has no view, is listed in `mismatches`.
- Legacy takes (no `version`) still replay with the library preset they name, and their `app.png` is compared whole.
  They have no views, so the mapping check reports `checked: 0`.
- Optional: `--brushes DIR` and `--patterns DIR` apply to legacy takes only.

## Known differences between replay and the app
- Pressure: the recording stores the OS pressure before the LUT. The replay applies the recorded LUT and the
  mouse fallback (`<= 0.001` becomes 1.0). A pen reporting exactly 0 differs.
- One engine per stroke on a shared canvas. The app keeps one engine; persistent engine state across strokes may differ.
- Window points are in points, so the mapping check does not cover backing-scale pixel rounding.
- Recordings start only in debug builds (`cargo tauri dev`); release builds refuse Start.

## Current status of local recordings (as of baseline)
- 7 takes: 2 legacy (no preset recorded, fail to replay), 2 version-2 takes whose `app.png` does not match the
  recorded canvas (fail the app compare), 3 replay cleanly. Those 3 are the baseline.
- The window -> canvas check reports mismatches on every version-2 event (max error hundreds of px). Not investigated yet.
- Coverage gaps: max pressure ~0.79 (never near 1.0); tilt_y always negative and tilt_x in 0..0.38; one stroke
  per recording at most; no mouse-only takes, erasers or tilt-only variation.
