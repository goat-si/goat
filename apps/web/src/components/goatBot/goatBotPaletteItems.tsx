// Seam (G20) for v1 apps/web/src/components/goatBot/goatBotPaletteItems.tsx @916b5ccc1b2:
// Bridges live GOAT 2 bots from PaletteHostPort into CommandPalette actions (main bot) and search (member bots),
// matching GOAT 1 goatBotPaletteItems.tsx:78-117.
import { createElement } from "react";
import { displayBotPurpose } from "../../bot-home/botPurpose.ts";
import { webT } from "../../i18n/index.ts";
import { BotIcon } from "../solar";
import { ITEM_ICON_CLASS, type CommandPaletteActionItem } from "../CommandPalette.logic";
import { currentPalettePort, usePalettePort, type PaletteBotEntry } from "../../palette/palettePort";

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
          description: displayBotPurpose(main, webT) || webT("botSidebar.roleMain"),
          icon: createElement(BotIcon, { className: ITEM_ICON_CLASS }),
          run: async () => {
            currentPalettePort()?.openBot(main.botId);
          },
        },
      ]
    : [];
  // #4246: step through the bots in the sidebar's order, with the bot.previous / bot.next shortcuts shown.
  if (bots.length > 1 && currentPalettePort()?.stepBot) {
    for (const [direction, title, command] of [[-1, "Previous bot", "bot.previous"], [1, "Next bot", "bot.next"]] as const) {
      actions.push({
        kind: "action",
        value: `action:goat-bot:${command}`,
        searchTerms: [title, "bot", "goat bot", direction < 0 ? "previous" : "next"],
        title,
        description: "Open the bot beside this one",
        icon: createElement(BotIcon, { className: ITEM_ICON_CLASS }),
        shortcutCommand: command,
        run: async () => {
          currentPalettePort()?.stepBot?.(direction);
        },
      });
    }
  }

  const search: CommandPaletteActionItem[] = [];
  for (const bot of bots) {
    if (bot === main) continue;
    search.push({
      kind: "action",
      value: `action:goat-bot:${bot.botId}`,
      searchTerms: [bot.name, "bot", "goat bot", ...(bot.purpose ? [bot.purpose] : [])],
      searchNameCount: 1,
      title: `Open ${bot.name}`,
      description: displayBotPurpose(bot, webT) || webT("botSidebar.roleMember"),
      icon: createElement(BotIcon, { className: ITEM_ICON_CLASS }),
      run: async () => {
        currentPalettePort()?.openBot(bot.botId);
      },
    });
  }

  return { actions, search };
}
