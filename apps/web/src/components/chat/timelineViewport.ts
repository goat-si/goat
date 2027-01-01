import { useSyncExternalStore } from "react";
import { registerCommands } from "../../shortcuts/dispatcher";
import {
  eventPathContainsSelector,
  TYPE_TO_FOCUS_EDITABLE_SELECTOR,
  TYPE_TO_FOCUS_FLOATING_LAYER_SELECTOR,
} from "./composerFocusRedirect";
import { resolveTimelineIsAtEnd } from "./MessagesTimeline.logic";
import {
  createUpwardScrollDetector,
  isTimelineScrollTarget,
  observeTimelineLayout,
} from "./timelineScrollTarget";

/**
 * Which thread the mounted timeline list opened on. LegendList's
 * initialScrollAtEnd only measures for that thread; once the same list shows
 * another thread the opening no longer applies, even if it later returns.
 */
export type TimelineListOpening =
  | { readonly mounted: false }
  | { readonly mounted: true; readonly identity: string | null };

export function nextListOpening(
  current: TimelineListOpening,
  listMounted: boolean,
  identity: string,
): TimelineListOpening {
  if (!listMounted) return current.mounted ? { mounted: false } : current;
  if (!current.mounted) return { mounted: true, identity };
  if (current.identity !== null && current.identity !== identity) {
    return { mounted: true, identity: null };
  }
  return current;
}

export type TimelineScrollDirection = "up" | "down";

/**
 * One user attempt to move the timeline. Gestures come from the viewport's own
 * listeners; "command" is a UI action that is about to move it (minimap,
 * citation, composer page keys, scroll to end).
 */
export type TimelineNavigation =
  | { readonly source: "wheel"; readonly direction: TimelineScrollDirection }
  | { readonly source: "touch" }
  | { readonly source: "pointer"; readonly onScrollbar: boolean }
  | { readonly source: "key"; readonly key: string; readonly direction: TimelineScrollDirection }
  | { readonly source: "scroll" }
  | { readonly source: "command"; readonly releasesFollow: boolean };

export interface TimelineViewport {
  readonly scrollNode: HTMLElement;
  /** Every consumer hears the same navigation, in subscription order. */
  readonly subscribe: (listener: (navigation: TimelineNavigation) => void) => () => void;
  readonly navigate: (options: { readonly releasesFollow: boolean }) => void;
  /**
   * Marks our own scrolling (anchoring a turn, restoring a position) so the
   * upward scroll it causes is not read as the user's. Returns the release.
   */
  readonly holdProgrammaticScroll: () => () => void;
  /** Follow announces letting go, so the list can remember it is reading history. */
  readonly followReleased: () => void;
  readonly onFollowReleased: (listener: () => void) => () => void;
  /** Re-seeds upward-scroll detection after LegendList adjusts scrollTop itself. */
  readonly resetScrollBaseline?: () => void;
  /** True while the reader is dragging to select or holding selected text inside the timeline. */
  readonly isSelectionActive?: () => boolean;
  readonly onSelectionActiveChange?: (listener: (active: boolean) => void) => () => void;
}

const UP_KEYS = new Set(["PageUp", "Home", "ArrowUp"]);
const DOWN_KEYS = new Set(["PageDown", "End", "ArrowDown", " "]);
// Wide enough for an overlay scrollbar, which takes no layout space (macOS Firefox).
const SCROLLBAR_HIT_PX = 16;
const SELECTION_DRAG_THRESHOLD_PX = 3;

export function hasActiveTimelineSelection(scrollNode: HTMLElement | null): boolean {
  if (!scrollNode) return false;
  const view = scrollNode.ownerDocument?.defaultView ?? (typeof window !== "undefined" ? window : null);
  const selection = view?.getSelection?.();
  if (!selection || selection.isCollapsed || selection.rangeCount === 0) return false;
  for (let index = 0; index < selection.rangeCount; index += 1) {
    const range = selection.getRangeAt(index);
    if (range.collapsed) continue;
    if (scrollNode.contains(range.startContainer) || scrollNode.contains(range.endContainer)) {
      return true;
    }
  }
  return false;
}

/**
 * Owns the timeline scroll node's input listeners for as long as the node is
 * mounted, and turns them into one navigation signal.
 */
export function attachTimelineViewport(scrollNode: HTMLElement): TimelineViewport & {
  readonly dispose: () => void;
} {
  const listeners = new Set<(navigation: TimelineNavigation) => void>();
  const followReleasedListeners = new Set<() => void>();
  const selectionActiveListeners = new Set<(active: boolean) => void>();
  let programmaticHolds = 0;
  let dragOrigin: { x: number; y: number } | null = null;
  let pointerSelecting = false;
  let selectionActive = hasActiveTimelineSelection(scrollNode);
  const syncSelectionActive = () => {
    const next = pointerSelecting || hasActiveTimelineSelection(scrollNode);
    if (next === selectionActive) return;
    selectionActive = next;
    for (const listener of selectionActiveListeners) listener(next);
  };
  const emit = (navigation: TimelineNavigation) => {
    for (const listener of listeners) listener(navigation);
  };
  const handleWheel = (event: WheelEvent) => {
    if (event.ctrlKey || !isTimelineScrollTarget(event.target, scrollNode, event.deltaY, event))
      return;
    emit({ source: "wheel", direction: event.deltaY < 0 ? "up" : "down" });
  };
  const handleTouchMove = () => emit({ source: "touch" });
  // Scrollbar drags produce no wheel/touch events. The scroll node's own padding
  // also targets it, so only a press at its trailing edge counts.
  const handlePointerDown = (event: PointerEvent) => {
    const onScrollbar =
      event.target === scrollNode &&
      scrollNode.getBoundingClientRect().right - event.clientX <=
        Math.max(SCROLLBAR_HIT_PX, scrollNode.offsetWidth - scrollNode.clientWidth);
    if (!onScrollbar && event.button === 0) {
      dragOrigin = { x: event.clientX, y: event.clientY };
    }
    emit({ source: "pointer", onScrollbar });
  };
  const handlePointerMove = (event: PointerEvent) => {
    if (dragOrigin === null || pointerSelecting) return;
    if ((event.buttons & 1) === 0) {
      dragOrigin = null;
      return;
    }
    if (Math.hypot(event.clientX - dragOrigin.x, event.clientY - dragOrigin.y) >= SELECTION_DRAG_THRESHOLD_PX) {
      pointerSelecting = true;
      syncSelectionActive();
    }
  };
  const handlePointerEnd = () => {
    if (dragOrigin === null && !pointerSelecting) return;
    dragOrigin = null;
    pointerSelecting = false;
    syncSelectionActive();
  };
  const handleSelectionChange = () => {
    syncSelectionActive();
  };
  // Clicking message text can leave DOM focus on body, and keyboard scrolling
  // bypasses wheel and pointer events, so scroll keys are heard app-wide.
  const handleKeyDown = (event: KeyboardEvent, consumed: boolean) => {
    const direction = UP_KEYS.has(event.key) ? "up" : DOWN_KEYS.has(event.key) ? "down" : null;
    if (
      direction === null ||
      consumed ||
      !(event.target instanceof Node) ||
      (!scrollNode.contains(event.target) &&
        event.target !== document.body &&
        event.target !== document.documentElement) ||
      event.isComposing ||
      event.altKey ||
      event.ctrlKey ||
      event.metaKey ||
      event.shiftKey ||
      eventPathContainsSelector(event, TYPE_TO_FOCUS_EDITABLE_SELECTOR) ||
      document.querySelector(TYPE_TO_FOCUS_FLOATING_LAYER_SELECTOR) ||
      (scrollNode.contains(event.target) &&
        !isTimelineScrollTarget(event.target, scrollNode, direction === "up" ? -1 : 1))
    ) {
      return;
    }
    emit({ source: "key", key: event.key, direction });
  };
  // Input inside an embedded frame reaches none of the listeners above, but
  // its scroll still chains out to the timeline.
  const measuredPosition = () => ({
    top: scrollNode.scrollTop,
    height: scrollNode.scrollHeight,
    viewportHeight: scrollNode.clientHeight,
  });
  let scrolledUp = createUpwardScrollDetector(measuredPosition());
  const handleScroll = () => {
    if (
      scrolledUp({
        ...measuredPosition(),
        programmatic: programmaticHolds > 0,
      }) &&
      // LegendList updates its scroll state on the next animation frame.
      resolveTimelineIsAtEnd({
        contentLength: scrollNode.scrollHeight,
        scroll: scrollNode.scrollTop,
        scrollLength: scrollNode.clientHeight,
      }) === false
    ) {
      emit({ source: "scroll" });
    }
  };
  // A clamp's scroll event can arrive after later growth hides the shrink that caused it.
  const stopObservingLayout = observeTimelineLayout(scrollNode, () => {
    scrolledUp({ ...measuredPosition(), programmatic: programmaticHolds > 0, layout: true });
  });
  scrollNode.addEventListener("scroll", handleScroll, { passive: true });
  scrollNode.addEventListener("wheel", handleWheel, { passive: true });
  scrollNode.addEventListener("touchmove", handleTouchMove, { passive: true });
  scrollNode.addEventListener("pointerdown", handlePointerDown, { passive: true });
  window.addEventListener("pointermove", handlePointerMove, { passive: true });
  window.addEventListener("pointerup", handlePointerEnd, { passive: true });
  window.addEventListener("pointercancel", handlePointerEnd, { passive: true });
  window.addEventListener("blur", handlePointerEnd);
  document.addEventListener("selectionchange", handleSelectionChange);
  const unregisterKeyDown = registerCommands({}, { observe: handleKeyDown });
  return {
    scrollNode,
    subscribe: (listener) => {
      listeners.add(listener);
      return () => listeners.delete(listener);
    },
    navigate: ({ releasesFollow }) => emit({ source: "command", releasesFollow }),
    holdProgrammaticScroll: () => {
      programmaticHolds += 1;
      let released = false;
      return () => {
        if (released) return;
        released = true;
        programmaticHolds -= 1;
      };
    },
    followReleased: () => {
      for (const listener of followReleasedListeners) listener();
    },
    onFollowReleased: (listener) => {
      followReleasedListeners.add(listener);
      return () => followReleasedListeners.delete(listener);
    },
    resetScrollBaseline: () => {
      scrolledUp = createUpwardScrollDetector(measuredPosition());
    },
    isSelectionActive: () => selectionActive,
    onSelectionActiveChange: (listener) => {
      selectionActiveListeners.add(listener);
      return () => selectionActiveListeners.delete(listener);
    },
    dispose: () => {
      listeners.clear();
      followReleasedListeners.clear();
      selectionActiveListeners.clear();
      stopObservingLayout();
      scrollNode.removeEventListener("scroll", handleScroll);
      scrollNode.removeEventListener("wheel", handleWheel);
      scrollNode.removeEventListener("touchmove", handleTouchMove);
      scrollNode.removeEventListener("pointerdown", handlePointerDown);
      window.removeEventListener("pointermove", handlePointerMove);
      window.removeEventListener("pointerup", handlePointerEnd);
      window.removeEventListener("pointercancel", handlePointerEnd);
      window.removeEventListener("blur", handlePointerEnd);
      document.removeEventListener("selectionchange", handleSelectionChange);
      unregisterKeyDown();
    },
  };
}

/**
 * Whether a navigation can carry the viewport away from the live edge. A spurious
 * release while pinned never re-arms, so streaming stops following. Downward input
 * counts only outside the end band: streaming growth makes isAtEnd flicker false
 * for a frame, and a gesture then must not release follow.
 */
export function navigationReleasesFollow(
  navigation: TimelineNavigation,
  viewport: { readonly contentScrollsUp: () => boolean; readonly awayFromEnd: () => boolean },
): boolean {
  switch (navigation.source) {
    case "wheel":
      return navigation.direction === "up" && viewport.contentScrollsUp();
    case "key":
      return navigation.direction === "up" ? viewport.contentScrollsUp() : viewport.awayFromEnd();
    case "pointer":
      return navigation.onScrollbar ? viewport.contentScrollsUp() : viewport.awayFromEnd();
    case "touch":
      // Touch direction is not observable; an upward flick leaves the end
      // band within its first few events.
      return viewport.awayFromEnd();
    case "scroll":
      return true;
    case "command":
      return navigation.releasesFollow;
  }
}

/**
 * Whether the timeline keeps the live end in view. An anchored new turn is
 * following with an anchor present (the anchor lives with the thread's
 * timeline state). `atEnd` only matters once released: while following, the
 * list is at its end by definition.
 */
export type TimelineFollow =
  | { readonly mode: "following" }
  | { readonly mode: "released"; readonly atEnd: boolean };

export type TimelineFollowEvent =
  | { readonly type: "navigated" }
  | { readonly type: "followEnd" }
  | { readonly type: "reachedEnd" }
  | { readonly type: "leftEnd" };

export const FOLLOWING: TimelineFollow = { mode: "following" };

export function useTimelineViewportSelection(viewport: TimelineViewport | null): boolean {
  return useSyncExternalStore(
    (listener) => viewport?.onSelectionActiveChange?.(listener) ?? (() => {}),
    () => viewport?.isSelectionActive?.() ?? false,
    () => false,
  );
}

export function shouldPreserveTimelineReadingPosition(options: {
  readonly liveFollowEnabled: boolean;
  readonly selectionActive: boolean;
  readonly anchoredEndSpace: unknown;
  readonly findActive: boolean;
  readonly citationPositioning: boolean;
  readonly restoringThreadPosition: boolean;
}): boolean {
  return (
    (!options.liveFollowEnabled || options.selectionActive) &&
    !options.anchoredEndSpace &&
    !options.findActive &&
    !options.citationPositioning &&
    !options.restoringThreadPosition
  );
}

export function resolveTimelineEndMaintenance<TSmooth, TInstant>(options: {
  readonly citationPositioning: boolean;
  readonly restoringThreadPosition: boolean;
  readonly rememberedAtEnd: boolean | undefined;
  readonly anchoredEndSpace: unknown;
  readonly liveFollowEnabled: boolean;
  readonly selectionActive: boolean;
  readonly fullscreenAppRowId: string | null;
  readonly disclosureToggleSettling: boolean;
  readonly isWorking: boolean;
  readonly syncing: boolean;
  readonly prefersReducedMotion: unknown;
  readonly settlingListIdentity: string | null;
  readonly smooth: TSmooth;
  readonly instant: TInstant;
}): false | TSmooth | TInstant {
  if (
    options.citationPositioning ||
    (options.restoringThreadPosition && options.rememberedAtEnd === false) ||
    options.anchoredEndSpace ||
    !options.liveFollowEnabled ||
    options.selectionActive ||
    options.fullscreenAppRowId !== null ||
    options.disclosureToggleSettling
  ) {
    return false;
  }
  return options.isWorking &&
    !options.syncing &&
    !options.prefersReducedMotion &&
    options.settlingListIdentity === null
    ? options.smooth
    : options.instant;
}

export function initialTimelineFollow(followEnd: boolean): TimelineFollow {
  return followEnd ? FOLLOWING : { mode: "released", atEnd: false };
}

export function transitionTimelineFollow(
  state: TimelineFollow,
  event: TimelineFollowEvent,
): TimelineFollow {
  switch (event.type) {
    case "navigated":
      return state.mode === "released" ? state : { mode: "released", atEnd: true };
    case "followEnd":
      return FOLLOWING;
    case "reachedEnd":
      // Navigating away while still at the end stays released until the list
      // reports leaving and returning, so a scroll key at the end cannot re-arm.
      return state.mode === "released" && !state.atEnd ? FOLLOWING : state;
    case "leftEnd":
      // While following, the list leaves the end band for a frame on every
      // streamed chunk before the follow scroll catches up.
      return state.mode === "released" && state.atEnd ? { mode: "released", atEnd: false } : state;
  }
}
