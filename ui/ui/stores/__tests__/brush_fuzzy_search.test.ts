import { describe, expect, it } from "vitest";
import { createBrushSearchIndex, queryWords, scoreWord, toSearchText, type SearchableBrush } from "@/ui/stores/brush_fuzzy_search";
import type { BrushPreset } from "@/types/brush";

const brush = (presetId: string, displayName: string, folderName = "My Brushes"): SearchableBrush => ({
  preset: { presetId, displayName } as unknown as BrushPreset,
  folderName,
});

const names = (result: readonly BrushPreset[]) => result.map((preset) => preset.displayName);

const LIBRARY = [
  brush("a", "Studio Pen"),
  brush("b", "Technical Pencil"),
  brush("c", "Sharp Pencil"),
  brush("d", "Ink_Basic"),
  brush("e", "Soft-Round (v2)", "Ink Bundle"),
];

describe("queryWords / toSearchText", () => {
  it("lower-cases and splits on punctuation and underscores", () => {
    expect(queryWords("Studio_Pen-2!")).toEqual(["studio", "pen", "2"]);
    expect(toSearchText("Ink_Basic").text).toBe("ink basic");
  });

  it("returns no words for empty or punctuation-only input", () => {
    expect(queryWords("")).toEqual([]);
    expect(queryWords("  ... __ ")).toEqual([]);
  });

  it("keeps non-ASCII letters", () => {
    expect(queryWords("Pinsel Größe")).toEqual(["pinsel", "größe"]);
  });
});

describe("scoreWord", () => {
  const target = toSearchText("Studio Pen");

  it("matches letters in order with gaps", () => {
    expect(scoreWord("spn", target)).not.toBeNull();
  });

  it("returns null when letters are missing or out of order", () => {
    expect(scoreWord("xyz", target)).toBeNull();
    expect(scoreWord("ns", target)).toBeNull();
  });

  it("scores word starts above mid-word letters", () => {
    const wordStart = scoreWord("p", toSearchText("Pen"));
    const midWord = scoreWord("e", toSearchText("Pen"));
    expect(wordStart!).toBeGreaterThan(midWord!);
  });

  it("scores consecutive letters above scattered ones", () => {
    const run = scoreWord("pen", toSearchText("pen box"));
    const scattered = scoreWord("pen", toSearchText("pxexnx"));
    expect(run!).toBeGreaterThan(scattered!);
  });

  it("handles an empty target without throwing", () => {
    expect(scoreWord("a", toSearchText(""))).toBeNull();
  });
});

describe("createBrushSearchIndex", () => {
  it("returns every brush in order for an empty or punctuation-only query", () => {
    const index = createBrushSearchIndex(LIBRARY);
    expect(names(index.search(""))).toEqual(names(index.search("  _ ")));
    expect(names(index.search(""))).toEqual(LIBRARY.map((b) => b.preset.displayName));
  });

  it("is case-insensitive and ignores punctuation in the query", () => {
    const index = createBrushSearchIndex(LIBRARY);
    expect(names(index.search("SOFT round"))).toEqual(["Soft-Round (v2)"]);
    expect(names(index.search("ink-basic"))).toEqual(["Ink_Basic"]);
  });

  it("requires every word to match", () => {
    const index = createBrushSearchIndex(LIBRARY);
    expect(names(index.search("studio sharp"))).toEqual([]);
  });

  it("matches the folder name as well as the brush name", () => {
    const index = createBrushSearchIndex(LIBRARY);
    expect(names(index.search("bundle"))).toEqual(["Soft-Round (v2)"]);
  });

  it("ranks the best match first", () => {
    const index = createBrushSearchIndex(LIBRARY);
    const result = names(index.search("pencil"));
    expect(result).toEqual(["Technical Pencil", "Sharp Pencil"]);
  });

  it("returns nothing when no brush matches", () => {
    const index = createBrushSearchIndex(LIBRARY);
    expect(index.search("zzz")).toEqual([]);
  });

  it("does not throw on odd characters", () => {
    const index = createBrushSearchIndex([brush("x", "🖌 Brush ✱ (Ω)")]);
    expect(names(index.search("brush ω"))).toEqual(["🖌 Brush ✱ (Ω)"]);
    expect(names(index.search("brush x"))).toEqual([]);
    // Symbols alone are not words, so the query counts as empty and nothing is filtered.
    expect(names(index.search("✱"))).toEqual(["🖌 Brush ✱ (Ω)"]);
  });

  it("searches 2000 brushes quickly", () => {
    const many = Array.from({ length: 2000 }, (_, i) => brush(`p${i}`, `Brush Number ${i} Textured`, i % 2 ? "Basic" : "Mine"));
    const index = createBrushSearchIndex(many);
    const start = performance.now();
    const result = index.search("tex num 199");
    const elapsed = performance.now() - start;
    expect(result.length).toBeGreaterThan(0);
    expect(elapsed).toBeLessThan(200);
  });
});
