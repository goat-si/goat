// Seam (G20) for v1 apps/web/src/components/goatBot/goatBotThreadFollowMenu.ts @916b5ccc1b2:
// Bot thread follow menu is not yet available in GOAT 2.
import type { CommandPaletteActionItem } from "../../../components/CommandPalette.logic";

const EMPTY: CommandPaletteActionItem[] = [];

export function webThreadFollowPaletteItems(_activeThread: unknown): CommandPaletteActionItem[] {
  return EMPTY;
}
