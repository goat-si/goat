// The Escape stack (W4-3): which layer owns one Escape press, strongest first. Exactly one layer answers; the layer that
// answers consumes the key (preventDefault, so the bubble-phase daily shortcuts never see it, and stopPropagation).
//
//   0 IME composition     an open composition ends; nothing else answers (isImeComposingEvent, isComposingKeyEvent)
//   1 emergency stop      Cmd/Ctrl+. and Cmd/Ctrl+Shift+Escape halt computer use from anywhere, an editor included
//                         (cua/escapeCoordinator.ts, window capture). Bare Escape never stops automation (#4688).
//   2 modal               the topmost dialog closes (MODAL_SELECTOR)
//   3 popover             a menu, popover, picker or trigger menu closes (POPOVER_SELECTOR; ContextUsageRing,
//                         ModelChip, OpenInPicker, ComposerStashControls and Base UI popups each consume the key)
//   4 inline interaction  voice recording, ThreadFind, BrowserFindBar or a citation highlight is cancelled
//   5 preview session     the expanded PreviewSessionStack card collapses (escapeCoordinator overlayPanel tier)
//   6 request dock        the expanded ComposerBannerStack collapses; Escape never answers an ask or denies an approval
//   7 narrow drawer       the narrow viewport's sidebar drawer closes (useNarrowViewport)
//   8 stop turn           the running turn stops (shortcuts.ts resolveDailyShortcut, window bubble), only when no
//                         layer above owns the key: the event is not consumed and openEscapeOwner finds nothing open
//
// Tiers 2 and 3 are found in the DOM: the selectors below are the one list every layer under them checks.

/** Tier 2: a dialog. */
export const MODAL_SELECTOR = [
  '[role="dialog"]',
  '[role="alertdialog"]',
  '[aria-modal="true"]',
  '[data-slot="dialog-popup"]',
  '[data-slot="alert-dialog-popup"]',
  '[data-slot="command-dialog-popup"]',
].join(",");

/** Tier 3: a menu, popover, picker or trigger menu. Every Base UI popup counts (`data-slot="*-popup"`), except the ones
 * NON_BLOCKING_SELECTOR names, which never take the keyboard. */
export const POPOVER_SELECTOR = [
  '[role="menu"]',
  '[role="listbox"][aria-modal="true"]',
  '[data-slot$="-popup"]',
  '[data-composer-trigger-menu="true"]',
  "[data-model-chip-popup]",
  "[data-context-usage-popover]",
].join(",");

export const ESCAPE_OWNER_SELECTOR = MODAL_SELECTOR + "," + POPOVER_SELECTOR;

/** Shown but never an Escape owner: hover hints, toasts, and the narrow sidebar sheet (tier 7 handles it). */
const NON_BLOCKING_SELECTOR = [
  "[hidden]",
  "[data-closed]",
  '[data-slot="sheet-popup"]',
  '[data-slot="toast-popup"]',
  '[data-slot="toast-viewport"]',
  '[data-slot="toast-viewport-anchored"]',
  '[data-slot="tooltip-popup"]',
  '[data-slot="preview-card-popup"]',
  '[role="tooltip"]',
].join(",");

/** Whether an element matching an owner selector is hidden, closing or a hint that never owns Escape. */
export function isNonBlockingOverlay(el: Element): boolean {
  return typeof el.closest === "function" && el.closest(NON_BLOCKING_SELECTOR) !== null;
}

export type EscapeOwnerTier = "modal" | "popover";

/** The strongest open layer above the page that owns Escape (tier 2 before tier 3), or null. */
export function openEscapeOwner(doc: Document | null = typeof document !== "undefined" ? document : null): EscapeOwnerTier | null {
  if (!doc || typeof doc.querySelectorAll !== "function") return null;
  let popover = false;
  for (const el of doc.querySelectorAll(ESCAPE_OWNER_SELECTOR)) {
    if (isNonBlockingOverlay(el)) continue;
    if (el.matches(MODAL_SELECTOR)) return "modal";
    popover = true;
  }
  return popover ? "popover" : null;
}

/** Whether a layer at tier 2 or 3 owns this Escape: the key comes from inside one, or one is open. */
export function escapeOwnedAbove(target: EventTarget | null, doc?: Document | null): boolean {
  if (target instanceof Element) {
    const owner = target.closest(ESCAPE_OWNER_SELECTOR);
    if (owner !== null && !isNonBlockingOverlay(owner)) return true;
  }
  return openEscapeOwner(doc) !== null;
}

/** A layer that answered Escape takes it: lower layers (stop turn among them) never see it. */
export function consumeEscape(event: Pick<Event, "preventDefault" | "stopPropagation">): void {
  event.preventDefault();
  event.stopPropagation();
}

// Stop the run shown by the focused composer. Its run feed can be ahead of the sidebar card.
export const composerStopActions = new WeakMap<Element, () => void>();
