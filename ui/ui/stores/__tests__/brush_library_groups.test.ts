import { describe, expect, it } from "vitest";
import {
  bundleTagGroupId,
  groupLibraryPresets,
  isGroupOpen,
  matchesQuery,
  normaliseQuery,
  railRows,
  validateFolderName,
} from "@/ui/stores/brush_library_groups";
import type { BrushLibraryWire } from "@/ui/stores/brush_library";
import type { BrushPreset } from "@/types/brush";

const preset = (presetId: string, displayName = presetId): BrushPreset =>
  ({ presetId, displayName, tags: [], engineSupported: true }) as unknown as BrushPreset;

const EMPTY_LIBRARY: BrushLibraryWire = {
  folders: [],
  membership: {},
  favourites: [],
  collapsed: [],
  shipped: ["studio_pen.kpp", "technical_pencil.kpp"],
  stabilizers: {},
};

const PRESETS = [
  preset("studio_pen.kpp", "Studio Pen"),
  preset("technical_pencil.kpp", "Technical Pencil"),
  preset("my_ink.kpp", "My Ink"),
  preset("Ink.kpp", "Ink Basic"),
  preset("Pen.kpp", "Pen Bundle"),
];

const names = (groups: ReturnType<typeof groupLibraryPresets>) =>
  groups.map((group) => [group.name, group.presets.map((p) => p.presetId)]);

describe("brush library grouping", () => {
  it("shows Basic and My Brushes, and hides Favourites when nothing is starred", () => {
    const groups = groupLibraryPresets(PRESETS, EMPTY_LIBRARY, "");
    expect(names(groups)).toEqual([
      ["Basic", ["studio_pen.kpp", "technical_pencil.kpp"]],
      ["My Brushes", ["my_ink.kpp", "Ink.kpp", "Pen.kpp"]],
    ]);
    expect(groups.map((g) => g.kind)).toEqual(["basic", "mine"]);
  });

  it("lists built-in folders even when they are empty, so a fresh library still has them", () => {
    const groups = groupLibraryPresets([], EMPTY_LIBRARY, "");
    expect(names(groups)).toEqual([
      ["Basic", []],
      ["My Brushes", []],
    ]);
  });

  it("puts starred brushes in Favourites first, and also in the folder they belong to", () => {
    const library = { ...EMPTY_LIBRARY, favourites: ["my_ink.kpp"] };
    const groups = groupLibraryPresets(PRESETS, library, "");
    expect(groups[0].id).toBe("favourites");
    expect(groups[0].presets.map((p) => p.presetId)).toEqual(["my_ink.kpp"]);
    expect(groups.find((g) => g.id === "mine")?.presets.map((p) => p.presetId)).toContain("my_ink.kpp");
  });

  it("places imported files in their stored folders, in creation order, with bundle and imported kinds", () => {
    const library: BrushLibraryWire = {
      ...EMPTY_LIBRARY,
      folders: [
        { id: "bundle-1", name: "Ink Pack", kind: "bundle" },
        { id: "imported", name: "Imported", kind: "imported" },
      ],
      membership: { "Ink.kpp": "bundle-1", "Pen.kpp": "imported" },
    };
    const groups = groupLibraryPresets(PRESETS, library, "");
    expect(groups.map((g) => [g.id, g.kind])).toEqual([
      ["basic", "basic"],
      ["mine", "mine"],
      ["bundle-1", "bundle"],
      ["imported", "imported"],
    ]);
    expect(groups.find((g) => g.id === "bundle-1")?.presets.map((p) => p.presetId)).toEqual(["Ink.kpp"]);
    expect(groups.find((g) => g.id === "imported")?.presets.map((p) => p.presetId)).toEqual(["Pen.kpp"]);
  });

  it("keeps an empty bundle folder visible, since it still exists", () => {
    const library: BrushLibraryWire = { ...EMPTY_LIBRARY, folders: [{ id: "bundle-1", name: "Gone", kind: "bundle" }] };
    const groups = groupLibraryPresets(PRESETS, library, "");
    expect(groups.at(-1)).toMatchObject({ id: "bundle-1", name: "Gone", kind: "bundle", presets: [] });
  });

  it("falls back to Basic or My Brushes when a membership points at a folder that is gone", () => {
    const library: BrushLibraryWire = { ...EMPTY_LIBRARY, membership: { "studio_pen.kpp": "bundle-9", "Ink.kpp": "bundle-9" } };
    const groups = groupLibraryPresets(PRESETS, library, "");
    expect(groups.find((g) => g.id === "basic")?.presets.map((p) => p.presetId)).toEqual(["studio_pen.kpp", "technical_pencil.kpp"]);
    expect(groups.find((g) => g.id === "mine")?.presets.map((p) => p.presetId)).toContain("Ink.kpp");
  });

  it("filters by name, ignoring case and surrounding spaces, and drops folders with no match", () => {
    const groups = groupLibraryPresets(PRESETS, EMPTY_LIBRARY, "  PENCIL ");
    expect(names(groups)).toEqual([["Basic", ["technical_pencil.kpp"]]]);
  });

  it("matches on the display name, not the file name", () => {
    expect(groupLibraryPresets([preset("x.kpp", "Ink")], EMPTY_LIBRARY, "x.kpp")).toEqual([]);
    expect(groupLibraryPresets([preset("x.kpp", "Ink")], EMPTY_LIBRARY, "ink")[0].presets).toHaveLength(1);
  });

  it("reports no groups when nothing matches the search", () => {
    expect(groupLibraryPresets(PRESETS, EMPTY_LIBRARY, "zzz")).toEqual([]);
  });

  it("treats a whitespace-only search as no search", () => {
    expect(groupLibraryPresets(PRESETS, EMPTY_LIBRARY, "   ")).toEqual(groupLibraryPresets(PRESETS, EMPTY_LIBRARY, ""));
  });
});

describe("brush library helpers", () => {
  it("normalises queries and matches names", () => {
    expect(normaliseQuery("  Ink ")).toBe("ink");
    expect(matchesQuery(preset("a", "Ink Pen"), "")).toBe(true);
    expect(matchesQuery(preset("a", "Ink Pen"), "pen")).toBe(true);
    expect(matchesQuery(preset("a", "Ink Pen"), "brush")).toBe(false);
  });

  it("keeps collapsed folders shut, but a search opens every folder", () => {
    expect(isGroupOpen("basic", ["basic"], false)).toBe(false);
    expect(isGroupOpen("basic", ["basic"], true)).toBe(true);
    expect(isGroupOpen("mine", ["basic"], false)).toBe(true);
    expect(isGroupOpen("mine", [], true)).toBe(true);
  });
});

describe("user folders in the rail", () => {
  const TREE = {
    ...EMPTY_LIBRARY,
    folders: [
      { id: "user-1", name: "Inks", kind: "user" as const },
      { id: "user-2", name: "Round", kind: "user" as const, parent: "user-1" },
      { id: "user-3", name: "Textures", kind: "user" as const },
    ],
    membership: { "my_ink.kpp": "user-1", "Pen.kpp": "user-2" },
  };

  it("lists a subfolder after its parent, with its own brushes", () => {
    const groups = groupLibraryPresets(PRESETS, TREE, "");
    const rows = railRows(groups, []).map((row) => [row.group.name, row.depth]);
    expect(rows).toEqual([
      ["Basic", 0],
      ["My Brushes", 0],
      ["Inks", 0],
      ["Round", 1],
      ["Textures", 0],
    ]);
    const round = groups.find((group) => group.id === "user-2");
    expect(round?.parentId).toBe("user-1");
    expect(round?.presets.map((p) => p.presetId)).toEqual(["Pen.kpp"]);
  });

  it("hides the subfolders of a collapsed folder", () => {
    const groups = groupLibraryPresets(PRESETS, TREE, "");
    expect(railRows(groups, ["user-1"]).map((row) => row.group.id)).not.toContain("user-2");
  });

  it("validates names the way Rust does", () => {
    expect(validateFolderName("  Inks  ")).toEqual({ ok: true, name: "Inks" });
    expect(validateFolderName("   ").ok).toBe(false);
    expect(validateFolderName("a/b").ok).toBe(false);
    expect(validateFolderName("a\\b").ok).toBe(false);
    expect(validateFolderName("tab\tname").ok).toBe(false);
    expect(validateFolderName("x".repeat(40)).ok).toBe(true);
    expect(validateFolderName("x".repeat(41)).ok).toBe(false);
  });
});

describe("bundle tag subfolders", () => {
  const BUNDLE = {
    id: "bundle-1",
    name: "Sketch Pack",
    kind: "bundle" as const,
    tags: ["SK2", "Ink"],
    brushTags: { "Ink.kpp": ["SK2", "Ink"], "Pen.kpp": ["SK2"] },
  };
  const BUNDLE_LIBRARY: BrushLibraryWire = {
    ...EMPTY_LIBRARY,
    folders: [BUNDLE],
    membership: { "Ink.kpp": "bundle-1", "Pen.kpp": "bundle-1", "Plain.kpp": "bundle-1" },
  };
  const BUNDLE_PRESETS = [preset("Ink.kpp", "Ink"), preset("Pen.kpp", "Pen"), preset("Plain.kpp", "Plain")];

  it("lists each tag under the bundle, with the brushes that carry it", () => {
    const groups = groupLibraryPresets(BUNDLE_PRESETS, BUNDLE_LIBRARY, "");
    const bundleGroups = groups.filter((group) => group.id === "bundle-1" || group.parentId === "bundle-1");
    expect(bundleGroups.map((group) => [group.name, group.kind, group.parentId])).toEqual([
      ["Sketch Pack", "bundle", null],
      ["SK2", "bundleTag", "bundle-1"],
      ["Ink", "bundleTag", "bundle-1"],
    ]);
    expect(bundleGroups[1].presets.map((p) => p.presetId)).toEqual(["Ink.kpp", "Pen.kpp"]);
    expect(bundleGroups[2].presets.map((p) => p.presetId)).toEqual(["Ink.kpp"]);
  });

  it("keeps untagged brushes at bundle level only, and the bundle shows every brush", () => {
    const groups = groupLibraryPresets(BUNDLE_PRESETS, BUNDLE_LIBRARY, "");
    expect(groups.find((group) => group.id === "bundle-1")?.presets.map((p) => p.presetId)).toEqual(["Ink.kpp", "Pen.kpp", "Plain.kpp"]);
    const tagged = groups.filter((group) => group.kind === "bundleTag").flatMap((group) => group.presets.map((p) => p.presetId));
    expect(tagged).not.toContain("Plain.kpp");
  });

  it("uses a tag id that cannot collide with a stored folder id", () => {
    expect(bundleTagGroupId("bundle-1", "SK2")).toBe("bundle-1#tag:SK2");
    const groups = groupLibraryPresets(BUNDLE_PRESETS, BUNDLE_LIBRARY, "");
    expect(new Set(groups.map((group) => group.id)).size).toBe(groups.length);
  });

  it("shows a tag with no brushes in it, and an empty bundle still lists its tags", () => {
    const library = { ...BUNDLE_LIBRARY, folders: [{ ...BUNDLE, tags: ["Empty"], brushTags: {} }], membership: {} };
    const groups = groupLibraryPresets([], library, "");
    expect(groups.filter((group) => group.parentId === "bundle-1").map((group) => [group.name, group.presets.length])).toEqual([["Empty", 0]]);
  });

  it("hides tags with no matching brush while searching", () => {
    const groups = groupLibraryPresets(BUNDLE_PRESETS, BUNDLE_LIBRARY, "plain");
    expect(groups.map((group) => group.id)).toEqual(["bundle-1"]);
    const sk2 = groupLibraryPresets(BUNDLE_PRESETS, BUNDLE_LIBRARY, "pen").find((group) => group.id === bundleTagGroupId("bundle-1", "SK2"));
    expect(sk2?.presets.map((p) => p.presetId)).toEqual(["Pen.kpp"]);
  });

  it("puts tag rows under their bundle in the rail, and hides them when the bundle is collapsed", () => {
    const groups = groupLibraryPresets(BUNDLE_PRESETS, BUNDLE_LIBRARY, "");
    const open = railRows(groups, []).map((row) => [row.group.name, row.depth]);
    expect(open.slice(-3)).toEqual([
      ["Sketch Pack", 0],
      ["SK2", 1],
      ["Ink", 1],
    ]);
    const closed = railRows(groups, ["bundle-1"]).map((row) => row.group.id);
    expect(closed.some((id) => id.includes("#tag:"))).toBe(false);
  });

  it("reads tags from an old library record with none as no tag rows", () => {
    const library = { ...BUNDLE_LIBRARY, folders: [{ id: "bundle-1", name: "Old", kind: "bundle" as const }] };
    const groups = groupLibraryPresets(BUNDLE_PRESETS, library, "");
    expect(groups.some((group) => group.kind === "bundleTag")).toBe(false);
  });
});

