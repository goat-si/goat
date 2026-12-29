export function isTimelineScrollTarget(
  target: EventTarget | null,
  timeline: HTMLElement,
  deltaY: number,
  wheel?: Pick<WheelEvent, "deltaX" | "shiftKey">,
): boolean {
  if (!(target instanceof Element) || !timeline.contains(target) || deltaY === 0) return false;
  // Shift-wheel scrolls sideways; trackpads can add vertical noise to a horizontal swipe.
  if (wheel?.shiftKey || Math.abs(wheel?.deltaX ?? 0) > Math.abs(deltaY)) return false;

  for (
    let element: Element | null = target;
    element && element !== timeline;
    element = element.parentElement
  ) {
    const style = getComputedStyle(element);
    if (style.overflowY !== "auto" && style.overflowY !== "scroll") continue;

    const canScroll =
      deltaY < 0
        ? element.scrollTop > 0
        : element.scrollTop < element.scrollHeight - element.clientHeight;
    if (
      canScroll ||
      style.overscrollBehaviorY === "contain" ||
      style.overscrollBehaviorY === "none"
    ) {
      return false;
    }
  }
  return true;
}

import { observeResize } from "../../lib/observeResize";

// Sandboxed iframe gestures are invisible to the parent; only their chained scroll arrives.
export function createUpwardScrollDetector(initial: {
  top: number;
  height: number;
  viewportHeight?: number;
}) {
  let baseline = initial;
  return (next: {
    top: number;
    height: number;
    viewportHeight?: number;
    programmatic?: boolean;
    /**
     * A layout sample taken between scroll events (see observeTimelineLayout). It moves the
     * baseline only for changes no gesture makes, and leaves an upward move to the scroll event.
     */
    layout?: boolean;
  }) => {
    const viewportGrew =
      typeof next.viewportHeight === "number" &&
      typeof baseline.viewportHeight === "number" &&
      next.viewportHeight > baseline.viewportHeight;
    if (
      next.programmatic ||
      next.height < baseline.height ||
      viewportGrew ||
      next.top > baseline.top
    ) {
      baseline = next;
      return false;
    }
    if (!next.layout && next.top < baseline.top - 1) {
      baseline = next;
      return true;
    }
    // A slow scroll can move under a pixel per event; let those moves add up.
    baseline = {
      top: baseline.top,
      height: next.height,
      ...(next.viewportHeight !== undefined ? { viewportHeight: next.viewportHeight } : {}),
    };
    return false;
  };
}

/**
 * Samples the scroller's layout after layout-affecting DOM commits inside it and every size change.
 *
 * Content that shrinks below the viewport makes the browser clamp scrollTop at the next layout,
 * often forced inside the same commit, but the scroll event reporting that clamp waits for the
 * next rendering update. A commit in between can grow the content again (an older page prepended,
 * a streamed chunk), so the event alone shows an upward move with no shrink. A sample taken
 * after the shrinking commit records the clamp before that event arrives.
 *
 * Shares one MutationObserver and one ResizeObserver per scrollNode across callers (timelineViewport
 * and useTimelineEndPin), refreshes ResizeObserver when scrollNode.firstElementChild mounts or is
 * replaced, and restricts attribute observation to layout-affecting attributes so streaming
 * metadata/reveal/scrolling-flag flips never force synchronous reflows.
 */
interface SharedTimelineLayoutObserver {
  readonly listeners: Set<() => void>;
  readonly syncContent: () => void;
  readonly dispose: () => void;
}

const sharedLayoutObservers = new WeakMap<HTMLElement, SharedTimelineLayoutObserver>();
const LAYOUT_ATTRIBUTE_FILTER = ["style", "class", "hidden", "open"];

export function observeTimelineLayout(scrollNode: HTMLElement, sample: () => void): () => void {
  let shared = sharedLayoutObservers.get(scrollNode);
  if (!shared) {
    const listeners = new Set<() => void>();
    const notify = () => {
      for (const listener of listeners) listener();
    };
    let observedContent: Element | null = scrollNode.firstElementChild;
    let stopResize = observeResize(observedContent ? [scrollNode, observedContent] : scrollNode, notify);
    const syncContent = () => {
      const nextContent = scrollNode.firstElementChild;
      if (nextContent === observedContent) return;
      observedContent = nextContent;
      stopResize();
      stopResize = observeResize(observedContent ? [scrollNode, observedContent] : scrollNode, notify);
    };
    const mutations =
      typeof MutationObserver === "undefined"
        ? null
        : new MutationObserver(() => {
            syncContent();
            notify();
          });
    mutations?.observe(scrollNode, {
      attributes: true,
      attributeFilter: LAYOUT_ATTRIBUTE_FILTER,
      characterData: true,
      childList: true,
      subtree: true,
    });
    shared = {
      listeners,
      syncContent,
      dispose: () => {
        mutations?.disconnect();
        stopResize();
      },
    };
    sharedLayoutObservers.set(scrollNode, shared);
  } else {
    shared.syncContent();
  }
  shared.listeners.add(sample);
  const entry = shared;
  return () => {
    entry.listeners.delete(sample);
    if (entry.listeners.size === 0) {
      entry.dispose();
      if (sharedLayoutObservers.get(scrollNode) === entry) {
        sharedLayoutObservers.delete(scrollNode);
      }
    }
  };
}
