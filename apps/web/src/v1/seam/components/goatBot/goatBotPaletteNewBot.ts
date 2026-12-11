// Seam (G20) for v1 apps/web/src/components/goatBot/goatBotPaletteNewBot.ts @916b5ccc1b2:
// Bot template creation stays in Bot Home's NewBotDialog in GOAT 2.
import type { EnvironmentId } from "@goat2/contracts";
import type { CommandPaletteActionItem } from "../../../components/CommandPalette.logic";

const EMPTY: ReadonlyArray<CommandPaletteActionItem> = [];

export function useGoatBotPaletteNewBot(
  _openTemplates: (environmentId: EnvironmentId) => void,
): ReadonlyArray<CommandPaletteActionItem> {
  return EMPTY;
}
