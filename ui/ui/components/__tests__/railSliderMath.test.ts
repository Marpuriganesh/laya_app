import { describe, it, expect } from "vitest";
import {
  fineSpeedFactor,
  horizontalDistanceFromTrack,
  nextRatioFromDrag,
  ratioFromPointerY,
  stepBrushSize,
  stepOpacity,
  previewDiameterPx,
  FINE_NEAR_ZONE_PX,
  FINE_FAR_ZONE_PX,
} from "../railSliderMath";

describe("fineSpeedFactor", () => {
  it("is 1x over the track and inside the near zone", () => {
    expect(fineSpeedFactor(0)).toBe(1);
    expect(fineSpeedFactor(FINE_NEAR_ZONE_PX)).toBe(1);
  });

  it("switches to 1/2 just past the near zone and up to the far zone", () => {
    expect(fineSpeedFactor(FINE_NEAR_ZONE_PX + 1)).toBe(0.5);
    expect(fineSpeedFactor(FINE_FAR_ZONE_PX)).toBe(0.5);
  });

  it("is 1/4 beyond the far zone, including very large values", () => {
    expect(fineSpeedFactor(FINE_FAR_ZONE_PX + 1)).toBe(0.25);
    expect(fineSpeedFactor(10_000)).toBe(0.25);
  });

  it("treats negative and non-finite distances as on the track", () => {
    expect(fineSpeedFactor(-50)).toBe(1);
    expect(fineSpeedFactor(Number.NaN)).toBe(1);
    expect(fineSpeedFactor(Number.POSITIVE_INFINITY)).toBe(1);
  });
});

describe("horizontalDistanceFromTrack", () => {
  it("is zero at the centre and anywhere within the half width", () => {
    expect(horizontalDistanceFromTrack(100, 100, 8)).toBe(0);
    expect(horizontalDistanceFromTrack(108, 100, 8)).toBe(0);
    expect(horizontalDistanceFromTrack(92, 100, 8)).toBe(0);
  });

  it("measures outward from the track edge on both sides", () => {
    expect(horizontalDistanceFromTrack(120, 100, 8)).toBe(12);
    expect(horizontalDistanceFromTrack(80, 100, 8)).toBe(12);
  });
});

describe("nextRatioFromDrag", () => {
  it("does not move for a zero delta at any zone", () => {
    expect(nextRatioFromDrag(0.5, 0, 112, 0)).toBe(0.5);
    expect(nextRatioFromDrag(0.5, 0, 112, 200)).toBe(0.5);
  });

  it("moves up for positive deltas and down for negative ones at 1x", () => {
    expect(nextRatioFromDrag(0.5, 56, 112, 0)).toBeCloseTo(1);
    expect(nextRatioFromDrag(0.5, -56, 112, 0)).toBeCloseTo(0);
  });

  it("scales the delta by the zone speed", () => {
    expect(nextRatioFromDrag(0.25, 28, 112, 40)).toBeCloseTo(0.25 + 14 / 112);
    expect(nextRatioFromDrag(0.25, 28, 112, 200)).toBeCloseTo(0.25 + 7 / 112);
  });

  it("clamps the result to [0, 1] for out-of-range input", () => {
    expect(nextRatioFromDrag(0.99, 1000, 112, 0)).toBe(1);
    expect(nextRatioFromDrag(0.01, -1000, 112, 0)).toBe(0);
    expect(nextRatioFromDrag(1.5, 0, 112, 0)).toBe(1);
    expect(nextRatioFromDrag(-0.5, 0, 112, 0)).toBe(0);
  });

  it("ignores zero or negative track heights and non-finite deltas", () => {
    expect(nextRatioFromDrag(0.4, 10, 0, 0)).toBe(0.4);
    expect(nextRatioFromDrag(0.4, 10, -112, 0)).toBe(0.4);
    expect(nextRatioFromDrag(0.4, Number.NaN, 112, 0)).toBe(0.4);
  });

  it("does not jump when the pointer crosses a zone boundary", () => {
    // Same 10 px move on either side of the near/far boundary: the step only shrinks,
    // it never resets to a position computed from the pointer.
    const before = nextRatioFromDrag(0.5, 10, 112, FINE_NEAR_ZONE_PX);
    const after = nextRatioFromDrag(before, 10, 112, FINE_NEAR_ZONE_PX + 1);
    expect(before - 0.5).toBeCloseTo(10 / 112);
    expect(after - before).toBeCloseTo(5 / 112);
  });
});

describe("ratioFromPointerY", () => {
  it("maps bottom to 0 and top to 1", () => {
    expect(ratioFromPointerY(212, 100, 112)).toBeCloseTo(0);
    expect(ratioFromPointerY(100, 100, 112)).toBe(1);
  });

  it("clamps pointers above or below the track", () => {
    expect(ratioFromPointerY(50, 100, 112)).toBe(1);
    expect(ratioFromPointerY(400, 100, 112)).toBe(0);
  });

  it("returns 0 for a degenerate track", () => {
    expect(ratioFromPointerY(100, 100, 0)).toBe(0);
  });
});

describe("stepBrushSize", () => {
  it("steps by whole pixels", () => {
    expect(stepBrushSize(24, 1)).toBe(25);
    expect(stepBrushSize(24, -1)).toBe(23);
  });

  it("clamps at 1 px and 300 px", () => {
    expect(stepBrushSize(1, -1)).toBe(1);
    expect(stepBrushSize(300, 1)).toBe(300);
    expect(stepBrushSize(5, -1000)).toBe(1);
  });

  it("handles zero, negative and non-finite input", () => {
    expect(stepBrushSize(0, 0)).toBe(1);
    expect(stepBrushSize(-20, 0)).toBe(1);
    expect(stepBrushSize(Number.NaN, 1)).toBe(2);
    expect(stepBrushSize(10, Number.NaN)).toBe(10);
  });
});

describe("stepOpacity", () => {
  it("steps by whole percent", () => {
    expect(stepOpacity(0.5, 1)).toBe(0.51);
    expect(stepOpacity(0.5, -1)).toBe(0.49);
  });

  it("clamps between 1% and 100%", () => {
    expect(stepOpacity(0.01, -1)).toBe(0.01);
    expect(stepOpacity(1, 1)).toBe(1);
    expect(stepOpacity(0.5, -200)).toBe(0.01);
    expect(stepOpacity(0.5, 200)).toBe(1);
  });

  it("handles zero, negative and non-finite input", () => {
    expect(stepOpacity(0, 0)).toBe(0.01);
    expect(stepOpacity(-0.3, 0)).toBe(0.01);
    expect(stepOpacity(0.5, Number.NaN)).toBe(0.5);
  });
});

describe("previewDiameterPx", () => {
  it("follows the brush size in range", () => {
    expect(previewDiameterPx(24)).toBe(24);
  });

  it("caps large sizes so the dab fits the guide ring", () => {
    expect(previewDiameterPx(300)).toBe(72);
  });

  it("keeps zero, negative and non-finite sizes at 1 px", () => {
    expect(previewDiameterPx(0)).toBe(1);
    expect(previewDiameterPx(-5)).toBe(1);
    expect(previewDiameterPx(Number.NaN)).toBe(1);
  });
});
