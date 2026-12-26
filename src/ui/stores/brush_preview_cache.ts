/**
 * Brush library preview cache. Each preview is painted by the Rust engine (`rust_brush_preview`) and
 * returned as raw RGBA pixels. At most `MAX_CONCURRENT` requests run at a time, and each size of each
 * brush is fetched once until the cache is cleared (after a save or a library change).
 * The UI thread only waits for the reply: all painting happens in Rust.
 */

import { createStore, type StoreApi } from "zustand/vanilla";

/** Preview requests in flight at once. Keeps the bridge and the Rust blocking pool calm. */
const MAX_CONCURRENT = 2;

/** RGBA pixels of one preview, `width * height * 4` bytes. */
export type PreviewPixels = Uint8ClampedArray<ArrayBuffer>;

/** Fetches one preview. Resolves null when no preview exists. */
export type PreviewFetcher = (presetId: string, width: number, height: number) => Promise<PreviewPixels | null>;

export interface BrushPreviewCache {
  /** Mounted previews listen to this and fetch again when it changes. */
  revisionStore: StoreApi<{ revision: number }>;
  request(presetId: string, width: number, height: number): Promise<PreviewPixels | null>;
  clear(): void;
}

/**
 * A cache around `fetchPixels`. A request that fails (null) is dropped from the cache, so a later
 * request tries again. Requests beyond `maxConcurrent` wait in arrival order.
 */
export function createBrushPreviewCache(fetchPixels: PreviewFetcher, maxConcurrent = MAX_CONCURRENT): BrushPreviewCache {
  const cache = new Map<string, Promise<PreviewPixels | null>>();
  const waiting: Array<() => void> = [];
  let running = 0;
  const revisionStore = createStore<{ revision: number }>()(() => ({ revision: 0 }));

  /** Runs `task` once a slot is free. */
  const runLimited = <T,>(task: () => Promise<T>): Promise<T> =>
    new Promise<T>((resolve, reject) => {
      const start = () => {
        running += 1;
        task()
          .then(resolve, reject)
          .finally(() => {
            running -= 1;
            waiting.shift()?.();
          });
      };
      if (running < maxConcurrent) start();
      else waiting.push(start);
    });

  return {
    revisionStore,
    request(presetId, width, height) {
      const key = `${presetId}|${width}x${height}`;
      const cached = cache.get(key);
      if (cached) return cached;
      const pending = runLimited(() => fetchPixels(presetId, width, height)).then((pixels) => {
        if (pixels === null) cache.delete(key);
        return pixels;
      });
      cache.set(key, pending);
      return pending;
    },
    clear() {
      cache.clear();
      revisionStore.setState((state) => ({ revision: state.revision + 1 }));
    },
  };
}

/** Asks Rust for one preview. Returns null (and logs) when it fails or the size does not match. */
export async function fetchPreviewFromRust(presetId: string, width: number, height: number): Promise<PreviewPixels | null> {
  try {
    const { invoke } = await import("@tauri-apps/api/core");
    const buffer = (await invoke("rust_brush_preview", { presetId, width, height })) as ArrayBuffer;
    const pixels: PreviewPixels = new Uint8ClampedArray(buffer);
    if (pixels.length !== width * height * 4) {
      console.warn(`Brush preview for ${presetId} had ${pixels.length} bytes, expected ${width * height * 4}`);
      return null;
    }
    return pixels;
  } catch (err) {
    console.warn(`Brush preview for ${presetId} failed:`, err);
    return null;
  }
}

/** The app's cache, fed by the Rust engine. */
export const brushPreviewCache = createBrushPreviewCache(fetchPreviewFromRust);
export const brushPreviewStore = brushPreviewCache.revisionStore;
export const requestBrushPreview = brushPreviewCache.request;
/** Forgets every cached preview and tells mounted previews to fetch again. Call after a brush file changes. */
export const clearBrushPreviewCache = brushPreviewCache.clear;
