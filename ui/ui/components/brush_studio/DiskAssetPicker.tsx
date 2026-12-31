// Thumbnail grid for picking a tip image or a pattern from the app's folders. The list and thumbnails come from Rust;
// picking a file sends one change (`tipFile` or `texturePattern`). Adding or deleting files is not done here.
import { useEffect, useState, type FC } from "react";
import type { StudioAsset } from "@/engine/brush/studio_client";

type AssetsState = { status: "loading" } | { status: "ready"; assets: readonly StudioAsset[] } | { status: "error"; message: string };

/** The files from `load`, once. A failed read is shown as an error line, not as an empty folder. */
export function useStudioAssets(load: () => Promise<StudioAsset[]>): AssetsState {
  const [state, setState] = useState<AssetsState>({ status: "loading" });
  useEffect(() => {
    let active = true;
    load().then(
      (assets) => {
        if (active) setState({ status: "ready", assets });
      },
      (error: unknown) => {
        if (active) setState({ status: "error", message: String(error) });
      }
    );
    return () => {
      active = false;
    };
  }, [load]);
  return state;
}

/** An object URL per thumbnail, revoked when the list changes or unmounts. */
function useThumbnailUrls(assets: readonly StudioAsset[]): Record<string, string> {
  const [urls, setUrls] = useState<Record<string, string>>({});
  useEffect(() => {
    const created: string[] = [];
    const next: Record<string, string> = {};
    for (const asset of assets) {
      if (asset.thumbnail === null) continue;
      const url = URL.createObjectURL(new Blob([asset.thumbnail as BlobPart], { type: "image/png" }));
      created.push(url);
      next[asset.name] = url;
    }
    setUrls(next);
    return () => created.forEach((url) => URL.revokeObjectURL(url));
  }, [assets]);
  return urls;
}

export interface AssetGridProps {
  /** Names the grid for screen readers, e.g. "Tip images". */
  label: string;
  assets: readonly StudioAsset[];
  /** The file the preset uses now. It is shown pressed. */
  selected: string;
  onPick: (fileName: string) => void;
}

/** The thumbnail grid. A file the engine does not paint says so under its name. */
export const AssetGrid: FC<AssetGridProps> = ({ label, assets, selected, onPick }) => {
  const urls = useThumbnailUrls(assets);
  if (assets.length === 0) {
    return <p className="text-[11px] text-zinc-500 dark:text-zinc-400">No files in this folder yet.</p>;
  }
  return (
    <div role="group" aria-label={label} className="grid grid-cols-3 gap-2 w-full max-w-full max-h-64 overflow-y-auto overflow-x-hidden">
      {assets.map((asset) => {
        const isSelected = asset.name === selected;
        return (
          <button
            key={asset.name}
            type="button"
            aria-pressed={isSelected}
            title={asset.painted ? asset.name : `${asset.name} (not painted yet)`}
            onClick={() => onPick(asset.name)}
            className={`flex flex-col items-center gap-1 min-w-0 p-1.5 rounded-lg border text-left cursor-pointer ${
              isSelected ? "border-blue-600 bg-blue-600/10" : "border-zinc-200 dark:border-white/10 hover:bg-zinc-100 dark:hover:bg-zinc-800/60"
            }`}
          >
            <span className="w-full aspect-square rounded bg-white dark:bg-zinc-900 flex items-center justify-center overflow-hidden">
              {urls[asset.name] ? (
                <img src={urls[asset.name]} alt="" className="w-full h-full object-contain" />
              ) : (
                <span className="text-[10px] text-zinc-500">No preview</span>
              )}
            </span>
            <span className="w-full truncate text-[10px] font-mono text-zinc-700 dark:text-zinc-300">{asset.name}</span>
            {!asset.painted && <span className="text-[10px] text-amber-700 dark:text-amber-400">not painted yet</span>}
          </button>
        );
      })}
    </div>
  );
};

export interface AssetPickerProps {
  label: string;
  load: () => Promise<StudioAsset[]>;
  selected: string;
  onPick: (fileName: string) => void;
}

/** The grid with its own load: shows a line while the folder is read, and the error if it cannot be read. */
export const AssetPicker: FC<AssetPickerProps> = ({ label, load, selected, onPick }) => {
  const state = useStudioAssets(load);
  if (state.status === "loading") return <p className="text-[11px] text-zinc-500 dark:text-zinc-400">Loading files…</p>;
  if (state.status === "error") {
    return <p role="alert" className="text-[11px] text-amber-700 dark:text-amber-400">Could not read the folder: {state.message}</p>;
  }
  return <AssetGrid label={label} assets={state.assets} selected={selected} onPick={onPick} />;
};
