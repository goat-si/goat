// @vitest-environment jsdom
import { act, createElement, type RefObject } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { LegendListRef } from "@legendapp/list/react";
import { attachTimelineViewport, type TimelineNavigation } from "../components/chat/timelineViewport.ts";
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

const DEFAULT_METRICS: ScrollMetrics = { scrollTop: 1200, scrollHeight: 2000, clientHeight: 800 };
const UP_KEYS = ["PageUp", "ArrowUp", "Home"] as const;
const DOWN_KEYS = ["PageDown", "ArrowDown", "End"] as const;

function makeScrollNode(metrics: ScrollMetrics) {
  const node = document.createElement("div");
  document.body.appendChild(node);
  let { scrollTop, scrollHeight, clientHeight } = metrics;
  Object.defineProperties(node, {
    scrollTop: { configurable: true, get: () => scrollTop, set: (v: number) => { scrollTop = v; } },
    scrollHeight: { configurable: true, get: () => scrollHeight },
    clientHeight: { configurable: true, get: () => clientHeight },
    offsetWidth: { configurable: true, get: () => 800 },
    clientWidth: { configurable: true, get: () => 784 },
  });
  node.getBoundingClientRect = () =>
    ({ left: 0, top: 0, right: 800, bottom: clientHeight, width: 800, height: clientHeight, x: 0, y: 0, toJSON: () => ({}) }) as DOMRect;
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
  const noop = () => {};
  Object.defineProperty(window, "matchMedia", {
    configurable: true,
    writable: true,
    value: vi.fn((query: string) => ({
      matches: query === "(prefers-reduced-motion: reduce)" ? reduced : false,
      media: query,
      onchange: null,
      addEventListener: noop,
      removeEventListener: noop,
      addListener: noop,
      removeListener: noop,
      dispatchEvent: () => true,
    })),
  });
}

const pressKey = (target: EventTarget, key: string) =>
  act(() => { target.dispatchEvent(new KeyboardEvent("keydown", { key, bubbles: true })); });
const wheelUp = (node: HTMLElement, deltaY = -80) =>
  act(() => { node.dispatchEvent(new WheelEvent("wheel", { deltaY, bubbles: true })); });
const pointerDown = (target: EventTarget, clientX: number) =>
  act(() => { target.dispatchEvent(new MouseEvent("pointerdown", { clientX, bubbles: true })); });
const advance = (ms: number) => act(() => { vi.advanceTimersByTime(ms); });

type HarnessProps = Omit<UseTimelineFollowInput, "listRef">;
const originalMatchMedia = Object.getOwnPropertyDescriptor(window, "matchMedia");
let cleanups: Array<() => void> = [];

function mountHook(initialProps: HarnessProps) {
  const scrollToEndMock = vi.fn();
  const listRef: RefObject<LegendListRef | null> = {
    current: { scrollToEnd: scrollToEndMock, getScrollableNode: () => null } as unknown as LegendListRef,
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
    get current() { return latest; },
    scrollToEndMock,
    rerender(nextProps: HarnessProps) {
      act(() => root.render(createElement(Harness, nextProps)));
    },
    attachRealViewport(overrides: Partial<ScrollMetrics> = {}) {
      const scroller = makeScrollNode({ ...DEFAULT_METRICS, ...overrides });
      const viewport = attachTimelineViewport(scroller.node);
      const onFollowReleased = vi.fn();
      const stopReleased = viewport.onFollowReleased(onFollowReleased);
      let detach: (() => void) | undefined;
      act(() => { detach = latest.attachTimelineViewport(viewport); });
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
        setAtEnd(scrollTop: number, isAtEnd: boolean) {
          act(() => {
            scroller.setMetrics({ scrollTop });
            latest.handleIsAtEndChange(isAtEnd);
          });
        },
        detach() {
          act(() => {
            detach?.();
            detach = undefined;
          });
        },
      };
    },
  };
}

beforeEach(() => { cleanups = []; });
afterEach(() => {
  for (const fn of cleanups.splice(0).reverse()) fn();
  if (originalMatchMedia) Object.defineProperty(window, "matchMedia", originalMatchMedia);
  else delete (window as { matchMedia?: unknown }).matchMedia;
  vi.restoreAllMocks();
  document.body.innerHTML = "";
});

describe("useTimelineFollow", () => {
  it("keeps follow released while find is open and resumes it on close only at the end", () => {
    const hook = mountHook({ threadKey: "find-open", suspended: false });
    const { viewport, setAtEnd } = hook.attachRealViewport();
    expect(hook.current.liveFollowEnabled).toBe(true);

    hook.rerender({ threadKey: "find-open", suspended: true });
    act(() => viewport.navigate({ releasesFollow: true }));
    setAtEnd(200, false);
    expect(hook.current.liveFollowEnabled).toBe(false);

    // Reaching end while suspended or paging away does not resume until find closes at end.
    setAtEnd(1200, true);
    expect(hook.current.liveFollowEnabled).toBe(false);
    setAtEnd(200, false);
    hook.rerender({ threadKey: "find-open", suspended: false });
    expect(hook.current.liveFollowEnabled).toBe(false);

    hook.rerender({ threadKey: "find-open", suspended: true });
    setAtEnd(1200, true);
    expect(hook.current.liveFollowEnabled).toBe(false);
    hook.rerender({ threadKey: "find-open", suspended: false });
    expect(hook.current.liveFollowEnabled).toBe(true);
  });

  it("leaves the next thread's opening follow alone when find closes because another thread opened", () => {
    const hook = mountHook({ threadKey: "find-thread-a", suspended: false });
    const { viewport, setAtEnd } = hook.attachRealViewport();
    hook.rerender({ threadKey: "find-thread-a", suspended: true });
    act(() => viewport.navigate({ releasesFollow: true }));
    setAtEnd(200, false);
    hook.rerender({ threadKey: "find-thread-b", suspended: false });
    expect(hook.current.liveFollowEnabled).toBe(true);
  });

  it("releases follow on upward keyboard navigation when scrollTop > 0, and ignores scrollTop === 0 or editable textarea", () => {
    const hook = mountHook({ threadKey: "hook-key-up" });
    const { scroller, onFollowReleased } = hook.attachRealViewport();

    for (const key of UP_KEYS) {
      expect(hook.current.liveFollowEnabled).toBe(true);
      pressKey(scroller.node, key);
      expect(hook.current.liveFollowEnabled).toBe(false);
      expect(onFollowReleased).toHaveBeenCalledTimes(1);
      onFollowReleased.mockClear();
      act(() => hook.current.scrollToEnd());
      expect(hook.current.liveFollowEnabled).toBe(true);
    }

    // scrollTop === 0 cannot scroll up.
    scroller.setMetrics({ scrollTop: 0 });
    for (const key of UP_KEYS) {
      pressKey(scroller.node, key);
      expect(hook.current.liveFollowEnabled).toBe(true);
      expect(onFollowReleased).not.toHaveBeenCalled();
    }

    // Editable <textarea> ignores upward keys even when scrollTop > 0.
    scroller.setMetrics({ scrollTop: 1200 });
    const textarea = document.createElement("textarea");
    scroller.node.appendChild(textarea);
    for (const key of UP_KEYS) {
      pressKey(textarea, key);
      expect(hook.current.liveFollowEnabled).toBe(true);
      expect(onFollowReleased).not.toHaveBeenCalled();
    }
  });

  it("ignores downward keyboard navigation inside the 40px end band and releases when awayFromEnd() is true", () => {
    const hook = mountHook({ threadKey: "hook-key-down" });
    const { scroller, onFollowReleased } = hook.attachRealViewport();

    for (const scrollTop of [1200, 1160]) {
      scroller.setMetrics({ scrollTop });
      for (const key of DOWN_KEYS) {
        pressKey(scroller.node, key);
        expect(hook.current.liveFollowEnabled).toBe(true);
        expect(onFollowReleased).not.toHaveBeenCalled();
      }
    }

    scroller.setMetrics({ scrollTop: 1159 });
    for (const key of DOWN_KEYS) {
      expect(hook.current.liveFollowEnabled).toBe(true);
      pressKey(scroller.node, key);
      expect(hook.current.liveFollowEnabled).toBe(false);
      expect(hook.current.isAtEnd).toBe(false);
      expect(onFollowReleased).toHaveBeenCalledTimes(1);

      onFollowReleased.mockClear();
      act(() => hook.current.scrollToEnd());
      expect(hook.current.liveFollowEnabled).toBe(true);
      expect(scroller.node.scrollTop).toBe(1200);
      scroller.setMetrics({ scrollTop: 1159 });
    }
  });

  it("releases on touchmove and non-scrollbar pointerdown only when awayFromEnd(), while scrollbar-edge pointerdown releases immediately when scrollTop > 0", () => {
    const hook = mountHook({ threadKey: "hook-touch-pointer" });
    const { scroller, onFollowReleased } = hook.attachRealViewport();
    const contentChild = document.createElement("div");
    scroller.node.appendChild(contentChild);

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

    // Away from end (distance 41): touchmove and non-scrollbar pointerdown release follow.
    scroller.setMetrics({ scrollTop: 1159 });
    act(() => { scroller.node.dispatchEvent(new Event("touchmove", { bubbles: true })); });
    expect(hook.current.liveFollowEnabled).toBe(false);
    expect(hook.current.isAtEnd).toBe(false);
    expect(onFollowReleased).toHaveBeenCalledTimes(1);

    onFollowReleased.mockClear();
    act(() => hook.current.scrollToEnd());
    expect(hook.current.liveFollowEnabled).toBe(true);
    scroller.setMetrics({ scrollTop: 1159 });
    pointerDown(scroller.node, 400);
    expect(hook.current.liveFollowEnabled).toBe(false);
    expect(hook.current.isAtEnd).toBe(false);
    expect(onFollowReleased).toHaveBeenCalledTimes(1);

    // Scrollbar-edge pointerdown releases at bottom (scrollTop = 1200), not at scrollTop = 0.
    onFollowReleased.mockClear();
    act(() => hook.current.scrollToEnd());
    scroller.setMetrics({ scrollTop: 1200 });
    pointerDown(scroller.node, 792);
    expect(hook.current.liveFollowEnabled).toBe(false);
    expect(onFollowReleased).toHaveBeenCalledTimes(1);

    onFollowReleased.mockClear();
    act(() => hook.current.scrollToEnd());
    scroller.setMetrics({ scrollTop: 0 });
    pointerDown(scroller.node, 792);
    expect(hook.current.liveFollowEnabled).toBe(true);
    expect(onFollowReleased).not.toHaveBeenCalled();
  });

  it("handles command navigation based on releasesFollow", () => {
    const hook = mountHook({ threadKey: "hook-command-nav" });
    const { viewport, onFollowReleased } = hook.attachRealViewport();

    act(() => viewport.navigate({ releasesFollow: false }));
    expect(hook.current.liveFollowEnabled).toBe(true);
    expect(onFollowReleased).not.toHaveBeenCalled();

    act(() => viewport.navigate({ releasesFollow: true }));
    expect(hook.current.liveFollowEnabled).toBe(false);
    expect(onFollowReleased).toHaveBeenCalledTimes(1);
  });

  it("scrollToEnd() respects prefers-reduced-motion, re-arms follow, and emits a non-releasing command navigation", () => {
    installReducedMotionMock(false);
    const hook = mountHook({ threadKey: "hook-scroll-to-end" });
    const { scroller, viewport, onFollowReleased } = hook.attachRealViewport();
    const receivedNavigations: TimelineNavigation[] = [];
    cleanups.push(viewport.subscribe((nav) => receivedNavigations.push(nav)));

    scroller.setMetrics({ scrollTop: 400 });
    act(() => viewport.navigate({ releasesFollow: true }));
    expect(hook.current.liveFollowEnabled).toBe(false);
    expect(hook.current.isAtEnd).toBe(false);
    receivedNavigations.length = 0;
    onFollowReleased.mockClear();

    const nativeScrollTo = vi.fn();
    scroller.node.scrollTo = nativeScrollTo as unknown as HTMLElement["scrollTo"];
    act(() => hook.current.scrollToEnd());
    expect(hook.current.liveFollowEnabled).toBe(true);
    expect(hook.current.isAtEnd).toBe(true);
    expect(nativeScrollTo).toHaveBeenLastCalledWith({ top: 1200, behavior: "smooth" });
    expect(hook.scrollToEndMock).not.toHaveBeenCalled();
    expect(receivedNavigations).toEqual([{ source: "command", releasesFollow: false }]);
    expect(onFollowReleased).not.toHaveBeenCalled();

    installReducedMotionMock(true);
    scroller.setMetrics({ scrollTop: 400 });
    act(() => viewport.navigate({ releasesFollow: true }));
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
    rememberTimelinePosition(threadKey, { rowId: "row-1", offsetWithinRow: 0, scrollOffset: 300, atEnd: false }, false);

    const hook = mountHook({ threadKey, pending: [] });
    const { scroller, viewport } = hook.attachRealViewport({ scrollTop: 300 });
    const receivedNavigations: TimelineNavigation[] = [];
    cleanups.push(viewport.subscribe((nav) => receivedNavigations.push(nav)));

    expect(hook.current.liveFollowEnabled).toBe(false);
    expect(hook.current.isAtEnd).toBe(false);

    // 1) Empty pending rerender must not re-arm.
    hook.rerender({ threadKey, pending: [] });
    expect(hook.current.liveFollowEnabled).toBe(false);
    expect(hook.current.isAtEnd).toBe(false);
    expect(hook.scrollToEndMock).not.toHaveBeenCalled();
    expect(receivedNavigations).toEqual([]);

    // 2) New pending send re-arms follow and pins scroll node without LegendList scrollToEnd.
    hook.rerender({ threadKey, pending: [{ id: "req1" }] });
    expect(hook.current.liveFollowEnabled).toBe(true);
    expect(hook.current.isAtEnd).toBe(true);
    expect(scroller.node.scrollTop).toBe(1200);
    expect(hook.scrollToEndMock).not.toHaveBeenCalled();
    expect(receivedNavigations).toEqual([{ source: "command", releasesFollow: false }]);

    // 3) Scrolling up then clearing req1 stays released.
    scroller.setMetrics({ scrollTop: 400 });
    act(() => viewport.navigate({ releasesFollow: true }));
    expect(hook.current.liveFollowEnabled).toBe(false);
    expect(hook.current.isAtEnd).toBe(false);

    hook.scrollToEndMock.mockClear();
    hook.rerender({ threadKey, pending: [] });
    expect(hook.current.liveFollowEnabled).toBe(false);
    expect(hook.current.isAtEnd).toBe(false);
    expect(scroller.node.scrollTop).toBe(400);

    // 4) Second pending send while one is already pending re-arms cleanly.
    hook.rerender({ threadKey, pending: [{ id: "req2" }] });
    expect(hook.current.liveFollowEnabled).toBe(true);
    scroller.setMetrics({ scrollTop: 350 });
    act(() => viewport.navigate({ releasesFollow: true }));
    expect(hook.current.liveFollowEnabled).toBe(false);

    hook.rerender({ threadKey, pending: [{ id: "req2" }, { id: "req3" }] });
    expect(hook.current.liveFollowEnabled).toBe(true);
    expect(scroller.node.scrollTop).toBe(1200);
    expect(hook.scrollToEndMock).not.toHaveBeenCalled();
  });

  it("removes the viewport subscription on detach so subsequent viewport events do not mutate hook state", () => {
    const hook = mountHook({ threadKey: "hook-detach-cleanup" });
    const { scroller, viewport, onFollowReleased, detach } = hook.attachRealViewport();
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
      const { scroller, setAtEnd } = hook.attachRealViewport();
      expect(SHOW_SCROLL_TO_END_DEBOUNCE_MS).toBe(150);
      expect(hook.current.showScrollToEnd).toBe(false);

      wheelUp(scroller.node);
      setAtEnd(600, false);
      expect(hook.current.liveFollowEnabled).toBe(false);
      expect(hook.current.isAtEnd).toBe(false);
      expect(hook.current.showScrollToEnd).toBe(false);

      advance(149);
      expect(hook.current.showScrollToEnd).toBe(false);
      advance(1);
      expect(hook.current.showScrollToEnd).toBe(true);

      // Returning to end hides pill immediately.
      setAtEnd(1200, true);
      expect(hook.current.liveFollowEnabled).toBe(true);
      expect(hook.current.showScrollToEnd).toBe(false);

      // Returning before 150ms cancels timer without flashing.
      wheelUp(scroller.node);
      setAtEnd(500, false);
      advance(100);
      expect(hook.current.showScrollToEnd).toBe(false);
      setAtEnd(1200, true);
      advance(200);
      expect(hook.current.showScrollToEnd).toBe(false);

      // Switching threadKey resets immediately and cancels pending timer.
      wheelUp(scroller.node);
      setAtEnd(500, false);
      advance(100);
      hook.rerender({ threadKey: "hook-debounce-other" });
      expect(hook.current.showScrollToEnd).toBe(false);
      advance(200);
      expect(hook.current.showScrollToEnd).toBe(false);
    } finally {
      vi.useRealTimers();
    }
  });

  it("handles PageUp and PageDown during streaming without snapping back or double-emitting followReleased", () => {
    vi.useFakeTimers();
    try {
      const hook = mountHook({ threadKey: "hook-pageup-streaming" });
      const { scroller, onFollowReleased, setAtEnd } = hook.attachRealViewport();

      // Synchronous PageUp + streaming jitter must not snap back.
      act(() => {
        document.body.dispatchEvent(new KeyboardEvent("keydown", { key: "PageUp", bubbles: true }));
        scroller.setMetrics({ scrollTop: 900, scrollHeight: 2150 });
        hook.current.handleIsAtEndChange(false);
        hook.current.handleIsAtEndChange(true);
      });
      expect(hook.current.liveFollowEnabled).toBe(false);
      expect(onFollowReleased).toHaveBeenCalledTimes(1);

      advance(150);
      expect(hook.current.showScrollToEnd).toBe(true);

      // PageDown while still away from end keeps follow released across streaming growth.
      scroller.setMetrics({ scrollTop: 950, scrollHeight: 2300 });
      pressKey(document.body, "PageDown");
      expect(hook.current.liveFollowEnabled).toBe(false);
      expect(onFollowReleased).toHaveBeenCalledTimes(1);

      // Reaching end band cleanly re-arms follow.
      setAtEnd(1500, true);
      expect(hook.current.liveFollowEnabled).toBe(true);
      expect(hook.current.showScrollToEnd).toBe(false);

      // Document-level PageUp + 250ms guard re-verifies after expiry.
      onFollowReleased.mockClear();
      pressKey(document.documentElement, "PageUp");
      expect(hook.current.liveFollowEnabled).toBe(false);
      expect(onFollowReleased).toHaveBeenCalledTimes(1);

      setAtEnd(1000, false);
      setAtEnd(1500, true);
      expect(hook.current.liveFollowEnabled).toBe(false);
      advance(260);
      expect(hook.current.isAtEnd).toBe(true);
      expect(hook.current.liveFollowEnabled).toBe(true);
    } finally {
      vi.useRealTimers();
    }
  });

  it("RENDER-STABILITY-02: always bottom-locks with 2-frame settle and post-send guard even when already following at end", () => {
    vi.useFakeTimers();
    installReducedMotionMock(false);
    const rafQueue: FrameRequestCallback[] = [];
    const origRaf = window.requestAnimationFrame;
    const origCancelRaf = window.cancelAnimationFrame;
    window.requestAnimationFrame = vi.fn((cb: FrameRequestCallback) => (rafQueue.push(cb), rafQueue.length));
    window.cancelAnimationFrame = vi.fn();

    try {
      const hook = mountHook({ threadKey: "bot-scroll-stability", pending: [] });
      const { scroller, setAtEnd } = hook.attachRealViewport();

      expect(hook.current.liveFollowEnabled).toBe(true);
      expect(hook.current.isAtEnd).toBe(true);
      expect(hook.current.isPostSendGuarded()).toBe(false);

      hook.rerender({ threadKey: "bot-scroll-stability", pending: [{ id: "bot-msg-1" }] });
      expect(scroller.node.scrollTop).toBe(1200);
      expect(hook.current.isPostSendGuarded()).toBe(true);

      // Transient scrollTop=0 glitch during post-send guard must not drop isAtEnd.
      setAtEnd(0, false);
      expect(hook.current.liveFollowEnabled).toBe(true);
      expect(hook.current.isAtEnd).toBe(true);

      // 2-frame settle re-pins scroll node directly, never via LegendList.scrollToEnd.
      expect(rafQueue.length).toBeGreaterThanOrEqual(1);
      act(() => { rafQueue.shift()?.(16); });
      expect(scroller.node.scrollTop).toBe(1200);

      scroller.setMetrics({ scrollTop: 0, scrollHeight: 2100 });
      expect(rafQueue.length).toBeGreaterThanOrEqual(1);
      act(() => { rafQueue.shift()?.(32); });
      expect(scroller.node.scrollTop).toBe(1300);
      expect(hook.scrollToEndMock).not.toHaveBeenCalled();

      advance(310);
      expect(hook.current.isPostSendGuarded()).toBe(false);
    } finally {
      window.requestAnimationFrame = origRaf;
      window.cancelAnimationFrame = origCancelRaf;
      vi.useRealTimers();
    }
  });
});
