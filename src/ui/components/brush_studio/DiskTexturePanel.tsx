// Texture page of a disk (.kpp) preset. Every value comes from the Rust snapshot and every edit goes to `rust_studio_set`.
// The strength is the Krita `Texture/Strength` option, shown with the Dynamics option panel.
import { useEffect, useState, type FC } from "react";
import { BrushDynamicsPanel } from "@/ui/components/BrushDynamicsPanel";
import { useStudioImage } from "@/ui/hooks/useStudioSnapshot";
import { useDiskDynamicsSnapshot } from "@/ui/hooks/useDiskDynamicsSnapshot";
import { diskQuickSettings } from "@/engine/brush/disk_quick_settings";
import { CheckField, SliderField, Section } from "./disk_field_controls";
import { AssetPicker } from "./DiskAssetPicker";
import {
  CUTOFF_POLICY_NAMES,
  TEXTURE_MODE_NAMES,
  texturePatternChange,
  textureFieldChange,
  textureModeLabel,
  type TextureFieldKey,
} from "@/engine/brush/disk_texture";
import { studioClient, type StudioTextureDto } from "@/engine/brush/studio_client";

/** Krita's texture option names, as the Dynamics panel keys them. */
const STRENGTH_KIND = "Texture/Strength";

const SELECT_CLASS =
  "w-full max-w-full bg-zinc-100 dark:bg-zinc-800 text-zinc-800 dark:text-zinc-200 text-xs rounded-lg px-2.5 py-1 border border-zinc-200 dark:border-zinc-700 cursor-pointer";

/** Pattern block: enable box, file name, pixel size, preview, and the picker of the patterns folder. */
const PatternBlock: FC<{
  presetId: string;
  texture: StudioTextureDto;
  onField: (key: TextureFieldKey, value: boolean | number) => void;
  onPattern: (fileName: string) => void;
}> = ({ presetId, texture, onField, onPattern }) => {
  const preview = useStudioImage(presetId, studioClient.patternImage);
  const [size, setSize] = useState<{ width: number; height: number } | null>(null);

  return (
    <Section title="Pattern">
      <CheckField label="Pattern enabled" checked={texture.enabled} onChange={(value) => onField("enabled", value)} />
      <div className="flex items-start gap-3">
        <div className="flex flex-col gap-1 min-w-0 flex-1 text-xs">
          <span className="font-medium text-zinc-700 dark:text-zinc-300">File</span>
          <span className="font-mono break-all text-zinc-600 dark:text-zinc-400">{texture.patternFile || "none"}</span>
          <span className="text-[11px] text-zinc-500 dark:text-zinc-400">
            Size: {size ? `${size.width} × ${size.height} px` : "unknown"}
          </span>
        </div>
        <div className="w-24 h-24 shrink-0 rounded border border-zinc-200 dark:border-white/10 bg-white flex items-center justify-center overflow-hidden">
          {preview.status === "ready" ? (
            <img
              src={preview.url}
              alt={`Pattern ${texture.patternFile}`}
              className="w-full h-full object-contain"
              onLoad={(event) => setSize({ width: event.currentTarget.naturalWidth, height: event.currentTarget.naturalHeight })}
            />
          ) : (
            <span className="text-[11px] text-zinc-500">{preview.status === "missing" ? "No preview" : "Loading"}</span>
          )}
        </div>
      </div>
      {texture.patternMissing && (
        <p role="alert" className="text-[11px] rounded-lg px-2.5 py-1.5 bg-amber-500/15 text-amber-700 dark:text-amber-400">
          Pattern file {texture.patternFile} is not in the app&apos;s patterns folder. The values are shown, but the texture is not applied to strokes.
        </p>
      )}
      <AssetPicker label="Patterns" load={studioClient.patternFiles} selected={texture.patternFile} onPick={onPattern} />
    </Section>
  );
};

/** Options block: texturing mode and the Krita numbers and flags. Every field is saved with the Studio. */
const OptionsBlock: FC<{
  texture: StudioTextureDto;
  onField: (key: TextureFieldKey, value: boolean | number) => void;
}> = ({ texture, onField }) => (
  <Section title="Options">
    <label className="flex items-center justify-between gap-2 text-xs">
      <span className="font-medium text-zinc-700 dark:text-zinc-300">Texturing mode</span>
      <select
        aria-label="Texturing mode"
        value={texture.mode}
        onChange={(event) => onField("mode", Number(event.target.value))}
        className={SELECT_CLASS}
        style={{ maxWidth: "60%" }}
      >
        {TEXTURE_MODE_NAMES.map((_, mode) => (
          <option key={mode} value={mode}>
            {textureModeLabel(mode, texture.paintedModes)}
          </option>
        ))}
      </select>
    </label>
    <CheckField label="Soft texturing" checked={texture.useSoftTexturing} onChange={(value) => onField("useSoftTexturing", value)} />
    <SliderField label="Scale" value={texture.scale} min={0.01} max={2} step={0.01} decimals={2} logarithmic onCommit={(value) => onField("scale", value)} />
    <SliderField label="Brightness" value={texture.brightness} min={-1} max={1} step={0.01} onCommit={(value) => onField("brightness", value)} />
    <SliderField label="Contrast" value={texture.contrast} min={0} max={2} step={0.01} onCommit={(value) => onField("contrast", value)} />
    <SliderField label="Neutral point" value={texture.neutralPoint} min={0} max={1} step={0.01} onCommit={(value) => onField("neutralPoint", value)} />
    <CheckField label="Invert" checked={texture.invert} onChange={(value) => onField("invert", value)} />
    <CheckField label="Auto invert on erase" checked={texture.autoInvertOnErase} onChange={(value) => onField("autoInvertOnErase", value)} />
    <SliderField label="Cutoff left" value={texture.cutoffLeft} min={0} max={255} step={1} decimals={0} onCommit={(value) => onField("cutoffLeft", Math.round(value))} />
    <SliderField label="Cutoff right" value={texture.cutoffRight} min={0} max={255} step={1} decimals={0} onCommit={(value) => onField("cutoffRight", Math.round(value))} />
    <label className="flex items-center justify-between gap-2 text-xs">
      <span className="font-medium text-zinc-700 dark:text-zinc-300">Cutoff policy</span>
      <select
        aria-label="Cutoff policy"
        value={texture.cutoffPolicy}
        onChange={(event) => onField("cutoffPolicy", Number(event.target.value))}
        className={SELECT_CLASS}
        style={{ maxWidth: "60%" }}
      >
        {CUTOFF_POLICY_NAMES.map((name, policy) => (
          <option key={policy} value={policy}>
            {name}
          </option>
        ))}
      </select>
    </label>
    <SliderField label="Offset X" value={texture.offsetX} min={0} max={4096} step={1} decimals={0} suffix="px" onCommit={(value) => onField("offsetX", Math.round(value))} />
    <CheckField label="Random offset X" checked={texture.randomOffsetX} onChange={(value) => onField("randomOffsetX", value)} />
    <SliderField label="Offset Y" value={texture.offsetY} min={0} max={4096} step={1} decimals={0} suffix="px" onCommit={(value) => onField("offsetY", Math.round(value))} />
    <CheckField label="Random offset Y" checked={texture.randomOffsetY} onChange={(value) => onField("randomOffsetY", value)} />
  </Section>
);

/**
 * The texture page for a snapshot's texture. Local values are the snapshot's until an edit; each edit is kept on
 * screen and sent through the disk queue, so a drag is not pulled back by an older snapshot.
 */
export const DiskTexturePanel: FC<{ presetId: string; texture: StudioTextureDto | null }> = ({ presetId, texture }) => {
  const [draft, setDraft] = useState(texture);
  useEffect(() => setDraft(texture), [texture]);

  if (draft === null) {
    return (
      <p className="text-xs text-zinc-500 dark:text-zinc-400">This brush has no texture. Krita stores texture settings only when a pattern is set.</p>
    );
  }

  const onField = (key: TextureFieldKey, value: boolean | number) => {
    setDraft((current) => (current === null ? current : { ...current, [key]: value }));
    diskQuickSettings.enqueue(presetId, textureFieldChange(key, value));
  };
  const onPattern = (fileName: string) => {
    setDraft((current) => (current === null ? current : { ...current, patternFile: fileName }));
    diskQuickSettings.enqueue(presetId, texturePatternChange(fileName));
  };

  return (
    <div className="flex flex-col gap-4 w-full max-w-full overflow-hidden">
      <PatternBlock presetId={presetId} texture={draft} onField={onField} onPattern={onPattern} />
      <OptionsBlock texture={draft} onField={onField} />
      <Section title="Strength">
        <BrushDynamicsPanel diskPresetId={presetId} onlyKinds={[STRENGTH_KIND]} />
      </Section>
    </div>
  );
};

/** The texture page of a disk preset, read from Rust. Shows a loading line until the snapshot arrives. */
export const DiskTexturePage: FC<{ presetId: string }> = ({ presetId }) => {
  const snapshot = useDiskDynamicsSnapshot(presetId);
  if (snapshot === null || snapshot.presetId !== presetId) {
    return <p className="text-xs text-zinc-500 dark:text-zinc-400">Loading texture…</p>;
  }
  return <DiskTexturePanel presetId={presetId} texture={snapshot.texture} />;
};
