// Responsive narrow-viewport sidebar state (G23 Item C / Issue #2):
// Below 768px (`(max-width: 767px)`), the inline second sidebar auto-collapses without mutating the persisted
// desktop `ui.sidebarOpen` preference. Toggling the sidebar while narrow opens it as an overlay drawer dismissed
// by Escape, backdrop click, or toggling again; widening back >= 768px restores desktop `ui.sidebarOpen`.
import { useCallback, useEffect, useRef, useState, useSyncExternalStore } from "react";
import { isImeComposingEvent } from "./ime.ts";

export const NARROW_VIEWPORT_QUERY = "(max-width: 767px)";

function subscribeNarrow(onChange: () => void): () => void {
  if (typeof window === "undefined" || typeof window.matchMedia !== "function") return () => {};
  const mql = window.matchMedia(NARROW_VIEWPORT_QUERY);
  mql.addEventListener("change", onChange);
  return () => mql.removeEventListener("change", onChange);
}

function readNarrow(): boolean {
  if (typeof window === "undefined" || typeof window.matchMedia !== "function") return false;
  return window.matchMedia(NARROW_VIEWPORT_QUERY).matches;
}

export function useNarrowViewport(): boolean {
  return useSyncExternalStore(subscribeNarrow, readNarrow, () => false);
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
): ResponsiveSidebarState {
  const isNarrow = useNarrowViewport();
  const [overlayOpen, setOverlayOpen] = useState(false);
  const crossing = useRef({ overlayOpen, onWidenFromOverlay });
  crossing.current = { overlayOpen, onWidenFromOverlay };

  // Crossing the 768px threshold in either direction resets transient overlay state while keeping desktopOpen intact.
  useEffect(() => {
    if (!isNarrow && crossing.current.overlayOpen) crossing.current.onWidenFromOverlay?.();
    setOverlayOpen(false);
  }, [isNarrow]);

  // Dismiss open overlay drawer on Escape.
  useEffect(() => {
    if (!isNarrow || !overlayOpen) return;
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.defaultPrevented || isImeComposingEvent(event)) return;
      if (event.key === "Escape") {
        event.preventDefault();
        event.stopPropagation();
        setOverlayOpen(false);
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [isNarrow, overlayOpen]);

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
