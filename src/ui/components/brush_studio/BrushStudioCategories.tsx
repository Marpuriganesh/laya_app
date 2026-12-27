import type { FC } from "react";
import {
  Compass,
  Droplet,
  Feather,
  Grid2x2,
  Maximize2,
  Paintbrush,
  Palette,
  PenLine,
  Pencil,
  Ratio,
  Route,
  Shuffle,
  SlidersHorizontal,
  Info,
  Layers,
  RotateCw,
  Wind,
  Waves,
} from "lucide-react";
import type {
  BrushStudioCategoryId,
  BrushStudioCategoryMeta,
} from "./BrushStudioTypes";

export interface BrushStudioCategoryGroup {
  readonly id: string;
  readonly label: string;
  readonly categories: readonly BrushStudioCategoryMeta[];
}

/** Krita-named sections come first, then Stabilization. Everything below is work in progress. */
export const BRUSH_STUDIO_CATEGORY_GROUPS: readonly BrushStudioCategoryGroup[] = [
  {
    id: "brush",
    label: "Brush",
    categories: [
      { id: "krita_tip", label: "Brush Tip", description: "Tip kind, parameters, and image", icon: Paintbrush },
      { id: "krita_blending", label: "Blending Mode", description: "Erase, build-up or wash", icon: Layers },
      { id: "krita_opacity", label: "Opacity", description: "Opacity value and sensor curves", icon: Droplet },
      { id: "krita_flow", label: "Flow", description: "Flow value and sensor curves", icon: Waves },
      { id: "krita_size", label: "Size", description: "Size sensor curves", icon: Maximize2 },
      { id: "krita_softness", label: "Softness", description: "Softness sensor curves", icon: Feather },
      { id: "krita_rotation", label: "Rotation", description: "Rotation sensor curves", icon: RotateCw },
      { id: "krita_ratio", label: "Ratio", description: "Ratio sensor curves", icon: Ratio },
      { id: "krita_spacing", label: "Spacing", description: "Auto and fixed spacing", icon: Route },
      { id: "krita_scatter", label: "Scatter", description: "Scatter axes and sensor curves", icon: Shuffle },
      { id: "krita_airbrush", label: "Airbrush", description: "Airbrush mode flag", icon: Wind },
      { id: "krita_texture", label: "Texture", description: "Texture pattern and strength", icon: Grid2x2 },
      {
        id: "stabilization",
        label: "Stabilization",
        description: "Streamline, moving average, and pull-string leash",
        icon: Compass,
      },
    ],
  },
  {
    id: "wip",
    label: "Work in progress",
    categories: [
      {
        id: "taper",
        label: "Taper",
        description: "Start, end, and pressure stroke tapering",
        icon: PenLine,
      },
      {
        id: "wet_mix",
        label: "Wet Mix",
        description: "Paint dilution, charge, and color pulling",
        icon: Droplet,
      },
      {
        id: "color_dynamics",
        label: "Color dynamics",
        description: "Hue, saturation, and lightness jitter per dab",
        icon: Palette,
      },
      {
        id: "apple_pencil",
        label: "Stylus settings",
        description: "Stylus tilt arc dynamics, pressure curve, and hardware sensitivity",
        icon: Pencil,
      },
      {
        id: "properties",
        label: "Properties",
        description: "Brush sizing bounds, opacity limits, and stamp scale",
        icon: SlidersHorizontal,
      },
      {
        id: "about",
        label: "About this brush",
        description: "Name, category tags, author, and reset options",
        icon: Info,
      },
    ],
  },
];

export interface BrushStudioCategoriesProps {
  selectedCategory: BrushStudioCategoryId;
  onSelectCategory: (id: BrushStudioCategoryId) => void;
  isDirty?: boolean;
}

const CategoryButton: FC<{
  category: BrushStudioCategoryMeta;
  isSelected: boolean;
  onSelect: (id: BrushStudioCategoryId) => void;
}> = ({ category, isSelected, onSelect }) => {
  const Icon = category.icon;
  return (
    <button
      type="button"
      onClick={() => onSelect(category.id)}
      aria-current={isSelected ? "page" : undefined}
      className={`flex items-center gap-3 px-3 py-2 rounded-xl text-xs font-medium transition-all text-left cursor-pointer group ${
        isSelected
          ? "bg-blue-600 text-white font-semibold shadow-xs"
          : "text-zinc-600 dark:text-zinc-400 hover:text-zinc-950 dark:hover:text-zinc-100 hover:bg-zinc-200/60 dark:hover:bg-zinc-800/50"
      }`}
    >
      <Icon
        className={`w-4 h-4 shrink-0 transition-colors ${
          isSelected
            ? "text-white"
            : "text-zinc-400 dark:text-zinc-500 group-hover:text-zinc-700 dark:group-hover:text-zinc-300"
        }`}
      />
      <span className="truncate flex-1">{category.label}</span>
    </button>
  );
};

export const BrushStudioCategories: FC<BrushStudioCategoriesProps> = ({
  selectedCategory,
  onSelectCategory,
}) => {
  return (
    <nav
      aria-label="Brush Studio Categories"
      className="w-56 shrink-0 bg-zinc-100/70 dark:bg-zinc-950/50 border-r border-zinc-200 dark:border-white/5 flex flex-col overflow-y-auto overflow-x-hidden p-2.5 gap-1 select-none"
    >
      <div className="px-2.5 py-1.5 mb-1">
        <h2 className="text-sm font-bold tracking-tight text-zinc-900 dark:text-zinc-100">
          Brush Studio
        </h2>
      </div>

      <div className="flex flex-col gap-0.5">
        {BRUSH_STUDIO_CATEGORY_GROUPS.map((group) => (
          <div key={group.id} role="group" aria-label={group.label} className="flex flex-col gap-0.5">
            <div className="px-3 pt-2 pb-1 text-[10px] font-semibold uppercase tracking-wide text-zinc-400 dark:text-zinc-500">
              {group.label}
            </div>
            {group.categories.map((category) => (
              <CategoryButton
                key={category.id}
                category={category}
                isSelected={selectedCategory === category.id}
                onSelect={onSelectCategory}
              />
            ))}
          </div>
        ))}
      </div>
    </nav>
  );
};
