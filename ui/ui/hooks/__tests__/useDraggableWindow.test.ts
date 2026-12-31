import { describe, it, expect } from "vitest";
import {
  calculateWindowBoundaries,
  applyMagneticResistance,
  calculateSnappedPosition,
  reclampPosition,
} from "../useDraggableWindow";

describe("calculateWindowBoundaries", () => {
  it("enforces strict top navbar barrier (minY = 0)", () => {
    const bounds = calculateWindowBoundaries(1920, 1080, 320, 520, 64, 16);
    expect(bounds.minY).toBe(0);
  });

  it("calculates maxX as 0 for right-anchored popovers", () => {
    const bounds = calculateWindowBoundaries(1920, 1080, 320, 520, 64, 16);
    expect(bounds.maxX).toBe(0);
  });

  it("calculates correct negative minX for leftward translation across viewport", () => {
    // Viewport width = 1920, window = 320, margin = 16 (both sides = 32)
    // 1920 - 320 - 32 = 1568
    const bounds = calculateWindowBoundaries(1920, 1080, 320, 520, 64, 16);
    expect(bounds.minX).toBe(-1568);
  });

  it("calculates correct maxY accounting for navbar and window height", () => {
    // 1080 - 64 (navbar) - 520 (window) - 16 (margin) = 480
    const bounds = calculateWindowBoundaries(1920, 1080, 320, 520, 64, 16);
    expect(bounds.maxY).toBe(480);
  });

  it("handles zero or negative viewport gracefully without crashing", () => {
    const bounds = calculateWindowBoundaries(0, 0, 320, 520);
    expect(bounds.minX).toBe(0);
    expect(bounds.maxX).toBe(0);
    expect(bounds.minY).toBe(0);
    expect(bounds.maxY).toBe(0);
  });
});

describe("applyMagneticResistance", () => {
  const minBound = -1000;
  const maxBound = 0;
  const magneticBand = 24;

  it("leaves values untouched when well within normal interior bounds", () => {
    const result = applyMagneticResistance(-500, minBound, maxBound, magneticBand, 0.4);
    expect(result).toBe(-500);
  });

  it("dampens movement near max bound with resistance factor 0.4", () => {
    // rawValue = -10 is within magneticBand (24) of maxBound (0)
    // damped = 0 + (-10 - 0) * 0.4 = -4
    const result = applyMagneticResistance(-10, minBound, maxBound, magneticBand, 0.4);
    expect(result).toBeCloseTo(-4);
  });

  it("dampens movement near min bound with resistance factor 0.4", () => {
    // rawValue = -990 is within magneticBand (24) of minBound (-1000)
    // delta = -990 - (-1000) = 10
    // damped = -1000 + 10 * 0.4 = -996
    const result = applyMagneticResistance(-990, minBound, maxBound, magneticBand, 0.4);
    expect(result).toBeCloseTo(-996);
  });

  it("strictly clamps values that exceed maximum bound", () => {
    const result = applyMagneticResistance(50, minBound, maxBound, magneticBand, 0.4);
    expect(result).toBe(maxBound);
  });

  it("strictly clamps values that exceed minimum bound", () => {
    const result = applyMagneticResistance(-1200, minBound, maxBound, magneticBand, 0.4);
    expect(result).toBe(minBound);
  });
});

describe("calculateSnappedPosition", () => {
  const boundaries = {
    minX: -1500,
    maxX: 0,
    minY: 0,
    maxY: 500,
  };
  const homeX = 0;
  const homeY = 0;
  const snapDistance = 45;

  it("snaps to home when close to initial dock position", () => {
    // Distance = sqrt(20^2 + 20^2) ≈ 28.3 < 45 * 1.5 = 67.5
    const snapped = calculateSnappedPosition(-20, 20, homeX, homeY, boundaries, snapDistance);
    expect(snapped.snappedX).toBe(0);
    expect(snapped.snappedY).toBe(0);
  });

  it("snaps to right margin (maxX = 0) when close to right edge", () => {
    // Distance from home = sqrt(10^2 + 200^2) > 67.5, but x = -10 is within snapDistance (45) of maxX (0)
    const snapped = calculateSnappedPosition(-10, 200, homeX, homeY, boundaries, snapDistance);
    expect(snapped.snappedX).toBe(0);
    expect(snapped.snappedY).toBe(200);
  });

  it("snaps to left margin (minX) when close to left edge", () => {
    const snapped = calculateSnappedPosition(-1480, 200, homeX, homeY, boundaries, snapDistance);
    expect(snapped.snappedX).toBe(-1500);
    expect(snapped.snappedY).toBe(200);
  });

  it("snaps to top navbar barrier (minY = 0) when close to top", () => {
    const snapped = calculateSnappedPosition(-400, 25, homeX, homeY, boundaries, snapDistance);
    expect(snapped.snappedX).toBe(-400);
    expect(snapped.snappedY).toBe(0);
  });

  it("snaps to bottom edge (maxY) when close to bottom", () => {
    const snapped = calculateSnappedPosition(-400, 485, homeX, homeY, boundaries, snapDistance);
    expect(snapped.snappedX).toBe(-400);
    expect(snapped.snappedY).toBe(500);
  });

  it("retains custom position when floating in open space", () => {
    const snapped = calculateSnappedPosition(-300, 250, homeX, homeY, boundaries, snapDistance);
    expect(snapped.snappedX).toBe(-300);
    expect(snapped.snappedY).toBe(250);
  });
});

describe("bottom margin flush (top-16 anchor, 16px margin)", () => {
  // Panel top sits at navbar 64px. Bottom edge must land exactly 16px above viewport bottom:
  // 64 + wh + maxY = vh - 16
  it("lands the rendered panel bottom exactly 16px above the viewport bottom", () => {
    const vh = 900;
    const wh = 437;
    const bounds = calculateWindowBoundaries(1440, vh, 480, wh, 64, 16);
    expect(64 + wh + bounds.maxY).toBe(vh - 16);
  });

  it("uses the real rendered height, not a static estimate", () => {
    const shortBounds = calculateWindowBoundaries(1440, 900, 480, 400, 64, 16);
    const staticBounds = calculateWindowBoundaries(1440, 900, 480, 620, 64, 16);
    expect(shortBounds.maxY).toBe(900 - 64 - 400 - 16);
    expect(shortBounds.maxY).toBeGreaterThan(staticBounds.maxY);
  });

  it("keeps maxY at 0 (header reachable) when the panel is taller than the viewport", () => {
    const bounds = calculateWindowBoundaries(1440, 500, 480, 700, 64, 16);
    expect(bounds.maxY).toBe(0);
    expect(bounds.minY).toBe(0);
  });

  it("uses anchorRight to compute the left bound (right-6 = 24px)", () => {
    // Left edge = vw - anchorRight - ww + x must stay >= margin => minX = -(vw - ww - anchorRight - margin)
    const bounds = calculateWindowBoundaries(1920, 1080, 480, 600, 64, 16, 24);
    expect(bounds.minX).toBe(-(1920 - 480 - 24 - 16));
    expect(1920 - 24 - 480 + bounds.minX).toBe(16);
  });

  it("defaults anchorRight to margin (right-4 behaviour unchanged)", () => {
    const withDefault = calculateWindowBoundaries(1920, 1080, 320, 520, 64, 16);
    const explicit = calculateWindowBoundaries(1920, 1080, 320, 520, 64, 16, 16);
    expect(withDefault).toEqual(explicit);
  });
});

describe("reclampPosition", () => {
  const before = { minX: -1000, maxX: 0, minY: 0, maxY: 400 };

  it("keeps a flush-bottom panel flush when the panel grows (bottom edge stays 16px margin)", () => {
    const after = { minX: -1000, maxX: 0, minY: 0, maxY: 300 };
    expect(reclampPosition({ x: 0, y: 400 }, before, after)).toEqual({ x: 0, y: 300 });
  });

  it("keeps a flush-bottom panel flush when the panel shrinks", () => {
    const after = { minX: -1000, maxX: 0, minY: 0, maxY: 500 };
    expect(reclampPosition({ x: 0, y: 400 }, before, after)).toEqual({ x: 0, y: 500 });
  });

  it("only clamps a panel floating above the bottom", () => {
    const after = { minX: -1000, maxX: 0, minY: 0, maxY: 300 };
    expect(reclampPosition({ x: 0, y: 100 }, before, after)).toEqual({ x: 0, y: 100 });
    expect(reclampPosition({ x: 0, y: 350 }, before, after)).toEqual({ x: 0, y: 300 });
  });

  it("clamps X when the viewport narrows and returns the same object when nothing changes", () => {
    const position = { x: -500, y: 10 };
    const narrower = { minX: -200, maxX: 0, minY: 0, maxY: 400 };
    expect(reclampPosition(position, before, narrower)).toEqual({ x: -200, y: 10 });
    expect(reclampPosition(position, before, before)).toBe(position);
  });

  it("with no previous bounds, only clamps", () => {
    expect(reclampPosition({ x: 0, y: 400 }, null, { minX: -1000, maxX: 0, minY: 0, maxY: 300 })).toEqual({ x: 0, y: 300 });
  });
});

describe("ColorPicker bottom re-clamp (320px main, 520 -> 562 when harmony wheel opens)", () => {
  it("keeps the flush-bottom picker 16px above the viewport bottom after it grows", () => {
    const vw = 1440;
    const vh = 900;
    const before = calculateWindowBoundaries(vw, vh, 320, 520, 64, 16, 16);
    const after = calculateWindowBoundaries(vw, vh, 320, 562, 64, 16, 16);
    const flush = reclampPosition({ x: 0, y: before.maxY }, null, before);
    const regrown = reclampPosition(flush, before, after);
    expect(regrown.y).toBe(after.maxY);
    expect(64 + 562 + regrown.y).toBe(vh - 16);
  });
});
