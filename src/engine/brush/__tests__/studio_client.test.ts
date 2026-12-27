import { describe, expect, it, vi, beforeEach } from "vitest";

const invokeMock = vi.fn();
vi.mock("@tauri-apps/api/core", () => ({ invoke: (...args: unknown[]) => invokeMock(...args) }));

import { studioClient } from "@/engine/brush/studio_client";

describe("studioClient", () => {
  beforeEach(() => invokeMock.mockReset());

  it("calls the three read-only Studio commands with presetId", async () => {
    invokeMock.mockResolvedValue(null);
    await studioClient.open("Ink.kpp");
    expect(invokeMock).toHaveBeenLastCalledWith("rust_studio_open", { presetId: "Ink.kpp" });
    await studioClient.tipImage("Ink.kpp");
    expect(invokeMock).toHaveBeenLastCalledWith("rust_studio_tip_image", { presetId: "Ink.kpp" });
    await studioClient.patternImage("Ink.kpp");
    expect(invokeMock).toHaveBeenLastCalledWith("rust_studio_pattern_image", { presetId: "Ink.kpp" });
  });

  it("returns image bytes as Uint8Array and null when Rust has no image", async () => {
    invokeMock.mockResolvedValueOnce([137, 80, 78, 71]);
    const bytes = await studioClient.tipImage("Ink.kpp");
    expect(bytes).toBeInstanceOf(Uint8Array);
    expect(Array.from(bytes ?? [])).toEqual([137, 80, 78, 71]);
    invokeMock.mockResolvedValueOnce(null);
    expect(await studioClient.patternImage("Ink.kpp")).toBeNull();
  });

  it("propagates command errors so the UI can show them", async () => {
    invokeMock.mockRejectedValueOnce("preset Ink.kpp is not a file");
    await expect(studioClient.open("Ink.kpp")).rejects.toBe("preset Ink.kpp is not a file");
  });
});

describe("studioClient previews", () => {
  beforeEach(() => invokeMock.mockReset());

  it("sends the stroke, pad size and ink to the stroke preview command", async () => {
    invokeMock.mockResolvedValue(new Uint8Array([0, 0, 0, 0]).buffer);
    const points = [{ x: 1, y: 2, pressure: 0.5, tiltX: 0, tiltY: 0, timeMs: 0 }];
    const pixels = await studioClient.strokePreview("Ink.kpp", 440, 600, points, [24, 24, 27]);
    expect(invokeMock).toHaveBeenLastCalledWith("rust_studio_stroke_preview", {
      presetId: "Ink.kpp",
      width: 440,
      height: 600,
      points,
      ink: [24, 24, 27],
    });
    expect(pixels).toBeInstanceOf(Uint8ClampedArray);
    expect(pixels.length).toBe(4);
  });

  it("sends the strip size to the strip preview command", async () => {
    invokeMock.mockResolvedValue(new ArrayBuffer(8));
    const pixels = await studioClient.stripPreview("Ink.kpp", 240, 36);
    expect(invokeMock).toHaveBeenLastCalledWith("rust_studio_strip_preview", { presetId: "Ink.kpp", width: 240, height: 36 });
    expect(pixels.length).toBe(8);
  });

  it("propagates a refused preview so the caller can show it", async () => {
    invokeMock.mockRejectedValueOnce("preview size 0x600 is outside 1..=4096");
    await expect(studioClient.strokePreview("Ink.kpp", 0, 600, [], [0, 0, 0])).rejects.toBe("preview size 0x600 is outside 1..=4096");
  });
});
