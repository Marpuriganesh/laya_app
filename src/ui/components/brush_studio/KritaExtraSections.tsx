import type { FC } from "react";
import type { StudioSnapshot } from "@/engine/brush/studio_client";
import { KritaAbsent, KritaField } from "./KritaSectionFrame";

/** Blending Mode: erase or normal, build-up or wash, and the raw Krita paint-op action when stored. */
export const KritaBlendingSection: FC<{ snapshot: StudioSnapshot }> = ({ snapshot }) => (
  <div className="flex flex-col gap-3">
    <KritaField label="Blend" value={snapshot.erase ? "Erase" : "Normal"} />
    <KritaField label="Painting mode" value={snapshot.paintingMode === "buildup" ? "Build-up" : "Wash"} />
    <KritaField label="Paint-op action" value={snapshot.paintOpAction === null ? "not stored" : String(snapshot.paintOpAction)} />
    <KritaField label="Paint-op" value={snapshot.paintopId} />
  </div>
);

export const KritaAirbrushSection: FC<{ airbrush: boolean }> = ({ airbrush }) => (
  <div className="flex flex-col gap-3">
    <KritaField label="Airbrush" value={airbrush ? "On" : "Off"} />
    {airbrush && <KritaAbsent text="Airbrush is read from the file but not painted yet." />}
  </div>
);

/** Spacing values beside the Spacing curve. Auto picks which value the engine steps by. */
export const KritaSpacingRows: FC<{ spacing: StudioSnapshot["spacing"] }> = ({ spacing }) => (
  <div className="flex flex-col gap-3 pt-2 border-t border-zinc-200 dark:border-white/5">
    <KritaField label="Auto spacing" value={spacing.auto ? "On" : "Off"} />
    <KritaField label="Fixed spacing" value={String(spacing.fixed)} />
    <KritaField label="Auto coefficient" value={String(spacing.autoCoeff)} />
  </div>
);

/** Scatter axes beside the Scatter curve. */
export const KritaScatterRows: FC<{ scatter: StudioSnapshot["scatter"] }> = ({ scatter }) => (
  <div className="flex flex-col gap-3 pt-2 border-t border-zinc-200 dark:border-white/5">
    <KritaField label="Scatter X axis" value={scatter.axisX ? "On" : "Off"} />
    <KritaField label="Scatter Y axis" value={scatter.axisY ? "On" : "Off"} />
  </div>
);
