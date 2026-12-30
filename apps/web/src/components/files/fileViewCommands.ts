import type { KeybindingCommand, ResolvedKeybindingsConfig } from "@goat2/contracts";

import { matchesPageCommand, pageCommandShortcutLabel } from "~/keybindings";
import { isEditableFocused, isTextFieldFocused } from "~/lib/editableFocus";
import { isFileTreeFocused } from "~/lib/fileViewFocus";

export type FileViewCommand = Extract<KeybindingCommand, `files.${string}`>;

export const FILE_TREE_COMMANDS = [
  "files.pageDown",
  "files.pageUp",
  "files.open",
  "files.expandRecursive",
  "files.collapseRecursive",
  "files.expandAll",
  "files.collapseAll",
] as const satisfies readonly FileViewCommand[];
export type FileTreeCommand = (typeof FILE_TREE_COMMANDS)[number];

/** Commands that also act while a source editor's text has focus, as their editors do. Form fields never trigger any. */
const EDITOR_SAFE_COMMANDS: ReadonlySet<FileViewCommand> = new Set([
  "files.find",
  "files.goToLine",
  "files.toggleFocus",
]);

/** Actions both the tree and the viewer offer for their current item. */
export const FILE_ITEM_COMMANDS = [
  "files.copyPath",
  "files.copyRelativePath",
  "files.copyName",
  "files.copyContents",
  "files.revealInFileManager",
  "files.refresh",
  "files.toggleFocus",
] as const satisfies readonly FileViewCommand[];

/** The server prepends new defaults to persisted rules. Check commands in order and
 * ignore later built-in defaults so older shortcuts can't shadow new file commands.
 * User overrides still win. */
export function fileViewCommandForEvent<Command extends FileViewCommand>(
  event: KeyboardEvent,
  keybindings: ResolvedKeybindingsConfig,
  commands: readonly Command[],
): Command | null {
  if (event.defaultPrevented || event.isComposing) return null;
  const textField = isTextFieldFocused(event.target);
  const editable = isEditableFocused(event.target);
  const context = {
    fileViewFocus: true,
    fileTreeFocus: isFileTreeFocused(event.target),
    editableFocus: editable,
  };
  return (
    commands.find(
      (command) =>
        !(EDITOR_SAFE_COMMANDS.has(command) ? textField : editable) &&
        matchesPageCommand(event, keybindings, command, { context }),
    ) ?? null
  );
}

export function fileViewShortcutLabel(
  keybindings: ResolvedKeybindingsConfig,
  command: FileViewCommand,
): string | null {
  return pageCommandShortcutLabel(keybindings, command, {
    context: { fileViewFocus: true, fileTreeFocus: true, editableFocus: false },
  });
}
