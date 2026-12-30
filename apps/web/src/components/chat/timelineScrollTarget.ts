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
    /** Between scroll events, adjust the baseline only for layout changes a gesture cannot cause. */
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

/** Shrinking content can clamp scrollTop before the scroll event, and intervening growth can hide the shrink. Sample
 * each layout change with shared observers and ignore metadata changes to avoid forced reflows during streaming. */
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
