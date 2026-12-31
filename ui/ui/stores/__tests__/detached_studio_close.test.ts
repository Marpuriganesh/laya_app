import { describe, expect, it, beforeEach } from "vitest";
import { useDocumentStore } from "@/ui/hooks/useDocumentStore";
import { useBrushStore } from "@/ui/stores/brush_store";

describe("Brush Studio detach / dock", () => {
  beforeEach(() => {
    useBrushStore.getState().setBrushStudioOpen(true);
    useDocumentStore.setState({
      isBrushStudioOpen: true,
      activePopover: "brushSettings",
      detachedPanels: { ...useDocumentStore.getState().detachedPanels, brushSettings: false },
    });
  });

  it("detaching closes the attached studio so it cannot reappear", () => {
    useDocumentStore.getState().detachPanel("brushSettings");

    expect(useDocumentStore.getState().detachedPanels.brushSettings).toBe(true);
    expect(useDocumentStore.getState().isBrushStudioOpen).toBe(false);
    expect(useBrushStore.getState().isBrushStudioOpen).toBe(false);
  });

  it("a closed detached studio does not reopen the attached one", () => {
    useDocumentStore.getState().detachPanel("brushSettings");
    // What PANEL_CLOSED does in the main window.
    useDocumentStore.getState().setPanelDetached("brushSettings", false);

    expect(useDocumentStore.getState().isBrushStudioOpen).toBe(false);
    expect(useDocumentStore.getState().activePopover).not.toBe("brushSettings");
  });

  it("docking reopens the attached studio", () => {
    useDocumentStore.getState().detachPanel("brushSettings");
    useDocumentStore.getState().dockPanel("brushSettings");

    expect(useDocumentStore.getState().detachedPanels.brushSettings).toBe(false);
    expect(useDocumentStore.getState().isBrushStudioOpen).toBe(true);
    expect(useBrushStore.getState().isBrushStudioOpen).toBe(true);
  });
});
