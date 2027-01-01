import {
  RAIL_JUMP_KEYBINDING_COMMANDS,
  THREAD_JUMP_KEYBINDING_COMMANDS,
  type KeybindingCommand,
  type ResolvedKeybindingsConfig,
} from "@goat2/contracts";
import { DEFAULT_RESOLVED_KEYBINDINGS, isMacPlatform } from "@goat2/client/runtime/shared/keybindings";
import {
  isDiffToggleShortcut,
  isThreadNavigationShortcut,
  resolveShortcutCommand,
  shortcutConflictKey,
  type ShortcutEventLike,
  type ShortcutMatchContext,
} from "../keybindings";
import { matchSplitPickerChord } from "../split/paneChords";

// Commands that remain active when a terminal has focus and must bubble to the app instead of
// being encoded into the PTY (matches ui-state/shortcuts.ts inTerminal handling + terminal actions).
const TERMINAL_YIELD_SHORTCUT_COMMANDS: ReadonlySet<KeybindingCommand> = new Set<KeybindingCommand>([
  "terminal.toggle",
  "terminal.split",
  "terminal.splitVertical",
  "terminal.new",
  "terminal.close",
  "diff.toggle",
  "workspace.focusNext",
  "workspace.focusPrevious",
  "rightPanel.toggle",
  "rightPanel.toggleMaximized",
  "rightPanel.close",
  "sideChat.toggle",
  "preview.toggle",
  "view.reopenClosed",
  "thread.previous",
  "thread.next",
  "commandPalette.toggle",
  ...THREAD_JUMP_KEYBINDING_COMMANDS,
  ...RAIL_JUMP_KEYBINDING_COMMANDS,
]);

// Commands that yield on Cmd (macOS) while keeping Ctrl+key in the PTY (tmux Ctrl+B, shell Ctrl+O).
const TERMINAL_NON_CTRL_YIELD_COMMANDS: ReadonlySet<KeybindingCommand> = new Set<KeybindingCommand>([
  "sidebar.toggle",
  "editor.openFavorite",
]);

const DEFAULT_RIGHT_PANEL_TOGGLE_KEYS = DEFAULT_RESOLVED_KEYBINDINGS.filter(
  (rule) => rule.command === "rightPanel.toggle",
);

function isDefaultRightPanelToggleBinding(
  keybindings: ResolvedKeybindingsConfig,
  platform: string,
): boolean {
  const current = keybindings.filter((rule) => rule.command === "rightPanel.toggle");
  if (current.length !== DEFAULT_RIGHT_PANEL_TOGGLE_KEYS.length) return false;
  return current.every((rule, index) => {
    const expected = DEFAULT_RIGHT_PANEL_TOGGLE_KEYS[index];
    return (
      expected !== undefined &&
      shortcutConflictKey(rule.shortcut, platform) ===
        shortcutConflictKey(expected.shortcut, platform)
    );
  });
}

/**
 * Returns true when a keydown inside a focused terminal belongs to an app/workspace/terminal
 * shortcut and should bypass Ghostty's key encoder so the app handles it instead of typing escapes.
 */
export function shouldYieldTerminalKeyEvent(
  event: ShortcutEventLike,
  keybindings: ResolvedKeybindingsConfig,
  context: Partial<ShortcutMatchContext> = {},
  platform: string = typeof navigator === "undefined" ? "" : navigator.platform,
): boolean {
  const matchOptions = {
    platform,
    context: { ...context, terminalFocus: true, terminalOpen: true },
  };
  const command = resolveShortcutCommand(event, keybindings, matchOptions);
  if (command !== null) {
    if (command === "diff.toggle") return isDiffToggleShortcut(event, keybindings, matchOptions);
    if (
      command === "thread.previous" ||
      command === "thread.next" ||
      command.startsWith("thread.jump.")
    ) {
      return isThreadNavigationShortcut(event, keybindings, matchOptions);
    }
    if (TERMINAL_YIELD_SHORTCUT_COMMANDS.has(command)) return true;
    if (TERMINAL_NON_CTRL_YIELD_COMMANDS.has(command) && !event.ctrlKey) return true;
    return false;
  }
  if (!event.ctrlKey) {
    if (matchSplitPickerChord(event, platform)) return true;
    if (
      isMacPlatform(platform) &&
      event.metaKey &&
      !event.shiftKey &&
      !event.altKey &&
      (event.key === "\\" || event.code === "Backslash") &&
      isDefaultRightPanelToggleBinding(keybindings, platform)
    ) {
      return true;
    }
  }
  return false;
}
