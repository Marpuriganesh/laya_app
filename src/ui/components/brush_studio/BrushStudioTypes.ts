import type { FC } from "react";
import type {
  BrushPreset,
  StrokeSmoothingConfig,
} from "@/types/brush";
import type { CurvePoint } from "@/engine/math/dynamics_curve";

/** Krita sections. Read-only: their values come from the Rust snapshot, never from the draft. */
export const KRITA_CATEGORY_IDS = [
  "krita_tip",
  "krita_blending",
  "krita_opacity",
  "krita_flow",
  "krita_size",
  "krita_softness",
  "krita_rotation",
  "krita_ratio",
  "krita_spacing",
  "krita_scatter",
  "krita_airbrush",
  "krita_texture",
] as const;

export type BrushStudioKritaCategoryId = (typeof KRITA_CATEGORY_IDS)[number];

export type BrushStudioCategoryId =
  | BrushStudioKritaCategoryId
  | "stabilization"
  | "taper"
  | "wet_mix"
  | "color_dynamics"
  | "apple_pencil"
  | "properties"
  | "about";

/** Categories the inspector renders itself (everything except the read-only Krita sections). */
export type BrushStudioInspectorCategoryId = Exclude<BrushStudioCategoryId, BrushStudioKritaCategoryId>;

export function isKritaCategory(id: BrushStudioCategoryId): id is BrushStudioKritaCategoryId {
  return (KRITA_CATEGORY_IDS as readonly string[]).includes(id);
}

export interface BrushStudioCategoryMeta {
  readonly id: BrushStudioCategoryId;
  readonly label: string;
  readonly description: string;
  readonly icon: FC<{ className?: string }>;
}

export interface BrushStudioDraftState {
  readonly initialPreset: BrushPreset;
  readonly draftPreset: BrushPreset;
  readonly draftSmoothing: StrokeSmoothingConfig;
  readonly draftPressureCurve: CurvePoint[];
  readonly isDirty: boolean;
  readonly selectedCategory: BrushStudioCategoryId;
}
