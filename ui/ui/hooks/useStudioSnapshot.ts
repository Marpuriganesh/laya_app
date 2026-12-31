import { useEffect, useState } from "react";
import { studioClient, type StudioSnapshot } from "@/engine/brush/studio_client";

export type StudioSnapshotState =
  | { status: "idle" }
  | { status: "loading" }
  | { status: "ready"; snapshot: StudioSnapshot }
  | { status: "error"; message: string };

interface SnapshotResult {
  presetId: string;
  state: StudioSnapshotState;
}

/**
 * Read-only snapshot of a .kpp preset, fetched from Rust. `null` (no disk file) is `idle`.
 * Re-fetches when the id changes; a response for an id that is no longer current is dropped.
 * Nothing here is stored as brush state: the snapshot is never edited.
 */
export function useStudioSnapshot(presetId: string | null): StudioSnapshotState {
  const [result, setResult] = useState<SnapshotResult | null>(null);

  useEffect(() => {
    if (presetId === null) return;
    let active = true;
    studioClient.open(presetId).then(
      (snapshot) => {
        if (active) setResult({ presetId, state: { status: "ready", snapshot } });
      },
      (error: unknown) => {
        if (active) setResult({ presetId, state: { status: "error", message: String(error) } });
      }
    );
    return () => {
      active = false;
    };
  }, [presetId]);

  if (presetId === null) return { status: "idle" };
  if (result === null || result.presetId !== presetId) return { status: "loading" };
  return result.state;
}

export type StudioImageState =
  | { status: "idle" }
  | { status: "loading" }
  | { status: "ready"; url: string }
  | { status: "missing" };

/**
 * Object URL for the tip or pattern image of a preset. `presetId` null means no image is needed.
 * Fetches again when `version` changes (the tip preview passes the snapshot revision, since its shape follows the edits).
 * Revokes the previous URL when it changes or unmounts.
 */
export function useStudioImage(
  presetId: string | null,
  fetchImage: (presetId: string) => Promise<Uint8Array | null>,
  version = 0
): StudioImageState {
  const [result, setResult] = useState<{ presetId: string; state: StudioImageState } | null>(null);

  useEffect(() => {
    if (presetId === null) return;
    let active = true;
    let url: string | null = null;
    fetchImage(presetId).then((bytes) => {
      if (!active) return;
      if (bytes === null) {
        setResult({ presetId, state: { status: "missing" } });
        return;
      }
      url = URL.createObjectURL(new Blob([bytes as BlobPart], { type: "image/png" }));
      setResult({ presetId, state: { status: "ready", url } });
    }, () => {
      if (active) setResult({ presetId, state: { status: "missing" } });
    });
    return () => {
      active = false;
      if (url !== null) URL.revokeObjectURL(url);
    };
  }, [presetId, fetchImage, version]);

  if (presetId === null) return { status: "idle" };
  if (result === null || result.presetId !== presetId) return { status: "loading" };
  return result.state;
}
