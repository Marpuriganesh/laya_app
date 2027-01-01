/**
 * Brush Library Popover
 * Floating window with the brush folders, a stroke preview per brush and the Brush Studio button.
 * The search field state lives here so the header search button and the content share it.
 */

import { useState, type FC } from "react";
import { Brush } from "lucide-react";
import { FloatingWindowPanel } from "@/ui/components/FloatingWindowPanel";
import { BrushLibraryContent } from "@/ui/components/BrushLibraryContent";
import { BrushLibraryHeaderActions } from "@/ui/components/brush_library/BrushLibraryHeaderActions";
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

  // Closing the search also clears it, so the library goes back to the folders.
  const toggleSearch = () => {
    setQuery("");
    setIsSearchOpen((open) => !open);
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
      headerActions={<BrushLibraryHeaderActions isSearchOpen={isSearchOpen} onToggleSearch={toggleSearch} />}
    >
      <div className="h-145 w-full flex flex-col">
        <BrushLibraryContent
          onOpenSettings={onOpenSettings}
          isSearchOpen={isSearchOpen}
          query={query}
          onQueryChange={setQuery}
          onCloseSearch={toggleSearch}
        />
      </div>
    </FloatingWindowPanel>
  );
};
