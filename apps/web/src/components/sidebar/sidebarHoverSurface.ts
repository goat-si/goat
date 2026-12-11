// GOAT 2 seam (no v1 counterpart): the thread sidebar shows one floating hover surface at a time. A row whose live
// space preview card (goat2/preview/SidebarThreadHoverPreview.tsx) is open or about to open owns the row's hover: the
// row's details tooltip stays disabled (Base UI hides a disabled tooltip in the same render), and the card closes as
// soon as the pointer or keyboard focus reaches any other sidebar hover target (a control tooltip in the row, another
// row), a scroller holding the row scrolls, or the window loses focus, so a card never lingers next to a tooltip or a
// row it no longer fits.
import { useSyncExternalStore } from "react";

export interface SidebarHoverPreviewClaim {
  /** The row's scoped thread key, as on its [data-sidebar-row]. */
  readonly rowKey: string;
  readonly row: () => HTMLElement | null;
  readonly card: () => HTMLElement | null;
  readonly close: () => void;
}

let owner: SidebarHoverPreviewClaim | null = null;
const listeners = new Set<() => void>();

function subscribe(listener: () => void): () => void {
  listeners.add(listener);
  return () => listeners.delete(listener);
}

function emit(): void {
  for (const listener of listeners) listener();
}

const TOOLTIP_TRIGGER = '[data-slot="tooltip-trigger"]';
// The pointer crosses the sidebar's resize edge (a hint tooltip trigger) on its way from the row to the card beside it.
const BRIDGE = "[data-resize-handle]";

/** True when `target` is a control inside `row` that opens its own tooltip (a status icon, Mark done, Unpin, ...). */
export function isSidebarRowControlTarget(target: EventTarget | null, row: HTMLElement | null): boolean {
  if (!row || !(target instanceof Element)) return false;
  const trigger = target.closest(TOOLTIP_TRIGGER);
  return trigger !== null && trigger !== row && row.contains(trigger) && !trigger.hasAttribute("data-sidebar-row");
}

/** True when the pointer over `target` starts another sidebar hover surface than the owner's card. */
function startsOtherSurface(target: EventTarget | null, claim: SidebarHoverPreviewClaim): boolean {
  if (!(target instanceof Element)) return false;
  if (claim.card()?.contains(target)) return false;
  const row = claim.row();
  if (isSidebarRowControlTarget(target, row)) return true;
  const otherRow = target.closest("[data-sidebar-row]");
  if (otherRow !== null && otherRow !== row) return true;
  if (target.closest(BRIDGE) !== null) return false;
  const trigger = target.closest(TOOLTIP_TRIGGER);
  return trigger !== null && trigger !== row && !(row?.contains(trigger) ?? false);
}

function onPointerOrFocus(event: Event): void {
  if (owner && startsOtherSurface(event.target, owner)) owner.close();
}

function onScroll(event: Event): void {
  if (!owner) return;
  // Only a scroll that moves the row (the sidebar list or the page) leaves the card beside nothing; the timeline
  // scrolling while an agent streams does not.
  const scrolled = event.target;
  const row = owner.row();
  if (scrolled === document || (scrolled instanceof Node && row !== null && scrolled.contains(row))) owner.close();
}

function onWindowBlur(): void {
  owner?.close();
}

function listen(on: boolean): void {
  if (typeof window === "undefined") return;
  if (on) {
    document.addEventListener("pointerover", onPointerOrFocus, true);
    document.addEventListener("focusin", onPointerOrFocus, true);
    document.addEventListener("scroll", onScroll, true);
    window.addEventListener("blur", onWindowBlur);
  } else {
    document.removeEventListener("pointerover", onPointerOrFocus, true);
    document.removeEventListener("focusin", onPointerOrFocus, true);
    document.removeEventListener("scroll", onScroll, true);
    window.removeEventListener("blur", onWindowBlur);
  }
}

/** Makes `claim` the sidebar's hover surface owner; a previous owner's card closes first. */
export function claimSidebarHoverPreview(claim: SidebarHoverPreviewClaim): void {
  const previous = owner;
  if (previous?.rowKey === claim.rowKey) {
    owner = claim;
    return;
  }
  if (previous) previous.close();
  if (owner === null) listen(true);
  owner = claim;
  emit();
}

/** Gives up the hover ownership `rowKey` holds, if it still holds it. */
export function releaseSidebarHoverPreview(rowKey: string): void {
  if (owner?.rowKey !== rowKey) return;
  owner = null;
  listen(false);
  emit();
}

/** True while the row's own space preview card owns its hover (its details tooltip then stays closed). */
export function useSidebarHoverPreviewOwnsRow(rowKey: string): boolean {
  return useSyncExternalStore(subscribe, () => owner?.rowKey === rowKey, () => false);
}
