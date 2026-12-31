// Which shortcuts Settings › Voice accepts for dictation.
import type { ResolvedKeybindingsConfig } from "@goat2/contracts";
import { parseKeybindingShortcut, type KeybindingShortcutParts } from "@goat2/client/keybinding-shortcut";
import { isMacPlatform } from "@goat2/client/runtime/shared/keybindings";
import { resolveShortcutCommand, shortcutConflictKey } from "../keybindings";

export type DictationShortcutProblem = "modifier" | "reserved" | "taken";

const EDITING_KEYS: ReadonlySet<string> = new Set([
  "enter", "tab", "escape", "backspace", "delete", "home", "end", "pageup", "pagedown",
  "arrowup", "arrowdown", "arrowleft", "arrowright",
]);
/**
 * Keys that are not in the keybinding list: text editing, the application menu (DesktopApplicationMenu.ts), the panes
 * (mux/muxShortcuts.ts), side chats, Persistent mode, pinned skills, SnapShot and the computer use emergency stop.
 */
const FIXED = [
  "mod+a", "mod+c", "mod+v", "mod+x", "mod+y", "mod+z", "mod+shift+v", "mod+shift+z", "mod+i", "mod+e",
  "mod+q", "mod+w", "mod+r", "mod+m", "mod+0", "mod+=", "mod++", "mod+-", "mod+shift+=", "mod+shift++", "mod+shift+r",
  "mod+alt+shift+r", "mod+d", "mod+shift+d", "mod+shift+l", "mod+alt+t", "mod+alt+w", "mod+alt+shift+w", "mod+\\",
  "mod+alt+\\", "mod+alt+s", "mod+alt+p", "alt+p", "mod+shift+2", "mod+.", "ctrl+.", "ctrl+alt+.", "ctrl+space",
];
const FIXED_MAC = [
  "mod+space", "mod+alt+space", "ctrl+alt+space", "ctrl+mod+space", "mod+h", "mod+alt+h", "mod+alt+i", "mod+alt+d",
  "mod+`", "ctrl+mod+q", "ctrl+mod+f", "mod+shift+q", "mod+shift+3", "mod+shift+4", "mod+shift+5",
  "ctrl+a", "ctrl+b", "ctrl+d", "ctrl+e", "ctrl+f", "ctrl+h", "ctrl+k", "ctrl+n", "ctrl+o", "ctrl+p", "ctrl+t", "ctrl+v", "ctrl+y",
];
const FIXED_OTHER = ["alt+space", "mod+shift+i"];

function isReserved(shortcut: KeybindingShortcutParts, platform: string): boolean {
  const mac = isMacPlatform(platform);
  if (EDITING_KEYS.has(shortcut.key) || (!mac && shortcut.metaKey)) return true;
  const functionKey = /^f(\d+)$/.exec(shortcut.key)?.[1];
  if (functionKey !== undefined) {
    // Browsers, menus and Japanese input use F5 to F12. Alt+F4 and Ctrl+F4 close windows and tabs.
    const number = Number(functionKey);
    const bare = !shortcut.modKey && !shortcut.ctrlKey && !shortcut.metaKey && !shortcut.altKey;
    return bare ? number >= 5 && number <= 12 : number === 4 || number === 5;
  }
  const wanted = shortcutConflictKey(shortcut, platform);
  return [...FIXED, ...(mac ? FIXED_MAC : FIXED_OTHER)].some((entry) => {
    const fixed = parseKeybindingShortcut(entry);
    return fixed !== null && shortcutConflictKey(fixed, platform) === wanted;
  });
}

/** A GOAT command that would also answer this shortcut while the message box has focus. */
function isTaken(shortcut: KeybindingShortcutParts, keybindings: ResolvedKeybindingsConfig, platform: string): boolean {
  const mac = isMacPlatform(platform);
  const press = {
    key: shortcut.key,
    metaKey: shortcut.metaKey || (shortcut.modKey && mac),
    ctrlKey: shortcut.ctrlKey || (shortcut.modKey && !mac),
    altKey: shortcut.altKey,
    shiftKey: shortcut.shiftKey,
  };
  return [false, true].some((active) => resolveShortcutCommand(press, keybindings, {
    platform,
    context: {
      composerFocus: true, editableFocus: true, isDesktop: true, isWeb: active, botChatFocus: active,
      turnRunning: active, draftThreadRoute: !active, rightPanelOpen: active, terminalOpen: active, previewOpen: active,
    },
  }) !== null);
}

export function dictationShortcutProblem(
  shortcut: KeybindingShortcutParts,
  keybindings: ResolvedKeybindingsConfig,
  platform: string,
): DictationShortcutProblem | null {
  if (isReserved(shortcut, platform)) return "reserved";
  const { modKey, ctrlKey, metaKey, altKey, key } = shortcut;
  // Option writes characters such as π and é on macOS. Option+Space only writes another kind of space.
  const altWrites = isMacPlatform(platform) && key !== " ";
  if (!modKey && !ctrlKey && !metaKey && (!altKey || altWrites) && !/^f\d+$/.test(key)) return "modifier";
  return isTaken(shortcut, keybindings, platform) ? "taken" : null;
}
