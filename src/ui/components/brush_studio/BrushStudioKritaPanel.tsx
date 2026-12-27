import type { FC, ReactNode } from "react";
import type { StudioSnapshot } from "@/engine/brush/studio_client";
import type { StudioSnapshotState } from "@/ui/hooks/useStudioSnapshot";
import { BRUSH_STUDIO_CATEGORY_GROUPS } from "./BrushStudioCategories";
import type { BrushStudioKritaCategoryId } from "./BrushStudioTypes";
import { KRITA_OPTION_KIND, ignoredForSection, unclaimedIgnored } from "./krita_studio_meta";
import { KritaSectionFrame } from "./KritaSectionFrame";
import { KritaOptionSection } from "./KritaOptionSection";
import { KritaTipSection } from "./KritaTipSection";
import { KritaTextureSection } from "./KritaTextureSection";
import { KritaAirbrushSection, KritaBlendingSection, KritaScatterRows, KritaSpacingRows } from "./KritaExtraSections";

/** Read-only Krita sections of the open brush. Every value comes from the Rust snapshot; nothing is editable here. */
export const BrushStudioKritaPanel: FC<{ category: BrushStudioKritaCategoryId; studio: StudioSnapshotState }> = ({
  category,
  studio,
}) => {
  if (studio.status === "idle") {
    return <Notice>This brush has no .kpp file, so its Krita settings are not shown. Read-only Krita sections need a saved preset.</Notice>;
  }
  if (studio.status === "loading") return <Notice>Loading Krita settings…</Notice>;
  if (studio.status === "error") return <Notice tone="error">Could not read this preset: {studio.message}</Notice>;
  const snapshot = studio.snapshot;
  return (
    <div className="flex flex-col gap-4 p-6 w-full max-w-full min-w-0">
      <SnapshotNotices snapshot={snapshot} />
      <KritaSectionFrame title={labelFor(category)} notPainted={ignoredForSection(snapshot.ignored, category)}>
        <SectionBody category={category} snapshot={snapshot} />
      </KritaSectionFrame>
      <UnclaimedIgnored lines={unclaimedIgnored(snapshot.ignored)} />
    </div>
  );
};

const SectionBody: FC<{ category: BrushStudioKritaCategoryId; snapshot: StudioSnapshot }> = ({ category, snapshot }) => {
  const option = snapshot.options.find((item) => item.kind === KRITA_OPTION_KIND[category]);
  switch (category) {
    case "krita_tip":
      return <KritaTipSection tip={snapshot.tip} presetId={snapshot.presetId} />;
    case "krita_blending":
      return <KritaBlendingSection snapshot={snapshot} />;
    case "krita_airbrush":
      return <KritaAirbrushSection airbrush={snapshot.airbrush} />;
    case "krita_texture":
      return <KritaTextureSection texture={snapshot.texture} presetId={snapshot.presetId} option={option} />;
    case "krita_spacing":
      return <KritaOptionSection option={option}><KritaSpacingRows spacing={snapshot.spacing} /></KritaOptionSection>;
    case "krita_scatter":
      return <KritaOptionSection option={option}><KritaScatterRows scatter={snapshot.scatter} /></KritaOptionSection>;
    default:
      return <KritaOptionSection option={option} />;
  }
};

/** Engine and file problems, shown above the section so they are never hidden. */
const SnapshotNotices: FC<{ snapshot: StudioSnapshot }> = ({ snapshot }) => (
  <>
    {!snapshot.engineSupported && (
      <Notice>
        The engine {snapshot.paintopId} is not supported yet. Its settings are shown read-only and are not painted.
      </Notice>
    )}
    {snapshot.warnings.length > 0 && (
      <ul role="status" className="flex flex-col gap-1 text-xs text-amber-700 dark:text-amber-400 break-words">
        {snapshot.warnings.map((warning) => (
          <li key={warning}>{warning}</li>
        ))}
      </ul>
    )}
  </>
);

const UnclaimedIgnored: FC<{ lines: readonly string[] }> = ({ lines }) => {
  if (lines.length === 0) return null;
  return (
    <div className="flex flex-col gap-1 pt-3 border-t border-zinc-200 dark:border-white/5">
      <span className="text-xs font-semibold text-zinc-700 dark:text-zinc-300">Other settings not painted yet</span>
      <ul className="flex flex-col gap-1 text-[11px] text-zinc-500 dark:text-zinc-400 break-words">
        {lines.map((line) => (
          <li key={line}>{line}</li>
        ))}
      </ul>
    </div>
  );
};

const Notice: FC<{ children: ReactNode; tone?: "error" }> = ({ children, tone }) => (
  <p
    role="status"
    className={`m-6 text-xs break-words ${tone === "error" ? "text-red-600 dark:text-red-400" : "text-zinc-500 dark:text-zinc-400"}`}
  >
    {children}
  </p>
);

function labelFor(category: BrushStudioKritaCategoryId): string {
  const meta = BRUSH_STUDIO_CATEGORY_GROUPS.flatMap((group) => group.categories).find((item) => item.id === category);
  return meta?.label ?? category;
}
