import { useLatestRef } from "../lib/useLatest.ts";
// Responsive narrow-viewport sidebar state (G23 Item C / Issue #2):
// Below 768px (`(max-width: 767px)`), the inline second sidebar auto-collapses without mutating the persisted
// desktop `ui.sidebarOpen` preference. Toggling the sidebar while narrow opens it as an overlay drawer dismissed
// by Escape, backdrop click, or toggling again; widening back >= 768px restores desktop `ui.sidebarOpen`.
import { useCallback, useEffect, useMemo, useState, useSyncExternalStore } from "react";
import { isImeComposingEvent } from "./ime.ts";

export const NARROW_VIEWPORT_QUERY = "(max-width: 767px)";

function subscribeTo(query: string) {
  return (onChange: () => void): (() => void) => {
    if (typeof window === "undefined" || typeof window.matchMedia !== "function") return () => {};
    const mql = window.matchMedia(query);
    mql.addEventListener("change", onChange);
    return () => mql.removeEventListener("change", onChange);
  };
}

function readQuery(query: string): boolean {
  if (typeof window === "undefined" || typeof window.matchMedia !== "function") return false;
  return window.matchMedia(query).matches;
}

/** `query` defaults to the 768px sidebar breakpoint; the bot's right panel passes its own (botPanelLayout.ts). */
export function useNarrowViewport(query: string = NARROW_VIEWPORT_QUERY): boolean {
  const subscribe = useMemo(() => subscribeTo(query), [query]);
  return useSyncExternalStore(subscribe, () => readQuery(query), () => false);
}

export interface ResponsiveSidebarState {
  readonly isNarrow: boolean;
  /** Desktop inline sidebar is open (`!isNarrow && desktopOpen`). */
  readonly inlineOpen: boolean;
  /** Narrow-window overlay drawer is open (`isNarrow && overlayOpen`). */
  readonly overlayOpen: boolean;
  /** Either inline or overlay sidebar is currently visible. */
  readonly effectiveOpen: boolean;
  /** The overlay was opened and not yet closed, including the render in which the window widens past it. */
  readonly overlayHeld: boolean;
  /** Toggles overlay when narrow, or persisted desktop `ui.sidebarOpen` when >= 768px. */
  readonly toggle: () => void;
  /** Opens the narrow overlay drawer without touching desktop preference. */
  readonly openOverlay: () => void;
  /** Closes the narrow overlay drawer without touching desktop `ui.sidebarOpen`. */
  readonly closeOverlay: () => void;
}

export function useResponsiveSidebar(
  desktopOpen: boolean,
  onToggleDesktop: () => void,
  /** Called when the window widens while the overlay is open (the bot's right panel stays open docked, P1-04.1). */
  onWidenFromOverlay?: () => void,
  options?: {
    /** Media query below which the overlay replaces the inline pane (default: the 768px sidebar breakpoint). */
    readonly query?: string;
    /** The overlay as a modal sheet (UX audit R13): focus moves into the element this selector finds, Tab stays inside
     * it, and closing it returns focus to what had it before. */
    readonly sheetSelector?: string;
  },
): ResponsiveSidebarState {
  const isNarrow = useNarrowViewport(options?.query);
  const sheetSelector = options?.sheetSelector ?? null;
  const [overlayOpen, setOverlayOpen] = useState(false);
  const crossing = useLatestRef({ overlayOpen, onWidenFromOverlay });

  // Crossing the 768px threshold in either direction resets transient overlay state while keeping desktopOpen intact.
  useEffect(() => {
    if (!isNarrow && crossing.current.overlayOpen) crossing.current.onWidenFromOverlay?.();
    setOverlayOpen(false);
  }, [isNarrow]);

  // Dismiss open overlay drawer on Escape. A modal sheet (UX audit R13) also takes focus, makes the rest of the app inert
  // (screen readers and focus cannot reach it; the scrim stays clickable to close), wraps Tab at its ends, and gives
  // focus back when it closes. Menus and dialogs portalled out of the sheet handle their own Tab and Escape.
  useEffect(() => {
    if (!isNarrow || !overlayOpen) return;
    const opener = document.activeElement instanceof HTMLElement ? document.activeElement : null;
    // Held once found: by the time the sheet closes its element no longer matches the selector.
    let sheetEl: HTMLElement | null = null;
    const sheet = () => (sheetEl = sheetEl ?? (sheetSelector === null ? null : document.querySelector<HTMLElement>(sheetSelector)));
    const inerted: HTMLElement[] = [];
    const frame = sheetSelector === null ? 0 : requestAnimationFrame(() => {
      const el = sheet();
      if (el === null) return;
      inerted.push(...inertAround(el));
      if (!el.contains(document.activeElement)) (focusablesIn(el)[0] ?? el).focus();
    });
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.defaultPrevented || isImeComposingEvent(event)) return;
      const el = sheet();
      const target = event.target instanceof Node ? event.target : null;
      // A key pressed in a portalled menu or dialog outside the sheet belongs to that layer.
      if (el !== null && target !== null && target !== document.body && !el.contains(target)) return;
      if (event.key === "Escape") {
        event.preventDefault();
        event.stopPropagation();
        setOverlayOpen(false);
        return;
      }
      if (event.key !== "Tab" || el === null) return;
      const all = focusablesIn(el);
      const active = document.activeElement;
      const first = all[0] ?? el;
      const last = all[all.length - 1] ?? el;
      if (!el.contains(active) || (event.shiftKey ? active === first || active === el : active === last)) {
        event.preventDefault();
        (event.shiftKey ? last : first).focus();
      }
    };
    // A click on the inert rest of the app lands on an ancestor of the sheet: it closes the sheet, as the panel toggle in
    // the top bar (now inert) did.
    const onPointerDown = (event: PointerEvent) => {
      const el = sheet();
      if (el !== null && event.target instanceof Node && event.target !== el && event.target.contains(el)) setOverlayOpen(false);
    };
    window.addEventListener("keydown", onKeyDown);
    if (sheetSelector !== null) window.addEventListener("pointerdown", onPointerDown);
    return () => {
      cancelAnimationFrame(frame);
      window.removeEventListener("keydown", onKeyDown);
      window.removeEventListener("pointerdown", onPointerDown);
      for (const node of inerted) node.inert = false;
      if (sheetSelector === null || opener === null || !opener.isConnected) return;
      const active = document.activeElement;
      const lost = active === null || active === document.body || active.getClientRects().length === 0;
      if (lost || sheetEl?.contains(active) === true) opener.focus();
    };
  }, [isNarrow, overlayOpen, sheetSelector]);

  const toggle = useCallback(() => {
    if (isNarrow) setOverlayOpen((open) => !open);
    else onToggleDesktop();
  }, [isNarrow, onToggleDesktop]);

  const openOverlay = useCallback(() => {
    if (isNarrow) setOverlayOpen(true);
  }, [isNarrow]);

  const closeOverlay = useCallback(() => {
    setOverlayOpen(false);
  }, []);

  const inlineOpen = !isNarrow && desktopOpen;
  const effectiveOverlayOpen = isNarrow && overlayOpen;

  return {
    isNarrow,
    inlineOpen,
    overlayOpen: effectiveOverlayOpen,
    effectiveOpen: inlineOpen || effectiveOverlayOpen,
    overlayHeld: overlayOpen,
    toggle,
    openOverlay,
    closeOverlay,
  };
}

const FOCUSABLE = 'a[href], button:not([disabled]), input:not([disabled]), select:not([disabled]), textarea:not([disabled]), [tabindex]:not([tabindex="-1"])';

/** The sheet's tab stops in order: rendered, not inert and in the tab order (a roving tablist's other tabs have tabindex -1). */
function focusablesIn(root: HTMLElement): HTMLElement[] {
  return [...root.querySelectorAll<HTMLElement>(FOCUSABLE)].filter((el) => el.tabIndex >= 0 && el.getClientRects().length > 0 && !el.closest("[inert]"));
}

/** Makes every element beside the sheet's ancestors inert inside the app root and returns what it changed. Left live: the
 * elements directly under body (the shared popup root `[data-v1-portal]` where menus, confirm dialogs and toasts mount,
 * and other portals), live regions (announcements keep reaching screen readers), the scrim (a click on it closes the
 * sheet) and elements already inert (left to whoever made them so). */
function inertAround(sheet: HTMLElement): HTMLElement[] {
  const changed: HTMLElement[] = [];
  for (let node: HTMLElement = sheet; node.parentElement !== null && node.parentElement !== document.body; node = node.parentElement) {
    for (const sibling of node.parentElement.children) {
      if (sibling === node || !(sibling instanceof HTMLElement) || sibling.inert) continue;
      if (sibling.hasAttribute("data-right-panel-scrim") || sibling.hasAttribute("aria-live")) continue;
      if (sibling.matches('[role="status"], [role="alert"], [role="log"], script, style')) continue;
      sibling.inert = true;
      changed.push(sibling);
    }
  }
  return changed;
}
