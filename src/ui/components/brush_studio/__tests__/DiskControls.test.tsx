import { describe, expect, it } from "vitest";
import { renderToStaticMarkup } from "react-dom/server";
import { AssetGrid } from "@/ui/components/brush_studio/DiskAssetPicker";
import { DiskRenderingPanel, strengthOf } from "@/ui/components/brush_studio/DiskRenderingPanel";
import { SliderField, roundTo, sliderPosition, sliderValue } from "@/ui/components/brush_studio/disk_field_controls";
import { BrushStudioCategories } from "@/ui/components/brush_studio/BrushStudioCategories";
import { changeSlot, createQuickSettingQueue } from "@/engine/brush/disk_quick_settings";
import { tipAutoChange, tipFileChange } from "@/engine/brush/disk_tip";
import { texturePatternChange } from "@/engine/brush/disk_texture";
import type { StudioOptionDto } from "@/engine/brush/studio_client";

/** The `<input>` tag labelled `label`, so attribute order in the markup does not matter. */
const inputTag = (html: string, label: string): string =>
  html.match(new RegExp(`<input[^>]*aria-label="${label.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")}"[^>]*>`))?.[0] ?? "";

describe("shared drag slider", () => {
  it("maps linear sliders to their ends and back", () => {
    expect(sliderPosition(0, [0, 1], false)).toBe(0);
    expect(sliderPosition(1, [0, 1], false)).toBe(1000);
    expect(sliderValue(500, [0, 1], false)).toBeCloseTo(0.5, 6);
  });

  it("gives small sizes room on the log scale: 1 px sits well inside the slider", () => {
    const range: [number, number] = [0.01, 1000];
    expect(sliderPosition(1, range, true)).toBeCloseTo(400, 0);
    expect(sliderPosition(0.01, range, true)).toBe(0);
    expect(sliderPosition(1000, range, true)).toBe(1000);
    for (const value of [0.01, 0.5, 12, 250]) {
      // 1000 steps over five decades is about 1.2% a step, so the round trip is checked as a relative error.
      const back = sliderValue(sliderPosition(value, range, true), range, true);
      expect(Math.abs(back - value) / value).toBeLessThan(0.013);
    }
  });

  it("clamps out-of-range positions and values", () => {
    expect(sliderPosition(-5, [0, 1], false)).toBe(0);
    expect(sliderPosition(9, [0, 1], false)).toBe(1000);
    expect(sliderValue(-10, [0.01, 1000], true)).toBeCloseTo(0.01, 9);
    expect(sliderValue(5000, [0.01, 1000], true)).toBeCloseTo(1000, 6);
  });

  it("rounds to the places it is given", () => {
    expect(roundTo(0.123456, 2)).toBe(0.12);
    expect(roundTo(12.5, 0)).toBe(13);
  });

  it("renders the drag slider and the number box with the value from the file", () => {
    const html = renderToStaticMarkup(<SliderField label="Ratio" value={0.5} min={0.01} max={1} step={0.01} onCommit={() => {}} />);
    expect(inputTag(html, "Ratio slider")).toContain('type="range"');
    expect(inputTag(html, "Ratio")).toContain('value="0.5"');
  });

  it("shows a fraction as a percent when asked, and keeps the fraction in the slider", () => {
    const html = renderToStaticMarkup(<SliderField label="Opacity" value={0.25} min={0} max={1} step={0.01} percent onCommit={() => {}} />);
    expect(inputTag(html, "Opacity")).toContain('value="25"');
    expect(html).toContain(">%</span>");
  });
});

describe("asset grid", () => {
  const ASSETS = [
    { name: "round.gbr", painted: true, thumbnail: null },
    { name: "stamp.gih", painted: false, thumbnail: null },
  ];

  it("lists each file by name, marks the one in use, and says a gih is not painted yet", () => {
    const html = renderToStaticMarkup(<AssetGrid label="Tip images" assets={ASSETS} selected="round.gbr" onPick={() => {}} />);
    expect(html).toContain('aria-label="Tip images"');
    expect(html).toContain(">round.gbr</span>");
    expect(html).toMatch(/aria-pressed="true"[^>]*title="round\.gbr"/);
    expect(html).toContain("not painted yet");
    expect(html).toMatch(/title="stamp\.gih \(not painted yet\)"/);
    expect(html).toContain("No preview");
  });

  it("says an empty folder is empty instead of showing nothing", () => {
    const html = renderToStaticMarkup(<AssetGrid label="Patterns" assets={[]} selected="" onPick={() => {}} />);
    expect(html).toContain("No files in this folder yet.");
  });
});

describe("Opacity & Flow page", () => {
  const option = (kind: string, strength: number, present = true): StudioOptionDto =>
    ({ kind, present, checkable: false, checked: true, useCurve: false, strength, curveMode: 0, sensors: [], painted: true }) as StudioOptionDto;

  it("reads the strengths of the Opacity and Flow options", () => {
    const options = [option("Opacity", 0.4), option("Flow", 0.9), option("Size", 1)];
    expect(strengthOf(options, "Opacity")).toBe(0.4);
    expect(strengthOf(options, "Flow")).toBe(0.9);
    expect(strengthOf([option("Flow", 0.9, false)], "Flow")).toBeNull();
  });

  it("shows both as percents, and says a missing option is missing", () => {
    const html = renderToStaticMarkup(<DiskRenderingPanel presetId="p.kpp" options={[option("Opacity", 0.4), option("Flow", 0.9)]} />);
    expect(inputTag(html, "Opacity")).toContain('value="40"');
    expect(inputTag(html, "Flow")).toContain('value="90"');
    const none = renderToStaticMarkup(<DiskRenderingPanel presetId="p.kpp" options={[]} />);
    expect(none).toContain("This preset does not store an opacity.");
    expect(none).toContain("This preset does not store a flow.");
  });
});

describe("tip and pattern changes", () => {
  it("builds the wire shapes Rust reads", () => {
    expect(tipAutoChange()).toEqual({ field: "tipAuto" });
    expect(tipFileChange("round.gbr")).toEqual({ field: "tipFile", fileName: "round.gbr" });
    expect(texturePatternChange("Sand_fine.png")).toEqual({ field: "texturePattern", fileName: "Sand_fine.png" });
  });

  it("keeps only the last tip-type choice in the queue, so a later pick is not overtaken by an older Auto", async () => {
    const sent: string[] = [];
    const queue = createQuickSettingQueue(async (_presetId, change) => {
      sent.push(change.field === "tipFile" ? `file:${change.fileName}` : change.field);
    });
    queue.enqueue("p.kpp", tipFileChange("a.gbr"));
    queue.enqueue("p.kpp", tipAutoChange());
    queue.enqueue("p.kpp", tipFileChange("b.gbr"));
    await queue.settled();
    expect(changeSlot(tipAutoChange())).toBe(changeSlot(tipFileChange("x.gbr")));
    expect(sent[sent.length - 1]).toBe("file:b.gbr");
  });
});

describe("Spacing & Scatter entry", () => {
  it("is left out of the list when hidden, and the other entries stay", () => {
    const html = renderToStaticMarkup(
      <BrushStudioCategories selectedCategory="shape" onSelectCategory={() => {}} hiddenIds={["stroke_path"]} />
    );
    expect(html).not.toContain("Spacing &amp; Scatter");
    expect(html).toContain("Opacity &amp; Flow");
  });
});
