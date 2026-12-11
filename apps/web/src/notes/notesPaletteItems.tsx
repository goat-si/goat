// Seam (G20) for v1 apps/web/src/notes/notesPaletteItems.tsx @916b5ccc1b2:
// GOAT 2 has no notes service yet.
import type { NavigateOptions } from "~/npm-shims/tanstack-react-router.tsx";
import type { CommandPaletteActionItem } from "../components/CommandPalette.logic";

const EMPTY: ReadonlyArray<CommandPaletteActionItem> = [];

export function notesPaletteItems(
  _navigate: (to: NavigateOptions) => unknown,
  _canCreateNote: boolean,
): ReadonlyArray<CommandPaletteActionItem> {
  return EMPTY;
}
