# Krita-style brush presets and persistence

## Goal

Brush settings survive restarts and brush switching the way they do in Krita. Saved brushes are real `.kpp` files, and Zustand is the only place live brush state is held.

## Non-Goals

- ABR import, and new rendering engines (color smudge, MyPaint).
- Separate remembered size and opacity for eraser mode.
- Tag management, version history UI, `.bundle` export.
- Native scratchpad and WASM removal (the next tasks after this one).

## Changes

### Order of work
Commit the pending smoothing and centring changes first. Then do, each as its own commit: (1) `.kpp` reader/writer, (2) preset storage, (3) store and engine rewiring, (4) UI, locks, detached windows.

### `.kpp` in Rust
- Start by dumping the XML of several real presets from `~/Library/Application Support/krita` (pen, pencil, eraser, textured, predefined tip, bundle entry). Take parameter names, units and the tip definition from these files, not from the current TypeScript parser, which looks for generic names.
- Reader and writer live in `sketch_core/src/brush/kpp/`, behind a Cargo feature that only the Tauri crate enables. Use `quick-xml` and `flate2`; `.bundle` unzipping (`zip`) stays in `src-tauri`.
- **Round-trip rule:** keep the original XML, thumbnail and embedded resources. Saving rewrites only parameters Laya understands *and* the user changed. Everything else is written back untouched.
- Laya-only values (smoothing, tags, anything with no Krita equivalent) go in `laya_*` parameters.
- Import and save map the same set: name, tip, size, spacing, opacity, flow, hardness, scatter, airbrush, dynamics curves and sensors, texture.
- Remove the TypeScript `.kpp`, bundle, zip and inflate parsers once the Rust path replaces them.

### Storage
- Presets live in `<app data>/resources/presets/*.kpp`. A preset's ID is its file name; renaming changes only the display name.
- The four built-in brushes are written there on first run only, so overwritten or deleted ones stay that way.
- Overwrite writes atomically (temp file, then rename) and first copies the old file to `presets/.history/`. Delete moves the file to `presets/.deleted/`.
- Importing `.kpp` or `.bundle` copies presets into that folder, and their tips and patterns into `resources/brushes` and `resources/patterns`. Identical files are skipped; different files with the same name get a numeric suffix.
- A missing tip or pattern falls back to a round tip or no texture, shows a warning on the brush, and keeps the reference in the file.
- Non-pixel engines are imported and labelled "unsupported", draw with an approximate pixel brush, and keep their XML.
- An unreadable file is skipped with a warning and never rewritten.

### State (Zustand)
- `brush_store` holds `saved[id]` (from disk), `tweaks[id]` (full working copy), `activePresetId`, `locks` and `temporarilySaveTweaks`.
- Effective settings = `tweaks[id] ?? saved[id]`, with locked values laid over the top.
- One `updateSettings(patch)` action serves every control. A brush is "modified" when its working copy differs from the saved one, for any setting including smoothing.
- Remove the other copies: brush fields mirrored into `useDocumentStore`, preset state inside `DrawingAppEngine`, the dynamics panel's local state, and the `localStorage` preset storage.
- The engine only consumes effective settings. One `rust_brush_apply_preset` command replaces the separate config, smoothing, tip, pattern and dynamics calls, so a switch applies all at once. The WASM preview pad is fed from the same effective settings.
- Color, blend/eraser mode and the pressure curve stay global, outside presets.

### Behavior
- Temporary tweaks on (default): tweaks survive brush switching and are discarded on quit. Off: switching away discards them.
- **Overwrite** saves the working copy. **Save New** creates and selects a new preset, leaving the original unchanged. **Reload** drops tweaks. Rename and Delete are available in the library.
- Brush Studio edits apply live as tweaks. Overwrite, Save New and Reload replace its draft, Apply and Cancel flow.
- The last used brush is restored at launch. It, the locks and the tweaks toggle are stored in the app settings file, replacing the unused brush fields there.

### Locks
- Padlocks on: size, opacity, flow, spacing, tip, each dynamics section, texture and smoothing.
- Locking captures the current value, which then applies to every brush. Editing a locked value updates the lock and does not mark the brush modified.
- Unlocking shows the preset's own value again. Saving a preset never writes a locked value into it.

### Detached windows
The main window owns brush state and disk writes. Detached panels send store actions and receive state snapshots, replacing the current per-field brush messages.

## Rollback / Recovery

- Trigger: saved brushes load wrong or files get damaged.
- Recovery: revert the phase's commit; restore files from `presets/.history/` or `.deleted/`.
- Recovery check: the restored `.kpp` opens with its previous settings. Krita's own folder is only ever read.

## Verification

- Rust tests on small hand-written fixtures: unchanged load and save keeps the XML parameters identical; editing one value changes only that one; zero, negative, out-of-range, truncated and non-PNG input return errors or clamp without panicking.
- Opt-in Rust test over a local Krita folder (`LAYA_KPP_DIR`): every preset parses and round-trips. Third-party brushes are not committed.
- Vitest with an in-memory repository: tweaks across switching with the toggle on and off, overwrite, save new, reload, lock and unlock, saving while locked.
- Manual: overwrite a built-in, restart, settings persist; tweak, restart, saved values return; import a bundle, restart, brushes and textures remain; a brush saved in Laya imports into Krita with its settings intact; detached panel stays in step.
- `cargo test` for `sketch_core` passes, `cargo check` for `src-tauri` has 0 warnings, `pnpm test` and `tsc -b` pass.

## Assumptions

- Brushes previously saved in `localStorage` are not migrated (their image data is likely damaged). The old key is left in place, so nothing is destroyed.
- Krita behavior described here comes from general knowledge, not checked against its source or docs. The real preset files settle the file format.
- Smoothing stays per brush, which differs from Krita; Krita ignores the `laya_*` values, and whether it keeps them when re-saving is untested.

## Status

Phase 1 (`.kpp` reader/writer) is done, in `crates/sketch_core/src/brush/kpp/`. Phase 2 (storage: `preset_store.rs`, `preset_import.rs`, built-ins in `resources/presets/`) is written but not wired into the app. Phase 3 is split: 3a (Tauri commands `rust_preset_*`) is done; 3b (one Zustand brush store) and 3c (engine takes settings only from it) are next. Phase 4 is not started.

For 3b: the list command sends thumbnails inline (may be slow with many presets), and does not send textures or multi-sensor dynamics.

Known gap: a renamed tip or pattern on import is only warned about.

It uses `roxmltree` instead of `quick-xml`, and is left out of wasm builds by target instead of a Cargo feature.

Both open items are done:
1. Saving parses the preset XML once and applies all edits in one pass.
2. Bytes that are not UTF-8 are kept in memory as private-use stand-ins (`kpp/text.rs`) and written back unchanged; the UI shows them as Latin-1. Renaming such a preset writes the new name as UTF-8. Not yet checked by importing a re-saved file into Krita.

Check against real presets (622, about 5 minutes in a debug build; add `--release` to speed it up):
`LAYA_KPP_DIR=<folder with unzipped presets> cargo test --manifest-path crates/sketch_core/Cargo.toml real_presets -- --ignored --nocapture`
