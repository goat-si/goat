// @vitest-environment jsdom
import { act, createElement, type RefObject } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { LegendListRef } from "@legendapp/list/react";
import {
  attachTimelineViewport,
  type TimelineNavigation,
} from "../components/chat/timelineViewport.ts";
import { rememberTimelinePosition } from "../components/chat/timelineScrollAnchoring.ts";
import {
  SHOW_SCROLL_TO_END_DEBOUNCE_MS,
  useTimelineFollow,
  type UseTimelineFollowInput,
  type UseTimelineFollowResult,
} from "./useTimelineFollow.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

interface ScrollMetrics {
  scrollTop: number;
  scrollHeight: number;
  clientHeight: number;
}

function makeScrollNode(metrics: ScrollMetrics) {
  const node = document.createElement("div");
  document.body.appendChild(node);
  let { scrollTop, scrollHeight, clientHeight } = metrics;
  Object.defineProperty(node, "scrollTop", {
    configurable: true,
    get: () => scrollTop,
    set: (value: number) => {
      scrollTop = value;
    },
  });
  Object.defineProperty(node, "scrollHeight", {
    configurable: true,
    get: () => scrollHeight,
  });
  Object.defineProperty(node, "clientHeight", {
    configurable: true,
    get: () => clientHeight,
  });
  Object.defineProperty(node, "offsetWidth", {
    configurable: true,
    get: () => 800,
  });
  Object.defineProperty(node, "clientWidth", {
    configurable: true,
    get: () => 784,
  });
  node.getBoundingClientRect = () =>
    ({
      left: 0,
      top: 0,
      right: 800,
      bottom: clientHeight,
      width: 800,
      height: clientHeight,
      x: 0,
      y: 0,
      toJSON: () => ({}),
    }) as DOMRect;
  return {
    node,
    setMetrics(next: Partial<ScrollMetrics>) {
      if (next.scrollTop !== undefined) scrollTop = next.scrollTop;
      if (next.scrollHeight !== undefined) scrollHeight = next.scrollHeight;
      if (next.clientHeight !== undefined) clientHeight = next.clientHeight;
    },
  };
}

function installReducedMotionMock(reduced: boolean) {
  Object.defineProperty(window, "matchMedia", {
    configurable: true,
    writable: true,
    value: vi.fn((query: string) => ({
      matches: query === "(prefers-reduced-motion: reduce)" ? reduced : false,
      media: query,
      onchange: null,
      addEventListener: () => {},
      removeEventListener: () => {},
      addListener: () => {},
      removeListener: () => {},
      dispatchEvent: () => true,
    })),
  });
}

type HarnessProps = Omit<UseTimelineFollowInput, "listRef">;

const originalMatchMedia = Object.getOwnPropertyDescriptor(window, "matchMedia");
let cleanups: Array<() => void> = [];

function mountHook(initialProps: HarnessProps) {
  const scrollToEndMock = vi.fn();
  const listRef: RefObject<LegendListRef | null> = {
    current: {
      scrollToEnd: scrollToEndMock,
      getScrollableNode: () => null,
    } as unknown as LegendListRef,
  };
  let latest!: UseTimelineFollowResult;

  function Harness(props: HarnessProps) {
    latest = useTimelineFollow({ ...props, listRef });
    return null;
  }

  const host = document.createElement("div");
  document.body.appendChild(host);
  const root = createRoot(host);
  act(() => root.render(createElement(Harness, initialProps)));

  cleanups.push(() => {
    act(() => root.unmount());
    host.remove();
  });

  return {
    get current() {
      return latest;
    },
    scrollToEndMock,
    rerender(nextProps: HarnessProps) {
      act(() => root.render(createElement(Harness, nextProps)));
    },
    attachRealViewport(metrics: ScrollMetrics) {
      const scroller = makeScrollNode(metrics);
      const viewport = attachTimelineViewport(scroller.node);
      const onFollowReleased = vi.fn();
      const stopReleased = viewport.onFollowReleased(onFollowReleased);
      let detach: (() => void) | undefined;
      act(() => {
        detach = latest.attachTimelineViewport(viewport);
      });
      cleanups.push(() => {
        detach?.();
        stopReleased();
        viewport.dispose();
        scroller.node.remove();
      });
      return {
        scroller,
        viewport,
        onFollowReleased,
        detach: () => {
          act(() => {
            detach?.();
            detach = undefined;
          });
        },
      };
    },
  };
}

beforeEach(() => {
  cleanups = [];
});

afterEach(() => {
  for (const fn of cleanups.splice(0).reverse()) {
    fn();
  }
  if (originalMatchMedia) {
    Object.defineProperty(window, "matchMedia", originalMatchMedia);
  } else {
    delete (window as { matchMedia?: unknown }).matchMedia;
  }
  vi.restoreAllMocks();
  document.body.innerHTML = "";
});

describe("useTimelineFollow", () => {
  it("keeps follow released while find is open and resumes it on close only at the end", () => {
    const hook = mountHook({ threadKey: "find-open", suspended: false });
    const { scroller, viewport } = hook.attachRealViewport({
      scrollTop: 1200,
      scrollHeight: 2000,
      clientHeight: 800,
    });
    expect(hook.current.liveFollowEnabled).toBe(true);
    // Find opens (a releasing command) and its first jump leaves the end.
    hook.rerender({ threadKey: "find-open", suspended: true });
    act(() => viewport.navigate({ releasesFollow: true }));
    act(() => {
      scroller.setMetrics({ scrollTop: 200 });
      hook.current.handleIsAtEndChange(false);
    });
    expect(hook.current.liveFollowEnabled).toBe(false);
    // A later jump lands at the live end, and an older page then moves the rows without a gesture.
    act(() => {
      scroller.setMetrics({ scrollTop: 1200 });
      hook.current.handleIsAtEndChange(true);
    });
    expect(hook.current.liveFollowEnabled).toBe(false);
    act(() => {
      scroller.setMetrics({ scrollTop: 200 });
      hook.current.handleIsAtEndChange(false);
    });
    // Closing find away from the end leaves the reader there.
    hook.rerender({ threadKey: "find-open", suspended: false });
    expect(hook.current.liveFollowEnabled).toBe(false);
    // Closing find at the end resumes following the live end.
    hook.rerender({ threadKey: "find-open", suspended: true });
    act(() => {
      scroller.setMetrics({ scrollTop: 1200 });
      hook.current.handleIsAtEndChange(true);
    });
    expect(hook.current.liveFollowEnabled).toBe(false);
    hook.rerender({ threadKey: "find-open", suspended: false });
    expect(hook.current.liveFollowEnabled).toBe(true);
  });

  it("leaves the next thread's opening follow alone when find closes because another thread opened", () => {
    const hook = mountHook({ threadKey: "find-thread-a", suspended: false });
    const { scroller, viewport } = hook.attachRealViewport({
      scrollTop: 1200,
      scrollHeight: 2000,
      clientHeight: 800,
    });
    hook.rerender({ threadKey: "find-thread-a", suspended: true });
    act(() => viewport.navigate({ releasesFollow: true }));
    act(() => {
      scroller.setMetrics({ scrollTop: 200 });
      hook.current.handleIsAtEndChange(false);
    });
    // Thread B opens (its position not restored yet, so the scroll node still reads thread A's place).
    hook.rerender({ threadKey: "find-thread-b", suspended: false });
    expect(hook.current.liveFollowEnabled).toBe(true);
  });

  it("releases follow on upward keyboard navigation when scrollTop > 0, and ignores scrollTop === 0 or editable textarea", () => {
    const hook = mountHook({
      threadKey: "hook-key-up",
    });
    const { scroller, onFollowReleased } = hook.attachRealViewport({
      scrollTop: 1200,
      scrollHeight: 2000,
      clientHeight: 800,
    });

    for (const key of ["PageUp", "ArrowUp", "Home"] as const) {
      expect(hook.current.liveFollowEnabled).toBe(true);
      act(() => {
        scroller.node.dispatchEvent(new KeyboardEvent("keydown", { key, bubbles: true }));
      });
      expect(hook.current.liveFollowEnabled).toBe(false);
      expect(onFollowReleased).toHaveBeenCalledTimes(1);

      onFollowReleased.mockClear();
      act(() => hook.current.scrollToEnd());
      expect(hook.current.liveFollowEnabled).toBe(true);
    }

    // At scrollTop === 0, upward keys cannot scroll up and must not release follow.
    scroller.setMetrics({ scrollTop: 0 });
    for (const key of ["PageUp", "ArrowUp", "Home"] as const) {
      act(() => {
        scroller.node.dispatchEvent(new KeyboardEvent("keydown", { key, bubbles: true }));
      });
      expect(hook.current.liveFollowEnabled).toBe(true);
      expect(onFollowReleased).not.toHaveBeenCalled();
    }

    // Inside an editable <textarea> (even inside scrollNode with scrollTop > 0), upward keys are ignored.
    scroller.setMetrics({ scrollTop: 1200 });
    const textarea = document.createElement("textarea");
    scroller.node.appendChild(textarea);
    for (const key of ["PageUp", "ArrowUp", "Home"] as const) {
      act(() => {
        textarea.dispatchEvent(new KeyboardEvent("keydown", { key, bubbles: true }));
      });
      expect(hook.current.liveFollowEnabled).toBe(true);
      expect(onFollowReleased).not.toHaveBeenCalled();
    }
  });

  it("ignores downward keyboard navigation inside the 40px end band and releases when awayFromEnd() is true", () => {
    const hook = mountHook({
      threadKey: "hook-key-down",
    });
    const { scroller, onFollowReleased } = hook.attachRealViewport({
      scrollTop: 1200,
      scrollHeight: 2000,
      clientHeight: 800,
    });

    // At exact bottom (distance 0) and at the 40px end-band boundary (distance 40): stay following.
    for (const scrollTop of [1200, 1160]) {
      scroller.setMetrics({ scrollTop });
      for (const key of ["PageDown", "ArrowDown", "End"] as const) {
        act(() => {
          scroller.node.dispatchEvent(new KeyboardEvent("keydown", { key, bubbles: true }));
        });
        expect(hook.current.liveFollowEnabled).toBe(true);
        expect(onFollowReleased).not.toHaveBeenCalled();
      }
    }

    // Just outside the 40px end band (distance 41): downward keys release follow and mark atEnd=false.
    scroller.setMetrics({ scrollTop: 1159 });
    for (const key of ["PageDown", "ArrowDown", "End"] as const) {
      expect(hook.current.liveFollowEnabled).toBe(true);
      act(() => {
        scroller.node.dispatchEvent(new KeyboardEvent("keydown", { key, bubbles: true }));
      });
      expect(hook.current.liveFollowEnabled).toBe(false);
      expect(hook.current.isAtEnd).toBe(false);
      expect(onFollowReleased).toHaveBeenCalledTimes(1);

      onFollowReleased.mockClear();
      act(() => hook.current.scrollToEnd());
      expect(hook.current.liveFollowEnabled).toBe(true);
      // Scroll to end moved the node to its end; the reader leaves the end band again.
      expect(scroller.node.scrollTop).toBe(1200);
      scroller.setMetrics({ scrollTop: 1159 });
    }
  });

  it("releases on touchmove and non-scrollbar pointerdown only when awayFromEnd(), while scrollbar-edge pointerdown releases immediately when scrollTop > 0", () => {
    const hook = mountHook({
      threadKey: "hook-touch-pointer",
    });
    const { scroller, onFollowReleased } = hook.attachRealViewport({
      scrollTop: 1200,
      scrollHeight: 2000,
      clientHeight: 800,
    });
    const contentChild = document.createElement("div");
    scroller.node.appendChild(contentChild);

    // Inside the 40px end band: touchmove and non-scrollbar pointerdown do not release follow.
    for (const scrollTop of [1200, 1160]) {
      scroller.setMetrics({ scrollTop });
      act(() => {
        scroller.node.dispatchEvent(new Event("touchmove", { bubbles: true }));
        scroller.node.dispatchEvent(new MouseEvent("pointerdown", { clientX: 400, bubbles: true }));
        contentChild.dispatchEvent(new MouseEvent("pointerdown", { clientX: 795, bubbles: true }));
      });
      expect(hook.current.liveFollowEnabled).toBe(true);
      expect(onFollowReleased).not.toHaveBeenCalled();
    }

    // Away from end (distance 41): touchmove releases follow.
    scroller.setMetrics({ scrollTop: 1159 });
    act(() => {
      scroller.node.dispatchEvent(new Event("touchmove", { bubbles: true }));
    });
    expect(hook.current.liveFollowEnabled).toBe(false);
    expect(hook.current.isAtEnd).toBe(false);
    expect(onFollowReleased).toHaveBeenCalledTimes(1);

    // Re-arm; away from end, non-scrollbar pointerdown releases follow.
    onFollowReleased.mockClear();
    act(() => hook.current.scrollToEnd());
    expect(hook.current.liveFollowEnabled).toBe(true);
    scroller.setMetrics({ scrollTop: 1159 });
    act(() => {
      scroller.node.dispatchEvent(new MouseEvent("pointerdown", { clientX: 400, bubbles: true }));
    });
    expect(hook.current.liveFollowEnabled).toBe(false);
    expect(hook.current.isAtEnd).toBe(false);
    expect(onFollowReleased).toHaveBeenCalledTimes(1);

    // Re-arm at exact bottom (scrollTop = 1200): scrollbar-edge pointerdown releases immediately.
    onFollowReleased.mockClear();
    act(() => hook.current.scrollToEnd());
    scroller.setMetrics({ scrollTop: 1200 });
    act(() => {
      scroller.node.dispatchEvent(new MouseEvent("pointerdown", { clientX: 792, bubbles: true }));
    });
    expect(hook.current.liveFollowEnabled).toBe(false);
    expect(onFollowReleased).toHaveBeenCalledTimes(1);

    // Re-arm at scrollTop === 0: scrollbar-edge pointerdown does not release (nothing above to scroll to).
    onFollowReleased.mockClear();
    act(() => hook.current.scrollToEnd());
    scroller.setMetrics({ scrollTop: 0 });
    act(() => {
      scroller.node.dispatchEvent(new MouseEvent("pointerdown", { clientX: 792, bubbles: true }));
    });
    expect(hook.current.liveFollowEnabled).toBe(true);
    expect(onFollowReleased).not.toHaveBeenCalled();
  });

  it("handles command navigation based on releasesFollow", () => {
    const hook = mountHook({
      threadKey: "hook-command-nav",
    });
    const { viewport, onFollowReleased } = hook.attachRealViewport({
      scrollTop: 1200,
      scrollHeight: 2000,
      clientHeight: 800,
    });

    // Non-releasing command keeps follow active.
    act(() => {
      viewport.navigate({ releasesFollow: false });
    });
    expect(hook.current.liveFollowEnabled).toBe(true);
    expect(onFollowReleased).not.toHaveBeenCalled();

    // Releasing command (e.g. ThreadFind / minimap jump) releases follow and notifies listeners.
    act(() => {
      viewport.navigate({ releasesFollow: true });
    });
    expect(hook.current.liveFollowEnabled).toBe(false);
    expect(onFollowReleased).toHaveBeenCalledTimes(1);
  });

  it("scrollToEnd() respects prefers-reduced-motion, re-arms follow, and emits a non-releasing command navigation", () => {
    installReducedMotionMock(false);
    const hook = mountHook({
      threadKey: "hook-scroll-to-end",
    });
    const { scroller, viewport, onFollowReleased } = hook.attachRealViewport({
      scrollTop: 1200,
      scrollHeight: 2000,
      clientHeight: 800,
    });

    const receivedNavigations: TimelineNavigation[] = [];
    const unsubscribe = viewport.subscribe((nav) => receivedNavigations.push(nav));
    cleanups.push(unsubscribe);

    // Release follow and move away from end.
    scroller.setMetrics({ scrollTop: 400 });
    act(() => {
      viewport.navigate({ releasesFollow: true });
    });
    expect(hook.current.liveFollowEnabled).toBe(false);
    expect(hook.current.isAtEnd).toBe(false);
    receivedNavigations.length = 0;
    onFollowReleased.mockClear();

    // Default motion -> a smooth native scroll of the node to its end, never LegendList's scrollToEnd (its open
    // scroll session is what jumped to the top when rows left the list; threadSwitchScroll.browser.test.tsx).
    const nativeScrollTo = vi.fn();
    scroller.node.scrollTo = nativeScrollTo as unknown as HTMLElement["scrollTo"];
    act(() => hook.current.scrollToEnd());
    expect(hook.current.liveFollowEnabled).toBe(true);
    expect(hook.current.isAtEnd).toBe(true);
    expect(nativeScrollTo).toHaveBeenLastCalledWith({ top: 1200, behavior: "smooth" });
    expect(hook.scrollToEndMock).not.toHaveBeenCalled();
    expect(receivedNavigations).toEqual([{ source: "command", releasesFollow: false }]);
    expect(onFollowReleased).not.toHaveBeenCalled();

    // Reduced motion -> the node jumps to its end.
    installReducedMotionMock(true);
    scroller.setMetrics({ scrollTop: 400 });
    act(() => {
      viewport.navigate({ releasesFollow: true });
    });
    expect(hook.current.liveFollowEnabled).toBe(false);
    receivedNavigations.length = 0;
    onFollowReleased.mockClear();
    nativeScrollTo.mockClear();

    act(() => hook.current.scrollToEnd());
    expect(hook.current.liveFollowEnabled).toBe(true);
    expect(hook.current.isAtEnd).toBe(true);
    expect(scroller.node.scrollTop).toBe(1200);
    expect(nativeScrollTo).not.toHaveBeenCalled();
    expect(hook.scrollToEndMock).not.toHaveBeenCalled();
    expect(receivedNavigations).toEqual([{ source: "command", releasesFollow: false }]);
    expect(onFollowReleased).not.toHaveBeenCalled();
  });

  it("re-arms follow only on new pending composer sends, not on empty rerenders, pending confirm, or pending discard", () => {
    installReducedMotionMock(false);
    const threadKey = "hook-user-send-transitions";
    rememberTimelinePosition(
      threadKey,
      { rowId: "row-1", offsetWithinRow: 0, scrollOffset: 300, atEnd: false },
      false,
    );

    const hook = mountHook({
      threadKey,
      pending: [],
    });
    const { scroller, viewport } = hook.attachRealViewport({
      scrollTop: 300,
      scrollHeight: 2000,
      clientHeight: 800,
    });
    const receivedNavigations: TimelineNavigation[] = [];
    cleanups.push(viewport.subscribe((nav) => receivedNavigations.push(nav)));

    // Starts released on a thread remembered away from end.
    expect(hook.current.liveFollowEnabled).toBe(false);
    expect(hook.current.isAtEnd).toBe(false);

    // 1) Rerendering with unchanged empty pending (e.g. hydration or log confirmation) MUST NOT re-arm.
    hook.rerender({
      threadKey,
      pending: [],
    });
    expect(hook.current.liveFollowEnabled).toBe(false);
    expect(hook.current.isAtEnd).toBe(false);
    expect(hook.scrollToEndMock).not.toHaveBeenCalled();
    expect(receivedNavigations).toEqual([]);

    // 2) New pending send from composer re-arms follow, emits non-releasing command, and pins the scroll node to its
    //    end without opening a LegendList scroll session (owner P0 2026-12-08, sendBottomScroll.browser.test.tsx).
    hook.rerender({
      threadKey,
      pending: [{ id: "req1" }],
    });
    expect(hook.current.liveFollowEnabled).toBe(true);
    expect(hook.current.isAtEnd).toBe(true);
    expect(scroller.node.scrollTop).toBe(1200);
    expect(hook.scrollToEndMock).not.toHaveBeenCalled();
    expect(receivedNavigations).toEqual([{ source: "command", releasesFollow: false }]);

    // 3) User scrolls up while req1 is still pending, then req1 clears (confirmed or discarded) -> stays released.
    scroller.setMetrics({ scrollTop: 400 });
    act(() => viewport.navigate({ releasesFollow: true }));
    expect(hook.current.liveFollowEnabled).toBe(false);
    expect(hook.current.isAtEnd).toBe(false);

    hook.scrollToEndMock.mockClear();
    hook.rerender({
      threadKey,
      pending: [],
    });
    expect(hook.current.liveFollowEnabled).toBe(false);
    expect(hook.current.isAtEnd).toBe(false);
    expect(scroller.node.scrollTop).toBe(400);

    // 4) Sending a second pending message while another is already pending re-arms follow cleanly.
    hook.rerender({
      threadKey,
      pending: [{ id: "req2" }],
    });
    expect(hook.current.liveFollowEnabled).toBe(true);
    scroller.setMetrics({ scrollTop: 350 });
    act(() => viewport.navigate({ releasesFollow: true }));
    expect(hook.current.liveFollowEnabled).toBe(false);

    hook.rerender({
      threadKey,
      pending: [{ id: "req2" }, { id: "req3" }],
    });
    expect(hook.current.liveFollowEnabled).toBe(true);
    expect(scroller.node.scrollTop).toBe(1200);
    expect(hook.scrollToEndMock).not.toHaveBeenCalled();
  });

  it("removes the viewport subscription on detach so subsequent viewport events do not mutate hook state", () => {
    const hook = mountHook({
      threadKey: "hook-detach-cleanup",
    });
    const { scroller, viewport, onFollowReleased, detach } = hook.attachRealViewport({
      scrollTop: 1200,
      scrollHeight: 2000,
      clientHeight: 800,
    });
    const receivedNavigations: TimelineNavigation[] = [];
    cleanups.push(viewport.subscribe((nav) => receivedNavigations.push(nav)));

    expect(hook.current.liveFollowEnabled).toBe(true);
    detach();

    act(() => {
      scroller.node.dispatchEvent(new WheelEvent("wheel", { deltaY: -100, bubbles: true }));
      scroller.node.dispatchEvent(new KeyboardEvent("keydown", { key: "PageUp", bubbles: true }));
      scroller.node.dispatchEvent(new MouseEvent("pointerdown", { clientX: 792, bubbles: true }));
      viewport.navigate({ releasesFollow: true });
    });

    expect(hook.current.liveFollowEnabled).toBe(true);
    expect(onFollowReleased).not.toHaveBeenCalled();

    // scrollToEnd() after detach does not emit onto the detached viewport.
    receivedNavigations.length = 0;
    act(() => hook.current.scrollToEnd());
    expect(hook.current.liveFollowEnabled).toBe(true);
    expect(receivedNavigations).toEqual([]);
    expect(hook.scrollToEndMock).not.toHaveBeenCalled();
  });

  it("debounces showScrollToEnd by 150ms and cancels cleanly when returning to end, switching threads, or unmounting", () => {
    vi.useFakeTimers();
    try {
      const hook = mountHook({ threadKey: "hook-debounce" });
      const { scroller } = hook.attachRealViewport({
        scrollTop: 1200,
        scrollHeight: 2000,
        clientHeight: 800,
      });

      expect(SHOW_SCROLL_TO_END_DEBOUNCE_MS).toBe(150);
      expect(hook.current.showScrollToEnd).toBe(false);

      // Scroll up and leave end band -> pill must stay hidden before 150ms.
      act(() => {
        scroller.node.dispatchEvent(new WheelEvent("wheel", { deltaY: -80, bubbles: true }));
      });
      scroller.setMetrics({ scrollTop: 600 });
      act(() => hook.current.handleIsAtEndChange(false));

      expect(hook.current.liveFollowEnabled).toBe(false);
      expect(hook.current.isAtEnd).toBe(false);
      expect(hook.current.showScrollToEnd).toBe(false);

      act(() => {
        vi.advanceTimersByTime(149);
      });
      expect(hook.current.showScrollToEnd).toBe(false);

      act(() => {
        vi.advanceTimersByTime(1);
      });
      expect(hook.current.showScrollToEnd).toBe(true);

      // Returning to end immediately hides the pill.
      scroller.setMetrics({ scrollTop: 1200 });
      act(() => hook.current.handleIsAtEndChange(true));
      expect(hook.current.liveFollowEnabled).toBe(true);
      expect(hook.current.showScrollToEnd).toBe(false);

      // Leaving end and returning before 150ms cancels timer so pill never flashes.
      act(() => {
        scroller.node.dispatchEvent(new WheelEvent("wheel", { deltaY: -80, bubbles: true }));
      });
      scroller.setMetrics({ scrollTop: 500 });
      act(() => hook.current.handleIsAtEndChange(false));
      act(() => {
        vi.advanceTimersByTime(100);
      });
      expect(hook.current.showScrollToEnd).toBe(false);
      scroller.setMetrics({ scrollTop: 1200 });
      act(() => hook.current.handleIsAtEndChange(true));
      act(() => {
        vi.advanceTimersByTime(200);
      });
      expect(hook.current.showScrollToEnd).toBe(false);

      // Switching threadKey resets showScrollToEnd immediately and cancels pending timer.
      act(() => {
        scroller.node.dispatchEvent(new WheelEvent("wheel", { deltaY: -80, bubbles: true }));
      });
      scroller.setMetrics({ scrollTop: 500 });
      act(() => hook.current.handleIsAtEndChange(false));
      act(() => {
        vi.advanceTimersByTime(100);
      });
      hook.rerender({ threadKey: "hook-debounce-other" });
      expect(hook.current.showScrollToEnd).toBe(false);
      act(() => {
        vi.advanceTimersByTime(200);
      });
      expect(hook.current.showScrollToEnd).toBe(false);
    } finally {
      vi.useRealTimers();
    }
  });

  it("handles PageUp and PageDown during streaming without snapping back or double-emitting followReleased", () => {
    vi.useFakeTimers();
    try {
      const hook = mountHook({ threadKey: "hook-pageup-streaming" });
      const { scroller, onFollowReleased } = hook.attachRealViewport({
        scrollTop: 1200,
        scrollHeight: 2000,
        clientHeight: 800,
      });

      // Synchronous PageUp + streaming jitter (leftEnd followed immediately by transient reachedEnd) MUST NOT snap back.
      act(() => {
        document.body.dispatchEvent(new KeyboardEvent("keydown", { key: "PageUp", bubbles: true }));
        scroller.setMetrics({ scrollTop: 900, scrollHeight: 2150 });
        hook.current.handleIsAtEndChange(false);
        hook.current.handleIsAtEndChange(true);
      });
      expect(hook.current.liveFollowEnabled).toBe(false);
      expect(onFollowReleased).toHaveBeenCalledTimes(1);

      // After 150ms debounce while still away from end, showScrollToEnd becomes true.
      act(() => {
        vi.advanceTimersByTime(150);
      });
      expect(hook.current.showScrollToEnd).toBe(true);

      // PageDown while still away from end keeps follow released across streaming growth.
      scroller.setMetrics({ scrollTop: 950, scrollHeight: 2300 });
      act(() => {
        document.body.dispatchEvent(new KeyboardEvent("keydown", { key: "PageDown", bubbles: true }));
      });
      expect(hook.current.liveFollowEnabled).toBe(false);
      expect(onFollowReleased).toHaveBeenCalledTimes(1);

      // Once PageDown actually brings viewport into the end band, onIsAtEndChange(true) cleanly re-arms follow.
      scroller.setMetrics({ scrollTop: 1500, scrollHeight: 2300 });
      act(() => hook.current.handleIsAtEndChange(true));
      expect(hook.current.liveFollowEnabled).toBe(true);
      expect(hook.current.showScrollToEnd).toBe(false);

      // Document-level PageUp (when scrollNode is not directly focused) also releases follow,
      // and a reachedEnd arriving during the 250ms guard re-verifies once the guard expires.
      onFollowReleased.mockClear();
      act(() => {
        document.documentElement.dispatchEvent(new KeyboardEvent("keydown", { key: "PageUp", bubbles: true }));
      });
      expect(hook.current.liveFollowEnabled).toBe(false);
      expect(onFollowReleased).toHaveBeenCalledTimes(1);

      // User scrolls slightly away then immediately back to bottom within the 250ms guard.
      scroller.setMetrics({ scrollTop: 1000, scrollHeight: 2300 });
      act(() => hook.current.handleIsAtEndChange(false));
      scroller.setMetrics({ scrollTop: 1500, scrollHeight: 2300 });
      act(() => hook.current.handleIsAtEndChange(true));
      // Still guarded during the 250ms window.
      expect(hook.current.liveFollowEnabled).toBe(false);
      // Once the 250ms guard expires, the deferred check sees the viewport really is at the end and re-arms.
      act(() => {
        vi.advanceTimersByTime(260);
      });
      expect(hook.current.isAtEnd).toBe(true);
      expect(hook.current.liveFollowEnabled).toBe(true);
    } finally {
      vi.useRealTimers();
    }
  });

  it("RENDER-STABILITY-02: always bottom-locks with 2-frame settle and post-send guard even when already following at end", () => {
    vi.useFakeTimers();
    installReducedMotionMock(false);
    const rafQueue: Array<FrameRequestCallback> = [];
    const origRaf = window.requestAnimationFrame;
    const origCancelRaf = window.cancelAnimationFrame;
    window.requestAnimationFrame = vi.fn((cb: FrameRequestCallback) => {
      rafQueue.push(cb);
      return rafQueue.length;
    });
    window.cancelAnimationFrame = vi.fn();

    try {
      const hook = mountHook({
        threadKey: "bot-scroll-stability",
        pending: [],
      });
      const { scroller } = hook.attachRealViewport({
        scrollTop: 1200,
        scrollHeight: 2000,
        clientHeight: 800,
      });

      // Already following & at end (desktop Bot Chat state with anchorMessageId={null}).
      expect(hook.current.liveFollowEnabled).toBe(true);
      expect(hook.current.isAtEnd).toBe(true);
      expect(hook.current.isPostSendGuarded()).toBe(false);

      // Sending a message MUST trigger bottom-lock immediately even when already following at end.
      hook.rerender({
        threadKey: "bot-scroll-stability",
        pending: [{ id: "bot-msg-1" }],
      });
      expect(scroller.node.scrollTop).toBe(1200);
      expect(hook.current.isPostSendGuarded()).toBe(true);

      // Transient scrollTop=0 glitch during post-send guard must NOT drop isAtEnd while still following.
      scroller.setMetrics({ scrollTop: 0 });
      act(() => hook.current.handleIsAtEndChange(false));
      expect(hook.current.liveFollowEnabled).toBe(true);
      expect(hook.current.isAtEnd).toBe(true);

      // Frame 1 & Frame 2 settle re-pin the scroll node to its end, never through LegendList's scrollToEnd.
      expect(rafQueue.length).toBeGreaterThanOrEqual(1);
      act(() => {
        const f1 = rafQueue.shift();
        f1?.(16);
      });
      expect(scroller.node.scrollTop).toBe(1200);
      scroller.setMetrics({ scrollTop: 0, scrollHeight: 2100 });
      expect(rafQueue.length).toBeGreaterThanOrEqual(1);
      act(() => {
        const f2 = rafQueue.shift();
        f2?.(32);
      });
      expect(scroller.node.scrollTop).toBe(1300);
      expect(hook.scrollToEndMock).not.toHaveBeenCalled();

      // Guard expires after 300ms so normal history loads work again.
      act(() => {
        vi.advanceTimersByTime(310);
      });
      expect(hook.current.isPostSendGuarded()).toBe(false);
    } finally {
      window.requestAnimationFrame = origRaf;
      window.cancelAnimationFrame = origCancelRaf;
      vi.useRealTimers();
    }
  });
});
