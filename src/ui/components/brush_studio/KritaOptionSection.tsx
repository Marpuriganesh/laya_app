import type { FC, ReactNode } from "react";
import type { StudioOptionDto } from "@/engine/brush/studio_client";
import { curveModeLabel, sensorLabel } from "./krita_studio_meta";
import { KritaAbsent, KritaField } from "./KritaSectionFrame";
import { KritaCurveGraph } from "./KritaCurveGraph";

const yesNo = (value: boolean) => (value ? "Yes" : "No");

/**
 * A curve option from the snapshot: checkbox state, strength, curve mode and every sensor with its graph.
 * `option` is undefined when the snapshot has no such option.
 */
export const KritaOptionSection: FC<{ option: StudioOptionDto | undefined; children?: ReactNode }> = ({ option, children }) => {
  if (!option || !option.present) {
    return (
      <>
        <KritaAbsent text="Not in this preset file." />
        {children}
      </>
    );
  }
  return (
    <div className="flex flex-col gap-3">
      {option.checkable ? (
        <label className="flex items-center justify-between gap-3 text-xs">
          <span className="text-zinc-600 dark:text-zinc-400">Checked</span>
          <input type="checkbox" checked={option.checked} disabled readOnly className="accent-blue-600" aria-label={`${option.kind} checked`} />
        </label>
      ) : (
        <KritaField label="Checked" value="Always on" />
      )}
      <KritaField label="Strength" value={String(option.strength)} />
      <KritaField label="Use curve" value={yesNo(option.useCurve)} />
      <KritaField label="Curve mode" value={curveModeLabel(option.curveMode)} />
      {option.sensors.length === 0 && <KritaAbsent text="No sensor curves in this option." />}
      {option.sensors.map((sensor) => {
        const label = sensorLabel(sensor.id);
        return (
          <div key={sensor.id} className="flex flex-col gap-1.5 min-w-0">
            <KritaField label={label} value={sensor.curve.length === 0 ? "linear" : `${sensor.curve.length} points`} />
            <KritaCurveGraph curve={sensor.curve} label={label} />
          </div>
        );
      })}
      {children}
    </div>
  );
};
