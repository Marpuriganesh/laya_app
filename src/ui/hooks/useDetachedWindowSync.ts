import { useEffect, useRef, useCallback, useState } from "react";
import { useDocumentStore } from "@/ui/hooks/useDocumentStore";
import { globalDrawingEngine } from "@/engine/drawing_engine_instance";
import {
  createWindowSyncChannel,
  type WindowSyncChannelInstance,
} from "@/ui/sync/window_sync_channel";
import type {
  DetachablePanelId,
  WindowSyncMessage,
  WindowSyncPayload,
} from "@/types/window";
import { globalRustBrushBridge } from "@/engine/brush/rust_brush_bridge";
import { loadSavedBrushes, saveBrush, saveNewBrush } from "@/ui/stores/saved_brushes";
import { applyStudioDraft } from "@/ui/stores/studio_draft_apply";
import type { BrushPreset, StrokeSmoothingConfig } from "@/types/brush";
import type { CurvePoint } from "@/engine/math/dynamics_curve";
import { closeCurrentWindow } from "@/ui/window/window_manager";
import type { StudioExternalLevels } from "@/ui/hooks/useBrushStudioDraft";

/** Payload of one APPLY_STUDIO_BRUSH message. */
type StudioBrushPayload = Omit<Extract<WindowSyncMessage, { type: "APPLY_STUDIO_BRUSH" }>, "type">;

export interface UseDetachedWindowSyncOptions {
  role: "main" | "detached";
  panelId?: DetachablePanelId;
}

export interface UseDetachedWindowSyncReturn {
  dockToMainWindow: () => Promise<void>;
  closeDetachedWindow: () => Promise<void>;
  /** Detached windows only: the main window's active brush once it has been synced. */
  syncedBrush: BrushPreset | null;
  /** Detached windows only: asks the main window to apply a studio draft to its live brush (once per frame). */
  sendStudioBrush: (preset: BrushPreset, smoothing: StrokeSmoothingConfig, pressureCurve: CurvePoint[]) => void;
  /** Detached windows only: size/opacity the main window changed while this studio is open. */
  studioExternalLevels: StudioExternalLevels | null;
  /** Detached windows only: sends the pending draft, then asks the main window to write the brush file. */
  saveStudioBrush: () => Promise<boolean>;
  /** Detached windows only: sends the pending draft, then asks the main window to create a new brush file. */
  saveNewStudioBrush: (name: string) => void;
}

/** Activates a preset by id in this window's engine. */
function activatePreset(presetId: string): void {
  const matching = globalDrawingEngine.getLoadedPresets?.().find((p) => p.presetId === presetId);
  if (matching) {
    globalDrawingEngine.setActiveBrush(matching);
  }
}

/** Snapshot of the main window's shared state, including its live active brush. */
function buildStatePayload(): WindowSyncPayload {
  const currentState = useDocumentStore.getState();
  return {
    activeColor: currentState.activeColor,
    activeTool: currentState.activeTool,
    brushSize: currentState.brushSize,
    brushOpacity: currentState.brushOpacity,
    layerStack: currentState.layerStack,
    gamutMask: currentState.gamutMask,
    wheelConfig: currentState.wheelConfig,
    activePresetId: currentState.activePresetId,
    brushSoftness: globalDrawingEngine.getBrushSoftness?.() ?? 0.45,
    brushSpacing: (globalDrawingEngine.getBrushSpacing?.() ?? 0.08) * 100,
    brushFlow: (globalDrawingEngine.getBrushFlow?.() ?? 1.0) * 100,
    sizeDynamics: globalDrawingEngine.getSizeDynamicsEnabled?.() ?? true,
    opacityDynamics: globalDrawingEngine.getOpacityDynamicsEnabled?.() ?? false,
    activePreset: globalDrawingEngine.getActiveBrush() ?? undefined,
  };
}

/** Makes the main window's preset the engine's active brush in this window. */
function applySyncedPreset(preset: BrushPreset): void {
  globalDrawingEngine.replacePreset(preset);
  globalDrawingEngine.setActiveBrush(preset);
}

/**
 * Main window: applies a draft sent from the detached studio.
 * Activates the draft's preset first when it is not the active one, then applies the draft.
 */
export function applyDetachedStudioBrush(message: Extract<WindowSyncMessage, { type: "APPLY_STUDIO_BRUSH" }>): void {
  const { preset } = message;
  if (useDocumentStore.getState().activePresetId !== preset.presetId) {
    useDocumentStore.getState().setActivePresetId(preset.presetId);
    applySyncedPreset(preset);
  }
  applyStudioDraft(preset, message.smoothing, message.pressureCurve);
}

/** Calls `broadcast` when `value` changes, never for the value the window opened with. */
function useBroadcastOnChange<T>(value: T, broadcast: (value: T) => void): void {
  const lastValueRef = useRef(value);
  useEffect(() => {
    if (Object.is(lastValueRef.current, value)) return;
    lastValueRef.current = value;
    broadcast(value);
  });
}

/**
 * React hook that coordinates bi-directional real-time state synchronization
 * between the main canvas window and any detached tool windows.
 */
export function useDetachedWindowSync({
  role,
  panelId,
}: UseDetachedWindowSyncOptions): UseDetachedWindowSyncReturn {
  const channelRef = useRef<WindowSyncChannelInstance | null>(null);
  const isInternalUpdateRef = useRef<boolean>(false);
  const [syncedBrush, setSyncedBrush] = useState<BrushPreset | null>(null);
  const [studioExternalLevels, setStudioExternalLevels] = useState<StudioExternalLevels | null>(null);
  // Detached studio sends: the latest draft waiting for the next frame, frame id, and sends not yet acknowledged.
  const pendingStudioRef = useRef<StudioBrushPayload | null>(null);
  const studioFrameRef = useRef<number | null>(null);
  const unackedStudioRef = useRef(0);

  const {
    activeColor,
    activeTool,
    brushSize,
    brushOpacity,
    layerStack,
    gamutMask,
    wheelConfig,
    activePresetId,
    setActiveColor,
    setActiveTool,
    setBrushSize,
    setBrushOpacity,
    setLayerStack,
    setGamutMask,
    setWheelConfig,
    setActivePresetId,
    dockPanel,
    setPanelDetached,
    setBrushStudioOpen,
  } = useDocumentStore();

  /** Sends the pending studio draft now. Called on close and dock so the last change is not lost. */
  const flushStudioBrush = useCallback(() => {
    if (studioFrameRef.current !== null) {
      cancelAnimationFrame(studioFrameRef.current);
      studioFrameRef.current = null;
    }
    const pending = pendingStudioRef.current;
    if (!pending) return;
    pendingStudioRef.current = null;
    unackedStudioRef.current += 1;
    channelRef.current?.postMessage({ type: "APPLY_STUDIO_BRUSH", ...pending });
  }, []);

  /** Sends the pending draft first (the main window applies messages in order), then requests the save. */
  const saveStudioBrush = useCallback(async () => {
    flushStudioBrush();
    channelRef.current?.postMessage({ type: "SAVE_STUDIO_BRUSH" });
    return true;
  }, [flushStudioBrush]);

  const saveNewStudioBrush = useCallback(
    (name: string) => {
      flushStudioBrush();
      channelRef.current?.postMessage({ type: "SAVE_NEW_STUDIO_BRUSH", name });
    },
    [flushStudioBrush]
  );

  /** Queues a studio draft; slider drags flood this, so only the latest draft is sent per frame. */
  const sendStudioBrush = useCallback(
    (preset: BrushPreset, smoothing: StrokeSmoothingConfig, pressureCurve: CurvePoint[]) => {
      pendingStudioRef.current = { preset, smoothing, pressureCurve };
      if (studioFrameRef.current === null) {
        studioFrameRef.current = requestAnimationFrame(() => {
          studioFrameRef.current = null;
          flushStudioBrush();
        });
      }
    },
    [flushStudioBrush]
  );

  /**
   * True while the studio has unsent or unacknowledged changes. The main window echoes those
   * changes back as size/opacity messages; they are stale, so the studio must not adopt them.
   */
  const isStudioSyncing = useCallback(
    () => pendingStudioRef.current !== null || unackedStudioRef.current > 0,
    []
  );

  // Helper to safely apply peer update to local store without echo broadcast
  const applyRemoteUpdate = useCallback(
    (updater: () => void) => {
      isInternalUpdateRef.current = true;
      try {
        if (role === "detached") {
          globalRustBrushBridge.runMuted(updater);
        } else {
          updater();
        }
      } finally {
        // Reset after tick to allow React re-renders to settle
        setTimeout(() => {
          isInternalUpdateRef.current = false;
        }, 0);
      }
    },
    [role]
  );

  useEffect(() => {
    const handleIncomingMessage = (message: WindowSyncMessage) => {
      switch (message.type) {
        case "REQUEST_STATE_SYNC": {
          if (role === "main" && channelRef.current) {
            channelRef.current.postMessage({ type: "STATE_SYNC", payload: buildStatePayload() });
          }
          break;
        }

        case "APPLY_STUDIO_BRUSH": {
          if (role === "main") {
            applyDetachedStudioBrush(message);
            // Full state goes back so the detached window reads the applied brush.
            channelRef.current?.postMessage({ type: "STATE_SYNC", payload: buildStatePayload() });
          }
          break;
        }

        case "SAVE_STUDIO_BRUSH": {
          if (role === "main") void saveBrush();
          break;
        }

        case "SAVE_NEW_STUDIO_BRUSH": {
          if (role === "main") void saveNewBrush(message.name);
          break;
        }

        case "STATE_SYNC": {
          if (role === "detached") {
            // Each applied studio draft is answered with a STATE_SYNC.
            unackedStudioRef.current = Math.max(0, unackedStudioRef.current - 1);
            applyRemoteUpdate(() => {
              // The preset goes first: activating it resets size and opacity to its own values.
              if (message.payload.activePreset) {
                setActivePresetId(message.payload.activePreset.presetId);
                applySyncedPreset(message.payload.activePreset);
                setSyncedBrush(message.payload.activePreset);
              } else if (message.payload.activePresetId) {
                setActivePresetId(message.payload.activePresetId);
                activatePreset(message.payload.activePresetId);
              }
              setActiveColor(message.payload.activeColor);
              setActiveTool(message.payload.activeTool);
              setBrushSize(message.payload.brushSize);
              setBrushOpacity(message.payload.brushOpacity);
              setLayerStack(message.payload.layerStack);
              if (message.payload.gamutMask) {
                setGamutMask(message.payload.gamutMask);
              }
              if (message.payload.wheelConfig) {
                setWheelConfig(message.payload.wheelConfig);
              }
              if (typeof message.payload.brushSoftness === "number") {
                globalDrawingEngine.setBrushSoftness?.(message.payload.brushSoftness);
              }
              if (typeof message.payload.brushSpacing === "number") {
                globalDrawingEngine.setBrushSpacing?.(message.payload.brushSpacing / 100);
              }
              if (typeof message.payload.brushFlow === "number") {
                globalDrawingEngine.setBrushFlow?.(message.payload.brushFlow / 100);
              }
              if (typeof message.payload.sizeDynamics === "boolean") {
                globalDrawingEngine.setSizeDynamicsEnabled?.(message.payload.sizeDynamics);
              }
              if (typeof message.payload.opacityDynamics === "boolean") {
                globalDrawingEngine.setOpacityDynamicsEnabled?.(message.payload.opacityDynamics);
              }
            });
          }
          break;
        }

        case "PANEL_DETACHED": {
          if (role === "main") {
            setPanelDetached(message.panelId, true);
          }
          break;
        }

        case "PANEL_REATTACHED": {
          if (role === "main") {
            dockPanel(message.panelId);
          }
          break;
        }

        case "PANEL_CLOSED": {
          if (role === "main") {
            setPanelDetached(message.panelId, false);
            // A closed detached studio leaves no studio open here; only Dock reopens it.
            if (message.panelId === "brushSettings") setBrushStudioOpen(false);
          }
          break;
        }

        case "SET_ACTIVE_COLOR": {
          if (useDocumentStore.getState().activeColor !== message.color) {
            applyRemoteUpdate(() => {
              setActiveColor(message.color);
            });
          }
          break;
        }

        case "SET_ACTIVE_TOOL": {
          if (useDocumentStore.getState().activeTool !== message.tool) {
            applyRemoteUpdate(() => {
              setActiveTool(message.tool);
            });
          }
          break;
        }

        case "SET_BRUSH_SIZE": {
          if (role === "detached" && !isStudioSyncing()) setStudioExternalLevels({ brushSize: message.size });
          if (useDocumentStore.getState().brushSize !== message.size) {
            applyRemoteUpdate(() => {
              setBrushSize(message.size);
            });
          }
          break;
        }

        case "SET_BRUSH_OPACITY": {
          if (role === "detached" && !isStudioSyncing()) setStudioExternalLevels({ brushOpacity: message.opacity });
          if (useDocumentStore.getState().brushOpacity !== message.opacity) {
            applyRemoteUpdate(() => {
              setBrushOpacity(message.opacity);
            });
          }
          break;
        }

        case "SET_ACTIVE_PRESET": {
          if (useDocumentStore.getState().activePresetId !== message.presetId) {
            applyRemoteUpdate(() => {
              setActivePresetId(message.presetId);
              activatePreset(message.presetId);
            });
          }
          break;
        }

        case "SET_BRUSH_SETTINGS": {
          applyRemoteUpdate(() => {
            globalDrawingEngine.setBrushSoftness?.(message.softness);
            globalDrawingEngine.setBrushSpacing?.(message.spacing / 100);
            globalDrawingEngine.setBrushFlow?.(message.flow / 100);
            globalDrawingEngine.setSizeDynamicsEnabled?.(message.sizeDynamics);
            globalDrawingEngine.setOpacityDynamicsEnabled?.(message.opacityDynamics);
          });
          break;
        }

        case "SET_LAYER_STACK": {
          applyRemoteUpdate(() => {
            setLayerStack(message.layerStack);
          });
          break;
        }

        case "SET_GAMUT_MASK": {
          applyRemoteUpdate(() => {
            setGamutMask(message.gamutMask);
          });
          break;
        }

        case "SET_WHEEL_CONFIG": {
          applyRemoteUpdate(() => {
            setWheelConfig(message.wheelConfig);
          });
          break;
        }
      }
    };

    const channel = createWindowSyncChannel(handleIncomingMessage);
    channelRef.current = channel;

    if (role === "detached" && panelId) {
      // Announce presence and request initial state snapshot from main window
      channel.postMessage({ type: "PANEL_DETACHED", panelId });
      // Presets must be listed before the main window's active one can be applied.
      let isOpen = true;
      void loadSavedBrushes().then(() => {
        if (isOpen) channel.postMessage({ type: "REQUEST_STATE_SYNC" });
      });

      const handleBeforeUnload = () => {
        flushStudioBrush();
        channel.postMessage({ type: "PANEL_CLOSED", panelId });
      };
      if (typeof window !== "undefined") {
        window.addEventListener("beforeunload", handleBeforeUnload);
      }

      return () => {
        isOpen = false;
        if (typeof window !== "undefined") {
          window.removeEventListener("beforeunload", handleBeforeUnload);
        }
        channel.close();
      };
    }

    return () => {
      channel.close();
    };
  }, [
    role,
    panelId,
    applyRemoteUpdate,
    setActiveColor,
    setActiveTool,
    setBrushSize,
    setBrushOpacity,
    setLayerStack,
    setGamutMask,
    setWheelConfig,
    setActivePresetId,
    dockPanel,
    setPanelDetached,
    setBrushStudioOpen,
    flushStudioBrush,
    isStudioSyncing,
  ]);

  // A preset switch in the main window reaches an open detached studio as a full preset.
  useEffect(() => {
    if (role === "main") {
      channelRef.current?.postMessage({ type: "STATE_SYNC", payload: buildStatePayload() });
    }
  }, [role, activePresetId]);

  // Broadcast state changes when modified locally
  const post = useCallback((message: WindowSyncMessage) => {
    if (!isInternalUpdateRef.current) channelRef.current?.postMessage(message);
  }, []);
  useBroadcastOnChange(activeColor, (activeColor) => post({ type: "SET_ACTIVE_COLOR", color: activeColor }));
  useBroadcastOnChange(activeTool, (activeTool) => post({ type: "SET_ACTIVE_TOOL", tool: activeTool }));
  useBroadcastOnChange(brushSize, (brushSize) => post({ type: "SET_BRUSH_SIZE", size: brushSize }));
  useBroadcastOnChange(brushOpacity, (brushOpacity) => post({ type: "SET_BRUSH_OPACITY", opacity: brushOpacity }));
  useBroadcastOnChange(activePresetId, (activePresetId) => post({ type: "SET_ACTIVE_PRESET", presetId: activePresetId }));
  useBroadcastOnChange(layerStack, (layerStack) => post({ type: "SET_LAYER_STACK", layerStack }));
  useBroadcastOnChange(gamutMask, (gamutMask) => post({ type: "SET_GAMUT_MASK", gamutMask }));
  useBroadcastOnChange(wheelConfig, (wheelConfig) => post({ type: "SET_WHEEL_CONFIG", wheelConfig }));

  const dockToMainWindow = useCallback(async () => {
    flushStudioBrush();
    if (panelId && channelRef.current) {
      channelRef.current.postMessage({
        type: "PANEL_REATTACHED",
        panelId,
      });
    }
    await closeCurrentWindow();
  }, [panelId, flushStudioBrush]);

  const closeDetachedWindow = useCallback(async () => {
    flushStudioBrush();
    if (panelId && channelRef.current) {
      channelRef.current.postMessage({
        type: "PANEL_CLOSED",
        panelId,
      });
    }
    await closeCurrentWindow();
  }, [panelId, flushStudioBrush]);

  return {
    dockToMainWindow,
    closeDetachedWindow,
    syncedBrush,
    sendStudioBrush,
    studioExternalLevels,
    saveStudioBrush,
    saveNewStudioBrush,
  };
}
