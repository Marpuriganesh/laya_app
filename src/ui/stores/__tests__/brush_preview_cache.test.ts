import { describe, expect, it, vi } from "vitest";
import { createBrushPreviewCache, type PreviewPixels } from "@/ui/stores/brush_preview_cache";

const pixelsOf = (width: number, height: number): PreviewPixels => new Uint8ClampedArray(width * height * 4) as PreviewPixels;

/** A fetcher whose calls are resolved by the test, one at a time. */
function controlledFetcher() {
  const pending: Array<{ resolve: (value: PreviewPixels | null) => void; args: [string, number, number] }> = [];
  let inFlight = 0;
  let maxInFlight = 0;
  const fetcher = vi.fn((presetId: string, width: number, height: number) => {
    inFlight += 1;
    maxInFlight = Math.max(maxInFlight, inFlight);
    return new Promise<PreviewPixels | null>((resolve) => {
      pending.push({
        args: [presetId, width, height],
        resolve: (value) => {
          inFlight -= 1;
          resolve(value);
        },
      });
    });
  });
  return { fetcher, pending, maxInFlight: () => maxInFlight };
}

const flush = () => new Promise((resolve) => setTimeout(resolve, 0));

describe("brush preview cache", () => {
  it("fetches each brush and size once and reuses the pixels", async () => {
    const fetcher = vi.fn(async (_id: string, width: number, height: number) => pixelsOf(width, height));
    const cache = createBrushPreviewCache(fetcher);
    const first = await cache.request("Ink.kpp", 10, 4);
    const second = await cache.request("Ink.kpp", 10, 4);
    expect(first).toBe(second);
    expect(fetcher).toHaveBeenCalledTimes(1);
    await cache.request("Ink.kpp", 20, 4);
    expect(fetcher).toHaveBeenCalledTimes(2);
  });

  it("never runs more requests at once than the limit, and starts waiting ones in order", async () => {
    const controlled = controlledFetcher();
    const cache = createBrushPreviewCache(controlled.fetcher, 2);
    const requests = ["A.kpp", "B.kpp", "C.kpp", "D.kpp", "E.kpp"].map((id) => cache.request(id, 8, 8));
    expect(controlled.fetcher).toHaveBeenCalledTimes(2);
    expect(controlled.pending.map((p) => p.args[0])).toEqual(["A.kpp", "B.kpp"]);

    controlled.pending[0].resolve(pixelsOf(8, 8));
    await flush();
    expect(controlled.fetcher).toHaveBeenCalledTimes(3);
    expect(controlled.pending[2].args[0]).toBe("C.kpp");

    for (const job of controlled.pending) job.resolve(pixelsOf(8, 8));
    await flush();
    for (const job of controlled.pending) job.resolve(pixelsOf(8, 8));
    await Promise.all(requests);
    expect(controlled.maxInFlight()).toBe(2);
  });

  it("drops a failed request from the cache so the next request tries again", async () => {
    const fetcher = vi.fn(async (): Promise<PreviewPixels | null> => null);
    const cache = createBrushPreviewCache(fetcher);
    expect(await cache.request("Ink.kpp", 10, 4)).toBeNull();
    expect(await cache.request("Ink.kpp", 10, 4)).toBeNull();
    expect(fetcher).toHaveBeenCalledTimes(2);
  });

  it("clear forgets every preview and bumps the revision that mounted previews watch", async () => {
    const fetcher = vi.fn(async (_id: string, width: number, height: number) => pixelsOf(width, height));
    const cache = createBrushPreviewCache(fetcher);
    await cache.request("Ink.kpp", 10, 4);
    const before = cache.revisionStore.getState().revision;
    cache.clear();
    expect(cache.revisionStore.getState().revision).toBe(before + 1);
    await cache.request("Ink.kpp", 10, 4);
    expect(fetcher).toHaveBeenCalledTimes(2);
  });
});
