# Agent Guidelines: Native Drawing App (macOS)

Scope: native macOS (Tauri + AppKit) only. iPad and web are out of scope for now.

## Goal
Brush engine that is compatible with Krita's Pixel brush engine, so Krita brush settings give visually similar strokes. ABR import comes later.

## Rust-first rule (mandatory)
- Drawing, raster, blending, brush dynamics, and texture logic live only in `crates/sketch_core`.
- Never implement these in TypeScript. The native app bypasses the JS/WebKit pipeline while drawing, so JS logic would silently do nothing.

## Implementation order for drawing features
1. `crates/sketch_core/src/brush/` (Rust): the math and data types. Verify with `cargo test --manifest-path crates/sketch_core/Cargo.toml`.
2. `src-tauri/src/brush_commands.rs`: expose settings through Tauri commands and DTOs. Verify with `cargo check --manifest-path src-tauri/Cargo.toml`.
3. `src/` (TypeScript UI): UI state, controls, and previews only. Never a second drawing implementation.

## Krita settings
- Krita vocabulary (size, spacing, hardness, flow, opacity) lives in `crates/sketch_core/src/brush/krita_pixel.rs`.
- Hardness maps to engine softness as `softness = 1 - hardness`.
- The dab falloff is not yet verified against Krita. Treat any Krita claim as "visually close", not pixel-exact.

## Code style
- One function, one job. Keep functions short.
- No hidden global state. Pass data explicitly.
- Clear names (`strokePoint`, `pixelBuffer`), not `pt` or `buf`.
- Explain non-obvious math in comments: the formula and why it is used.

## Verification before finishing
- `cargo test --manifest-path crates/sketch_core/Cargo.toml` passes.
- `cargo check --manifest-path src-tauri/Cargo.toml` passes with 0 warnings.
- New Rust functions have unit tests, including zero, negative, and out-of-range inputs.

## UI rules (native overlay)
- Icons come from `lucide-react` only, with an `aria-label` or `title` on icon-only buttons.
- Floating panels and menus must have `data-native-ui="<id>"` or `role="menu|dialog|listbox|combobox"`, and call `triggerNativeUiRectsSync()` when opened or closed.
- Floating panels stop pointer propagation (`onPointerDown={(e) => e.stopPropagation()}`) and use `overflow-hidden` so overflowing rects don't block painting.
- Keep layouts fluid (`w-full`, `max-w-full`). No rigid pixel widths in narrow popovers.

## Legacy (not in use)
- `crates/sketch_core/src/wasm.rs` and `src/engine/wasm/` are web-only. They will be removed in a separate cleanup commit once the native build is green. Do not extend them.
