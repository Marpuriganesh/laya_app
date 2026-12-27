import { afterEach, describe, expect, it, vi } from "vitest";
import type { StudioSnapshot, StudioQuickChange } from "@/engine/brush/studio_client";
import { createQuickSettingQueue, quickValuesToApply } from "@/engine/brush/disk_quick_settings";

const invokeMock = vi.hoisted(() => vi.fn());
const listenMock = vi.hoisted(() => vi.fn());
vi.mock("@tauri-apps/api/core", () => ({ invoke: (...args: unknown[]) => invokeMock(...args) }));
vi.mock("@tauri-apps/api/event", () => ({ listen: (...args: unknown[]) => listenMock(...args) }));

import { studioClient } from "@/engine/brush/studio_client";

function deferred(): { promise: Promise<void>; resolve: () => void } {
  let resolve!: () => void;
  const promise = new Promise<void>((done) => (resolve = done));
  return { promise, resolve };
}

function snapshot(overrides: Partial<StudioSnapshot> = {}): StudioSnapshot {
  return {
    revision: 5,
    presetId: "ink.kpp",
    unsaved: { size: null, opacity: null, flow: null, spacing: null },
    dirty: false,
    ...overrides,
  } as StudioSnapshot;
}

afterEach(() => {
  invokeMock.mockReset();
  listenMock.mockReset();
});

describe("quick-setting queue", () => {
  it("keeps only the newest unsent value of a field while one call is in flight", async () => {
    const gate = deferred();
    const sent: Array<[string, StudioQuickChange]> = [];
    const queue = createQuickSettingQueue(async (presetId, change) => {
      sent.push([presetId, change]);
      if (sent.length === 1) await gate.promise;
    });

    queue.enqueue("ink.kpp", { field: "size", value: 1 });
    queue.enqueue("ink.kpp", { field: "size", value: 2 });
    queue.enqueue("ink.kpp", { field: "size", value: 3 });
    expect(queue.hasUnsent("ink.kpp", "size")).toBe(true);
    gate.resolve();
    await queue.settled();

    expect(sent).toEqual([
      ["ink.kpp", { field: "size", value: 1 }],
      ["ink.kpp", { field: "size", value: 3 }],
    ]);
    expect(queue.hasUnsent("ink.kpp", "size")).toBe(false);
  });

  it("never runs two calls at once and keeps the order of different fields", async () => {
    let running = 0;
    let maxRunning = 0;
    const order: string[] = [];
    const queue = createQuickSettingQueue(async (_presetId, change) => {
      running++;
      maxRunning = Math.max(maxRunning, running);
      order.push(change.field);
      await new Promise((done) => setTimeout(done, 0));
      running--;
    });

    queue.enqueue("ink.kpp", { field: "size", value: 4 });
    queue.enqueue("ink.kpp", { field: "opacity", value: 0.5 });
    queue.enqueue("ink.kpp", { field: "flow", value: 0.7 });
    await queue.settled();

    expect(maxRunning).toBe(1);
    expect(order).toEqual(["size", "opacity", "flow"]);
  });

  it("logs a failed call and moves on to the next one", async () => {
    const warn = vi.spyOn(console, "warn").mockImplementation(() => undefined);
    const sent: string[] = [];
    const queue = createQuickSettingQueue(async (_presetId, change) => {
      sent.push(change.field);
      if (change.field === "size") throw new Error("preset missing");
    });

    queue.enqueue("ink.kpp", { field: "size", value: 4 });
    queue.enqueue("ink.kpp", { field: "opacity", value: 0.5 });
    await queue.settled();

    expect(sent).toEqual(["size", "opacity"]);
    expect(warn).toHaveBeenCalled();
    warn.mockRestore();
  });
});

describe("quickValuesToApply", () => {
  it("returns the unsaved values Rust holds for the active preset", () => {
    const values = quickValuesToApply(
      snapshot({
        unsaved: { size: 0.01, opacity: 0.4, flow: null, spacing: { value: 2.5, auto: true } },
      }),
      "ink.kpp",
      4,
      () => false
    );
    expect(values).toEqual({ size: 0.01, opacity: 0.4, spacing: { value: 2.5, auto: true } });
  });

  it("ignores a snapshot for another preset", () => {
    expect(quickValuesToApply(snapshot({ presetId: "other.kpp" }), "ink.kpp", 0, () => false)).toBeNull();
  });

  it("ignores a snapshot that is not newer than the last one applied", () => {
    expect(quickValuesToApply(snapshot({ revision: 5 }), "ink.kpp", 5, () => false)).toBeNull();
    expect(quickValuesToApply(snapshot({ revision: 4 }), "ink.kpp", 5, () => false)).toBeNull();
  });

  it("leaves out a field the user changed again and has not sent yet", () => {
    const values = quickValuesToApply(
      snapshot({ unsaved: { size: 3, opacity: 0.2, flow: null, spacing: null } }),
      "ink.kpp",
      0,
      (field) => field === "size"
    );
    expect(values).toEqual({ opacity: 0.2 });
  });

  it("returns an empty set when the snapshot has no unsaved values (after a save)", () => {
    expect(quickValuesToApply(snapshot({ dirty: false }), "ink.kpp", 0, () => false)).toEqual({});
  });
});

describe("studioClient quick-setting calls", () => {
  it("sends rust_studio_set with presetId and the change", async () => {
    invokeMock.mockResolvedValue(9);
    await expect(studioClient.setQuick("ink.kpp", { field: "spacing", value: 0.2, auto: false })).resolves.toBe(9);
    expect(invokeMock).toHaveBeenLastCalledWith("rust_studio_set", {
      presetId: "ink.kpp",
      change: { field: "spacing", value: 0.2, auto: false },
    });
  });

  it("listens to brush-changed and passes the payload on", async () => {
    const stop = vi.fn();
    listenMock.mockResolvedValue(stop);
    const handler = vi.fn();
    await studioClient.onBrushChanged(handler);
    expect(listenMock).toHaveBeenCalledWith("brush-changed", expect.any(Function));
    const callback = listenMock.mock.calls[0][1] as (event: { payload: StudioSnapshot }) => void;
    callback({ payload: snapshot({ revision: 7 }) });
    expect(handler).toHaveBeenCalledWith(expect.objectContaining({ revision: 7 }));
  });
});
