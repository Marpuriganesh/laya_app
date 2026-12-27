// Brush Tip page of a disk (.kpp) preset, laid out like Krita's Brush Tip page. Every value comes from the Rust
// snapshot and every edit goes to `rust_studio_set`. Size and spacing use the same changes as the sidebar and the
// Stroke page. Switching the tip type or the image file is not in the Studio yet, so those tabs and boxes are display only.
import { useState, type FC } from "react";
import { useStudioImage } from "@/ui/hooks/useStudioSnapshot";
import { useDiskDynamicsSnapshot } from "@/ui/hooks/useDiskDynamicsSnapshot";
import { diskQuickSettings } from "@/engine/brush/disk_quick_settings";
import { studioClient, type StudioPrecisionDto, type StudioQuickChange, type StudioSnapshot, type StudioTipDto } from "@/engine/brush/studio_client";
import {
  TIP_APPLICATION_OPTIONS,
  TIP_MASK_OPTIONS,
  TIP_RANGE,
  TIP_SHAPE_OPTIONS,
  clampToRange,
  degreesFromRadians,
  paintedLabel,
  precisionAutoChange,
  precisionLevelChange,
  sizeChange,
  spacingChange,
  tipFlagChange,
  tipImageNumberChange,
  tipNumberChange,
  tipTextChange,
} from "@/engine/brush/disk_tip";
import { CheckField, NumberField, Section } from "./disk_field_controls";

type TipSpacing = StudioSnapshot["spacing"];
type AutoTip = Extract<StudioTipDto, { kind: "auto" }>;
type PredefinedTip = Extract<StudioTipDto, { kind: "predefined" }>;

const SELECT_CLASS =
  "w-full max-w-full bg-zinc-100 dark:bg-zinc-800 text-zinc-800 dark:text-zinc-200 text-xs rounded-lg px-2.5 py-1 border border-zinc-200 dark:border-zinc-700 cursor-pointer";

const TAB_CLASS = "flex-1 px-2.5 py-1.5 rounded-lg text-xs font-medium transition-colors disabled:cursor-default";

/** A choice box. Options the file uses that Krita does not list are added, so the file's value always shows. */
const ChoiceField: FC<{
  label: string;
  value: string;
  options: readonly { id: string; label: string; painted: boolean }[];
  onChange: (value: string) => void;
}> = ({ label, value, options, onChange }) => {
  const known = options.some((option) => option.id === value);
  return (
    <label className="flex items-center justify-between gap-2 text-xs">
      <span className="font-medium text-zinc-700 dark:text-zinc-300">{label}</span>
      <select aria-label={label} value={value} onChange={(event) => onChange(event.target.value)} className={SELECT_CLASS} style={{ maxWidth: "60%" }}>
        {!known && <option value={value}>{paintedLabel(value, false)}</option>}
        {options.map((option) => (
          <option key={option.id} value={option.id}>
            {paintedLabel(option.label, option.painted)}
          </option>
        ))}
      </select>
    </label>
  );
};

/** Tip type tabs. Only the file's type is selectable, because switching the type is not in the Studio yet. */
const TipTypeTabs: FC<{ active: "auto" | "predefined" }> = ({ active }) => {
  const tabs: { id: "auto" | "predefined" | "text"; label: string; enabled: boolean }[] = [
    { id: "auto", label: "Auto", enabled: active === "auto" },
    { id: "predefined", label: "Predefined", enabled: active === "predefined" },
    { id: "text", label: paintedLabel("Text", false), enabled: false },
  ];
  return (
    <div role="tablist" aria-label="Tip type" className="flex gap-1 rounded-xl bg-zinc-100 dark:bg-zinc-800/60 p-1">
      {tabs.map((tab) => {
        const selected = tab.id === active;
        return (
          <button
            key={tab.id}
            type="button"
            role="tab"
            aria-selected={selected}
            disabled={!tab.enabled}
            title={tab.enabled ? undefined : "Switching the tip type is not in the Studio yet"}
            className={`${TAB_CLASS} ${selected ? "bg-blue-600 text-white" : "text-zinc-500 dark:text-zinc-400"}`}
          >
            {tab.label}
          </button>
        );
      })}
    </div>
  );
};

/** The tip image as the engine draws it. It follows the snapshot revision, so an edit to the shape shows at once. */
const TipPreview: FC<{ presetId: string; revision: number; caption: string }> = ({ presetId, revision, caption }) => {
  const preview = useStudioImage(presetId, studioClient.tipImage, revision);
  return (
    <div className="flex items-center gap-3">
      <div className="w-24 h-24 shrink-0 rounded border border-zinc-200 dark:border-white/10 bg-white flex items-center justify-center overflow-hidden">
        {preview.status === "ready" ? (
          <img src={preview.url} alt="Brush tip preview" className="w-full h-full object-contain" />
        ) : (
          <span className="text-[11px] text-zinc-500">{preview.status === "missing" ? "No preview" : "Loading"}</span>
        )}
      </div>
      <p className="text-[11px] text-zinc-500 dark:text-zinc-400 min-w-0">{caption}</p>
    </div>
  );
};

/** Auto tip: mask, shape, anti-alias, diameter, ratio, fades (with a link), angle, spikes, randomness and density. */
const AutoTipFields: FC<{ tip: AutoTip; send: (change: StudioQuickChange) => void }> = ({ tip, send }) => {
  const [linkFades, setLinkFades] = useState(true);
  const painted = tip.painted;
  const setHorizontalFade = (value: number) => {
    send(tipNumberChange("tipFadeHorizontal", value));
    if (linkFades) send(tipNumberChange("tipFadeVertical", value));
  };
  const fadeUnit = { min: TIP_RANGE.unit[0], max: TIP_RANGE.unit[1], step: 0.01 };

  return (
    <>
      <Section title="Shape">
        <ChoiceField
          label="Mask type"
          value={tip.maskId}
          options={TIP_MASK_OPTIONS.map((option) => ({ ...option, painted: painted.masks.includes(option.id) }))}
          onChange={(value) => send(tipTextChange("tipMaskId", value))}
        />
        <ChoiceField
          label="Shape"
          value={tip.shapeType}
          options={TIP_SHAPE_OPTIONS.map((option) => ({ ...option, painted: painted.shapes.includes(option.id) }))}
          onChange={(value) => send(tipTextChange("tipShapeType", value))}
        />
        <CheckField label="Anti-alias" checked={tip.antialias} onChange={(value) => send({ field: "tipAntialias", value })} />
      </Section>

      <Section title="Dimensions">
        <NumberField
          label="Diameter"
          value={tip.size ?? tip.diameter}
          min={TIP_RANGE.size[0]}
          max={TIP_RANGE.size[1]}
          step={1}
          suffix="px"
          onCommit={(value) => send(sizeChange(clampToRange(value, TIP_RANGE.size)))}
        />
        <NumberField
          label="Ratio"
          value={tip.ratio}
          min={TIP_RANGE.ratio[0]}
          max={TIP_RANGE.ratio[1]}
          step={0.01}
          onCommit={(value) => send(tipNumberChange("tipRatio", clampToRange(value, TIP_RANGE.ratio)))}
        />
        <NumberField
          label="Fade horizontal"
          value={tip.hfade}
          {...fadeUnit}
          onCommit={(value) => setHorizontalFade(clampToRange(value, TIP_RANGE.unit))}
        />
        <CheckField label="Link fades" checked={linkFades} onChange={setLinkFades} />
        <NumberField
          label={paintedLabel("Fade vertical", painted.verticalFade)}
          value={tip.vfade}
          {...fadeUnit}
          onCommit={(value) => {
            const clamped = clampToRange(value, TIP_RANGE.unit);
            send(tipNumberChange("tipFadeVertical", clamped));
            if (linkFades) send(tipNumberChange("tipFadeHorizontal", clamped));
          }}
        />
      </Section>

      <Section title="Shape motion">
        <NumberField
          label="Angle"
          value={degreesFromRadians(tip.angleRadians)}
          min={TIP_RANGE.angle[0]}
          max={TIP_RANGE.angle[1]}
          step={1}
          suffix="°"
          onCommit={(value) => send(tipNumberChange("tipAngle", clampToRange(value, TIP_RANGE.angle)))}
        />
        <NumberField
          label={paintedLabel("Spikes", painted.spikes)}
          value={tip.spikes}
          min={TIP_RANGE.spikes[0]}
          max={TIP_RANGE.spikes[1]}
          step={1}
          onCommit={(value) => send(tipNumberChange("tipSpikes", clampToRange(value, TIP_RANGE.spikes)))}
        />
        <NumberField
          label={paintedLabel("Randomness", painted.randomness)}
          value={tip.randomness}
          {...fadeUnit}
          onCommit={(value) => send(tipNumberChange("tipRandomness", clampToRange(value, TIP_RANGE.unit)))}
        />
        <NumberField
          label={paintedLabel("Density", painted.density)}
          value={tip.density}
          {...fadeUnit}
          onCommit={(value) => send(tipNumberChange("tipDensity", clampToRange(value, TIP_RANGE.unit)))}
        />
      </Section>
    </>
  );
};

/** Predefined tip: the image file (display only), its size, the angle, and Krita's image attributes (not painted yet). */
const PredefinedTipFields: FC<{ tip: PredefinedTip; send: (change: StudioQuickChange) => void }> = ({ tip, send }) => (
  <Section title="Image">
    <div className="flex flex-col gap-1 text-xs min-w-0">
      <span className="font-medium text-zinc-700 dark:text-zinc-300">File</span>
      <span className="font-mono break-all text-zinc-600 dark:text-zinc-400">{tip.fileName || "none"}</span>
      <span className="text-[11px] text-zinc-500 dark:text-zinc-400">Changing the image file or tip type is not in the Studio yet.</span>
    </div>
    {tip.fileMissing && (
      <p role="alert" className="text-[11px] rounded-lg px-2.5 py-1.5 bg-amber-500/15 text-amber-700 dark:text-amber-400">
        Tip file {tip.fileName} is not in the app&apos;s brushes folder. The values are shown, but the tip is drawn as a circle.
      </p>
    )}
    {tip.size === null ? (
      <p className="text-[11px] text-zinc-500 dark:text-zinc-400">The image width is unknown, so the size cannot be edited.</p>
    ) : (
      <NumberField
        label="Size"
        value={tip.size}
        min={TIP_RANGE.size[0]}
        max={TIP_RANGE.size[1]}
        step={1}
        suffix="px"
        onCommit={(value) => send(sizeChange(clampToRange(value, TIP_RANGE.size)))}
      />
    )}
    <NumberField
      label="Angle"
      value={degreesFromRadians(tip.angleRadians)}
      min={TIP_RANGE.angle[0]}
      max={TIP_RANGE.angle[1]}
      step={1}
      suffix="°"
      onCommit={(value) => send(tipNumberChange("tipAngle", clampToRange(value, TIP_RANGE.angle)))}
    />
    <CheckField
      label={paintedLabel("Color as mask", false)}
      checked={tip.colorAsMask}
      onChange={(value) => send(tipFlagChange("tipColorAsMask", value))}
    />
    <ChoiceField
      label={paintedLabel("Brush application", false)}
      value={String(tip.brushApplication)}
      options={TIP_APPLICATION_OPTIONS.map((option) => ({ ...option, painted: true }))}
      onChange={(value) => send(tipImageNumberChange("tipBrushApplication", Number(value)))}
    />
    <NumberField
      label={paintedLabel("Brightness", false)}
      value={tip.brightness}
      min={TIP_RANGE.brightness[0]}
      max={TIP_RANGE.brightness[1]}
      step={0.01}
      onCommit={(value) => send(tipImageNumberChange("tipBrightness", clampToRange(value, TIP_RANGE.brightness)))}
    />
    <NumberField
      label={paintedLabel("Contrast", false)}
      value={tip.contrast}
      min={TIP_RANGE.contrast[0]}
      max={TIP_RANGE.contrast[1]}
      step={0.01}
      onCommit={(value) => send(tipImageNumberChange("tipContrast", clampToRange(value, TIP_RANGE.contrast)))}
    />
    <NumberField
      label={paintedLabel("Adjustment midpoint", false)}
      value={tip.adjustmentMidpoint}
      min={TIP_RANGE.midpoint[0]}
      max={TIP_RANGE.midpoint[1]}
      step={1}
      onCommit={(value) => send(tipImageNumberChange("tipAdjustmentMidpoint", clampToRange(value, TIP_RANGE.midpoint)))}
    />
  </Section>
);

/**
 * Krita's precision level and its Auto switch (`KisPrecisionOption`). The engine does not apply them yet. A level the
 * preset does not store has no box, so nothing is shown as if it were the file's value.
 */
const PrecisionFields: FC<{ precision: StudioPrecisionDto; send: (change: StudioQuickChange) => void }> = ({ precision, send }) => (
  <Section title="Precision">
    {precision.level === null ? (
      <p className="text-[11px] text-zinc-500 dark:text-zinc-400">This preset does not store a precision level.</p>
    ) : (
      <NumberField
        label={paintedLabel("Precision level", false)}
        value={precision.level}
        min={TIP_RANGE.precision[0]}
        max={TIP_RANGE.precision[1]}
        step={1}
        onCommit={(value) => send(precisionLevelChange(clampToRange(Math.round(value), TIP_RANGE.precision)))}
      />
    )}
    <CheckField label={paintedLabel("Auto", false)} checked={precision.auto === true} onChange={(value) => send(precisionAutoChange(value))} />
  </Section>
);

/**
 * Spacing with Krita's Auto switch. The fixed spacing and the auto coefficient are both shown; only the one in use is
 * editable, so switching Auto sends the other value as the one in use.
 */
const SpacingFields: FC<{ spacing: TipSpacing; send: (change: StudioQuickChange) => void }> = ({ spacing, send }) => (
  <Section title="Spacing">
    <CheckField label="Auto" checked={spacing.auto} onChange={(auto) => send(spacingChange(auto ? spacing.autoCoeff : spacing.fixed, auto))} />
    <NumberField
      label="Spacing"
      value={spacing.fixed}
      min={TIP_RANGE.spacing[0]}
      max={TIP_RANGE.spacing[1]}
      step={0.01}
      disabled={spacing.auto}
      onCommit={(value) => send(spacingChange(clampToRange(value, TIP_RANGE.spacing), false))}
    />
    <NumberField
      label="Auto spacing coefficient"
      value={spacing.autoCoeff}
      min={TIP_RANGE.spacing[0]}
      max={TIP_RANGE.spacing[1]}
      step={0.01}
      disabled={!spacing.auto}
      onCommit={(value) => send(spacingChange(clampToRange(value, TIP_RANGE.spacing), true))}
    />
  </Section>
);

/** The Brush Tip page for a snapshot's tip. Each edit goes through the disk queue, like the other Studio pages. */
export const DiskTipPanel: FC<{
  presetId: string;
  tip: StudioTipDto | null;
  spacing: TipSpacing;
  precision: StudioPrecisionDto;
  revision: number;
}> = ({ presetId, tip, spacing, precision, revision }) => {
  const send = (change: StudioQuickChange) => diskQuickSettings.enqueue(presetId, change);
  if (tip === null) {
    return <p className="text-xs text-zinc-500 dark:text-zinc-400">This brush has no tip. Krita stores a tip for paint brushes.</p>;
  }
  const isAuto = tip.kind === "auto";
  return (
    <div className="flex flex-col gap-4 w-full max-w-full overflow-hidden">
      <TipTypeTabs active={isAuto ? "auto" : "predefined"} />
      <Section title="Preview">
        <TipPreview
          presetId={presetId}
          revision={revision}
          caption={isAuto ? "The shape as the engine draws it." : "The tip image from the brushes folder."}
        />
      </Section>
      {isAuto ? <AutoTipFields tip={tip} send={send} /> : <PredefinedTipFields tip={tip} send={send} />}
      <SpacingFields spacing={spacing} send={send} />
      <PrecisionFields precision={precision} send={send} />
    </div>
  );
};

/** The Brush Tip page of a disk preset, read from Rust. Shows a loading line until the snapshot arrives. */
export const DiskTipPage: FC<{ presetId: string }> = ({ presetId }) => {
  const snapshot = useDiskDynamicsSnapshot(presetId);
  if (snapshot === null || snapshot.presetId !== presetId) {
    return <p className="text-xs text-zinc-500 dark:text-zinc-400">Loading brush tip…</p>;
  }
  return (
    <DiskTipPanel presetId={presetId} tip={snapshot.tip} spacing={snapshot.spacing} precision={snapshot.precision} revision={snapshot.revision} />
  );
};
