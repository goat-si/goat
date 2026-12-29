// GOAT 2: which chords the desktop forwards out of a focused web page (GOAT 1 ReopenClosedViewShortcut.tsx:50-63,233-261
// @ 916b5ccc1b2). A guest page eats the keys a person presses in it, so the desktop forwards the listed chords as menu
// actions (apps/desktop/src/preview/Input.ts); without the layout commands here, Cmd+W, Cmd+T, Cmd+Alt+B, Cmd+B or
// Cmd+Shift+T do nothing while a page has focus. GOAT 2's fixed preview chords (find, URL, zoom) stay as they were;
// the layout chords follow the person's keybindings, as in v1, and Cmd+Shift+T only while a closed tab can come back.
import type {
  KeybindingCommand,
  KeybindingShortcut,
  PreviewForwardedShortcut,
  ResolvedKeybindingsConfig,
} from "@goat2/contracts";
import { RAIL_JUMP_KEYBINDING_COMMANDS } from "@goat2/contracts";

import { isMacPlatform } from "@goat2/client/runtime/shared/keybindings";
import { effectiveShortcutsForCommand, resolveShortcutCommand } from "../keybindings";

/** v1 PREVIEW_FORWARDED_LAYOUT_COMMANDS that GOAT 2 handles (rightPanel.new: useRightPanelNewShortcut; the rest:
 * ui-state/v1ShortcutsDispatch.ts dispatchForwardedCommand). */
export const FORWARDED_LAYOUT_COMMANDS = [
  "commandPalette.toggle",
  "filePicker.toggle",
  "projectSearch.toggle",
  "sidebar.toggle",
  "sidebar.toggleActivity",
  "sidebar.toggleSections",
  "rightPanel.toggle",
  "rightPanel.new",
  "rightPanel.close",
  "rightPanel.toggleMaximized",
  "workspace.focusNext",
  "workspace.focusPrevious",
  "inbox.open",
  "workspace.nextNeedsAnswer",
  "settings.open",
  "shortcuts.help",
  // GOAT 2: the far-left rail's Cmd+Option+1..9 keeps working while a page has focus.
  ...RAIL_JUMP_KEYBINDING_COMMANDS,
] as const satisfies ReadonlyArray<KeybindingCommand>;

const PAGE_FOCUS_CONTEXT = {
  previewFocus: true,
  previewOpen: true,
  rightPanelOpen: true,
  terminalFocus: false,
  terminalOpen: false,
  editableFocus: false,
  modelPickerOpen: false,
  isDesktop: true,
  isWeb: false,
} as const;

export function forwardedPreviewShortcuts(
  base: ReadonlyArray<PreviewForwardedShortcut>,
  keybindings: ResolvedKeybindingsConfig,
  canReopenClosed: boolean,
  platform: string = typeof navigator === "undefined" ? "" : navigator.platform,
): PreviewForwardedShortcut[] {
  const commands: KeybindingCommand[] = [...(canReopenClosed ? (["view.reopenClosed"] as const) : []), ...FORWARDED_LAYOUT_COMMANDS];
  return [
    ...base,
    ...commands.flatMap((command) =>
      effectiveShortcutsForCommand(keybindings, command, { context: PAGE_FOCUS_CONTEXT }).map((shortcut) => ({ command, shortcut })),
    ),
    ...hardReloadClaim(keybindings, commands, platform),
  ];
}

const HARD_RELOAD_SHORTCUT: KeybindingShortcut = {
  key: "r",
  metaKey: false,
  ctrlKey: false,
  shiftKey: true,
  altKey: false,
  modKey: true,
};

/**
 * GOAT 2: Cmd/Ctrl+Shift+R hard-reloads a focused page (apps/desktop/src/preview/previewHardReload.ts) unless a binding
 * of the person's claims the chord there. Forwarding that binding makes the desktop hand the chord to the app and leave
 * the page alone, as the Browser panel's chrome does (ui-state/browserReloadShortcut.ts). v1's Cmd/Ctrl+R refresh keeps
 * its v1 order (forwarded layout bindings first, then the refresh).
 */
function hardReloadClaim(
  keybindings: ResolvedKeybindingsConfig,
  forwarded: ReadonlyArray<KeybindingCommand>,
  platform: string,
): PreviewForwardedShortcut[] {
  const mac = isMacPlatform(platform);
  const command = resolveShortcutCommand(
    { key: "r", code: "KeyR", metaKey: mac, ctrlKey: !mac, shiftKey: true, altKey: false },
    keybindings,
    { platform, context: PAGE_FOCUS_CONTEXT },
  );
  if (command === null || command === "preview.refresh" || forwarded.includes(command)) return [];
  return [{ command, shortcut: HARD_RELOAD_SHORTCUT }];
}
