/**
 * Test fixture: the shipped `.kpp` brushes, read from `resources/presets` and parsed synchronously.
 * Tests use these instead of hand-written copies, so the shipped files stay the only definition.
 *
 * Reads the fields the Rust loader maps (rust/app/src/preset_dto.rs): tip from `brush_definition`
 * (hardness = vfade, aspect ratio = ratio), size, spacing, opacity, flow, the pressure curves, the airbrush
 * flag, the `laya_smoothing` stabilizer, tags and name. The TS `kpp_parser` does not read `brush_definition`,
 * so it is not used here.
 */

import { readFileSync } from "node:fs";
import path from "node:path";
import { inflateSync } from "node:zlib";
import type { BrushPreset, PixelBrushParameters, StrokeSmoothingConfig } from "@/types/brush";
import { scanPngChunks } from "@/engine/brush/kpp_parser";

export type ShippedPresetFileName = "studio_pen.kpp" | "technical_pencil.kpp" | "calligraphy_pen.kpp" | "soft_airbrush.kpp";

const PRESETS_DIR = path.resolve(import.meta.dirname, "../../../../resources/presets");

/** Same order as the built-in list used to have, so index-based tests keep their brush. */
export const SHIPPED_PRESET_FILE_NAMES: readonly ShippedPresetFileName[] = [
  "studio_pen.kpp",
  "technical_pencil.kpp",
  "calligraphy_pen.kpp",
  "soft_airbrush.kpp",
];

/** The preset XML inside a `.kpp` (a PNG with a compressed `zTXt` "preset" chunk). */
function readPresetXml(fileBytes: Uint8Array): string {
  const chunk = scanPngChunks(fileBytes).find((c) => c.chunkType === "zTXt");
  if (!chunk) throw new Error("Shipped .kpp has no zTXt chunk");
  const nullIndex = chunk.chunkData.indexOf(0);
  return inflateSync(chunk.chunkData.subarray(nullIndex + 2)).toString("utf8");
}

/** The text of one `<param name="...">` element, or null. */
function paramText(xml: string, name: string): string | null {
  const escaped = name.replace(/[/]/g, "\\/");
  const match = new RegExp(`<param name="${escaped}"[^>]*>(?:<!\\[CDATA\\[)?([\\s\\S]*?)(?:\\]\\]>)?</param>`).exec(xml);
  return match ? match[1].trim() : null;
}

/** A numeric attribute of the first element named `tag`, e.g. `diameter` of `<MaskGenerator>`. */
function attr(xml: string, tag: string, name: string): number {
  const element = new RegExp(`<${tag}\\s[^>]*>`).exec(xml);
  const match = element ? new RegExp(`\\s${name}="([^"]+)"`).exec(element[0]) : null;
  if (!match) throw new Error(`Shipped .kpp has no ${tag}@${name}`);
  return Number(match[1]);
}

/** Krita curve text "0,0.15;1,1;" as curve points. */
function curvePoints(text: string): { inputValue: number; outputValue: number }[] {
  return text.split(";").filter((pair) => pair.includes(",")).map((pair) => {
    const [inputValue, outputValue] = pair.split(",").map(Number);
    return { inputValue, outputValue };
  });
}

/** The pressure mapping of a size, opacity or flow parameter, or null when pressure is off. */
function pressureDynamics(xml: string, key: "Size" | "Opacity", pressureOn: boolean) {
  if (!pressureOn) return null;
  return { sensorInput: "pressure" as const, curvePoints: curvePoints(paramText(xml, `${key}commonCurve`) ?? "0,0;1,1;"), isEnabled: true };
}

function shippedParameters(xml: string): PixelBrushParameters {
  const diameter = attr(xml, "MaskGenerator", "diameter");
  const hardness = attr(xml, "MaskGenerator", "vfade");
  const sizeOn = paramText(xml, "PressureSize") === "true";
  return {
    engineId: "pixelbrush",
    brushTip: { tipType: "generated", diameter, hardness, aspectRatio: attr(xml, "MaskGenerator", "ratio"), angleRadians: attr(xml, "Brush", "angle") },
    spacingFraction: attr(xml, "Brush", "spacing"),
    baseOpacity: Number(paramText(xml, "OpacityValue")),
    baseFlow: Number(paramText(xml, "FlowValue")),
    baseSizePx: diameter,
    softness: 1 - hardness,
    scatterAmplitude: 0,
    scatterX: true,
    scatterY: true,
    isAirbrushMode: paramText(xml, "PaintOpSettings/isAirbrushing") === "true",
    sizeDynamics: pressureDynamics(xml, "Size", sizeOn),
    opacityDynamics: pressureDynamics(xml, "Opacity", paramText(xml, "PressureOpacity") === "true"),
    flowDynamics: null,
    angleDynamics: null,
    scatterDynamics: null,
  };
}

/** The stabilizer the file stores in its `laya_smoothing` parameter. */
function shippedStabilizer(xml: string): StrokeSmoothingConfig {
  return JSON.parse(paramText(xml, "laya_smoothing") ?? "null") as StrokeSmoothingConfig;
}

/** One shipped brush, with the id the library gives it (its file name). */
export function shippedPresetFixture(fileName: ShippedPresetFileName): BrushPreset {
  const xml = readPresetXml(new Uint8Array(readFileSync(path.join(PRESETS_DIR, fileName))));
  const displayName = /<Preset name="([^"]*)"/.exec(xml)?.[1] ?? fileName;
  const tags = (paramText(xml, "laya_tags") ?? "").split(",").map((tag) => tag.trim()).filter(Boolean);
  return {
    presetId: fileName,
    displayName,
    engineType: "pixelbrush",
    thumbnailPngData: null,
    engineParameters: shippedParameters(xml),
    smoothingConfig: shippedStabilizer(xml),
    tags,
  };
}

/** All four shipped brushes, in `SHIPPED_PRESET_FILE_NAMES` order. */
export function shippedPresets(): BrushPreset[] {
  return SHIPPED_PRESET_FILE_NAMES.map(shippedPresetFixture);
}

/** A shipped brush's values under a new id, with no file behind it: a session copy the loader must not read. */
export function sessionCopyFixture(fileName: ShippedPresetFileName, presetId: string): BrushPreset {
  return { ...shippedPresetFixture(fileName), presetId };
}
