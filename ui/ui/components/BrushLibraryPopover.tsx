/**
 * Brush Library Popover
 * Floating window with the brush folders, a stroke preview per brush and the Brush Studio button.
 * The search field and the selected folder live here, so the header buttons and the content share them.
 * The header "+" makes a brush in the selected user folder and opens it in Brush Studio.
 */

import { useState, type FC } from "react";
import { Brush } from "lucide-react";
import { FloatingWindowPanel } from "@/ui/components/FloatingWindowPanel";
import { BrushLibraryContent } from "@/ui/components/BrushLibraryContent";
import { BrushLibraryHeaderActions } from "@/ui/components/brush_library/BrushLibraryHeaderActions";
import { brushLibraryStore } from "@/ui/stores/brush_library";
import { createBrushInFolder } from "@/ui/stores/brush_folder_actions";
import { BASIC_GROUP_ID } from "@/ui/stores/brush_library_groups";
import type { BrushPreset } from "@/types/brush";

interface BrushLibraryPopoverProps {
  isOpen: boolean;
  onClose: () => void;
  onSelectPreset?: (presetName: string) => void;
  onOpenSettings?: (preset?: BrushPreset) => void;
}

export const BrushLibraryPopover: FC<BrushLibraryPopoverProps> = ({
  isOpen,
  onClose,
  onOpenSettings,
}) => {
  const [isSearchOpen, setIsSearchOpen] = useState(false);
  const [query, setQuery] = useState("");
  const [selectedId, setSelectedId] = useState<string>(BASIC_GROUP_ID);

  // Closing the search also clears it, so the library goes back to the folders.
  const toggleSearch = () => {
    setQuery("");
    setIsSearchOpen((open) => !open);
  };

  // A brush made from the header goes into the selected user folder; from any other folder it goes to My Brushes.
  const newBrush = async () => {
    const isUserFolder = brushLibraryStore.getState().folders.some((folder) => folder.id === selectedId && folder.kind === "user");
    try {
      const preset = await createBrushInFolder(isUserFolder ? selectedId : null);
      if (preset) onOpenSettings?.(preset);
    } catch {
      // The library store keeps the message; the notes show it.
    }
  };

  return (
    <FloatingWindowPanel
      title="Brushes"
      icon={<Brush className="w-4 h-4 text-blue-500" />}
      isOpen={isOpen}
      onClose={onClose}
      width={540}
      height={620}
      initialOffset={{ x: 0, y: 0 }}
      anchorClassName="fixed right-6 top-16"
      anchorRight={24}
      headerActions={<BrushLibraryHeaderActions isSearchOpen={isSearchOpen} onToggleSearch={toggleSearch} onNewBrush={() => void newBrush()} />}
    >
      <div className="h-145 w-full flex flex-col">
        <BrushLibraryContent
          onOpenSettings={onOpenSettings}
          isSearchOpen={isSearchOpen}
          query={query}
          onQueryChange={setQuery}
          onCloseSearch={toggleSearch}
          selectedId={selectedId}
          onSelectId={setSelectedId}
        />
      </div>
    </FloatingWindowPanel>
  );
};
