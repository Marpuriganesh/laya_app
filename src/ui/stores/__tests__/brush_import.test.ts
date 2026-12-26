import { describe, expect, it } from "vitest";
import { firstImportedPresetId, isBrushFileName, type ImportReportWire } from "@/ui/stores/brush_import";

const emptyReport: ImportReportWire = { added: [], skipped: [], warnings: [] };

describe("brush import helpers", () => {
  it("selects the first added preset, skipping brush and pattern files", () => {
    const report: ImportReportWire = {
      ...emptyReport,
      added: [
        { kind: "brush", fileName: "chalk.gbr" },
        { kind: "preset", fileName: "Ink.kpp" },
        { kind: "preset", fileName: "Pen.kpp" },
      ],
    };
    expect(firstImportedPresetId([report])).toBe("Ink.kpp");
  });

  it("falls back to an identical preset that was already in the library", () => {
    const report: ImportReportWire = { ...emptyReport, skipped: [{ kind: "preset", fileName: "Ink.kpp" }] };
    expect(firstImportedPresetId([emptyReport, report])).toBe("Ink.kpp");
  });

  it("returns null when no preset was imported", () => {
    const report: ImportReportWire = { ...emptyReport, added: [{ kind: "pattern", fileName: "paper.pat" }] };
    expect(firstImportedPresetId([report])).toBeNull();
    expect(firstImportedPresetId([])).toBeNull();
  });

  it("accepts only brush file names, in any letter case", () => {
    expect(isBrushFileName("Set.BUNDLE")).toBe(true);
    expect(isBrushFileName("Ink.kpp")).toBe(true);
    expect(isBrushFileName("Old.abr")).toBe(true);
    expect(isBrushFileName("photo.png")).toBe(false);
    expect(isBrushFileName("kpp")).toBe(false);
  });
});
