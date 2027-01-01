import { describe, expect, it, vi } from "vitest";
import type { LayerItem } from "@/types/layer";
import {
  effectiveRevision,
  thumbnailsFromCache,
  updateLayerThumbnailCache,
  type LayerRevisions,
  type LayerThumbnailCache,
} from "@/ui/hooks/useLayerThumbnails";

/** A thumbnail payload: width and height as little-endian u32, then RGBA bytes. */
function payload(width: number, height: number, rgba: number[]): ArrayBuffer {
  const bytes = new Uint8Array(8 + rgba.length);
  const view = new DataView(bytes.buffer);
  view.setUint32(0, width, true);
  view.setUint32(4, height, true);
  bytes.set(rgba, 8);
  return bytes.buffer;
}

function layer(id: string, mask = false): LayerItem {
  return { id, name: id, mask: mask ? { enabled: true } : undefined } as unknown as LayerItem;
}

/** Fake Rust: per-layer pixel colour, and a set of ids that refuse fetches (a stroke in flight). */
function fakeInvoke(colours: Record<string, number>, refusing = new Set<string>()) {
  const calls: string[] = [];
  const invoke = vi.fn(async (command: string, args?: Record<string, unknown>) => {
    if (command !== "rust_layer_thumbnail") throw new Error(`unexpected ${command}`);
    const id = String(args?.id);
    calls.push(`${id}${args?.mask ? ":mask" : ""}`);
    if (refusing.has(id)) throw new Error("the GPU has not landed the last stroke yet");
    return payload(1, 1, [colours[id] ?? 0, 0, 0, 255]);
  });
  return { invoke: invoke as never, calls, refusing };
}

const revisions = (all: number, layers: Record<string, number> = {}): LayerRevisions => ({ all, layers });

describe("effectiveRevision", () => {
  it("adds the all-layers counter to the layer's own counter", () => {
    expect(effectiveRevision(revisions(3, { a: 2 }), "a")).toBe(5);
    expect(effectiveRevision(revisions(3, { a: 2 }), "b")).toBe(3);
  });
});

describe("updateLayerThumbnailCache", () => {
  it("fetches every layer the first time, then nothing while revisions hold still", async () => {
    const cache: LayerThumbnailCache = new Map();
    const fake = fakeInvoke({ a: 10, b: 20 });
    const layers = [layer("a"), layer("b")];
    expect((await updateLayerThumbnailCache(fake.invoke, layers, revisions(0), cache)).changed).toBe(true);
    expect(fake.calls).toEqual(["a", "b"]);
    fake.calls.length = 0;
    expect((await updateLayerThumbnailCache(fake.invoke, layers, revisions(0), cache)).changed).toBe(false);
    expect(fake.calls).toEqual([]);
  });

  it("refetches only the layer whose own revision moved", async () => {
    const cache: LayerThumbnailCache = new Map();
    const fake = fakeInvoke({ a: 10, b: 20, c: 30 });
    const layers = [layer("a"), layer("b"), layer("c")];
    await updateLayerThumbnailCache(fake.invoke, layers, revisions(0), cache);
    fake.calls.length = 0;
    await updateLayerThumbnailCache(fake.invoke, layers, revisions(0, { b: 1 }), cache);
    expect(fake.calls).toEqual(["b"]);
  });

  it("a refused fetch keeps the old revision, so the next poll retries the same revision", async () => {
    const cache: LayerThumbnailCache = new Map();
    const fake = fakeInvoke({ a: 10 }, new Set(["a"]));
    const layers = [layer("a")];
    const first = await updateLayerThumbnailCache(fake.invoke, layers, revisions(1), cache);
    expect(first).toEqual({ changed: false, failed: true });
    expect(cache.has("a")).toBe(false);
    // The GPU lands the stroke; the revision has not moved since the refusal.
    fake.refusing.clear();
    const second = await updateLayerThumbnailCache(fake.invoke, layers, revisions(1), cache);
    expect(second).toEqual({ changed: true, failed: false });
    expect(cache.get("a")?.revision).toBe(1);
    expect(thumbnailsFromCache(layers, cache).pixels.a?.rgba[0]).toBe(10);
  });

  it("a refusal on one layer does not stop the other layers from updating", async () => {
    const cache: LayerThumbnailCache = new Map();
    const fake = fakeInvoke({ a: 10, b: 20 }, new Set(["a"]));
    const layers = [layer("a"), layer("b")];
    const result = await updateLayerThumbnailCache(fake.invoke, layers, revisions(1), cache);
    expect(result).toEqual({ changed: true, failed: true });
    expect(cache.has("b")).toBe(true);
    expect(cache.has("a")).toBe(false);
  });

  it("fetches a mask when the layer gains one, even at the same revision", async () => {
    const cache: LayerThumbnailCache = new Map();
    const fake = fakeInvoke({ a: 10 });
    await updateLayerThumbnailCache(fake.invoke, [layer("a")], revisions(0), cache);
    fake.calls.length = 0;
    await updateLayerThumbnailCache(fake.invoke, [layer("a", true)], revisions(0), cache);
    expect(fake.calls).toEqual(["a", "a:mask"]);
  });

  it("drops cache entries for layers that were removed", async () => {
    const cache: LayerThumbnailCache = new Map();
    const fake = fakeInvoke({ a: 10, b: 20 });
    await updateLayerThumbnailCache(fake.invoke, [layer("a"), layer("b")], revisions(0), cache);
    const result = await updateLayerThumbnailCache(fake.invoke, [layer("a")], revisions(0), cache);
    expect(result.changed).toBe(true);
    expect(cache.has("b")).toBe(false);
  });
});
