// Bot chat tab commands (#6310): the botTab.* keybindings reach the tab bar that is on screen through here, the way
// modelPicker.toggle reaches the active model chip. The shown bot's BotChatTabBar registers while it is mounted; the
// newest registration wins. A handler returns false when the command has nothing to act on (the first chat never
// closes, nothing closed to reopen, one tab only), so the shortcut dispatcher can leave the key to the next owner.
import type { BotTabKeybindingCommand } from "@goat2/contracts";

/** "export" has no keybinding: the inspector asks for it. */
export type BotTabCommand = "new" | "close" | "rename" | "next" | "previous" | "reopen" | "export";
export type BotTabCommandHandler = (command: BotTabCommand) => boolean;

export const BOT_TAB_COMMAND_OF: Readonly<Record<BotTabKeybindingCommand, BotTabCommand>> = {
  "botTab.new": "new",
  "botTab.close": "close",
  "botTab.rename": "rename",
  "botTab.next": "next",
  "botTab.previous": "previous",
  "botTab.reopen": "reopen",
};

const handlers: BotTabCommandHandler[] = [];

/** Registers the mounted tab bar; the returned function unregisters it. */
export function registerBotTabCommands(handler: BotTabCommandHandler): () => void {
  handlers.push(handler);
  return () => {
    const index = handlers.lastIndexOf(handler);
    if (index >= 0) handlers.splice(index, 1);
  };
}

/** Runs a bot tab command on the shown tab bar; false when none is mounted or it had nothing to act on. */
export function runBotTabCommand(command: BotTabCommand): boolean {
  return handlers.at(-1)?.(command) ?? false;
}
