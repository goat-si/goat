// Seam (G20) for v1 apps/web/src/components/goatBot/goatBotPaletteItems.tsx @916b5ccc1b2:
// Bridges live GOAT 2 bots from PaletteHostPort into CommandPalette actions (main bot) and search (member bots),
// matching GOAT 1 goatBotPaletteItems.tsx:78-117.
import { createElement } from "react";
import { BotIcon } from "../../../components/solar";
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
  const main = bots.find((bot) => bot.role === "main");
  const actions: CommandPaletteActionItem[] = main
    ? [
        {
          kind: "action",
          value: "action:goat-bot",
          searchTerms: [
            "goat bot",
            "bot",
            "assistant",
            "helper",
            main.name,
            ...(main.purpose ? [main.purpose] : []),
          ],
          title: `Open ${main.name}`,
          description: main.purpose || "Main bot",
          icon: createElement(BotIcon, { className: ITEM_ICON_CLASS }),
          run: async () => {
            currentPalettePort()?.openBot(main.botId);
          },
        },
      ]
    : [];

  const search: CommandPaletteActionItem[] = [];
  for (const bot of bots) {
    if (bot.role === "main") continue;
    search.push({
      kind: "action",
      value: `action:goat-bot:${bot.botId}`,
      searchTerms: [bot.name, "bot", "goat bot", ...(bot.purpose ? [bot.purpose] : [])],
      searchNameCount: 1,
      title: `Open ${bot.name}`,
      description: bot.purpose || "Bot",
      icon: createElement(BotIcon, { className: ITEM_ICON_CLASS }),
      run: async () => {
        currentPalettePort()?.openBot(bot.botId);
      },
    });
  }

  return { actions, search };
}
