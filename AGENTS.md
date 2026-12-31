# Agent Guidelines: Native Drawing App (macOS)

Scope: native macOS (Tauri + AppKit) only. iPad and web are out of scope for now.

## Goal
Brush engine that is compatible with Krita's Pixel brush engine, so Krita brush settings give visually similar strokes. ABR import comes later.

## Repo map
- `rust/engine/core/`: `sketch_core` Rust drawing engine (brush, raster, dynamics). Source of truth for drawing math.
- `rust/engine/lab/`, `rust/engine/playground/`: brush test CLI and native AppKit POC.
- `rust/app/`: Tauri v2 host, macOS AppKit overlay, IPC commands (`rust/app/src/brush_commands.rs`), `tauri.conf.json`.
- Root: pnpm workspace (`pnpm-workspace.yaml` lists `ui`; `pnpm-lock.yaml` lives at the root) with a private `package.json` whose scripts forward to `ui/`.
- `ui/`: React + Vite frontend, the only workspace package (`package.json`, `vite.config.ts`, `tsconfig*.json`, `eslint.config.js`). Source folders live directly under `ui/` (`ui/engine`, `ui/ui`, `ui/input`, `ui/types`, `ui/App.tsx`). Also `ui/public/` and `ui/scripts/`.
- `resources/`: brushes, patterns, presets bundled into the app. `docs/`: `TRACKING.md`, `known-issues.md`, plans, `spec/`, `designs/` (design source files).
- Root: `Cargo.toml` (Cargo workspace), `Cargo.lock`, `LICENSE`, `README.md`, `AGENTS.md`.
- Ignored and local-only: `target/`, `test-brushes/`, `ui/node_modules/`, `ui/dist/`.

**pnpm commands run from the repo root** (`pnpm install --frozen-lockfile`, `pnpm test`, `pnpm dev`, `pnpm build`, `pnpm lint`, `pnpm tauri dev`). The root scripts forward to `ui/` via `pnpm --filter laya`. `ui/` still has its own scripts, and `pnpm tauri` there sets `TAURI_APP_PATH=../rust/app` because the Tauri CLI only searches downward for `tauri.conf.json`.

## Rust-first rule (mandatory)
- Drawing, raster, blending, brush dynamics, and texture logic live only in `rust/engine/core`.
- Never implement these in TypeScript. The native app bypasses the JS/WebKit pipeline while drawing, so JS logic would silently do nothing.

## Implementation order for drawing features
1. `rust/engine/core/src/brush/` (Rust): the math and data types. Verify with `cargo test --manifest-path rust/engine/core/Cargo.toml`.
2. `rust/app/src/brush_commands.rs`: expose settings through Tauri commands and DTOs. Verify with `cargo check --manifest-path rust/app/Cargo.toml`.
3. `ui/` (TypeScript UI): UI state, controls, and previews only. Never a second drawing implementation.

## Krita settings
- Krita vocabulary (size, spacing, hardness, flow, opacity) lives in `rust/engine/core/src/brush/krita_pixel.rs`.
- Hardness maps to engine softness as `softness = 1 - hardness`.
- The dab falloff is not yet verified against Krita. Treat any Krita claim as "visually close", not pixel-exact.

## Code style
- One function, one job. Keep functions short.
- No hidden global state. Pass data explicitly.
- Clear names (`strokePoint`, `pixelBuffer`), not `pt` or `buf`.
- Explain non-obvious math in comments: the formula and why it is used.

## Verification before finishing
- `cargo test --manifest-path rust/engine/core/Cargo.toml` passes.
- `cargo check --manifest-path rust/app/Cargo.toml` passes with 0 warnings.
- New Rust functions have unit tests, including zero, negative, and out-of-range inputs.

## UI rules (native overlay)
- Icons come from `lucide-react` only, with an `aria-label` or `title` on icon-only buttons.
- Floating panels and menus must have `data-native-ui="<id>"` or `role="menu|dialog|listbox|combobox"`, and call `triggerNativeUiRectsSync()` when opened or closed.
- Floating panels stop pointer propagation (`onPointerDown={(e) => e.stopPropagation()}`) and use `overflow-hidden` so overflowing rects don't block painting.
- Keep layouts fluid (`w-full`, `max-w-full`). No rigid pixel widths in narrow popovers.

## Legacy (not in use)
- `rust/engine/core/src/wasm.rs` and `ui/engine/wasm/` are web-only. They are not removed yet, and the UI still depends on them: the UI still imports `ui/engine/wasm/wasm_brush_bridge.ts` from 6 source files (e.g. `ui/ui/hooks/useDocumentStore.ts`, `ui/ui/stores/brush_store.ts`), and `vite build`/`tsc` need the generated `ui/engine/wasm/pkg` from `pnpm build:wasm`. Do not extend them.
