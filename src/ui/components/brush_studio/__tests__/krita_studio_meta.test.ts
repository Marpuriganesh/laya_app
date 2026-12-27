import { describe, expect, it } from "vitest";
import {
  curveModeLabel,
  drawableCurvePoints,
  ignoredForSection,
  sensorLabel,
  unclaimedIgnored,
} from "@/ui/components/brush_studio/krita_studio_meta";

describe("ignored lines", () => {
  const ignored = [
    "size: fuzzy sensor is not supported",
    "tip file tip.gbr is missing; shown as round",
    "vertical fade differs from horizontal; only horizontal fade is used",
    "texture is off in the preset; not applied",
    "pattern file paper.pat is missing; texture not applied",
    "ratio curve is not applied on image tips yet (Krita applies it)",
    "airbrush mode is not supported",
    "colorsmudge engine detail",
  ];

  it("gives each section only the lines that start with its settings", () => {
    expect(ignoredForSection(ignored, "krita_size")).toEqual(["size: fuzzy sensor is not supported"]);
    expect(ignoredForSection(ignored, "krita_tip")).toEqual([
      "tip file tip.gbr is missing; shown as round",
      "vertical fade differs from horizontal; only horizontal fade is used",
    ]);
    expect(ignoredForSection(ignored, "krita_texture")).toEqual([
      "texture is off in the preset; not applied",
      "pattern file paper.pat is missing; texture not applied",
    ]);
    expect(ignoredForSection(ignored, "krita_ratio")).toHaveLength(1);
    expect(ignoredForSection(ignored, "krita_airbrush")).toEqual(["airbrush mode is not supported"]);
    expect(ignoredForSection(ignored, "krita_blending")).toEqual([]);
  });

  it("lists lines no section claims, and nothing else", () => {
    expect(unclaimedIgnored(ignored)).toEqual(["colorsmudge engine detail"]);
    expect(unclaimedIgnored([])).toEqual([]);
  });
});

describe("names", () => {
  it("maps file sensor ids to Krita names and keeps unknown ids as written", () => {
    expect(sensorLabel("pressure")).toBe("Pressure");
    expect(sensorLabel("declination")).toBe("Tilt Elevation");
    expect(sensorLabel("drawingangle")).toBe("Drawing Angle");
    expect(sensorLabel("mystery")).toBe("mystery");
  });

  it("names the combine modes and shows out-of-range numbers as numbers", () => {
    expect([0, 1, 2, 3, 4].map(curveModeLabel)).toEqual(["Multiply", "Add", "Maximum", "Minimum", "Difference"]);
    expect(curveModeLabel(9)).toBe("Mode 9");
    expect(curveModeLabel(-1)).toBe("Mode -1");
  });
});

describe("drawableCurvePoints", () => {
  it("returns no points for an empty curve (linear)", () => {
    expect(drawableCurvePoints([])).toEqual([]);
  });

  it("drops non-finite points, clamps to 0..1 and sorts by input", () => {
    const points = drawableCurvePoints([
      { input: 1, output: 0.5 },
      { input: Number.NaN, output: 0 },
      { input: 0.2, output: 2 },
      { input: -1, output: 0.1 },
      { input: 0.5, output: Number.POSITIVE_INFINITY },
    ]);
    expect(points).toEqual([
      { x: 0, y: 0.1 },
      { x: 0.2, y: 1 },
      { x: 1, y: 0.5 },
    ]);
  });
});
