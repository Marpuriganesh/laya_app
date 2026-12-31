import { describe, expect, it, beforeEach } from "vitest";

import type { BrushPreset } from "@/types/brush";
import {
  buildOpeningDraft,
  cloneDraft,
  isSameDraft,
  withEngineParams,
  withExternalLevels,
  withSmoothing,
  type StudioDraft,
} from "@/ui/hooks/useBrushStudioDraft";
import { shippedPresets } from "@/engine/brush/__fixtures__/shipped_presets";

const [FIRST] = shippedPresets();

function baseDraft(): StudioDraft {
  return buildOpeningDraft(FIRST);
}

function sizeOf(draft: StudioDraft): number | undefined {
  const params = draft.preset.engineParameters;
  return params.engineId === "pixelbrush" ? params.baseSizePx : undefined;
}

describe("studio draft baseline", () => {
  beforeEach(() => {
    baseDraft();
  });

  it("a fresh copy of the opening brush is not modified", () => {
    const opening = buildOpeningDraft(FIRST);
    expect(isSameDraft(cloneDraft(opening), opening)).toBe(true);
  });

  it("is modified after a size change and clean again once the size is put back", () => {
    const opening = buildOpeningDraft(FIRST);
    const original = sizeOf(opening)!;

    const changed = withEngineParams(cloneDraft(opening), { baseSizePx: original + 10 });
    expect(isSameDraft(changed, opening)).toBe(false);

    const restored = withEngineParams(changed, { baseSizePx: original });
    expect(isSameDraft(restored, opening)).toBe(true);
  });

  it("editing a copy never changes the baseline", () => {
    const opening = buildOpeningDraft(FIRST);
    const before = sizeOf(opening);
    withEngineParams(cloneDraft(opening), { baseSizePx: 999 });
    expect(sizeOf(opening)).toBe(before);
  });

  it("ignores thumbnail bytes when comparing", () => {
    const opening = buildOpeningDraft(FIRST);
    const other = cloneDraft(opening);
    const withThumb: BrushPreset = { ...other.preset, thumbnailPngData: new Uint8Array([9, 9]) };
    expect(isSameDraft({ ...other, preset: withThumb }, opening)).toBe(true);
  });
});

describe("withEngineParams", () => {
  it("returns the same draft object for non-pixel engines", () => {
    const opening = buildOpeningDraft(FIRST);
    const colorSmudge = {
      ...opening,
      preset: { ...opening.preset, engineParameters: { engineId: "colorsmudge" } },
    } as unknown as StudioDraft;
    expect(withEngineParams(colorSmudge, { baseSizePx: 5 })).toBe(colorSmudge);
  });
});

describe("withSmoothing", () => {
  it("merges nested moving-average updates without dropping the other fields", () => {
    const opening = buildOpeningDraft(FIRST);
    const next = withSmoothing(opening, { movingAverage: { ...opening.smoothing.movingAverage!, windowMs: 333 } });
    expect(next.smoothing.movingAverage?.windowMs).toBe(333);
    expect(next.smoothing.movingAverage?.velocityMultiplier).toBe(opening.smoothing.movingAverage?.velocityMultiplier);
    expect(opening.smoothing.movingAverage?.windowMs).not.toBe(333);
  });
});

describe("withExternalLevels", () => {
  it("adopts the main window's size and opacity into the draft", () => {
    const draft = buildOpeningDraft(FIRST);
    const adopted = withExternalLevels(draft, { brushSize: 61, brushOpacity: 0.35 });
    const params = adopted.preset.engineParameters;
    if (params.engineId !== "pixelbrush") throw new Error("not pixel");
    expect(params.baseSizePx).toBe(61);
    expect(params.baseOpacity).toBeCloseTo(0.35);
  });

  it("leaves the other field alone when only one level is given", () => {
    const draft = buildOpeningDraft(FIRST);
    const before = draft.preset.engineParameters;
    if (before.engineId !== "pixelbrush") throw new Error("not pixel");
    const adopted = withExternalLevels(draft, { brushSize: 12 });
    const params = adopted.preset.engineParameters;
    if (params.engineId !== "pixelbrush") throw new Error("not pixel");
    expect(params.baseSizePx).toBe(12);
    expect(params.baseOpacity).toBe(before.baseOpacity);
  });
});
