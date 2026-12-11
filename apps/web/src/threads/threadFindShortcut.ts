// Cmd+F on macOS, Ctrl+F on Windows and Linux (the chat.find binding, rebindable in Settings > Shortcuts) opens the
// inline find bar on the conversation on screen: the open thread (ThreadMode) or the GOAT Bot chat (BotChat). The key
// stays with whatever owns its own find or holds the keyboard: a focused terminal, a focused browser preview, an open
// file (files.find resolves instead of chat.find there), the right panel (GOAT 1's !previewFocus), a dialog, menu or
// popover, and shortcut capture in Settings. A side chat finds in itself. A bot's split thread (SplitThreadPane) finds in itself when it holds focus
// or covers the bot chat (the narrow takeover leaves the chat inert).
import { useEffect } from "react";
import { isConfirmDialogActive, openThreadFindForId, resolveKeybindingCommand } from "../surfaces.ts";
import { isBrowserSurfaceFocused } from "../uiHelpersEntry.ts";
import { isImeComposingEvent } from "../ui-state/ime.ts";
import { readDomShortcutContext, type ShortcutKeyEventLike } from "../ui-state/shortcuts.ts";

export function isThreadFindShortcut(event: ShortcutKeyEventLike & { readonly defaultPrevented: boolean }): boolean {
  if (event.defaultPrevented || isImeComposingEvent(event)) return false;
  const ctx = readDomShortcutContext(event, { confirmDialogActive: isConfirmDialogActive(), canStopTurn: false });
  if (ctx.inTerminal || ctx.inKeybindingCapture || ctx.hasOverlay || isBrowserSurfaceFocused()) return false;
  // GOAT 1 resolves with previewFocus over the whole right panel; file views elsewhere keep the key for files.find
  // (a text field there, such as the Files filter, would otherwise lose it to the thread).
  // A side chat in the right panel is a conversation of its own and finds in itself (useThreadFindShortcut).
  const focused = focusedElement(event);
  if (!focused?.closest("[data-side-chat-surface]") && focused?.closest("[data-preview-panel-mode], [data-file-view], [data-file-browser-panel]")) return false;
  return resolveKeybindingCommand(event, { platform: ctx.platform, terminalFocus: false, editableFocus: ctx.inEditable }) === "chat.find";
}

function focusedElement(event: Pick<ShortcutKeyEventLike, "target">): Element | null {
  const target = event.target;
  if (target instanceof Element) return target;
  return document.activeElement;
}

const SPLIT_PANE = "[data-split-thread-pane]";

/** The default rule: a conversation on its own takes the chord wherever focus is (stable, so the listener stays put). */
const anyFocus = (): boolean => true;

/** The split thread takes the chord when focus is in it or the bot chat beside it is inert (narrow takeover). */
export function splitPaneOwnsFind(focused: Element | null): boolean {
  return Boolean(focused?.closest(SPLIT_PANE)) || document.querySelector("[data-split-main][inert]") !== null;
}

/** Opens find on `threadId` (the timeline's thread key; null: no conversation on screen) on the find chord, when
 *  `owns` (given the focused element) accepts it. */
export function useThreadFindShortcut(threadId: string | null, owns: (focused: Element | null) => boolean = anyFocus): void {
  // ratchet-allow react-effect-hooks -- subscribes the window keydown listener for the find chord while this conversation is on screen
  useEffect(() => {
    if (threadId === null) return;
    const onKey = (event: KeyboardEvent) => {
      if (!owns(focusedElement(event)) || !isThreadFindShortcut(event)) return;
      event.preventDefault();
      // A side chat finds in itself, as GOAT 1's embedded side view does.
      openThreadFindForId(focusedElement(event)?.closest("[data-side-chat-surface]")?.getAttribute("data-side-chat-surface") || threadId);
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [threadId, owns]);
}

/** The bot chat's rule: everything its split thread does not own. */
export function botChatOwnsFind(focused: Element | null): boolean {
  return !splitPaneOwnsFind(focused);
}

