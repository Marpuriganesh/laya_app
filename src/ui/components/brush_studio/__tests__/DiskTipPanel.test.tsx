import { describe, expect, it } from "vitest";
import { renderToStaticMarkup } from "react-dom/server";
import { DiskTipPanel } from "@/ui/components/brush_studio/DiskTipPanel";
import type { StudioTipDto } from "@/engine/brush/studio_client";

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
const inputTag = (html: string, label: string): string => html.match(new RegExp(`<input[^>]*aria-label="${label}"[^>]*>`))?.[0] ?? "";

const render = (tip: StudioTipDto | null, spacing = SPACING) =>
  renderToStaticMarkup(<DiskTipPanel presetId="c) SK2-10 Squared Eraser.kpp" tip={tip} spacing={spacing} revision={3} />);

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
    } as StudioTipDto;
    const html = render(predefined);
    expect(html).toContain("Flat Soft Grad 01.gbr");
    expect(inputTag(html, "Size")).toContain('value="44"');
    expect(inputTag(html, "Angle")).toContain('value="90"');
    expect(html).toContain("Changing the image file or tip type is not in the Studio yet.");
    expect(html).toContain("Text (not painted yet)");
  });

  it("says a brush with no tip has no Brush Tip values", () => {
    expect(render(null)).toContain("This brush has no tip.");
  });
});
