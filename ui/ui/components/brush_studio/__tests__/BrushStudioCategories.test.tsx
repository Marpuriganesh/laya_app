import { describe, expect, it } from "vitest";
import { renderToStaticMarkup } from "react-dom/server";
import {
  BRUSH_STUDIO_CATEGORIES,
  BRUSH_STUDIO_CATEGORY_GROUPS,
  BrushStudioCategories,
} from "@/ui/components/brush_studio/BrushStudioCategories";

const render = () =>
  renderToStaticMarkup(
    <BrushStudioCategories selectedCategory="shape" onSelectCategory={() => {}} />
  );

describe("Brush Studio category sidebar", () => {
  it("has two headed groups in order: Brush, then Procreate (work in progress)", () => {
    const html = render();
    const brush = html.indexOf('aria-label="Brush"');
    const procreate = html.indexOf('aria-label="Procreate (work in progress)"');
    expect(brush).toBeGreaterThan(-1);
    expect(procreate).toBeGreaterThan(brush);
    expect(BRUSH_STUDIO_CATEGORY_GROUPS.map((group) => group.heading)).toEqual(["Brush", "Procreate (work in progress)"]);
  });

  it("lists the Brush group's labels, renamed from the old ones", () => {
    const brush = BRUSH_STUDIO_CATEGORY_GROUPS[0].ids.map((id) => BRUSH_STUDIO_CATEGORIES.find((c) => c.id === id)?.label);
    expect(brush).toEqual(["Brush Tip", "Texture", "Spacing & Scatter", "Opacity & Flow", "Dynamics", "Stabilization", "About this brush"]);
  });

  it("lists the Procreate group's labels, with the stylus pressure page still there", () => {
    const procreate = BRUSH_STUDIO_CATEGORY_GROUPS[1].ids.map((id) => BRUSH_STUDIO_CATEGORIES.find((c) => c.id === id)?.label);
    expect(procreate).toEqual(["Taper", "Wet Mix", "Color dynamics", "Stylus settings", "Properties"]);
  });

  it("puts every category in exactly one group", () => {
    const grouped = BRUSH_STUDIO_CATEGORY_GROUPS.flatMap((group) => group.ids);
    expect(grouped.length).toBe(BRUSH_STUDIO_CATEGORIES.length);
    expect(new Set(grouped).size).toBe(grouped.length);
  });

  it("never shows the word Grain", () => {
    expect(render()).not.toMatch(/grain/i);
    expect(BRUSH_STUDIO_CATEGORIES.some((category) => /grain/i.test(`${category.label} ${category.description}`))).toBe(false);
  });
});
