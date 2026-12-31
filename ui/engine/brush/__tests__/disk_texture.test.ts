import { describe, expect, it } from "vitest";
import { parseTextureNumber, textureFieldChange, textureModeLabel, TEXTURE_MODE_NAMES, type TextureFieldKey } from "@/engine/brush/disk_texture";

describe("texture field changes", () => {
  it("sends each field under the name Rust's StudioChange takes", () => {
    const cases: [TextureFieldKey, boolean | number, unknown][] = [
      ["enabled", false, { field: "textureEnabled", value: false }],
      ["mode", 5, { field: "textureMode", value: 5 }],
      ["scale", 0.5, { field: "textureScale", value: 0.5 }],
      ["brightness", -0.2, { field: "textureBrightness", value: -0.2 }],
      ["contrast", 1.2, { field: "textureContrast", value: 1.2 }],
      ["neutralPoint", 0.3, { field: "textureNeutralPoint", value: 0.3 }],
      ["invert", true, { field: "textureInvert", value: true }],
      ["autoInvertOnErase", true, { field: "textureAutoInvertOnErase", value: true }],
      ["useSoftTexturing", true, { field: "textureSoftTexturing", value: true }],
      ["cutoffLeft", 10, { field: "textureCutoffLeft", value: 10 }],
      ["cutoffRight", 200, { field: "textureCutoffRight", value: 200 }],
      ["cutoffPolicy", 2, { field: "textureCutoffPolicy", value: 2 }],
      ["offsetX", 12, { field: "textureOffsetX", value: 12 }],
      ["offsetY", 7, { field: "textureOffsetY", value: 7 }],
      ["randomOffsetX", true, { field: "textureRandomOffsetX", value: true }],
      ["randomOffsetY", false, { field: "textureRandomOffsetY", value: false }],
    ];
    for (const [key, value, expected] of cases) {
      expect(textureFieldChange(key, value), key).toEqual(expected);
    }
  });
});

describe("texture mode labels", () => {
  it("has the sixteen Krita mode names", () => {
    expect(TEXTURE_MODE_NAMES.length).toBe(16);
    expect(TEXTURE_MODE_NAMES[1]).toBe("Subtract");
    expect(TEXTURE_MODE_NAMES[15]).toBe("Linear Height (Photoshop)");
  });

  it("marks a mode the engine does not paint", () => {
    expect(textureModeLabel(0, [0, 1, 4, 5])).toBe("Multiply");
    expect(textureModeLabel(2, [0, 1, 4, 5])).toBe("Lightness Map (not painted yet)");
  });
});

describe("parseTextureNumber", () => {
  it("reads numbers and treats blank or non-numeric text as no edit", () => {
    expect(parseTextureNumber("0.5")).toBe(0.5);
    expect(parseTextureNumber(" -1 ")).toBe(-1);
    expect(parseTextureNumber("")).toBeNull();
    expect(parseTextureNumber("   ")).toBeNull();
    expect(parseTextureNumber("abc")).toBeNull();
    expect(parseTextureNumber("Infinity")).toBeNull();
  });
});
