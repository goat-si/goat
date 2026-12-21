// Seam (lane F, wp7 / message markdown): replaces v1 apps/web/src/contextMenuSource.ts @916b5cc.
// GOAT 2 uses the styled DOM context menu fallback (contextMenuFallback.ts); openContextMenuFromKeyboard is v1's (contextMenuSource.ts:31-50).
// Listed in docs/PROVENANCE.md (v1 bridge table).
import type { ContextMenuShow, ContextMenuSource } from "@goat2/contracts";
import { showContextMenuFallback } from "./contextMenuFallback.ts";

const keyboardContextMenus = new WeakSet<Event>();

type ContextMenuEvent = Pick<MouseEvent, "type" | "button" | "detail"> & {
  readonly nativeEvent?: Event;
};

export function contextMenuForEvent(event: ContextMenuEvent): ContextMenuShow | undefined {
  if (typeof document === "undefined") return undefined;
  const rawEvent = event.nativeEvent ?? (event as unknown as Event);
  const source: ContextMenuSource =
    (typeof Event !== "undefined" && rawEvent instanceof Event && keyboardContextMenus.has(rawEvent)) ||
    (event.type === "contextmenu" && event.button === 0 && event.detail === 0)
      ? "keyboard"
      : "mouse";
  return (items, position, explicitSource) =>
    showContextMenuFallback(items, position, explicitSource ?? source);
}

export function openContextMenuFromKeyboard(
  event: Pick<KeyboardEvent, "key" | "shiftKey" | "preventDefault"> & {
    readonly currentTarget: Element;
  },
): void {
  if (event.key !== "ContextMenu" && !(event.shiftKey && event.key === "F10")) return;
  event.preventDefault();
  const bounds = event.currentTarget.getBoundingClientRect();
  const menu = new MouseEvent("contextmenu", {
    bubbles: true,
    cancelable: true,
    clientX: bounds.left,
    clientY: bounds.bottom,
  });
  keyboardContextMenus.add(menu);
  event.currentTarget.dispatchEvent(menu);
}
