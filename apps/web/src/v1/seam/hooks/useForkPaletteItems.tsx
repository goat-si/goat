// Seam (G20) for v1 apps/web/src/hooks/useForkPaletteItems.tsx @916b5ccc1b2:
// Thread forking from CommandPalette is not bridged yet.
import type { CommandPaletteActionItem } from "../../components/CommandPalette.logic";

const EMPTY: ReadonlyArray<CommandPaletteActionItem> = [];

export function useForkPaletteItems(_activeThread: unknown): ReadonlyArray<CommandPaletteActionItem> {
  return EMPTY;
}
