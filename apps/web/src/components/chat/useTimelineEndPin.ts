import type { LegendListRef } from "@legendapp/list/react";
import { useEffect, type RefObject } from "react";
import { observeResize } from "../../lib/observeResize";
import { createUpwardScrollDetector, observeTimelineLayout } from "./timelineScrollTarget";
import type { TimelineViewport } from "./timelineViewport";

/** Simultaneous growth above and at the end can exceed LegendList's follow threshold.
 * Pin to the measured end before paint after content or viewport resizes. */
export function useTimelineEndPin({
  listRef,
  scrollNode,
  viewport,
  enabled,
  smooth,
}: {
  readonly listRef: RefObject<LegendListRef | null>;
  readonly scrollNode: HTMLElement | null;
  readonly viewport?: Pick<TimelineViewport, "onFollowReleased" | "resetScrollBaseline"> | null;
  /** True exactly when the list maintains its end, so every opt-out still applies. */
  readonly enabled: boolean;
  /** Animated follow glides to an end within one viewport; only a lost end jumps. */
  readonly smooth: boolean;
}) {
  useEffect(() => {
    const content = scrollNode?.firstElementChild;
    if (!scrollNode || !content || !enabled) return;
    // Release the pin synchronously on upward navigation so a resize cannot snap back before React commits.
    let released = false;
    let followReleased = false;
    const stopFollowReleased = viewport?.onFollowReleased(() => {
      followReleased = true;
    });
    const distanceFromEnd = () =>
      scrollNode.scrollHeight - scrollNode.clientHeight - scrollNode.scrollTop;
    const measuredPosition = () => ({
      top: scrollNode.scrollTop,
      height: scrollNode.scrollHeight,
      viewportHeight: scrollNode.clientHeight,
    });
    let scrolledUp = createUpwardScrollDetector(measuredPosition());
    const onScroll = () => {
      if (scrolledUp(measuredPosition())) {
        released = true;
      }
      if (released && distanceFromEnd() <= 1) released = false;
    };
    // A shrink's clamp can reach onScroll after later growth makes it look upward.
    const stopObservingLayout = observeTimelineLayout(scrollNode, () => {
      scrolledUp({ ...measuredPosition(), layout: true });
    });
    // LegendList corrects its anchor toward the offset it last saw, which can still predate a
    // pin on a slow frame. That move is the list's own, so upward movement is measured from
    // where it left the view. Its scrollBy runs inside the signal, before this microtask.
    const listAdjusted = () =>
      queueMicrotask(() => {
        scrolledUp = createUpwardScrollDetector(measuredPosition());
        viewport?.resetScrollBaseline?.();
      });
    // The pinned LegendList 3.3.5 emits these signals from ScrollAdjust; its public listener
    // type leaves them out.
    const listen = listRef.current?.getState().listen as
      | ((signal: "scrollAdjust" | "scrollAdjustUserOffset", callback: () => void) => () => void)
      | undefined;
    const stopListening = [
      listen?.("scrollAdjust", listAdjusted),
      listen?.("scrollAdjustUserOffset", listAdjusted),
    ];
    // Only growth after follow turns on is ours to correct: an explicit
    // animated scroll to the end must not be cut short by an immediate jump.
    let height = scrollNode.scrollHeight;
    let viewportHeight = scrollNode.clientHeight;
    const pin = () => {
      if (scrollNode.scrollHeight === height && scrollNode.clientHeight === viewportHeight) return;
      height = scrollNode.scrollHeight;
      viewportHeight = scrollNode.clientHeight;
      if (followReleased) return;
      const scrollable: HTMLElement | undefined = listRef.current?.getScrollableNode();
      const distance = distanceFromEnd();
      if (distance <= 1) released = false;
      if (released || !scrollable) return;
      if (distance <= 1 || (smooth && distance <= viewportHeight)) return;
      scrollable.scrollTop = scrollable.scrollHeight;
      // Its scroll event arrives later and coalesces with any user scroll in
      // between, so upward movement is measured from where the pin landed.
      scrolledUp = createUpwardScrollDetector(measuredPosition());
    };
    scrollNode.addEventListener("scroll", onScroll, { passive: true });
    const stopObserving = observeResize([scrollNode, content], pin);
    return () => {
      stopFollowReleased?.();
      stopObservingLayout();
      stopObserving();
      scrollNode.removeEventListener("scroll", onScroll);
      for (const stop of stopListening) stop?.();
    };
  }, [enabled, listRef, scrollNode, smooth, viewport]);
}
