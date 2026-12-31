import { describe, expect, it } from "vitest";
import { parseCursorStyle } from "@/engine/brush/rust_brush_bridge";

describe("parseCursorStyle", () => {
  it("keeps the three known styles", () => {
    expect(parseCursorStyle("tip_outline")).toBe("tip_outline");
    expect(parseCursorStyle("circle")).toBe("circle");
    expect(parseCursorStyle("crosshair_dot")).toBe("crosshair_dot");
  });

  it("reads missing, unknown and non-string values as the default", () => {
    for (const value of [undefined, null, "", "hologram", 5, {}]) {
      expect(parseCursorStyle(value)).toBe("tip_outline");
    }
  });
});
