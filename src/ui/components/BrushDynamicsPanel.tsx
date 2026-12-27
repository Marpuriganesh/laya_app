import { useState, useCallback, useEffect, useId, useRef, type FC } from "react";
import {
  Activity,
  Maximize2,
  Compass,
  Gauge,
  Shuffle,
  Ruler,
  Navigation,
  Pin,
  ChevronLeft,
  ChevronRight,
  ChevronDown,
  Droplet,
  RotateCw,
  Eye,
  CircleDot,
} from "lucide-react";
import { CurveEditor } from "@/ui/components/CurveEditor";
import {
  createLinearCurve,
  createSCurve,
  curvePointFromDynamics,
  dynamicsPointFromCurve,
  generateCurveLookupTable256,
  type CurvePoint,
} from "@/engine/math/dynamics_curve";
import { globalRustBrushBridge } from "@/engine/brush/rust_brush_bridge";
import { globalWasmBrushBridge } from "@/engine/wasm/wasm_brush_bridge";
import { globalDrawingEngine } from "@/engine/drawing_engine_instance";
import { useBrushStore } from "@/ui/stores/brush_store";
import { useHorizontalWheelBinder } from "@/ui/hooks/useHorizontalWheelScroll";
import type { SensorInputName } from "@/types/brush";
import { useDiskOptions } from "@/ui/hooks/useDiskDynamicsSnapshot";
import { SliderField } from "@/ui/components/brush_studio/disk_field_controls";
import {
  curveModeName,
  curveModeNumber,
  diskSensorLabel,
  enqueueDiskOptionChanges,
  type DiskOptionState,
  type DiskOptionValues,
} from "@/engine/brush/disk_dynamics";

/** Krita option name (disk presets) or a TS parameter id. */
export type DynamicsParameterId = string;

/** A sensor id: a TS sensor id, or the Krita sensor id of a disk preset. */
export type SensorTypeId = string;

/** TS parameters use these four. A disk preset also has Krita's "difference", which the TS engine does not apply. */
export type CalculationMode = "multiply" | "add" | "max" | "min";
export type DiskCalculationMode = CalculationMode | "difference";

export interface SensorDynamicsState {
  enabled: boolean;
  minOutput: number;
  maxOutput: number;
  curvePoints: CurvePoint[];
}

export interface ParameterMultiDynamicsState {
  enabled: boolean;
  strength?: number; // 0.0 to 1.0 (Krita dynamic strength)
  selectedSensor: SensorTypeId;
  calculationMode: DiskCalculationMode;
  sensors: Record<SensorTypeId, SensorDynamicsState>;
  /** Disk presets only: Krita's checkbox state, the "Use curve" box and the Scatter axes. */
  checkable?: boolean;
  useCurve?: boolean;
  axes?: { x: boolean; y: boolean };
}

export interface BrushDynamicsPanelProps {
  initialState?: Partial<Record<DynamicsParameterId, ParameterMultiDynamicsState>>;
  onChange?: (state: Record<DynamicsParameterId, ParameterMultiDynamicsState>) => void;
  /** A disk (.kpp) preset id. Its options come from Rust and every edit goes to `rust_studio_set`; TS state is not used. */
  diskPresetId?: string | null;
  /** Disk presets only: show just these Krita options (e.g. `Texture/Strength`), expanded. Default: all of them. */
  onlyKinds?: readonly DynamicsParameterId[];
  className?: string;
}

interface ParameterMeta {
  id: DynamicsParameterId;
  label: string;
  description: string;
  icon: FC<{ className?: string }>;
  defaultSensor: SensorTypeId;
  defaultCurve: () => CurvePoint[];
  /** Disk presets: false when the engine does not apply this option yet. */
  painted?: boolean;
}

/** Icons of the Krita options on a disk preset. The TS parameter icons are used for the same options where they exist. */
const DISK_OPTION_ICONS: Record<string, FC<{ className?: string }>> = {
  Size: Maximize2,
  Ratio: Compass,
  Spacing: Ruler,
  Opacity: Eye,
  Flow: Droplet,
  Softness: CircleDot,
  Rotation: RotateCw,
  Scatter: Shuffle,
  "Texture/Strength": CircleDot,
};

/** Builds the panel's parameter entry for one Krita option of a disk preset. */
function diskParameterMeta(option: DiskOptionState): ParameterMeta {
  return {
    id: option.kind,
    label: option.label,
    description: option.painted ? "Krita option" : "Not painted yet",
    icon: DISK_OPTION_ICONS[option.kind] ?? CircleDot,
    defaultSensor: "pressure",
    defaultCurve: createLinearCurve,
    painted: option.painted,
  };
}

/** The panel's state for one disk option, built from the snapshot. The selected sensor is kept when it still exists. */
function paramStateFromDisk(option: DiskOptionState, previous?: ParameterMultiDynamicsState): ParameterMultiDynamicsState {
  const sensors: Record<SensorTypeId, SensorDynamicsState> = {};
  for (const sensor of option.sensors) {
    sensors[sensor.id] = { enabled: sensor.checked, minOutput: 0, maxOutput: 1, curvePoints: sensor.curvePoints };
  }
  const keepSelected = previous && sensors[previous.selectedSensor] ? previous.selectedSensor : undefined;
  return {
    enabled: option.checkable ? option.checked : true,
    checkable: option.checkable,
    strength: option.strength,
    useCurve: option.useCurve,
    selectedSensor: keepSelected ?? option.sensors[0]?.id ?? "",
    calculationMode: curveModeName(option.curveMode) as DiskCalculationMode,
    sensors,
    axes: option.axes,
  };
}

/** The panel state as the disk queue compares it. */
function diskValuesOf(state: ParameterMultiDynamicsState): DiskOptionValues {
  return {
    checkable: state.checkable ?? true,
    checked: state.enabled,
    useCurve: state.useCurve ?? false,
    strength: state.strength ?? 1,
    curveMode: curveModeNumber(state.calculationMode),
    sensors: Object.entries(state.sensors).map(([id, sensor]) => ({ id, checked: sensor.enabled, curvePoints: sensor.curvePoints })),
    axes: state.axes,
  };
}

/** The sensor tabs of a disk option: every sensor in its state, with Krita's names. */
function diskSensorMetas(state: ParameterMultiDynamicsState): SensorMeta[] {
  return Object.keys(state.sensors).map((id) => ({ id, label: diskSensorLabel(id), icon: Activity, description: diskSensorLabel(id) }));
}

/**
 * Parameters a Krita (`.kpp`) brush shows. The native loader maps these Krita options. The other parameters
 * (ratio, spacing, softness, scatter) are Procreate-style or not loaded from Krita yet: kept, but hidden.
 */
const KRITA_VISIBLE_PARAMETER_IDS: readonly DynamicsParameterId[] = ["size", "opacity", "flow", "angle"];

const PARAMETERS: readonly ParameterMeta[] = [
  {
    id: "size",
    label: "Size",
    description: "Modulates brush diameter",
    icon: Maximize2,
    defaultSensor: "pressure",
    defaultCurve: createLinearCurve,
  },
  {
    id: "ratio",
    label: "Ratio",
    description: "Modulates tip aspect ratio roundness",
    icon: Compass,
    defaultSensor: "pressure",
    defaultCurve: createLinearCurve,
  },
  {
    id: "spacing",
    label: "Spacing",
    description: "Modulates dab pacing along stroke",
    icon: Ruler,
    defaultSensor: "velocity",
    defaultCurve: createLinearCurve,
  },
  {
    id: "opacity",
    label: "Opacity",
    description: "Modulates stroke transparency",
    icon: Eye,
    defaultSensor: "pressure",
    defaultCurve: createLinearCurve,
  },
  {
    id: "flow",
    label: "Flow",
    description: "Modulates per-dab paint accumulation",
    icon: Droplet,
    defaultSensor: "pressure",
    defaultCurve: createSCurve,
  },
  {
    id: "softness",
    label: "Softness",
    description: "Modulates radial tip blur and feathering",
    icon: CircleDot,
    defaultSensor: "pressure",
    defaultCurve: createLinearCurve,
  },
  {
    id: "angle",
    label: "Rotation",
    description: "Modulates tip rotation angle",
    icon: RotateCw,
    defaultSensor: "stroke_direction",
    defaultCurve: createLinearCurve,
  },
  {
    id: "jitter",
    label: "Scatter",
    description: "Randomizes dab position offset",
    icon: Shuffle,
    defaultSensor: "random",
    defaultCurve: createLinearCurve,
  },
];

interface SensorMeta {
  id: SensorTypeId;
  label: string;
  icon: FC<{ className?: string }>;
  description: string;
}

const SENSORS: readonly SensorMeta[] = [
  { id: "pressure", label: "Pressure", icon: Activity, description: "Stylus tip pressure (0.0 to 1.0)" },
  { id: "tilt_elevation", label: "Tilt Elevation", icon: Maximize2, description: "Stylus angle relative to canvas" },
  { id: "tilt_azimuth", label: "Tilt Direction", icon: Compass, description: "Stylus compass rotation heading" },
  { id: "stroke_direction", label: "Stroke Direction", icon: Navigation, description: "Instantaneous stroke movement tangent angle" },
  { id: "initial_stroke_direction", label: "Initial Direction", icon: Pin, description: "Initial stroke direction locked at stroke start" },
  { id: "velocity", label: "Speed", icon: Gauge, description: "Instantaneous stroke speed" },
  { id: "distance", label: "Distance", icon: Ruler, description: "Cyclic distance along stroke" },
  { id: "random", label: "Fuzzy Dab", icon: Shuffle, description: "Organic random noise per dab" },
];

function createBlankSensorState(enabled = false): SensorDynamicsState {
  return {
    enabled,
    minOutput: 0.0,
    maxOutput: 1.0,
    curvePoints: createLinearCurve(),
  };
}

function createDefaultDynamicsState(): Record<DynamicsParameterId, ParameterMultiDynamicsState> {
  const active = globalDrawingEngine.getActiveBrush?.();
  const p = active?.engineParameters && active.engineParameters.engineId === "pixelbrush" ? active.engineParameters : null;

  const sizeDyn = p?.sizeDynamics;
  const opDyn = p?.opacityDynamics;
  const scatterDyn = p?.scatterDynamics;
  const scatterAmp = typeof p?.scatterAmplitude === "number" ? p.scatterAmplitude : 0;
  const multiDyn = p?.multiDynamics;

  const createParamState = (
    paramId: DynamicsParameterId,
    defaultPrimary: SensorTypeId,
    isParamEnabledByDefault: boolean,
    existingLegacyDyn: any
  ): ParameterMultiDynamicsState => {
    const existingMulti = multiDyn?.[paramId];
    const isMasterEnabled = existingMulti ? (existingMulti.isEnabled ?? true) : (existingLegacyDyn ? existingLegacyDyn.isEnabled : isParamEnabledByDefault);
    const calcMode: CalculationMode = (existingMulti?.calculationMode as CalculationMode) ?? "multiply";

    const sensors: Record<SensorTypeId, SensorDynamicsState> = {
      pressure: createBlankSensorState(false),
      tilt_elevation: createBlankSensorState(false),
      tilt_azimuth: createBlankSensorState(false),
      stroke_direction: createBlankSensorState(false),
      initial_stroke_direction: createBlankSensorState(false),
      velocity: createBlankSensorState(false),
      distance: createBlankSensorState(false),
      random: createBlankSensorState(false),
    };

    if (existingMulti?.sensors) {
      for (const [sKey, sVal] of Object.entries(existingMulti.sensors)) {
        if (sVal && sKey in sensors) {
          sensors[sKey as SensorTypeId] = {
            enabled: sVal.isEnabled,
            minOutput: sVal.minOutput ?? 0.0,
            maxOutput: sVal.maxOutput ?? 1.0,
            curvePoints: sVal.curvePoints && sVal.curvePoints.length >= 2
              ? sVal.curvePoints.map(curvePointFromDynamics)
              : createLinearCurve(),
          };
        }
      }
    } else if (existingLegacyDyn) {
      const sId = (existingLegacyDyn.sensorInput as SensorTypeId) ?? defaultPrimary;
      if (sId in sensors) {
        sensors[sId] = {
          enabled: existingLegacyDyn.isEnabled,
          minOutput: 0.0,
          maxOutput: paramId === "jitter" && scatterAmp > 0 ? scatterAmp : 1.0,
          curvePoints: existingLegacyDyn.curvePoints && existingLegacyDyn.curvePoints.length >= 2
            ? existingLegacyDyn.curvePoints.map(curvePointFromDynamics)
            : createLinearCurve(),
        };
      }
    } else {
      sensors[defaultPrimary] = {
        enabled: isParamEnabledByDefault,
        minOutput: 0.0,
        maxOutput: 1.0,
        curvePoints: createLinearCurve(),
      };
    }

    return {
      enabled: isMasterEnabled,
      strength: 1.0,
      selectedSensor: defaultPrimary,
      calculationMode: calcMode,
      sensors,
    };
  };

  return {
    size: createParamState("size", "pressure", true, sizeDyn),
    ratio: createParamState("ratio", "pressure", false, null),
    spacing: createParamState("spacing", "velocity", false, null),
    opacity: createParamState("opacity", "pressure", false, opDyn),
    flow: createParamState("flow", "pressure", false, p?.flowDynamics),
    softness: createParamState("softness", "pressure", false, null),
    angle: createParamState("angle", "stroke_direction", false, p?.angleDynamics),
    jitter: createParamState("jitter", "random", Boolean(scatterDyn?.isEnabled || scatterAmp > 0.01), scatterDyn),
  };
}

/**
 * Fills every sensor the panel shows. A preset file lists only the sensors it uses, so a missing sensor
 * becomes a blank one; a selected sensor the panel does not show falls back to the first one.
 */
function completeParamState(state: ParameterMultiDynamicsState): ParameterMultiDynamicsState {
  const sensors = {} as Record<SensorTypeId, SensorDynamicsState>;
  for (const sensor of SENSORS) {
    sensors[sensor.id] = state.sensors?.[sensor.id] ?? createBlankSensorState(false);
  }
  const selectedSensor = sensors[state.selectedSensor] ? state.selectedSensor : SENSORS[0].id;
  return { ...state, selectedSensor, sensors };
}

export const BrushDynamicsPanel: FC<BrushDynamicsPanelProps> = ({
  initialState,
  onChange,
  diskPresetId = null,
  onlyKinds,
  className = "",
}) => {
  const isDisk = diskPresetId !== null;
  const diskOptions = useDiskOptions(diskPresetId);
  const [dynamicsState, setDynamicsState] = useState<Record<DynamicsParameterId, ParameterMultiDynamicsState>>(() => {
    const base = createDefaultDynamicsState();
    if (isDisk) return {};
    if (initialState) {
      const completed = Object.fromEntries(
        Object.entries(initialState).map(([paramId, paramState]) => [paramId, completeParamState(paramState!)])
      );
      return { ...base, ...completed };
    }
    return base;
  });

  // Track expanded accordion parameters; defaults to "size" open
  const [expandedParams, setExpandedParams] = useState<Set<DynamicsParameterId>>(() => new Set(onlyKinds ?? ["size"]));
  const scrollContainersRef = useRef<Record<string, HTMLDivElement | null>>({});
  const bindHorizontalWheel = useHorizontalWheelBinder();
  const uniqueId = useId();

  const toggleExpand = (paramId: DynamicsParameterId) => {
    setExpandedParams((prev) => {
      const next = new Set(prev);
      if (next.has(paramId)) {
        next.delete(paramId);
      } else {
        next.add(paramId);
      }
      return next;
    });
  };

  // Sync parameter curve and 256-LUT directly to Rust (Desktop AppKit) and Wasm (Browser)
  const syncToEngines = useCallback(
    (paramId: DynamicsParameterId, paramState: ParameterMultiDynamicsState) => {
      for (const s of SENSORS) {
        const sensorConfig = paramState.sensors[s.id];
        const isSensorActive = paramState.enabled && sensorConfig.enabled;
        const lut = generateCurveLookupTable256(sensorConfig.curvePoints);

        const strengthMultiplier = paramState.strength ?? 1.0;
        const effectiveMax = sensorConfig.maxOutput * strengthMultiplier;

        // Desktop Tauri Rust core bridge
        void globalRustBrushBridge.setDynamicsMapping(
          paramId,
          isSensorActive,
          s.id,
          sensorConfig.minOutput,
          effectiveMax,
          lut
        );

        // Browser Web Wasm core bridge
        globalWasmBrushBridge.setDynamicsMapping(
          paramId,
          isSensorActive,
          s.id,
          sensorConfig.minOutput,
          effectiveMax,
          lut
        );
      }

      // Sync calculation mode
      const calculationMode = paramState.calculationMode as CalculationMode;
      void globalRustBrushBridge.setDynamicsCalculationMode(paramId, calculationMode);
      globalWasmBrushBridge.setDynamicsCalculationMode(paramId, calculationMode);

      // Sync into active preset for storage and live previews
      const anySensorActive = Object.values(paramState.sensors).some((s) => s.enabled);
      const activeSensorId = paramState.selectedSensor as SensorInputName;
      const activeSensorConfig = paramState.sensors[activeSensorId];

      const multiSensorsMap: Record<string, any> = {};
      for (const [sId, sVal] of Object.entries(paramState.sensors)) {
        multiSensorsMap[sId] = {
          isEnabled: sVal.enabled,
          minOutput: sVal.minOutput,
          maxOutput: sVal.maxOutput,
          curvePoints: sVal.curvePoints.map(dynamicsPointFromCurve),
        };
      }

      const activeBrush = globalDrawingEngine.getActiveBrush?.();
      const existingMulti = activeBrush?.engineParameters && activeBrush.engineParameters.engineId === "pixelbrush"
        ? (activeBrush.engineParameters.multiDynamics ?? {})
        : {};

      const updatedMultiDynamics = {
        ...existingMulti,
        [paramId]: {
          isEnabled: paramState.enabled,
          calculationMode,
          sensors: multiSensorsMap,
        },
      };

      if (paramId === "jitter") {
        globalDrawingEngine.updateActivePreset?.({
          scatterAmplitude: paramState.enabled && anySensorActive ? activeSensorConfig.maxOutput : 0,
          scatterDynamics: {
            sensorInput: activeSensorId,
            curvePoints: activeSensorConfig.curvePoints.map(dynamicsPointFromCurve),
            isEnabled: paramState.enabled && anySensorActive,
          },
          multiDynamics: updatedMultiDynamics,
        });
      } else if (paramId === "size") {
        globalDrawingEngine.updateActivePreset?.({
          sizeDynamics: {
            sensorInput: activeSensorId,
            curvePoints: activeSensorConfig.curvePoints.map(dynamicsPointFromCurve),
            isEnabled: paramState.enabled && anySensorActive,
          },
          multiDynamics: updatedMultiDynamics,
        });
      } else if (paramId === "opacity") {
        globalDrawingEngine.updateActivePreset?.({
          opacityDynamics: {
            sensorInput: activeSensorId,
            curvePoints: activeSensorConfig.curvePoints.map(dynamicsPointFromCurve),
            isEnabled: paramState.enabled && anySensorActive,
          },
          multiDynamics: updatedMultiDynamics,
        });
      } else {
        globalDrawingEngine.updateActivePreset?.({
          multiDynamics: updatedMultiDynamics,
        });
      }

      const activeId = useBrushStore.getState().activePresetId;
      useBrushStore.getState().markPresetDirty(activeId, {
        multiDynamics: updatedMultiDynamics,
      });
      useBrushStore.getState().bumpBrushSettingsRevision();
    },
    []
  );

  // A disk preset's options come from Rust: the snapshot replaces the panel state, and only edits are sent back.
  useEffect(() => {
    if (!diskOptions) return;
    setDynamicsState((prev) =>
      Object.fromEntries(diskOptions.map((option) => [option.kind, paramStateFromDisk(option, prev[option.kind])]))
    );
  }, [diskOptions]);

  const updateParamState = (
    paramId: DynamicsParameterId,
    updater: (prev: ParameterMultiDynamicsState) => ParameterMultiDynamicsState
  ) => {
    setDynamicsState((prev) => {
      const next = {
        ...prev,
        [paramId]: updater(prev[paramId]),
      };
      if (diskPresetId !== null) {
        if (prev[paramId] && next[paramId]) {
          enqueueDiskOptionChanges(diskPresetId, paramId, diskValuesOf(prev[paramId]), diskValuesOf(next[paramId]));
        }
        return next;
      }
      onChange?.(next);
      syncToEngines(paramId, next[paramId]);
      return next;
    });
  };

  const diskParameters = (diskOptions?.map(diskParameterMeta) ?? []).filter((param) => !onlyKinds || onlyKinds.includes(param.id));
  const visibleParameters: readonly ParameterMeta[] = isDisk
    ? diskParameters
    : globalDrawingEngine.hasNativeLoadedPreset?.()
      ? PARAMETERS.filter((param) => KRITA_VISIBLE_PARAMETER_IDS.includes(param.id))
      : PARAMETERS;

  const scrollSensors = (paramId: string, direction: "left" | "right") => {
    const el = scrollContainersRef.current[paramId];
    if (el) {
      el.scrollBy({
        left: direction === "left" ? -120 : 120,
        behavior: "smooth",
      });
    }
  };

  return (
    <div className={`flex flex-col gap-2.5 w-full max-w-full select-none ${className}`}>
      {visibleParameters.map((param) => {
        const paramState = dynamicsState[param.id];
        if (!paramState) return null;
        const isExpanded = expandedParams.has(param.id);
        const isMasterEnabled = paramState.enabled;
        const activeSensorsCount = Object.values(paramState.sensors).filter((s) => s.enabled).length;
        const selectedSensorState = paramState.sensors[paramState.selectedSensor];
        const sensorList = isDisk ? diskSensorMetas(paramState) : SENSORS;
        const selectedSensorMeta = sensorList.find((s) => s.id === paramState.selectedSensor) ?? sensorList[0];
        const isCheckable = paramState.checkable ?? true;
        const ParamIcon = param.icon;

        return (
          <div
            key={param.id}
            className={`rounded-xl border transition-all duration-150 overflow-hidden ${
              isExpanded
                ? "bg-white dark:bg-zinc-800/60 border-zinc-300 dark:border-white/10 shadow-xs"
                : "bg-zinc-50/80 dark:bg-zinc-800/30 border-zinc-200/80 dark:border-white/5 hover:bg-zinc-100/70 dark:hover:bg-zinc-800/50"
            }`}
          >
            {/* Accordion Dropdown Header */}
            <div
              onClick={() => toggleExpand(param.id)}
              className="flex items-center justify-between p-3 cursor-pointer select-none"
              title={`${isExpanded ? "Collapse" : "Expand"} ${param.label} Dynamics options`}
            >
              <div className="flex items-center gap-2.5 min-w-0">
                {isExpanded ? (
                  <ChevronDown className="w-4 h-4 text-zinc-400 dark:text-zinc-500 shrink-0" />
                ) : (
                  <ChevronRight className="w-4 h-4 text-zinc-400 dark:text-zinc-500 shrink-0" />
                )}
                <div className={`p-1.5 rounded-lg shrink-0 ${
                  isMasterEnabled
                    ? "bg-blue-600 text-white"
                    : "bg-zinc-200 dark:bg-zinc-700 text-zinc-500 dark:text-zinc-400"
                }`}>
                  <ParamIcon className="w-3.5 h-3.5" />
                </div>
                <div className="flex items-center gap-2 min-w-0">
                  <span className="text-xs font-semibold text-zinc-900 dark:text-zinc-100 truncate">
                    {param.label} Dynamics
                  </span>
                  {param.painted === false && (
                    <span className="text-[10px] font-medium px-2 py-0.5 rounded-full bg-amber-500/15 text-amber-700 dark:text-amber-400 shrink-0">
                      not painted yet
                    </span>
                  )}
                  {isMasterEnabled && activeSensorsCount > 0 && (
                    <span className="text-[10px] font-mono px-2 py-0.5 rounded-full bg-blue-500/15 text-blue-600 dark:text-blue-400 font-bold shrink-0">
                      {activeSensorsCount} {activeSensorsCount === 1 ? "Sensor" : "Sensors"}
                    </span>
                  )}
                </div>
              </div>

              {/* Independent Normal Enable/Disable Toggle Switch */}
              <div
                className="flex items-center gap-2"
                onClick={(e) => e.stopPropagation()}
              >
                {!isCheckable && <span className="text-[11px] text-zinc-500 dark:text-zinc-400">Always on</span>}
                {isCheckable && <label className="flex items-center gap-2 cursor-pointer text-xs font-medium text-zinc-600 dark:text-zinc-400 hover:text-zinc-900 dark:hover:text-zinc-100">
                  <span className="text-[11px] hidden xs:inline">{isMasterEnabled ? "Enabled" : "Disabled"}</span>
                  <input
                    type="checkbox"
                    checked={isMasterEnabled}
                    onChange={(e) => {
                      updateParamState(param.id, (prev) => ({
                        ...prev,
                        enabled: e.target.checked,
                      }));
                    }}
                    className="accent-blue-600 w-4 h-4 rounded cursor-pointer"
                    title={`Enable or disable ${param.label} dynamics`}
                    aria-label={`Enable or disable ${param.label} dynamics`}
                  />
                </label>}
              </div>
            </div>

            {/* Expanded Full-Width Settings Body (Zero Cramping!) */}
            {isExpanded && (
              <div className="p-3 pt-0 border-t border-zinc-100 dark:border-white/5 flex flex-col gap-3 animate-in fade-in duration-100">
                {/* Krita-Style Strength Slider Bar. A disk preset gets the drag slider with its number box. */}
                {isDisk ? (
                  <div className="mt-2 px-2.5 py-1.5 rounded-lg bg-blue-500/10 border border-blue-500/20 text-xs">
                    <SliderField
                      label="Strength"
                      value={paramState.strength ?? 1.0}
                      min={0}
                      max={1}
                      step={0.01}
                      percent
                      decimals={0}
                      onCommit={(value) => updateParamState(param.id, (prev) => ({ ...prev, strength: value }))}
                    />
                  </div>
                ) : (
                <div className="flex items-center justify-between gap-3 mt-2 px-2.5 py-1.5 rounded-lg bg-blue-500/10 border border-blue-500/20 text-xs">
                  <span className="font-semibold text-blue-700 dark:text-blue-300 shrink-0">Strength:</span>
                  <input
                    type="range"
                    min={0}
                    max={1.0}
                    step={0.01}
                    value={paramState.strength ?? 1.0}
                    onChange={(e) =>
                      updateParamState(param.id, (prev) => ({
                        ...prev,
                        strength: Number(e.target.value),
                      }))
                    }
                    className="flex-1 accent-blue-600 h-1.5 bg-blue-200 dark:bg-zinc-700 rounded-lg cursor-pointer"
                    title="Overall dynamic modulation strength (Krita option strength)"
                  />
                  <span className="font-mono text-xs font-bold text-blue-600 dark:text-blue-400 w-10 text-right shrink-0">
                    {Math.round((paramState.strength ?? 1.0) * 100)}%
                  </span>
                </div>
                )}

                {/* Calculation Mode Selector Bar */}
                <div className="flex items-center justify-between gap-2 pt-1 text-xs">
                  <span className="text-zinc-600 dark:text-zinc-400 font-medium">Combination Mode:</span>
                  <select
                    value={paramState.calculationMode}
                    onChange={(e) =>
                      updateParamState(param.id, (prev) => ({
                        ...prev,
                        calculationMode: e.target.value as DiskCalculationMode,
                      }))
                    }
                    className="bg-zinc-100 dark:bg-zinc-800 text-zinc-800 dark:text-zinc-200 text-xs rounded-lg px-2.5 py-1 border border-zinc-200 dark:border-zinc-700 cursor-pointer focus:outline-none focus:ring-1 focus:ring-blue-500"
                    title="Method used to combine multiple active sensor curves"
                  >
                    <option value="multiply">Multiply (Default)</option>
                    <option value="add">Addition</option>
                    <option value="max">Maximum</option>
                    <option value="min">Minimum</option>
                    {isDisk && <option value="difference">Difference</option>}
                  </select>
                </div>

                {/* Disk presets: Krita's "Use curve" box, and the Scatter axes */}
                {isDisk && (
                  <label className="flex items-center gap-2 text-xs text-zinc-600 dark:text-zinc-400 cursor-pointer">
                    <input
                      type="checkbox"
                      checked={paramState.useCurve ?? false}
                      onChange={(e) =>
                        updateParamState(param.id, (prev) => ({ ...prev, useCurve: e.target.checked }))
                      }
                      className="accent-blue-600 w-3.5 h-3.5 rounded cursor-pointer"
                    />
                    Use curve
                  </label>
                )}
                {paramState.axes && (
                  <div className="flex items-center gap-4 text-xs text-zinc-600 dark:text-zinc-400">
                    {(["x", "y"] as const).map((axis) => (
                      <label key={axis} className="flex items-center gap-1.5 cursor-pointer">
                        <input
                          type="checkbox"
                          checked={paramState.axes?.[axis] ?? false}
                          onChange={(e) =>
                            updateParamState(param.id, (prev) => ({
                              ...prev,
                              axes: { x: prev.axes?.x ?? false, y: prev.axes?.y ?? false, [axis]: e.target.checked },
                            }))
                          }
                          className="accent-blue-600"
                        />
                        {axis === "x" ? "X (along stroke)" : "Y (across stroke)"}
                      </label>
                    ))}
                  </div>
                )}

                {/* Sensor Tabs Carousel Row */}
                <div className="relative flex items-center w-full max-w-full">
                  <button
                    type="button"
                    onClick={() => scrollSensors(param.id, "left")}
                    className="p-1 rounded-md text-zinc-500 hover:text-zinc-900 dark:hover:text-zinc-100 hover:bg-zinc-200/70 dark:hover:bg-zinc-700/60 transition-colors cursor-pointer shrink-0 mr-1"
                    title="Scroll sensors left"
                    aria-label="Scroll sensors left"
                  >
                    <ChevronLeft className="w-3.5 h-3.5" />
                  </button>

                  <div
                    ref={(el) => {
                      scrollContainersRef.current[param.id] = el;
                      bindHorizontalWheel(el);
                    }}
                    className="studio-scrollbar flex items-center gap-1.5 overflow-x-auto scroll-smooth flex-1 py-1"
                  >
                    {sensorList.map((s) => {
                      const isSelected = paramState.selectedSensor === s.id;
                      const isChecked = paramState.sensors[s.id].enabled;
                      const Icon = s.icon;

                      return (
                        <div
                          key={s.id}
                          onClick={() =>
                            updateParamState(param.id, (prev) => ({
                              ...prev,
                              selectedSensor: s.id,
                            }))
                          }
                          className={`flex items-center gap-1.5 px-2.5 py-1 rounded-lg text-xs font-medium cursor-pointer transition-all border shrink-0 select-none ${
                            isSelected
                              ? "bg-blue-500/10 border-blue-500 text-blue-600 dark:text-blue-400 font-semibold"
                              : isChecked
                              ? "bg-zinc-100 dark:bg-zinc-800 border-zinc-300 dark:border-zinc-600 text-zinc-800 dark:text-zinc-200"
                              : "bg-transparent border-transparent text-zinc-500 hover:bg-zinc-100 dark:hover:bg-zinc-800/40"
                          }`}
                          title={`Click to edit curve for ${s.label} (${isChecked ? "Active" : "Inactive"})`}
                        >
                          <input
                            type="checkbox"
                            checked={isChecked}
                            onChange={(e) => {
                              e.stopPropagation();
                              const newEnabled = e.target.checked;
                              updateParamState(param.id, (prev) => ({
                                ...prev,
                                selectedSensor: s.id,
                                sensors: {
                                  ...prev.sensors,
                                  [s.id]: {
                                    ...prev.sensors[s.id],
                                    enabled: newEnabled,
                                  },
                                },
                              }));
                            }}
                            className="accent-blue-600 w-3.5 h-3.5 rounded cursor-pointer shrink-0"
                            title={`Toggle ${s.label} sensor for ${param.label}`}
                          />
                          <Icon className="w-3.5 h-3.5 shrink-0" />
                          <span className="whitespace-nowrap">{s.label}</span>
                          {isChecked && (
                            <span className="w-1.5 h-1.5 rounded-full bg-blue-500 shrink-0" />
                          )}
                        </div>
                      );
                    })}
                  </div>

                  <button
                    type="button"
                    onClick={() => scrollSensors(param.id, "right")}
                    className="p-1 rounded-md text-zinc-500 hover:text-zinc-900 dark:hover:text-zinc-100 hover:bg-zinc-200/70 dark:hover:bg-zinc-700/60 transition-colors cursor-pointer shrink-0 ml-1"
                    title="Scroll sensors right"
                    aria-label="Scroll sensors right"
                  >
                    <ChevronRight className="w-3.5 h-3.5" />
                  </button>
                </div>

                {/* Full-Width CurveEditor for Active Sensor */}
                <div className="w-full max-w-full overflow-hidden">
                  <CurveEditor
                    key={`${uniqueId}-${param.id}-${paramState.selectedSensor}`}
                    value={selectedSensorState.curvePoints}
                    onChange={(nextPoints) =>
                      updateParamState(param.id, (prev) => ({
                        ...prev,
                        sensors: {
                          ...prev.sensors,
                          [prev.selectedSensor]: {
                            ...prev.sensors[prev.selectedSensor],
                            curvePoints: nextPoints,
                          },
                        },
                      }))
                    }
                    inputLabel={selectedSensorMeta.label}
                    outputLabel={`${param.label} Output`}
                    showLiveTelemetry={true}
                    showPresets={true}
                  />
                </div>
              </div>
            )}
          </div>
        );
      })}
    </div>
  );
};
