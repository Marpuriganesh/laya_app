# Brush recording and replay (dev only)

## Record in the app (debug builds)
1. Open the brush debug panel (Brush Input Debugger). The Recorder section is at the top.
2. Press **Record**, draw, press **Stop**. Closing the panel does not stop recording.
3. Each take is written to `test-brushes/_recordings/<unix-ms>/` as `strokes.json` (raw pen samples,
   per-stroke settings and seed) and `app.png` (the canvas at Stop). The folder is git-ignored.
   Start on an empty canvas so `app.png` shows only the recorded strokes.
4. In the list: **Re-record** starts a new take that replaces the old folder when you press Stop
   (the old folder is kept until the new one is saved). **Delete** removes one folder after inline confirmation.

## Replay with brush_lab (one command)
Run from the repo root:

```sh
cargo run --manifest-path crates/brush_lab/Cargo.toml -- --replay test-brushes/_recordings/<unix-ms>
```

Output goes to `<recording>/replay/`: `render.png`, `replay_report.json`, and a stdout summary with
per-stroke raw pressure range, dab count, dab diameter/opacity range, and the pixel difference from `app.png`.
Optional: `--out DIR`, `--brushes DIR` (default `resources/brushes`), `--patterns DIR` (default `resources/patterns`).

## Known differences between replay and the app
- Pressure: the recording stores the OS pressure before the LUT. The replay applies the recorded LUT and the
  mouse fallback (`<= 0.001` becomes 1.0) without knowing whether the device was a tablet, so a pen reporting exactly 0 differs.
- One engine per stroke on a shared canvas. The app keeps one engine; persistent engine state across strokes may differ.
- Only size, opacity, flow, stabilizers, LUT and dynamics overrides are replayed. Other settings changed through
  the UI and not listed here are taken from the preset file.
- Brush presets are read from the app's preset folder at the path recorded in `strokes.json`.
- Recordings start only in debug builds (`cargo tauri dev`); release builds refuse Start.
