// GOAT 2: which chords the desktop forwards out of a focused web page (GOAT 1 ReopenClosedViewShortcut.tsx:50-63,233-261
// @ 916b5ccc1b2). A guest page eats the keys a person presses in it, so the desktop forwards the listed chords as menu
// actions (apps/desktop/src/preview/Input.ts); without the layout commands here, Cmd+W, Cmd+T, Cmd+Alt+B, Cmd+B or
// Cmd+Shift+T do nothing while a page has focus. GOAT 2's fixed preview chords (find, URL, zoom) stay as they were;
// the layout chords follow the person's keybindings, as in v1, and Cmd+Shift+T only while a closed tab can come back.
import type { KeybindingCommand, PreviewForwardedShortcut, ResolvedKeybindingsConfig } from "@goat/contracts";

import { effectiveShortcutsForCommand } from "../../../keybindings";

/** v1 PREVIEW_FORWARDED_LAYOUT_COMMANDS that GOAT 2 handles (rightPanel.new: useRightPanelNewShortcut; the rest:
 * ui-state/v1ShortcutsDispatch.ts dispatchForwardedCommand). */
export const FORWARDED_LAYOUT_COMMANDS = [
  "sidebar.toggle",
  "sidebar.toggleActivity",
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
): PreviewForwardedShortcut[] {
  const commands: KeybindingCommand[] = [...(canReopenClosed ? (["view.reopenClosed"] as const) : []), ...FORWARDED_LAYOUT_COMMANDS];
  return [
    ...base,
    ...commands.flatMap((command) =>
      effectiveShortcutsForCommand(keybindings, command, { context: PAGE_FOCUS_CONTEXT }).map((shortcut) => ({ command, shortcut })),
    ),
  ];
}
