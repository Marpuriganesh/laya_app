import { describe, expect, it, vi, beforeEach } from "vitest";

const invokeMock = vi.fn();
vi.mock("@tauri-apps/api/core", () => ({ invoke: (...args: unknown[]) => invokeMock(...args) }));

import { brushRecordApi } from "@/engine/brush/brush_record_api";

describe("brushRecordApi", () => {
  beforeEach(() => invokeMock.mockReset());

  it("maps each action to its Rust command with the expected arguments", async () => {
    invokeMock.mockResolvedValue(undefined);
    await brushRecordApi.start();
    expect(invokeMock).toHaveBeenLastCalledWith("rust_record_start", { replaceId: null });
    await brushRecordApi.start("1716000000123");
    expect(invokeMock).toHaveBeenLastCalledWith("rust_record_start", { replaceId: "1716000000123" });
    await brushRecordApi.stop();
    expect(invokeMock).toHaveBeenLastCalledWith("rust_record_stop");
    await brushRecordApi.remove("1716000000123");
    expect(invokeMock).toHaveBeenLastCalledWith("rust_record_delete", { id: "1716000000123" });
    await brushRecordApi.list();
    expect(invokeMock).toHaveBeenLastCalledWith("rust_record_list");
  });
});
