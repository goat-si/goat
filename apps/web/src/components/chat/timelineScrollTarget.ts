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
 * Samples the scroller's layout after every DOM commit inside it and every size change.
 *
 * Content that shrinks below the viewport makes the browser clamp scrollTop at the next layout,
 * often forced inside the same commit, but the scroll event reporting that clamp waits for the
 * next rendering update. A commit in between can grow the content again (an older page prepended,
 * a streamed chunk), so the event alone shows an upward move with no shrink. A sample taken
 * after the shrinking commit records the clamp before that event arrives.
 */
export function observeTimelineLayout(scrollNode: HTMLElement, sample: () => void): () => void {
  const mutations =
    typeof MutationObserver === "undefined" ? null : new MutationObserver(() => sample());
  mutations?.observe(scrollNode, {
    attributes: true,
    characterData: true,
    childList: true,
    subtree: true,
  });
  const content = scrollNode.firstElementChild;
  const stopResize = observeResize(content ? [scrollNode, content] : scrollNode, sample);
  return () => {
    mutations?.disconnect();
    stopResize();
  };
}
