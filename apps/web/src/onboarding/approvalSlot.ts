// Where the cards that approve a new computer are drawn. They float in a corner; a dialog that asks for such an approval
// gives them a place inside itself, because the corner is behind its backdrop and outside its focus. The docks stay mounted
// where they are and only draw elsewhere, so an answer on its way or an Undo that still runs is never lost.
import { useSyncExternalStore } from "react";
import { isImeComposingEvent } from "../ui-state/ime.ts";

let slot: HTMLElement | null = null;
const listeners = new Set<() => void>();

function setSlot(next: HTMLElement | null): void {
  slot = next;
  for (const listener of [...listeners]) listener();
}

/** The ref of the place. React sends key events along the component tree, so Escape in a card closes the dialog here. */
export function approvalSlotRef(node: HTMLElement | null) {
  if (node === null) return undefined;
  const onKeyDown = (event: KeyboardEvent) => {
    if (event.key !== "Escape" || isImeComposingEvent(event)) return;
    event.stopPropagation();
    node.closest("[role=dialog]")?.querySelector<HTMLButtonElement>("[data-recovery-close]")?.click();
  };
  node.addEventListener("keydown", onKeyDown);
  setSlot(node);
  return () => {
    node.removeEventListener("keydown", onKeyDown);
    if (slot === node) setSlot(null);
  };
}

const subscribe = (listener: () => void) => {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
};
const read = () => slot;

export const useApprovalSlot = (): HTMLElement | null => useSyncExternalStore(subscribe, read, () => null);

/** How a dock lies inside the slot. */
export const IN_SLOT = { display: "flex", flexDirection: "column", gap: 12, marginTop: 14 } as const;
