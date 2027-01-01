import { useEffect, useRef, useState } from "react";
import type { LayerItem } from "@/types/layer";
import { decodeThumbnailBytes, THUMBNAIL_MAX_EDGE, type ThumbnailImage } from "@/ui/components/layers/layerThumbnailModel";

/** How often the open panel checks Rust's layer revision. The check is a lock-free read. */
const REVISION_POLL_MS = 300;

export interface LayerThumbnails {
  readonly pixels: Readonly<Record<string, ThumbnailImage>>;
  readonly masks: Readonly<Record<string, ThumbnailImage>>;
}

type Invoke = <T>(command: string, args?: Record<string, unknown>) => Promise<T>;

/** Fetches every layer's pixel thumbnail, and its mask thumbnail when it has one. Throws if any call fails. */
async function fetchLayerThumbnails(invoke: Invoke, layers: readonly LayerItem[]): Promise<LayerThumbnails> {
  const pixels: Record<string, ThumbnailImage> = {};
  const masks: Record<string, ThumbnailImage> = {};
  for (const layer of layers) {
    const pixelImage = decodeThumbnailBytes(await invoke<ArrayBuffer>("rust_layer_thumbnail", { id: layer.id, maxEdge: THUMBNAIL_MAX_EDGE, mask: false }));
    if (pixelImage) pixels[layer.id] = pixelImage;
    if (layer.mask) {
      const maskImage = decodeThumbnailBytes(await invoke<ArrayBuffer>("rust_layer_thumbnail", { id: layer.id, maxEdge: THUMBNAIL_MAX_EDGE, mask: true }));
      if (maskImage) masks[layer.id] = maskImage;
    }
  }
  return { pixels, masks };
}

/**
 * Layer thumbnails for the open layers panel. Rust bumps a revision after each stroke end and layer edit. The hook
 * fetches only when that revision moves, or when the layer set changes. Nothing is fetched mid-stroke, because the
 * revision does not move then. A refused or failed fetch keeps the old revision, so the next poll retries.
 */
export function useLayerThumbnails(layers: readonly LayerItem[]): LayerThumbnails {
  const [thumbnails, setThumbnails] = useState<LayerThumbnails>({ pixels: {}, masks: {} });
  const layersRef = useRef(layers);
  // Re-run the polling effect only when the layer set changes, not on every opacity or name edit.
  const layerSetKey = layers.map((layer) => `${layer.id}:${layer.mask ? "m" : "-"}`).join("|");

  useEffect(() => {
    layersRef.current = layers;
  }, [layers]);

  useEffect(() => {
    let cancelled = false;
    let busy = false;
    let lastRevision: number | null = null;
    let invoke: Invoke | null = null;

    const refresh = async () => {
      if (busy || cancelled) return;
      busy = true;
      try {
        invoke ??= (await import("@tauri-apps/api/core")).invoke as Invoke;
        const revision = await invoke<number>("rust_layer_thumbnail_revision");
        if (revision === lastRevision) return;
        const next = await fetchLayerThumbnails(invoke, layersRef.current);
        if (!cancelled) {
          setThumbnails(next);
          lastRevision = revision;
        }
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
