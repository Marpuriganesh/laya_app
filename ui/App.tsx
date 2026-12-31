import { useCallback, useEffect } from "react";
import { useShallow } from "zustand/react/shallow";
import { useDocumentStore, type DocumentState } from "@/ui/hooks/useDocumentStore";
import { useDiskQuickSettingsSync } from "@/ui/hooks/useDiskQuickSettingsSync";
import { useWindowKeyShortcuts } from "@/ui/hooks/useWindowKeyShortcuts";
import { useSpringLoadedToolShortcuts } from "@/ui/hooks/useSpringLoadedToolShortcuts";
import { useClearActiveLayerShortcut } from "@/ui/hooks/useClearActiveLayerShortcut";
import { useNativeUiRectsSync } from "@/ui/hooks/useNativeUiRectsSync";
import { TopNavBar } from "@/ui/components/TopNavBar";
import { SidebarRail } from "@/ui/components/SidebarRail";
import { CanvasViewport } from "@/ui/components/CanvasViewport";
import { NewCanvasModal } from "@/ui/components/NewCanvasModal";
import { ColorPickerPopover } from "@/ui/components/ColorPickerPopover";
import { BrushLibraryPopover } from "@/ui/components/BrushLibraryPopover";
import { BrushSettingsPopover } from "@/ui/components/BrushSettingsPopover";
import { LayersPopover } from "@/ui/components/LayersPopover";
import { BrushDebugPanel } from "@/ui/components/BrushDebugPanel";
import { ErrorBoundary } from "@/ui/components/ErrorBoundary";
import { ThemeProvider, useTheme } from "@/ui/theme/ThemeProvider";
import { globalRustBrushBridge } from "@/engine/brush/rust_brush_bridge";
import { loadSavedBrushes } from "@/ui/stores/saved_brushes";

export default function App() {
  useEffect(() => {
    void loadSavedBrushes();
  }, []);

  return (
    <ThemeProvider defaultTheme="dark">
      <MainWindow />
    </ThemeProvider>
  );
}

// Only the fields MainWindow renders or passes down. Unrelated store writes (layers, wheel, mask) then skip this shell.
const selectMainWindowState = (state: DocumentState) => ({
  document: state.document,
  activeTool: state.activeTool,
  activeColor: state.activeColor,
  brushSize: state.brushSize,
  brushOpacity: state.brushOpacity,
  activePopover: state.activePopover,
  isBrushStudioOpen: state.isBrushStudioOpen,
  isDebugPanelOpen: state.isDebugPanelOpen,
  softProofMode: state.softProofMode,
  setDocument: state.setDocument,
  setActiveTool: state.setActiveTool,
  setActiveColor: state.setActiveColor,
  setBrushSize: state.setBrushSize,
  setBrushOpacity: state.setBrushOpacity,
  setTransform: state.setTransform,
  setActivePopover: state.setActivePopover,
  setBrushStudioOpen: state.setBrushStudioOpen,
  setDebugPanelOpen: state.setDebugPanelOpen,
  toggleDebugPanel: state.toggleDebugPanel,
  togglePopover: state.togglePopover,
  setSoftProofMode: state.setSoftProofMode,
});

function MainWindow() {
  useDiskQuickSettingsSync();
  const { resolvedTheme } = useTheme();

  const {
    document,
    activeTool,
    activeColor,
    brushSize,
    brushOpacity,
    activePopover,
    isBrushStudioOpen,
    isDebugPanelOpen,
    softProofMode,
    setDocument,
    setActiveTool,
    setActiveColor,
    setBrushSize,
    setBrushOpacity,
    setTransform,
    setActivePopover,
    setBrushStudioOpen,
    setDebugPanelOpen,
    toggleDebugPanel,
    togglePopover,
    setSoftProofMode,
  } = useDocumentStore(useShallow(selectMainWindowState));

  // Only the zoom scale: pan and per-frame transform publishes must not re-render the whole window.
  const zoomScale = useDocumentStore((state) => state.transform.scale);

  useWindowKeyShortcuts({ enableMinimize: true, onToggleDebug: toggleDebugPanel });
  useSpringLoadedToolShortcuts();
  useClearActiveLayerShortcut();

  useNativeUiRectsSync(activePopover);

  useEffect(() => {
    globalRustBrushBridge.setWorkspaceTheme(resolvedTheme === "dark");
  }, [resolvedTheme]);

  const handleClosePopover = useCallback(() => {
    setActivePopover("none");
  }, [setActivePopover]);

  useEffect(() => {
    // Full-screen modal dialogs (New Canvas, Brush Studio) block native canvas painting.
    const isModalOpen = activePopover === "newCanvas" || isBrushStudioOpen;
    globalRustBrushBridge.setModalOpen(isModalOpen);
  }, [activePopover, isBrushStudioOpen]);

  const handleResetZoom = useCallback(() => {
    const scaleFactor = Math.min(
      (window.innerWidth * 0.85) / document.width,
      (window.innerHeight * 0.85) / document.height,
      1.0
    );
    const scale = Math.max(0.05, Math.min(scaleFactor, 2.0));
    const panX = (window.innerWidth - document.width * scale) / 2;
    const panY = (window.innerHeight - document.height * scale) / 2;
    setTransform({ scale, panX, panY });
  }, [document.width, document.height, setTransform]);

  return (
    <div
      className={`flex flex-col h-screen w-screen overflow-hidden ${
        typeof window !== "undefined" && "__TAURI_INTERNALS__" in window
          ? "bg-transparent"
          : "bg-background"
      } text-foreground font-sans select-none transition-colors duration-150 rounded-xl border border-border/80`}
    >
      {/* Procreate-Style Top Navigation Bar */}
      <TopNavBar
        document={document}
        activeTool={activeTool}
        activeColor={activeColor}
        zoomScale={zoomScale}
        activePopover={activePopover}
        softProofMode={softProofMode}
        onSelectTool={setActiveTool}
        onTogglePopover={togglePopover}
        onResetZoom={handleResetZoom}
        onSelectSoftProofMode={setSoftProofMode}
      />

      {/* Main Workspace Body */}
      <div className="flex-1 relative flex overflow-hidden">
        {/* Procreate-Style Vertical Rail (Brush Size & Opacity) */}
        <SidebarRail
          brushSize={brushSize}
          brushOpacity={brushOpacity}
          onBrushSizeChange={setBrushSize}
          onBrushOpacityChange={setBrushOpacity}
        />

        {/* Central Pan & Zoom Canvas Viewport */}
        <CanvasViewport
          document={document}
          activeTool={activeTool}
          activeColor={activeColor}
          brushSize={brushSize}
          brushOpacity={brushOpacity}
          softProofMode={softProofMode}
          onTransformChange={setTransform}
        />
      </div>

      {/* Floating Popovers & Dialogs */}
      <ColorPickerPopover
        isOpen={activePopover === "color"}
        activeColor={activeColor}
        onClose={handleClosePopover}
        onSelectColor={setActiveColor}
      />

      <LayersPopover
        isOpen={activePopover === "layers"}
        onClose={handleClosePopover}
      />

      <BrushLibraryPopover
        isOpen={activePopover === "brushLibrary"}
        onClose={handleClosePopover}
        onOpenSettings={() => setBrushStudioOpen(true)}
      />

      <BrushSettingsPopover
        isOpen={isBrushStudioOpen}
        onClose={() => setBrushStudioOpen(false)}
      />

      <NewCanvasModal
        isOpen={activePopover === "newCanvas"}
        onClose={handleClosePopover}
        onCreateDocument={setDocument}
      />

      <ErrorBoundary fallbackTitle="Brush Debug Panel Error" onReset={() => setDebugPanelOpen(false)}>
        <BrushDebugPanel
          isOpen={isDebugPanelOpen}
          onClose={() => setDebugPanelOpen(false)}
        />
      </ErrorBoundary>
    </div>
  );
}
