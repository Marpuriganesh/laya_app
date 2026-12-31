import { describe, expect, it } from "vitest";
import { renderToStaticMarkup } from "react-dom/server";
import { DiskTexturePanel } from "@/ui/components/brush_studio/DiskTexturePanel";
import type { StudioTextureDto } from "@/engine/brush/studio_client";

/** The values Rust reads from `c) SK2-10 Squared Eraser.kpp` (the Rust test `sk2_10_snapshot_has_the_file_texture...`). */
const SK2_10_TEXTURE: StudioTextureDto = {
  enabled: true,
  patternFile: "Graphite_RealGrain_01.png",
  patternMissing: false,
  mode: 1,
  paintedModes: [0, 1, 4, 5],
  scale: 1,
  brightness: -0.25,
  contrast: 1.04,
  neutralPoint: 0.7,
  invert: true,
  autoInvertOnErase: false,
  useSoftTexturing: false,
  cutoffLeft: 0,
  cutoffRight: 255,
  cutoffPolicy: 0,
  offsetX: 95,
  offsetY: 30,
  randomOffsetX: true,
  randomOffsetY: true,
};

/** The `<input>` tag labelled `label`, so attribute order in the markup does not matter. */
const inputTag = (html: string, label: string): string => html.match(new RegExp(`<input[^>]*aria-label="${label}"[^>]*>`))?.[0] ?? "";

const render = (texture: StudioTextureDto | null) =>
  renderToStaticMarkup(<DiskTexturePanel presetId="c) SK2-10 Squared Eraser.kpp" texture={texture} />);

describe("Texture page of a disk preset", () => {
  it("shows the file's values in the boxes", () => {
    const html = render(SK2_10_TEXTURE);
    expect(inputTag(html, "Brightness")).toContain('value="-0.25"');
    expect(inputTag(html, "Contrast")).toContain('value="1.04"');
    expect(inputTag(html, "Neutral point")).toContain('value="0.7"');
    expect(inputTag(html, "Offset X")).toContain('value="95"');
    expect(inputTag(html, "Offset Y")).toContain('value="30"');
    expect(inputTag(html, "Scale")).toContain('value="1"');
  });

  it("shows the file's flags and the texturing mode the file stores", () => {
    const html = render(SK2_10_TEXTURE);
    expect(inputTag(html, "Pattern enabled")).toContain('checked=""');
    expect(inputTag(html, "Invert")).toContain('checked=""');
    expect(inputTag(html, "Random offset X")).toContain('checked=""');
    expect(inputTag(html, "Random offset Y")).toContain('checked=""');
    expect(inputTag(html, "Soft texturing")).not.toContain('checked=""');
    expect(html).toContain('<option value="1" selected="">Subtract</option>');
    expect(html).toContain("Graphite_RealGrain_01.png");
  });

  it("names every Krita texturing mode and marks the unpainted ones", () => {
    const html = render(SK2_10_TEXTURE);
    expect(html).toContain(">Lightness Map (not painted yet)</option>");
    expect(html).toContain(">Color Dodge (not painted yet)</option>");
    expect(html).toContain(">Multiply</option>");
    expect(html).toContain(">Linear Height (Photoshop) (not painted yet)</option>");
    expect(html).not.toContain("Multiply (not painted yet)");
  });

  it("shows the cutoff policy names", () => {
    const html = render(SK2_10_TEXTURE);
    expect(html).toContain("Cut Off Disabled");
    expect(html).toContain("Cut Off Pattern");
  });

  it("keeps the values and warns when the pattern file is missing from the patterns folder", () => {
    const html = render({ ...SK2_10_TEXTURE, patternMissing: true });
    expect(html).toContain('role="alert"');
    expect(html).toContain("Pattern file Graphite_RealGrain_01.png is not in the app&#x27;s patterns folder");
    expect(inputTag(html, "Offset X")).toContain('value="95"');
  });

  it("says so when the preset has no texture", () => {
    expect(render(null)).toContain("This brush has no texture");
  });

  it("offers the patterns folder as a picker, read from Rust when the page opens", () => {
    const html = render(SK2_10_TEXTURE);
    expect(html).not.toContain("not in the Studio yet");
    expect(html).toContain("Loading files…");
  });
});
