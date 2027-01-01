import { describe, it, expect } from "vitest";
import type { LayerItem } from "@/types/layer";
import {
  BLEND_MODE_OPTIONS,
  blendModeCode,
  blendModeLabel,
  countNonBackgroundLayers,
  canDeleteLayer,
} from "../layerRowModel";

function layer(overrides: Partial<LayerItem> = {}): LayerItem {
  return {
    id: "l",
    name: "Layer",
    visible: true,
    opacity: 1,
    blendMode: "normal",
    locked: false,
    alphaLocked: false,
    isClipped: false,
    kind: "raster",
    ...overrides,
  };
}

describe("blend mode codes", () => {
  it("gives every blend mode a unique code", () => {
    const codes = BLEND_MODE_OPTIONS.map((o) => o.code);
    expect(new Set(codes).size).toBe(BLEND_MODE_OPTIONS.length);
    expect(BLEND_MODE_OPTIONS).toHaveLength(16);
  });
  it("maps known modes to their short codes", () => {
    expect(blendModeCode("normal")).toBe("N");
    expect(blendModeCode("multiply")).toBe("M");
    expect(blendModeCode("screen")).toBe("Sc");
  });
  it("returns labels for known modes", () => {
    expect(blendModeLabel("parallel")).toBe("Krita Parallel");
  });
});

describe("canDeleteLayer", () => {
  it("never allows deleting the background", () => {
    expect(canDeleteLayer(layer({ isBackground: true }), 5)).toBe(false);
  });
  it("blocks deleting the only non-background layer", () => {
    expect(canDeleteLayer(layer(), 1)).toBe(false);
    expect(canDeleteLayer(layer(), 0)).toBe(false);
  });
  it("allows deleting when another non-background layer exists", () => {
    expect(canDeleteLayer(layer(), 2)).toBe(true);
  });
});

describe("countNonBackgroundLayers", () => {
  it("excludes background layers", () => {
    const layers = [layer({ id: "a" }), layer({ id: "b" }), layer({ id: "bg", isBackground: true })];
    expect(countNonBackgroundLayers(layers)).toBe(2);
    expect(countNonBackgroundLayers([])).toBe(0);
  });
});
