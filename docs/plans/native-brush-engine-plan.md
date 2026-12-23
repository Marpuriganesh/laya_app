# Plan: Native Brush Engine Rewrite (saved for continuation)

Status: DRAFT, awaiting answers to the open questions below. Nothing has been changed yet.

## Context
- Current branch: `native-rust-canvas` (matches origin, 6b4dc6b).
- `main` (local) is stale. `origin/main` is at f38edd2.
- Branches `feature/brush-scratchpad-poc` was deleted (local and remote). Its last commit was `d53c125`, recoverable with `git branch scratchpad-recovery d53c125`.
- Remote URL changed to `https://github.com/Marpuriganesh/laya_app.git`.
- Scope: native macOS (Tauri + AppKit) only. iPad and web are out of scope.
- Priority 1: a proper, working brush engine in Rust (`crates/sketch_core`).

## Existing code (brush engine)
- `crates/sketch_core/src/brush/`: `engine.rs` (PixelBrushEngine), `blitter.rs`, `rasterizer.rs`, `tip.rs`, `texture.rs`, `dynamics.rs`, `blend.rs` (about 30 blend modes), `resource.rs` (.gbr and .pat parsers), `config.rs`, `canvas.rs`, `rect.rs`.
- `crates/sketch_core/src/stroke/`: `moving_average.rs`, `pull_string.rs`, `trajectory.rs`, `stepper.rs`, `event.rs`.
- Bridges: `src-tauri/src/brush_commands.rs`, `native_overlay.m`.
- TypeScript side is large and mostly UI or debug scaffolding (brush studio, debug panel, telemetry store). Web/wasm bridge is out of scope.

## Steps
1. Create branch `rewrite/native-brush-engine` from `native-rust-canvas`. Keep `main` and `native-rust-canvas` as reference.
2. Freeze scope to native. Remove the web/wasm target (`crates/sketch_core/src/wasm.rs`, `src/engine/wasm/`, wasm-pack setup) and iPad/iOS artifacts (`.github/workflows/build-ipados.yml`, iOS icons). Only after confirmation.
3. Define a small engine contract in Rust: `BrushSettings`, `DabInput` (position, pressure, tilt, velocity), and a `begin_stroke` / `paint_to` / `end_stroke` surface.
4. Rebuild in layers, each with Rust tests:
   a. Dab mask generation (round tip, hardness falloff, spacing).
   b. Spacing and stepping along the spline (reuse `trajectory.rs` and `stepper.rs` if they pass tests).
   c. Dynamics (pressure, tilt, velocity), simplified to what is used.
   d. Blitter and blend modes (normal, multiply, screen first).
   e. Texture and tip (reuse `tip.rs`, `texture.rs`, `resource.rs` behind the new interface).
5. Golden-image test for a fixed stroke to catch regressions.
6. Rewire `src-tauri/src/brush_commands.rs` to the new contract.
7. Cut the TS shell to a thin layer (input, brush picker, a few sliders, overlay).
8. Update `AGENTS.md` and `.agents/rules/canonical_rust_core.md` to native-only. Merge them into one file, remove web/PWA/Vitest/wasm rules, and keep the Rust-first rule and the `data-native-ui` overlay rules.
9. Reconcile MCP configs (`.agents/mcp_config.json`, `.pi/mcp.json`, `~/.pi/agent/mcp.json`). Rotate the plaintext `VECTORCRAFT_CONTROL_TOKEN` in `~/.pi/agent/mcp.json`.

## Verification
- `cargo test --manifest-path crates/sketch_core/Cargo.toml`
- `cargo check --manifest-path src-tauri/Cargo.toml`

## Open questions (not yet answered)
1. Branch name `rewrite/native-brush-engine`: OK?
2. Base branch: `native-rust-canvas` (keeps code) or `main`?
3. Remove web/wasm and iPad parts now, or only stop building them?
4. V1 brush features: round tip, pressure size/opacity, spacing, smoothing. Texture, `.gbr` tips, and blend modes in v1?
5. Keep the TS UI shell, or drop it and focus on Rust plus the Tauri bridge?
6. OK to update `AGENTS.md` and save the memory notes?
7. Keep the lucide-figcraft skill?

## Memory notes to save (only after approval)
- sketch_app is native macOS only for now. iPad and web are out of scope.
- Brush rewrite lives on `rewrite/native-brush-engine`.
- `AGENTS.md` was rewritten to be native-only.

## Related decision (this session)
- Plan mode: replacing local `~/.pi/agent/extensions/plan-mode/` with npm `@narumitw/pi-plan-mode`. The local folder is moved to `~/.pi/agent/extensions-backup/plan-mode/`, not deleted.
