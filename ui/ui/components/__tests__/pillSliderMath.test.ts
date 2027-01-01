import { describe, it, expect } from "vitest";
import { sliderFraction, percentLabel } from "../pillSliderMath";

describe("sliderFraction", () => {
  it("maps the range linearly", () => {
    expect(sliderFraction(0.5, 0, 1)).toBe(0.5);
    expect(sliderFraction(5, 0, 10)).toBe(0.5);
  });
  it("clamps out-of-range values", () => {
    expect(sliderFraction(-1, 0, 1)).toBe(0);
    expect(sliderFraction(2, 0, 1)).toBe(1);
  });
  it("returns 0 for a degenerate range or NaN", () => {
    expect(sliderFraction(3, 5, 5)).toBe(0);
    expect(sliderFraction(3, 5, 1)).toBe(0);
    expect(sliderFraction(Number.NaN, 0, 1)).toBe(0);
  });
});

describe("percentLabel", () => {
  it("rounds to whole percent", () => {
    expect(percentLabel(0.8)).toBe("80%");
    expect(percentLabel(0.005)).toBe("1%");
  });
  it("clamps negative and above-one values", () => {
    expect(percentLabel(-0.2)).toBe("0%");
    expect(percentLabel(1.5)).toBe("100%");
  });
});
