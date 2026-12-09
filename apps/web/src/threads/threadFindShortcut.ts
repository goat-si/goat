// Cmd+F on macOS, Ctrl+F on Windows and Linux (the chat.find binding, rebindable in Settings > Shortcuts) opens the
// inline find bar on the conversation on screen: the open thread (ThreadMode) or the GOAT Bot chat (BotChat). The key
// stays with whatever owns its own find or holds the keyboard: a focused terminal, a focused browser preview, an open
// file (files.find resolves instead of chat.find there), a dialog, menu or popover, and shortcut capture in Settings.
import { useEffect } from "react";
import { isConfirmDialogActive, openThreadFindForId, resolveKeybindingCommand } from "@v1/surfaces";
import { isBrowserSurfaceFocused } from "@v1/ui-helpers";
import { isImeComposingEvent } from "../ui-state/ime.ts";
import { readDomShortcutContext, type ShortcutKeyEventLike } from "../ui-state/shortcuts.ts";

export function isThreadFindShortcut(event: ShortcutKeyEventLike & { readonly defaultPrevented: boolean }): boolean {
  if (event.defaultPrevented || isImeComposingEvent(event)) return false;
  const ctx = readDomShortcutContext(event, { confirmDialogActive: isConfirmDialogActive(), canStopTurn: false });
  if (ctx.inTerminal || ctx.inKeybindingCapture || ctx.hasOverlay || isBrowserSurfaceFocused()) return false;
  return resolveKeybindingCommand(event, { platform: ctx.platform, terminalFocus: false, editableFocus: ctx.inEditable }) === "chat.find";
}

/** Opens find on `threadId` (the timeline's thread key; null: no conversation on screen) on the find chord. */
export function useThreadFindShortcut(threadId: string | null): void {
  // ratchet-allow react-effect-hooks -- subscribes the window keydown listener for the find chord while this conversation is on screen
  useEffect(() => {
    if (threadId === null) return;
    const onKey = (event: KeyboardEvent) => {
      if (!isThreadFindShortcut(event)) return;
      event.preventDefault();
      openThreadFindForId(threadId);
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [threadId]);
}

