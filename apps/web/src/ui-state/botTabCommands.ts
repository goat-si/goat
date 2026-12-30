// The newest mounted bar gets first claim.
// Return false when the action is unavailable so another shortcut can handle the key.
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
