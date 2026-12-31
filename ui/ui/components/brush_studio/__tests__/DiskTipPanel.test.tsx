import { describe, expect, it } from "vitest";
import { renderToStaticMarkup } from "react-dom/server";
import { DiskTipPanel } from "@/ui/components/brush_studio/DiskTipPanel";
import type { StudioPrecisionDto, StudioTipDto } from "@/engine/brush/studio_client";

/** The values Rust reads from `c) SK2-10 Squared Eraser.kpp` (the Rust test `sk2_10_tip_values_appear_in_the_snapshot`). */
const SK2_10_TIP: StudioTipDto = {
  kind: "auto",
  angleRadians: 0,
  size: 80,
  diameter: 80,
  ratio: 1,
  hfade: 0.49,
  vfade: 0.49,
  maskId: "default",
  antialias: true,
  spikes: 2,
  density: 1,
  randomness: 0,
  shapeType: "rect",
  painted: {
    masks: ["default", "gauss"],
    shapes: ["circle"],
    verticalFade: false,
    spikes: false,
    density: false,
    randomness: false,
  },
} as StudioTipDto;

const SPACING = { auto: false, fixed: 0.09, autoCoeff: 1 };

/** The `<input>` tag labelled `label`, so attribute order in the markup does not matter. */
const escapeRegExp = (text: string): string => text.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
const inputTag = (html: string, label: string): string =>
  html.match(new RegExp(`<input[^>]*aria-label="${escapeRegExp(label)}"[^>]*>`))?.[0] ?? "";

const PRECISION: StudioPrecisionDto = { level: 5, auto: false };

const render = (tip: StudioTipDto | null, spacing = SPACING, precision: StudioPrecisionDto = PRECISION) =>
  renderToStaticMarkup(
    <DiskTipPanel presetId="c) SK2-10 Squared Eraser.kpp" tip={tip} spacing={spacing} precision={precision} revision={3} />,
  );

describe("Brush Tip page of a disk preset", () => {
  it("shows the auto tip's values from the file", () => {
    const html = render(SK2_10_TIP);
    expect(inputTag(html, "Diameter")).toContain('value="80"');
    expect(inputTag(html, "Ratio")).toContain('value="1"');
    expect(inputTag(html, "Fade horizontal")).toContain('value="0.49"');
    expect(inputTag(html, "Angle")).toContain('value="0"');
    expect(html).toMatch(/aria-selected="true"[^>]*>Auto<\/button>/);
  });

  it("labels what the engine does not paint: the square, spikes, vertical fade, randomness and density", () => {
    const html = render(SK2_10_TIP);
    expect(html).toContain("Square (not painted yet)");
    expect(html).toMatch(/<option value="default"[^>]*>Default<\/option>/);
    expect(html).toContain('aria-label="Fade vertical (not painted yet)"');
    expect(html).toContain('aria-label="Spikes (not painted yet)"');
    expect(html).toContain('aria-label="Randomness (not painted yet)"');
    expect(html).toContain('aria-label="Density (not painted yet)"');
  });

  it("shows the spacing in use as editable and the other value disabled", () => {
    const manual = render(SK2_10_TIP);
    expect(inputTag(manual, "Spacing")).toContain('value="0.09"');
    expect(inputTag(manual, "Spacing")).not.toContain(' disabled=""');
    expect(inputTag(manual, "Auto spacing coefficient")).toContain(' disabled=""');
    const auto = render(SK2_10_TIP, { auto: true, fixed: 0.09, autoCoeff: 0.5 });
    expect(inputTag(auto, "Auto spacing coefficient")).toContain('value="0.5"');
    expect(inputTag(auto, "Auto spacing coefficient")).not.toContain(' disabled=""');
  });

  it("shows a predefined tip's file and size, and says the file cannot be switched here", () => {
    const predefined = {
      kind: "predefined",
      angleRadians: 1.5708,
      size: 44,
      brushType: "gbr_brush",
      fileName: "Flat Soft Grad 01.gbr",
      scale: 0.472121,
      imageWidth: 93,
      fileMissing: false,
      colorAsMask: false,
      brushApplication: 1,
      brightness: 0,
      contrast: 1,
      adjustmentMidpoint: 127,
    } as StudioTipDto;
    const html = render(predefined);
    expect(html).toContain("Flat Soft Grad 01.gbr");
    expect(inputTag(html, "Size")).toContain('value="44"');
    expect(inputTag(html, "Angle")).toContain('value="90"');
    expect(html).not.toContain("not in the Studio yet");
    expect(html).toContain("Loading files…");
    expect(html).toContain("Text (not painted yet)");
  });

  it("labels a predefined tip's image attributes as not painted yet, and shows the file's values", () => {
    const predefined = {
      kind: "predefined",
      angleRadians: 0,
      size: 44,
      brushType: "gbr_brush",
      fileName: "tip.gbr",
      scale: 0.5,
      imageWidth: 88,
      fileMissing: false,
      colorAsMask: true,
      brushApplication: 0,
      brightness: -0.25,
      contrast: 1.5,
      adjustmentMidpoint: 100,
    } as StudioTipDto;
    const html = render(predefined);
    expect(html).toContain('aria-label="Color as mask (not painted yet)"');
    expect(html).toContain('aria-label="Brush application (not painted yet)"');
    expect(html).toContain(">Alpha mask</option>");
    expect(inputTag(html, "Brightness (not painted yet)")).toContain('value="-0.25"');
    expect(inputTag(html, "Contrast (not painted yet)")).toContain('value="1.5"');
    expect(inputTag(html, "Adjustment midpoint (not painted yet)")).toContain('value="100"');
  });

  it("shows the precision level and Auto as not painted yet, and says when the preset stores no level", () => {
    const html = render(SK2_10_TIP, SPACING, { level: 2, auto: true });
    expect(inputTag(html, "Precision level (not painted yet)")).toContain('value="2"');
    expect(inputTag(html, "Auto (not painted yet)")).toContain("checked");
    const none = render(SK2_10_TIP, SPACING, { level: null, auto: null });
    expect(none).toContain("This preset does not store a precision level.");
    expect(none).not.toContain('aria-label="Precision level');
  });

  it("says a brush with no tip has no Brush Tip values", () => {
    expect(render(null)).toContain("This brush has no tip.");
  });
});
