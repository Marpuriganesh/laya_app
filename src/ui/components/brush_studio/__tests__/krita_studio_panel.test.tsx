import { describe, expect, it } from "vitest";
import { renderToStaticMarkup } from "react-dom/server";
import type { StudioOptionDto, StudioSnapshot } from "@/engine/brush/studio_client";
import type { StudioSnapshotState } from "@/ui/hooks/useStudioSnapshot";
import { BrushStudioKritaPanel } from "@/ui/components/brush_studio/BrushStudioKritaPanel";
import { BrushStudioCategories } from "@/ui/components/brush_studio/BrushStudioCategories";
import type { BrushStudioKritaCategoryId } from "@/ui/components/brush_studio/BrushStudioTypes";

function option(kind: string, overrides: Partial<StudioOptionDto> = {}): StudioOptionDto {
  return {
    kind,
    present: true,
    checkable: true,
    checked: true,
    useCurve: true,
    strength: 0.75,
    curveMode: 1,
    sensors: [],
    ...overrides,
  };
}

function absent(kind: string): StudioOptionDto {
  return { kind, present: false, checkable: true, checked: false, useCurve: false, strength: 1, curveMode: 0, sensors: [] };
}

function snapshot(overrides: Partial<StudioSnapshot> = {}): StudioSnapshot {
  return {
    revision: 0,
    presetId: "Ink.kpp",
    name: "Ink",
    paintopId: "paintbrush",
    engineSupported: true,
    blendMode: "normal",
    erase: false,
    paintingMode: "buildup",
    paintOpAction: 1,
    airbrush: false,
    tags: [],
    tip: null,
    spacing: { auto: false, fixed: 0.1, autoCoeff: 1 },
    scatter: { axisX: true, axisY: false },
    options: [
      option("Size", {
        sensors: [
          { id: "pressure", curve: [{ input: 0, output: 0 }, { input: 1, output: 1 }] },
          { id: "declination", curve: [] },
        ],
      }),
      option("Opacity", { checkable: false }),
      absent("Flow"),
    ],
    texture: null,
    ignored: ["size: fuzzy sensor is not supported", "colorsmudge detail"],
    warnings: ["pattern file paper.pat is missing"],
    ...overrides,
  };
}

function render(category: BrushStudioKritaCategoryId, studio: StudioSnapshotState): string {
  return renderToStaticMarkup(<BrushStudioKritaPanel category={category} studio={studio} />);
}

describe("Krita panel states", () => {
  it("says so when the brush has no .kpp file", () => {
    expect(render("krita_size", { status: "idle" })).toContain("no .kpp file");
  });

  it("shows loading and error states", () => {
    expect(render("krita_size", { status: "loading" })).toContain("Loading Krita settings");
    expect(render("krita_size", { status: "error", message: "not a file" })).toContain("Could not read this preset: not a file");
  });
});

describe("Krita panel sections", () => {
  it("shows every sensor with its Krita name, linear marker and curve graph", () => {
    const html = render("krita_size", { status: "ready", snapshot: snapshot() });
    expect(html).toContain("Pressure");
    expect(html).toContain("Tilt Elevation");
    expect(html).toContain("linear");
    expect(html).toContain("2 points");
    expect(html).toContain('aria-label="Pressure curve"');
    expect(html).toContain("Add");
    expect(html).toContain("0.75");
  });

  it("labels an ignored line that matches its section as not painted yet, and lists others", () => {
    const html = render("krita_size", { status: "ready", snapshot: snapshot() });
    expect(html).toContain("not painted yet:</span> size: fuzzy sensor is not supported");
    expect(html).toContain("Other settings not painted yet");
    expect(html).toContain("colorsmudge detail");
  });

  it("says a section absent from the file is not in the file", () => {
    expect(render("krita_flow", { status: "ready", snapshot: snapshot() })).toContain("Not in this preset file.");
  });

  it("shows checked state read-only, and Always on for non-checkable options", () => {
    const checked = render("krita_size", { status: "ready", snapshot: snapshot() });
    const checkbox = checked.match(/<input[^>]*aria-label="Size checked"[^>]*>/)?.[0] ?? "";
    expect(checkbox).toContain('checked=""');
    expect(checkbox).toContain('disabled=""');
    expect(render("krita_opacity", { status: "ready", snapshot: snapshot() })).toContain("Always on");
  });

  it("shows warnings and the unsupported engine notice", () => {
    const html = render("krita_size", {
      status: "ready",
      snapshot: snapshot({ engineSupported: false, paintopId: "colorsmudge", warnings: ["engine colorsmudge is not supported"] }),
    });
    expect(html).toContain("The engine colorsmudge is not supported yet");
    expect(html).toContain("engine colorsmudge is not supported");
  });

  it("shows the tip kind and parameters for an auto tip", () => {
    const tip = {
      angleRadians: 0.5,
      kind: "auto" as const,
      diameter: 12,
      ratio: 1,
      hfade: 0.5,
      vfade: 0.5,
      maskId: "default",
      antialias: true,
      spikes: 2,
      density: 1,
      randomness: 0,
    };
    const html = render("krita_tip", { status: "ready", snapshot: snapshot({ tip }) });
    expect(html).toContain("Auto (generated)");
    expect(html).toContain("12 px");
    expect(html).toContain("default");
  });

  it("says a missing tip file is missing and shows no image", () => {
    const tip = {
      angleRadians: 0,
      kind: "predefined" as const,
      brushType: "img",
      fileName: "tip.gbr",
      scale: 1,
      imageWidth: null,
      fileMissing: true,
    };
    const html = render("krita_tip", { status: "ready", snapshot: snapshot({ tip }) });
    expect(html).toContain("Tip file is missing from the brushes folder.");
    expect(html).toContain("unknown");
    expect(html).not.toContain("<img");
  });

  it("says when there is no tip or no texture", () => {
    expect(render("krita_tip", { status: "ready", snapshot: snapshot() })).toContain("No brush tip in this preset file.");
    expect(render("krita_texture", { status: "ready", snapshot: snapshot() })).toContain("No texture pattern in this preset file.");
  });

  it("shows blending mode and the airbrush flag from the snapshot", () => {
    const html = render("krita_blending", { status: "ready", snapshot: snapshot({ erase: true, paintingMode: "wash", paintOpAction: null }) });
    expect(html).toContain("Erase");
    expect(html).toContain("Wash");
    expect(html).toContain("not stored");
    expect(render("krita_airbrush", { status: "ready", snapshot: snapshot({ airbrush: true }) })).toContain("read from the file but not painted yet");
  });

  it("shows spacing and scatter values beside their curves", () => {
    expect(render("krita_spacing", { status: "ready", snapshot: snapshot() })).toContain("Fixed spacing");
    const scatter = render("krita_scatter", { status: "ready", snapshot: snapshot() });
    expect(scatter).toContain("Scatter X axis");
    expect(scatter).toContain(">On<");
  });

  it("never shows a Grain section", () => {
    expect(render("krita_texture", { status: "ready", snapshot: snapshot() })).not.toContain("Grain");
  });
});

describe("Brush Studio category groups", () => {
  it("lists Brush first with the Krita names and Stabilization, then Work in progress", () => {
    const html = renderToStaticMarkup(<BrushStudioCategories selectedCategory="krita_tip" onSelectCategory={() => {}} />);
    const order = ["Brush Tip", "Blending Mode", "Opacity", "Flow", "Size", "Softness", "Rotation", "Ratio", "Spacing", "Scatter", "Airbrush", "Texture", "Stabilization", "Work in progress", "Taper", "Stylus settings"];
    const positions = order.map((label) => html.indexOf(`>${label}<`));
    expect(positions.every((position) => position >= 0), `missing in ${JSON.stringify(positions)}`).toBe(true);
    expect([...positions].sort((a, b) => a - b)).toEqual(positions);
    expect(html).toContain('aria-label="Brush"');
    expect(html).toContain('aria-label="Work in progress"');
  });

  it("no longer lists the removed or duplicated sections", () => {
    const html = renderToStaticMarkup(<BrushStudioCategories selectedCategory="krita_tip" onSelectCategory={() => {}} />);
    for (const name of ["Grain", "Shape", "Stroke path", "Rendering", "Dynamics"]) {
      expect(html).not.toContain(`>${name}<`);
    }
  });
});
