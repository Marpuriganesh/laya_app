import { describe, expect, it } from "vitest";
import {
  TIP_RANGE,
  clampToRange,
  degreesFromRadians,
  paintedLabel,
  precisionAutoChange,
  precisionLevelChange,
  sizeChange,
  spacingChange,
  tipFlagChange,
  tipImageNumberChange,
  tipNumberChange,
  tipTextChange,
} from "@/engine/brush/disk_tip";

describe("Brush Tip page helpers", () => {
  it("labels a choice the engine does not paint", () => {
    expect(paintedLabel("Soft", false)).toBe("Soft (not painted yet)");
    expect(paintedLabel("Default", true)).toBe("Default");
  });

  it("turns the file's radians into degrees and wraps into [0, 360)", () => {
    expect(degreesFromRadians(Math.PI / 2)).toBe(90);
    expect(degreesFromRadians(1.5708)).toBe(90);
    expect(degreesFromRadians(-Math.PI / 2)).toBe(270);
    expect(degreesFromRadians(2 * Math.PI)).toBe(0);
  });

  it("clamps into a Krita range, zero and negative included", () => {
    expect(clampToRange(-4, TIP_RANGE.angle)).toBe(0);
    expect(clampToRange(900, TIP_RANGE.angle)).toBe(360);
    expect(clampToRange(0, TIP_RANGE.size)).toBe(0.01);
    expect(clampToRange(0.5, TIP_RANGE.unit)).toBe(0.5);
  });

  it("builds the rust_studio_set changes the page sends", () => {
    expect(tipNumberChange("tipRatio", 0.5)).toEqual({ field: "tipRatio", value: 0.5 });
    expect(tipTextChange("tipMaskId", "gauss")).toEqual({ field: "tipMaskId", value: "gauss" });
    expect(sizeChange(33)).toEqual({ field: "size", value: 33 });
    expect(spacingChange(0.7, true)).toEqual({ field: "spacing", value: 0.7, auto: true });
  });
});

describe("Brush Tip page: image attributes and precision", () => {
  it("builds the rust_studio_set changes for the predefined tip attributes and precision", () => {
    expect(tipFlagChange("tipColorAsMask", true)).toEqual({ field: "tipColorAsMask", value: true });
    expect(tipImageNumberChange("tipBrushApplication", 0)).toEqual({ field: "tipBrushApplication", value: 0 });
    expect(tipImageNumberChange("tipBrightness", -0.5)).toEqual({ field: "tipBrightness", value: -0.5 });
    expect(tipImageNumberChange("tipContrast", 1.25)).toEqual({ field: "tipContrast", value: 1.25 });
    expect(tipImageNumberChange("tipAdjustmentMidpoint", 90)).toEqual({ field: "tipAdjustmentMidpoint", value: 90 });
    expect(precisionLevelChange(3)).toEqual({ field: "precisionLevel", value: 3 });
    expect(precisionAutoChange(false)).toEqual({ field: "precisionAuto", value: false });
  });

  it("clamps brightness, contrast, midpoint and precision level like Rust", () => {
    expect(clampToRange(-3, TIP_RANGE.brightness)).toBe(-1);
    expect(clampToRange(0, TIP_RANGE.contrast)).toBe(0);
    expect(clampToRange(999, TIP_RANGE.midpoint)).toBe(255);
    expect(clampToRange(0, TIP_RANGE.precision)).toBe(1);
  });
});
