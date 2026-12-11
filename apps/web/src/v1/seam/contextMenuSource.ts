// Seam (lane F, wp7 / message markdown): replaces v1 apps/web/src/contextMenuSource.ts @916b5cc. GOAT 2 has no native context menu bridge (v1 returns undefined without one); openContextMenuFromKeyboard is v1's (contextMenuSource.ts:31-50).
// Listed in docs/PROVENANCE.md (v1 bridge table).
import type { ContextMenuShow } from "@goat2/contracts";

const keyboardContextMenus = new WeakSet<Event>();

type ContextMenuEvent = Pick<MouseEvent, "type" | "button" | "detail"> & {
  readonly nativeEvent?: Event;
};

export function contextMenuForEvent(_event: ContextMenuEvent): ContextMenuShow | undefined {
  return undefined;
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
