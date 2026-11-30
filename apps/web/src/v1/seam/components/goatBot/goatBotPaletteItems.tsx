// Seam (G20) for v1 apps/web/src/components/goatBot/goatBotPaletteItems.tsx @916b5ccc1b2:
// Bridges live GOAT 2 bots from PaletteHostPort into CommandPalette search and navigation.
import { createElement } from "react";
import { MessageSquareIcon } from "../../../components/solar";
import { ITEM_ICON_CLASS, type CommandPaletteActionItem } from "../../../components/CommandPalette.logic";
import { currentPalettePort, usePalettePort, type PaletteBotEntry } from "../../goat2/palette/palettePort";

const NO_BOTS: ReadonlyArray<PaletteBotEntry> = [];

export function useGoatBotPaletteBots(): ReadonlyArray<PaletteBotEntry> {
  return usePalettePort()?.bots ?? NO_BOTS;
}

export function goatBotPaletteItems(
  bots: ReadonlyArray<PaletteBotEntry>,
  _navigate: unknown,
): {
  readonly actions: ReadonlyArray<CommandPaletteActionItem>;
  readonly search: ReadonlyArray<CommandPaletteActionItem>;
} {
  const items: CommandPaletteActionItem[] = bots.map((bot) => ({
    kind: "action",
    value: `goat-bot:${bot.botId}`,
    searchTerms: [bot.name, bot.purpose, "bot", "goat bot"].filter(Boolean),
    searchNameCount: 1,
    title: bot.name,
    description: bot.purpose || (bot.role === "main" ? "Main bot" : "Bot"),
    icon: createElement(MessageSquareIcon, { className: ITEM_ICON_CLASS }),
    run: async () => {
      currentPalettePort()?.openBot(bot.botId);
    },
  }));
  return {
    actions: [],
    search: items,
  };
}
