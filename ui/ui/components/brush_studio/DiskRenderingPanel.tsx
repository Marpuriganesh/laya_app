// Opacity & Flow page of a disk (.kpp) preset. The values are the Krita `Opacity` and `Flow` option strengths, read from
// the Rust snapshot; each slider move goes through the disk queue as an `opacity` or `flow` change.
import type { FC } from "react";
import { useDiskDynamicsSnapshot } from "@/ui/hooks/useDiskDynamicsSnapshot";
import { diskQuickSettings } from "@/engine/brush/disk_quick_settings";
import type { StudioOptionDto, StudioQuickChange } from "@/engine/brush/studio_client";
import { SliderField, Section } from "./disk_field_controls";

/** The strength of one Krita option in the snapshot, or `null` when the file does not have the option. */
export function strengthOf(options: readonly StudioOptionDto[], kind: string): number | null {
  const option = options.find((candidate) => candidate.kind === kind);
  return option && option.present ? option.strength : null;
}

/** The Opacity & Flow controls for one snapshot. Each value is a fraction, shown as a percent. */
export const DiskRenderingPanel: FC<{ presetId: string; options: readonly StudioOptionDto[] }> = ({ presetId, options }) => {
  const send = (change: StudioQuickChange) => diskQuickSettings.enqueue(presetId, change);
  const opacity = strengthOf(options, "Opacity");
  const flow = strengthOf(options, "Flow");
  return (
    <div className="flex flex-col gap-4 w-full max-w-full overflow-hidden">
      <Section title="Opacity & flow">
        {opacity === null ? (
          <p className="text-[11px] text-zinc-500 dark:text-zinc-400">This preset does not store an opacity.</p>
        ) : (
          <SliderField label="Opacity" value={opacity} min={0} max={1} step={0.01} percent onCommit={(value) => send({ field: "opacity", value })} />
        )}
        {flow === null ? (
          <p className="text-[11px] text-zinc-500 dark:text-zinc-400">This preset does not store a flow.</p>
        ) : (
          <SliderField label="Flow" value={flow} min={0} max={1} step={0.01} percent onCommit={(value) => send({ field: "flow", value })} />
        )}
      </Section>
    </div>
  );
};

/** The Opacity & Flow page of a disk preset, read from Rust. Shows a loading line until the snapshot arrives. */
export const DiskRenderingPage: FC<{ presetId: string }> = ({ presetId }) => {
  const snapshot = useDiskDynamicsSnapshot(presetId);
  if (snapshot === null || snapshot.presetId !== presetId) {
    return <p className="text-xs text-zinc-500 dark:text-zinc-400">Loading opacity and flow…</p>;
  }
  return <DiskRenderingPanel presetId={presetId} options={snapshot.options} />;
};
