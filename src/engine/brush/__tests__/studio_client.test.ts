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
