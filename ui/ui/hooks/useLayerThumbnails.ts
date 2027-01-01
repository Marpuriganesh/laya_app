import { useEffect, useRef, useState } from "react";
import type { LayerItem } from "@/types/layer";
import { decodeThumbnailBytes, THUMBNAIL_MAX_EDGE, type ThumbnailImage } from "@/ui/components/layers/layerThumbnailModel";

/** How often the open panel checks Rust's layer revisions. The check is a lock-free copy of a few counters. */
const REVISION_POLL_MS = 300;

export interface LayerThumbnails {
  readonly pixels: Readonly<Record<string, ThumbnailImage>>;
  readonly masks: Readonly<Record<string, ThumbnailImage>>;
}

/** Rust's `LayerRevisions`: `all` moves for changes that may touch any layer, `layers` for one layer id. */
export interface LayerRevisions {
  readonly all: number;
  readonly layers: Readonly<Record<string, number>>;
}

/** One layer's fetched thumbnails and the revision they were fetched at. `null` means Rust sent no image (empty). */
export interface CachedLayerThumbnail {
  readonly revision: number;
  readonly hasMask: boolean;
  readonly pixels: ThumbnailImage | null;
  readonly mask: ThumbnailImage | null;
}

export type LayerThumbnailCache = Map<string, CachedLayerThumbnail>;

type Invoke = <T>(command: string, args?: Record<string, unknown>) => Promise<T>;

/** A layer's effective revision: moves on any change that touches it. Rust's `all + layers[id]`, never goes back. */
export function effectiveRevision(revisions: LayerRevisions, layerId: string): number {
  return revisions.all + (revisions.layers[layerId] ?? 0);
}

async function fetchLayerThumbnail(invoke: Invoke, layer: LayerItem, revision: number): Promise<CachedLayerThumbnail> {
  const pixels = decodeThumbnailBytes(await invoke<ArrayBuffer>("rust_layer_thumbnail", { id: layer.id, maxEdge: THUMBNAIL_MAX_EDGE, mask: false }));
  const mask = layer.mask
    ? decodeThumbnailBytes(await invoke<ArrayBuffer>("rust_layer_thumbnail", { id: layer.id, maxEdge: THUMBNAIL_MAX_EDGE, mask: true }))
    : null;
  return { revision, hasMask: Boolean(layer.mask), pixels, mask };
}

/**
 * Brings `cache` up to date with `revisions`. Only layers whose effective revision moved (or that are new, or that gained
 * a mask) are fetched. A layer whose fetch fails (refused while the GPU owns the pixels) keeps its old entry, so the next
 * poll retries it; the other layers are still fetched. Entries for layers no longer present are dropped.
 * Returns whether the cache changed and whether any fetch failed.
 */
export async function updateLayerThumbnailCache(
  invoke: Invoke,
  layers: readonly LayerItem[],
  revisions: LayerRevisions,
  cache: LayerThumbnailCache,
): Promise<{ changed: boolean; failed: boolean }> {
  let changed = false;
  let failed = false;
  const presentIds = new Set(layers.map((layer) => layer.id));
  for (const id of [...cache.keys()]) {
    if (!presentIds.has(id)) {
      cache.delete(id);
      changed = true;
    }
  }
  for (const layer of layers) {
    const revision = effectiveRevision(revisions, layer.id);
    const cached = cache.get(layer.id);
    if (cached && cached.revision === revision && cached.hasMask === Boolean(layer.mask)) continue;
    try {
      cache.set(layer.id, await fetchLayerThumbnail(invoke, layer, revision));
      changed = true;
    } catch (error) {
      failed = true;
      console.warn(`Layer thumbnail for ${layer.id} not refreshed:`, error);
    }
  }
  return { changed, failed };
}

/** Cache entries in the shape the panel reads. Layers without an image are left out, as before. */
export function thumbnailsFromCache(layers: readonly LayerItem[], cache: LayerThumbnailCache): LayerThumbnails {
  const pixels: Record<string, ThumbnailImage> = {};
  const masks: Record<string, ThumbnailImage> = {};
  for (const layer of layers) {
    const entry = cache.get(layer.id);
    if (entry?.pixels) pixels[layer.id] = entry.pixels;
    if (entry?.mask) masks[layer.id] = entry.mask;
  }
  return { pixels, masks };
}

/**
 * Layer thumbnails for the open layers panel. Rust bumps revisions after a change is visible (see
 * rust/app/src/layer_thumbnails.rs). The hook fetches only the layers whose revision moved. Nothing is fetched mid-stroke,
 * because no revision moves then. A refused fetch leaves that layer's cache entry old, so the next poll retries it.
 */
export function useLayerThumbnails(layers: readonly LayerItem[]): LayerThumbnails {
  const [thumbnails, setThumbnails] = useState<LayerThumbnails>({ pixels: {}, masks: {} });
  const layersRef = useRef(layers);
  const cacheRef = useRef<LayerThumbnailCache>(new Map());
  // Re-run the polling effect only when the layer set changes, not on every opacity or name edit.
  const layerSetKey = layers.map((layer) => `${layer.id}:${layer.mask ? "m" : "-"}`).join("|");

  useEffect(() => {
    layersRef.current = layers;
  }, [layers]);

  useEffect(() => {
    let cancelled = false;
    let busy = false;
    let invoke: Invoke | null = null;

    const refresh = async () => {
      if (busy || cancelled) return;
      busy = true;
      try {
        invoke ??= (await import("@tauri-apps/api/core")).invoke as Invoke;
        const revisions = await invoke<LayerRevisions>("rust_layer_thumbnail_revisions");
        const { changed } = await updateLayerThumbnailCache(invoke, layersRef.current, revisions, cacheRef.current);
        if (changed && !cancelled) setThumbnails(thumbnailsFromCache(layersRef.current, cacheRef.current));
      } catch (error) {
        console.warn("Layer thumbnails not refreshed:", error);
      } finally {
        busy = false;
      }
    };

    void refresh();
    const timer = setInterval(() => void refresh(), REVISION_POLL_MS);
    return () => {
      cancelled = true;
      clearInterval(timer);
    };
  }, [layerSetKey]);

  return thumbnails;
}
