# Scope and roadmap (sketch_app)

Known issues: see [docs/known-issues.md](../known-issues.md).

Status: PLAN ONLY. No code changed. Written from the decisions Ganesh made in chat.
Where these decisions conflict with older docs, these decisions win (see "Conflicts").

## 1. Purpose

Ganesh wants to draw again. The app exists to make inking and pencil sketches.

**Reminder for every session:** "buddy, don't increase the scope." If a new idea shows up,
write it in the Later list (section 6) and keep going on the current milestone.

## 2. Decisions

1. **Purpose:** Ganesh draws with this app. Scope discipline comes first.
2. **Primary goal:** a Pixel engine that matches Krita's Pixel engine, with two-way `.kpp`
   compatibility.
   - Import and export.
   - Settings we do not support are kept and written back, with a warning.
   - Same feel, not pixel-identical. The algorithm may differ or improve.
   - Check: draw the same test strokes in both apps and compare by eye.
3. **v1 focus:** inking and pencil-sketching brushes. Cross-hatching is NOT a target.
   - Test set: 5 inking and 5 sketching Krita Pixel presets (still to be picked).
   - Import comes before export, but every setting is kept from day one.
4. **Bundled brushes:** no Krita brushes are shipped. The app ships about 10 of its own
   brushes. Users import their own. Copied Krita tips and patterns must be replaced or
   licence-checked.
5. **Engines:** every brush stores and shows its engine. Engines are pluggable. An engine
   that is not built yet shows "Coming soon".
6. **One brush, several tools:** Paint, Erase and Smudge use the same brush. Each tool
   remembers its own brush.
   - Erase = erase mode of the brush.
   - Smudge = one implementation that follows Krita Color Smudge, plus a small optional
     per-brush smudge section with defaults.
   - Smudge settings on a Pixel brush probably will not carry back to Krita. To be tested.
   - Smudge comes AFTER Pixel.
7. **Engine tiers:**
   - Must: Pixel.
   - Next: Color Smudge.
   - Then: Shape (Krita id `experimentbrush`, outline and fill).
   - Maybe: Bristle (`hairybrush`), Spray.
   - Skip: Hatching, Sketch, Curve and others.
   - Add an engine only when an effect cannot be had any other way.
8. **Liquify:** Procreate-style. It is a tool, not a brush engine. It is LATER.
   See section 5.
9. **Parked:** detached windows, ABR import, and any new ideas go to the Later list.
10. **Licence:** GPLv3. The repo's `LICENSE` and README already say GPLv3, so porting Krita GPL
    code fits as long as the app stays GPLv3. Copied brush and pattern assets get their own
    licence check (M10). Not legal advice.

## 3. Verified current status

Branch: `rewrite/native-brush-engine`. Working tree: not clean. Uncommitted work is listed in the git status at the time of the last edit to this file (timestamp fix in `src-tauri`, plus the changes from the extras list in section 4).
HEAD: `167608f Load, save and revert brushes from .kpp files; fix detached Brush Studio`.

| Area | Status | Evidence |
|---|---|---|
| Brush engine (Pixel) | Partly built. `PixelBrushEngine` exists. Visual match to Krita is unverified. | `crates/sketch_core/src/brush/engine.rs`, `krita_pixel.rs` (verified in code). Krita comparison: unverified. |
| Tip falloff (auto circle) | Committed in `bc45992` ("untested in app"). It is NOT uncommitted. Not compared with Krita. | `brush/krita_mask.rs`, `docs/krita-parity.md` (verified in code). App test: unverified. |
| Spacing, opacity/flow, wash | Differ from Krita (spacing min 1 px, no alpha-darken wash). | `docs/krita-parity.md` (verified in code). |
| Smudge | Not built. Only the word appears in `.kpp` settings and a comment about `colorsmudge`. | grep on `crates/` (verified in code). |
| Eraser | Erase is a blend mode, not a brush mode. Unverified end to end. | `brush/blend.rs`, `blitter.rs`, `engine.rs` mention erase (verified in code). Behaviour: unverified. |
| Layers | Layer stack exists: add, remove, duplicate, reorder, opacity, blend, visibility, lock, alpha lock, clipped flag, layer mask. | `composite/stack.rs`, `composite/layer.rs` (verified in code). |
| Groups | `LayerKind::Group` exists in the enum. No group behaviour seen. | `composite/layer.rs` (verified in code). Behaviour: unverified. |
| Clipping | Flag `is_clipped` and `set_layer_clipped` exist. Rendering use: unverified. | `composite/stack.rs` (verified in code). |
| Multi-selection of layers | Not found in `src/`. | grep for multi-select terms (verified in code: absent). |
| Liquify | Not built. | grep for `liquify` across crates, src, src-tauri: no hits (verified in code). |
| Engine field on brushes | Parsed field `paintop_id` in `KppSettings`. Brushes do not yet show an engine label in UI (not found). | `brush/kpp/settings.rs` (verified in code). UI display: unverified. |
| Falloff | See the tip falloff row above. | verified in code. |
| Detached windows | Code exists: `DetachedWindowRoot.tsx`, `DetachedWindowLayout.tsx`, detach flags in `TopNavBar.tsx`. Commit `167608f` says it fixes detached Brush Studio. | verified in code. Current behaviour: unverified. |
| Krita-copied resources | `resources/brushes` (7 files), `resources/patterns` (7 files), `resources/presets` (4 `.kpp`). Brushes and patterns added in `01b7f28`, presets in `2a4815c`. Origin and licence per file not checked. | verified in code (files exist). Krita origin and licence per file: unverified. |

## 4. Milestones

Each step is small. Do not start a step until the previous one's "done when" holds.

**M0. Clean up the docs.**
- Mark the two older plans as superseded by this file.
- Done when: both older plans have a one-line "Superseded by docs/plans/scope-and-roadmap.md" note.

**M1. Test set.**
- Pick 5 inking and 5 sketching Krita Pixel presets. Save their `.kpp` files and a
  short list of stroke tests (line, taper, pressure ramp, fast curve).
- Done when: a list of 10 preset names is in this doc, and the test strokes are written.

**M2. Falloff check (committed in `bc45992`, untested in app).**
- Draw the test strokes with the committed falloff in the app and in Krita. Note the differences.
- Done when: a short note with screenshots exists in `docs/` and says "close" or lists the gaps.

**M3. Erase mode.**
- Erase is a mode of the brush (decision 6). Make it work end to end with a Pixel brush,
  so drawing early is possible before parity work.
- Done when: an erase stroke removes pixels on the active layer in the app, and undo restores them.

**M4. Pixel parity gaps.**
- Fix the known gaps from `docs/krita-parity.md`: spacing minimum and axes, wash mode,
  softness divisor, texture blend modes. One fix per commit, each with a Rust unit test.
- Done when: `cargo test --manifest-path crates/sketch_core/Cargo.toml` passes and the M2
  strokes look closer to Krita.

**M5. `.kpp` import.** (Started now, ahead of M1-M4, on Ganesh's request. This is deliberate.
M1-M4 are NOT started unless Ganesh asks.)
- Load the 10 test presets. Map the settings used. Keep all other settings.
- Done when: all 10 load without error and show their settings in the UI.

**Deliberate extras (asked for by Ganesh, outside M0-M11):**
- Command-line brush test tool (no MCP server).
- Moving-average faceting fix (uses event timestamps).
- Visible Brush Studio Dynamics scrollbars (pen users have no scroll wheel).
- Save New duplicate fix (disk brushes no longer listed twice in the library).

**M6. `.kpp` export with round-trip.**
- Save a changed preset. Unsupported settings are written back unchanged. Show a warning
  for any setting that is kept but not used.
- Done when: load, save and reload gives the same XML for untouched parameters, and Krita
  opens the saved file.

**M7. Engine label and "Coming soon".**
- Each brush shows its engine. Non-Pixel engines show "Coming soon" and do not draw.
- Done when: an imported Color Smudge preset shows its engine and the "Coming soon" notice,
  and a stroke with it leaves no pixels.

**M8. One brush, three tools.**
- Paint, Erase and Smudge share a brush. Each tool remembers its own brush. Smudge gets its
  tool slot here; the smudge engine itself comes in M9.
- Done when: switching tools keeps each tool's brush and erase mode still works end to end.

**M9. Color Smudge engine.**
- Follow Krita Color Smudge. Add the small smudge section with defaults.
- Done when: a smudge stroke is compared with Krita, and the per-brush smudge settings
  round-trip (or are flagged as not carried to Krita, per the test).

**M10. Own brushes.**
- Replace or licence-check copied tips and patterns. Ship about 10 own brushes.
- Done when: every file in `resources/` has a known origin and licence, and no Krita-copied
  file is left without a decision.

**M11. Later items** (section 6) come only after M10 and a new decision.

## 5. Liquify proposal (LATER, tool not engine)

Goal: push pixels with a warp field, Procreate style, across several layers at once.

- **Selection:** the user selects layers. A selected group expands to its children.
  Clipped layers are included with the layer they clip to, so the clip still works.
  Locked and hidden layers are skipped and listed in a small notice.
- **Field:** one displacement field for the whole stroke, in document space. Each selected
  layer samples the same field. Layers stay separate; nothing is merged.
- **Preview:** show the warp on the canvas while dragging. Apply on pointer up.
- **Undo:** one undo step for all layers changed by the stroke.
- **Performance risk:** big canvases and many layers. Warp is per pixel. A cache or tile
  approach may be needed. Unproven.
- **Open questions:**
  - Should a clipping mask follow its base layer, or be warped on its own?
  - Should a layer mask be warped with its layer?
  - What is the maximum number of layers before the app warns?

## 6. Parked and Later

**Parked (do not work on):**
- Detached (pop-out) windows. Stays parked; Ganesh confirmed this. Laptop screen only for now. Known bug: detached Brush Studio.
  Do not delete the code. Hiding the button is optional.
- ABR import.

**Later:**
- Liquify tool (section 5).
- Shape engine, Bristle engine, Spray engine (tier list, section 2, decision 7).
- Any new idea from chat.

## 7. Open questions

1. Which 5 inking and 5 sketching presets to test (M1).
2. Does Smudge carry to Krita? (M9 test.)
3. Liquify: the open questions in section 5.

## Conflicts with older docs

- `docs/plans/brush-presets-kpp-plan.md` lists "new rendering engines (color smudge, MyPaint)"
  as non-goals. New decision: Color Smudge is next after Pixel. Newer decision wins.
- `brush-presets-kpp-plan.md` says non-pixel engines "draw with an approximate pixel brush".
  New decision: show "Coming soon". Newer decision wins.
- `brush-presets-kpp-plan.md` says the four built-in brushes are written on first run.
  New decision 4: no Krita brushes are shipped; about 10 own brushes. Newer decision wins,
  and the bundled `resources/presets` need review (M10).
- Commit `5fa3227` "Bundle default brushes, patterns and presets with the app" conflicts
  with decision 4. Origin of those files is unverified.
- `native-brush-engine-plan.md` is a draft with unanswered questions and an old base branch
  (`native-rust-canvas`). It is superseded.
- User said the falloff was uncommitted. It is committed in `bc45992`, with the message
  "untested in app".
- Licence: the repo says GPLv3 (`LICENSE`, README), which fits porting Krita GPL code.
  Copied assets still need a licence check (M10). Not legal advice.

## Start here next chat

1. Read this file and `docs/krita-parity.md`.
2. Check `git status` and `git branch --show-current` (expect `rewrite/native-brush-engine`).
3. Do M0, then M1 (pick the 10 presets with Ganesh).
4. Say "buddy, don't increase the scope" if a new idea appears.
