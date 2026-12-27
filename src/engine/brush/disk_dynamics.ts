// Krita dynamics of a disk (.kpp) preset, as the Studio panel shows them. Rust owns the values: this file maps the
// snapshot for the panel and turns the panel's edits into `rust_studio_set` changes. Nothing is written to TS state.
import { createLinearCurve, type CurvePoint } from "@/engine/math/dynamics_curve";
import { diskQuickSettings } from "@/engine/brush/disk_quick_settings";
import {
  studioClient,
  type StudioPointDto,
  type StudioQuickChange,
  type StudioSensorDto,
  type StudioSensorEdit,
  type StudioSnapshot,
} from "@/engine/brush/studio_client";

/** Krita options in the order the panel lists them. `kind` is the name Rust uses. */
export const DISK_OPTIONS: readonly { kind: string; label: string }[] = [
  { kind: "Size", label: "Size" },
  { kind: "Ratio", label: "Ratio" },
  { kind: "Spacing", label: "Spacing" },
  { kind: "Opacity", label: "Opacity" },
  { kind: "Flow", label: "Flow" },
  { kind: "Softness", label: "Softness" },
  { kind: "Rotation", label: "Rotation" },
  { kind: "Scatter", label: "Scatter" },
  { kind: "Texture/Strength", label: "Texture Strength" },
];

/** Krita sensors the engine reads, with Krita's names. A file sensor not listed here keeps its file id as its label. */
export const DISK_SENSORS: readonly { id: string; label: string }[] = [
  { id: "pressure", label: "Pressure" },
  { id: "declination", label: "Tilt Elevation" },
  { id: "ascension", label: "Tilt Direction" },
  { id: "xtilt", label: "X Tilt" },
  { id: "ytilt", label: "Y Tilt" },
  { id: "speed", label: "Speed" },
  { id: "drawingangle", label: "Drawing Angle" },
  { id: "distance", label: "Distance" },
  { id: "fuzzy", label: "Fuzzy Dab" },
  { id: "fuzzystroke", label: "Fuzzy Stroke" },
];

/** Krita combine modes, indexed by the number Rust uses (`curveMode`). */
export const CURVE_MODE_NAMES: readonly string[] = ["multiply", "add", "max", "min", "difference"];

export function diskSensorLabel(id: string): string {
  return DISK_SENSORS.find((sensor) => sensor.id === id)?.label ?? id;
}

export function curveModeName(curveMode: number): string {
  return CURVE_MODE_NAMES[curveMode] ?? CURVE_MODE_NAMES[0];
}

export function curveModeNumber(name: string): number {
  return Math.max(0, CURVE_MODE_NAMES.indexOf(name));
}

export interface DiskSensorState {
  id: string;
  label: string;
  /** Listed in the file. Krita's sensor checkbox. */
  checked: boolean;
  /** Corner flags are kept: `isCorner` maps to `StudioPointDto.isCorner`. */
  curvePoints: CurvePoint[];
}

export interface DiskOptionState {
  kind: string;
  label: string;
  present: boolean;
  checkable: boolean;
  checked: boolean;
  /** False when the engine does not apply this option yet. */
  painted: boolean;
  useCurve: boolean;
  strength: number;
  curveMode: number;
  /** Every Krita sensor, then any file sensor this app does not know. */
  sensors: DiskSensorState[];
  /** Scatter only: the X and Y axis boxes. */
  axes?: { x: boolean; y: boolean };
}

/** The editable values of one option, as the panel holds them. `diskOptionChanges` compares two of these. */
export interface DiskOptionValues {
  checkable: boolean;
  checked: boolean;
  useCurve: boolean;
  strength: number;
  curveMode: number;
  sensors: { id: string; checked: boolean; curvePoints: CurvePoint[] }[];
  axes?: { x: boolean; y: boolean };
}

/** A file's curve as panel points. Fewer than two knots means linear, as in the file. */
function curveFromFile(points: StudioPointDto[]): CurvePoint[] {
  if (points.length < 2) return createLinearCurve();
  return points.map((point) => ({ x: point.input, y: point.output, isCorner: point.isCorner }));
}

function sensorsFromFile(fileSensors: StudioSensorDto[]): DiskSensorState[] {
  const known = DISK_SENSORS.map(({ id, label }) => {
    const fileSensor = fileSensors.find((sensor) => sensor.id === id);
    return { id, label, checked: fileSensor !== undefined, curvePoints: fileSensor ? curveFromFile(fileSensor.curve) : createLinearCurve() };
  });
  const unknown = fileSensors
    .filter((sensor) => !DISK_SENSORS.some((known) => known.id === sensor.id))
    .map((sensor) => ({ id: sensor.id, label: sensor.id, checked: true, curvePoints: curveFromFile(sensor.curve) }));
  return [...known, ...unknown];
}

/** The panel's options, in `DISK_OPTIONS` order. An option the file lacks comes back neutral and not present. */
export function optionsFromSnapshot(snapshot: StudioSnapshot): DiskOptionState[] {
  return DISK_OPTIONS.map(({ kind, label }) => {
    const dto = snapshot.options.find((option) => option.kind === kind);
    return {
      kind,
      label,
      present: dto?.present ?? false,
      checkable: dto?.checkable ?? false,
      checked: dto?.checked ?? false,
      painted: dto?.painted ?? false,
      useCurve: dto?.useCurve ?? false,
      strength: dto?.strength ?? 1,
      curveMode: dto?.curveMode ?? 0,
      sensors: sensorsFromFile(dto?.sensors ?? []),
      ...(kind === "Scatter" ? { axes: { x: snapshot.scatter.axisX, y: snapshot.scatter.axisY } } : {}),
    };
  });
}

/** Linear means two knots at (0,0) and (1,1) with no corners. The file writes that as an empty curve. */
function isLinearPoints(points: CurvePoint[]): boolean {
  return (
    points.length === 2 &&
    points[0].x === 0 && points[0].y === 0 &&
    points[1].x === 1 && points[1].y === 1 &&
    !points.some((point) => point.isCorner)
  );
}

/** The listed sensors with their knots, in the panel's order. This is the whole sensor list `optionSensors` takes. */
function checkedSensorEdits(sensors: DiskOptionValues["sensors"]): StudioSensorEdit[] {
  return sensors
    .filter((sensor) => sensor.checked)
    .map((sensor) => ({
      id: sensor.id,
      points: isLinearPoints(sensor.curvePoints)
        ? []
        : sensor.curvePoints.map((point) => ({ input: point.x, output: point.y, isCorner: point.isCorner === true })),
    }));
}

function scatterAxisChanges(prev: DiskOptionValues, next: DiskOptionValues): StudioQuickChange[] {
  if (!next.axes) return [];
  const changes: StudioQuickChange[] = [];
  if (prev.axes?.x !== next.axes.x) changes.push({ field: "scatterAxis", axis: "x", value: next.axes.x });
  if (prev.axes?.y !== next.axes.y) changes.push({ field: "scatterAxis", axis: "y", value: next.axes.y });
  return changes;
}

/**
 * The `rust_studio_set` changes that turn option `kind` from `prev` into `next`. Only changed fields are sent, so a
 * curve drag sends one `optionSensors` per tick (the queue keeps only the newest).
 */
export function diskOptionChanges(kind: string, prev: DiskOptionValues, next: DiskOptionValues): StudioQuickChange[] {
  const changes: StudioQuickChange[] = [];
  if (next.checkable && prev.checked !== next.checked) changes.push({ field: "optionEnabled", kind, value: next.checked });
  if (prev.strength !== next.strength) changes.push({ field: "optionStrength", kind, value: next.strength });
  if (prev.useCurve !== next.useCurve) changes.push({ field: "optionUseCurve", kind, value: next.useCurve });
  if (prev.curveMode !== next.curveMode) changes.push({ field: "optionCurveMode", kind, value: next.curveMode });
  const sensorsBefore = JSON.stringify(checkedSensorEdits(prev.sensors));
  const sensorsAfter = checkedSensorEdits(next.sensors);
  if (sensorsBefore !== JSON.stringify(sensorsAfter)) changes.push({ field: "optionSensors", kind, sensors: sensorsAfter });
  changes.push(...scatterAxisChanges(prev, next));
  return changes;
}

/**
 * Sends the changes from `prev` to `next` through the disk queue. Used for every panel edit of a disk preset.
 * Nothing else is written: no engine call, no TS preset.
 */
export function enqueueDiskOptionChanges(presetId: string, kind: string, prev: DiskOptionValues, next: DiskOptionValues): void {
  for (const change of diskOptionChanges(kind, prev, next)) diskQuickSettings.enqueue(presetId, change);
}

/** Options as the studio opened, per preset. Cancel and Reset send back to these. Each window keeps its own. */
const openedOptions = new Map<string, DiskOptionState[]>();

/** Records the snapshot's dynamics as the baseline. Called when the studio opens and after each save. */
export async function captureDiskDynamicsBaseline(presetId: string): Promise<void> {
  openedOptions.set(presetId, optionsFromSnapshot(await studioClient.open(presetId)));
}

/**
 * Sends the baseline's values for every option that differs from the current snapshot, then waits until Rust has them.
 * Does nothing when no baseline was captured for `presetId`.
 */
export async function restoreDiskDynamicsBaseline(presetId: string): Promise<void> {
  const baseline = openedOptions.get(presetId);
  if (!baseline) return;
  await diskQuickSettings.settled();
  const current = optionsFromSnapshot(await studioClient.open(presetId));
  baseline.forEach((target, index) => {
    for (const change of diskOptionChanges(target.kind, current[index], target)) {
      diskQuickSettings.enqueue(presetId, change);
    }
  });
  await diskQuickSettings.settled();
}
