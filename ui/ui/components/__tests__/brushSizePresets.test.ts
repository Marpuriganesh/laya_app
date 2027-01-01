import { describe, it, expect, beforeEach, afterEach, vi } from "vitest";
import {
  normalizeSizePresets,
  parseStoredSizePresets,
  addSizePreset,
  removeSizePreset,
  loadSizePresets,
  saveSizePresets,
  DEFAULT_SIZE_PRESETS,
  MAX_SIZE_PRESETS,
  STORAGE_KEY_SIZE_PRESETS,
} from "../brushSizePresets";

describe("normalizeSizePresets", () => {
  it("sorts, dedupes, and rounds", () => {
    expect(normalizeSizePresets([24, 4, 24, 12.4])).toEqual([4, 12, 24]);
  });

  it("clamps to the brush size range", () => {
    expect(normalizeSizePresets([0, -5, 500, 1000])).toEqual([1, 300]);
  });

  it("drops NaN, infinity, and non-numbers", () => {
    expect(normalizeSizePresets([NaN, Infinity, "12", null, undefined, 8])).toEqual([8]);
  });

  it("caps the list at MAX_SIZE_PRESETS, keeping the smallest sizes", () => {
    const sizes = [1, 2, 3, 4, 5, 6, 7, 8, 9, 10];
    expect(normalizeSizePresets(sizes)).toEqual(sizes.slice(0, MAX_SIZE_PRESETS));
  });

  it("returns an empty list for empty input", () => {
    expect(normalizeSizePresets([])).toEqual([]);
  });
});

describe("parseStoredSizePresets", () => {
  it("returns defaults when nothing is stored", () => {
    expect(parseStoredSizePresets(null)).toEqual([4, 12, 24, 48]);
  });

  it("returns defaults for broken JSON", () => {
    expect(parseStoredSizePresets("{not json")).toEqual([...DEFAULT_SIZE_PRESETS]);
  });

  it("returns defaults for non-array JSON", () => {
    expect(parseStoredSizePresets('{"a":1}')).toEqual([...DEFAULT_SIZE_PRESETS]);
    expect(parseStoredSizePresets("42")).toEqual([...DEFAULT_SIZE_PRESETS]);
    expect(parseStoredSizePresets("null")).toEqual([...DEFAULT_SIZE_PRESETS]);
  });

  it("returns defaults when an array has no valid numbers", () => {
    expect(parseStoredSizePresets('["a", null, {}]')).toEqual([...DEFAULT_SIZE_PRESETS]);
  });

  it("keeps an empty array, since the user may have removed every preset", () => {
    expect(parseStoredSizePresets("[]")).toEqual([]);
  });

  it("cleans valid but messy stored data", () => {
    expect(parseStoredSizePresets('[48, "x", 12, 12, 9999]')).toEqual([12, 48, 300]);
  });
});

describe("addSizePreset", () => {
  it("adds the size in sorted position", () => {
    expect(addSizePreset([4, 48], 24)).toEqual([4, 24, 48]);
  });

  it("does nothing when the size is already saved", () => {
    expect(addSizePreset([4, 12], 12)).toEqual([4, 12]);
  });

  it("does nothing when the list is full", () => {
    const full = [1, 2, 3, 4, 5, 6, 7, 8];
    expect(addSizePreset(full, 100)).toEqual(full);
  });

  it("rejects invalid sizes without changing the list", () => {
    expect(addSizePreset([4], NaN)).toEqual([4]);
    expect(addSizePreset([4], Infinity)).toEqual([4]);
  });

  it("clamps a size above the range", () => {
    expect(addSizePreset([4], 900)).toEqual([4, 300]);
  });

  it("clamps a size below the range", () => {
    expect(addSizePreset([4], -3)).toEqual([1, 4]);
  });
});

describe("removeSizePreset", () => {
  it("removes the matching size", () => {
    expect(removeSizePreset([4, 12, 24], 12)).toEqual([4, 24]);
  });

  it("leaves the list unchanged when the size is absent", () => {
    expect(removeSizePreset([4, 24], 99)).toEqual([4, 24]);
  });

  it("can empty the list", () => {
    expect(removeSizePreset([4], 4)).toEqual([]);
  });
});

describe("localStorage load and save", () => {
  const store = new Map<string, string>();

  beforeEach(() => {
    store.clear();
    vi.stubGlobal("localStorage", {
      getItem: (key: string) => store.get(key) ?? null,
      setItem: (key: string, value: string) => void store.set(key, value),
    });
  });

  afterEach(() => {
    vi.unstubAllGlobals();
  });

  it("round-trips saved presets", () => {
    saveSizePresets([2, 30]);
    expect(store.get(STORAGE_KEY_SIZE_PRESETS)).toBe("[2,30]");
    expect(loadSizePresets()).toEqual([2, 30]);
  });

  it("loads defaults when storage holds corrupt data", () => {
    store.set(STORAGE_KEY_SIZE_PRESETS, "garbage");
    expect(loadSizePresets()).toEqual([4, 12, 24, 48]);
  });

  it("loads defaults when storage throws", () => {
    vi.stubGlobal("localStorage", {
      getItem: () => {
        throw new Error("denied");
      },
    });
    expect(loadSizePresets()).toEqual([4, 12, 24, 48]);
  });

  it("does not throw when saving fails", () => {
    vi.stubGlobal("localStorage", {
      setItem: () => {
        throw new Error("quota");
      },
    });
    expect(() => saveSizePresets([4])).not.toThrow();
  });
});
