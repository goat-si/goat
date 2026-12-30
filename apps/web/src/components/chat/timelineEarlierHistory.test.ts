// @vitest-environment jsdom
// The upward-scroll prefetch of a timeline's earlier turns, on a scroll node whose size and position the test sets:
// what may ask (only upward navigations near the top of a list that opened, can scroll, and has more), and how often
// (once per page, even while the store has not yet said the page is loading, and never again after a failure).
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import {
  EARLIER_HISTORY_PREFETCH_PX,
  EARLIER_HISTORY_REARM_PX,
  attachEarlierHistoryPrefetch,
  captureTimelineAnchor,
  shouldPrefetchEarlierHistory,
  type EarlierHistoryGate,
} from "./timelineEarlierHistory";
import type { TimelineNavigation, TimelineViewport } from "./timelineViewport";

const OPEN: EarlierHistoryGate = { ready: true, hasMore: true, loading: false, failed: false, oldestEntryId: "e-1" };
const TALL = { scrollHeight: 20_000, clientHeight: 800 };

describe("shouldPrefetchEarlierHistory", () => {
  it("asks only near the top of a list that opened, can scroll, has more, and is not loading or failed", () => {
    const near = { ...TALL, scrollTop: EARLIER_HISTORY_PREFETCH_PX };
    expect(shouldPrefetchEarlierHistory(OPEN, near, true)).toBe(true);
    expect(shouldPrefetchEarlierHistory(OPEN, { ...TALL, scrollTop: EARLIER_HISTORY_PREFETCH_PX + 1 }, true)).toBe(false);
    // Still opening at the bottom (or restoring, finding, citing, settling a send).
    expect(shouldPrefetchEarlierHistory({ ...OPEN, ready: false }, near, true)).toBe(false);
    expect(shouldPrefetchEarlierHistory({ ...OPEN, hasMore: false }, near, true)).toBe(false);
    expect(shouldPrefetchEarlierHistory({ ...OPEN, loading: true }, near, true)).toBe(false);
    expect(shouldPrefetchEarlierHistory({ ...OPEN, failed: true }, near, true)).toBe(false);
    expect(shouldPrefetchEarlierHistory(OPEN, near, false)).toBe(false);
    // Too short to scroll: the Load earlier button stays on screen instead.
    expect(shouldPrefetchEarlierHistory(OPEN, { scrollTop: 0, scrollHeight: 800, clientHeight: 800 }, true)).toBe(false);
  });
});

let frames: Array<() => void> = [];
const runFrame = () => {
  const due = frames;
  frames = [];
  for (const callback of due) callback();
};

beforeEach(() => {
  frames = [];
  vi.stubGlobal("requestAnimationFrame", (callback: () => void) => frames.push(callback));
  vi.stubGlobal("cancelAnimationFrame", () => {});
});
afterEach(() => {
  vi.unstubAllGlobals();
  document.body.innerHTML = "";
});

function harness(initial: Partial<EarlierHistoryGate> = {}) {
  const node = document.createElement("div");
  let top = 6_000;
  Object.defineProperty(node, "scrollTop", { get: () => top, set: (value: number) => { top = value; } });
  Object.defineProperty(node, "scrollHeight", { get: () => TALL.scrollHeight });
  Object.defineProperty(node, "clientHeight", { get: () => TALL.clientHeight });
  document.body.append(node);
  const listeners = new Set<(navigation: TimelineNavigation) => void>();
  const viewport = {
    scrollNode: node,
    subscribe: (listener: (navigation: TimelineNavigation) => void) => {
      listeners.add(listener);
      return () => listeners.delete(listener);
    },
  } as unknown as TimelineViewport;
  let gate: EarlierHistoryGate | null = { ...OPEN, ...initial };
  const load = vi.fn();
  const stop = attachEarlierHistoryPrefetch(viewport, { gate: () => gate, load });
  const scrollTo = (next: number, navigation: TimelineNavigation = { source: "scroll" }) => {
    top = next;
    node.dispatchEvent(new Event("scroll"));
    for (const listener of listeners) listener(navigation);
  };
  return { load, scrollTo, stop, setGate: (next: Partial<EarlierHistoryGate> | null) => { gate = next && { ...gate!, ...next }; } };
}

describe("attachEarlierHistoryPrefetch", () => {
  it("asks once per page however many upward scrolls arrive before the store says it is loading", () => {
    const { load, scrollTo } = harness();
    scrollTo(3_000);
    expect(load).not.toHaveBeenCalled();
    for (let step = 0; step < 20; step++) scrollTo(EARLIER_HISTORY_PREFETCH_PX - step * 20);
    expect(load).toHaveBeenCalledTimes(1);
  });

  it("asks for the next page after the first one changes the oldest entry", () => {
    const { load, scrollTo, setGate } = harness();
    scrollTo(200);
    setGate({ loading: true });
    runFrame();
    runFrame();
    scrollTo(100);
    expect(load).toHaveBeenCalledTimes(1);
    setGate({ loading: false, oldestEntryId: "e-0" });
    scrollTo(80);
    expect(load).toHaveBeenCalledTimes(2);
  });

  it("re-arms after a bare page advances progressKey even when oldestEntryId does not change", () => {
    const { load, scrollTo, setGate } = harness({ progressKey: "seq:600" } as Partial<EarlierHistoryGate>);
    scrollTo(200);
    setGate({ loading: true });
    runFrame();
    runFrame();
    expect(load).toHaveBeenCalledTimes(1);
    // Page landed containing only hidden internal logs: oldestEntryId stays "e-1", but oldest loaded seq moved to 550.
    setGate({ loading: false, oldestEntryId: "e-1", progressKey: "seq:550" } as Partial<EarlierHistoryGate>);
    scrollTo(120);
    expect(load).toHaveBeenCalledTimes(2);
  });

  it("hears only upward navigations: never an opening, a downward wheel, a touch alone or a command", () => {
    const { load, scrollTo } = harness();
    scrollTo(100, { source: "command", releasesFollow: true });
    scrollTo(100, { source: "wheel", direction: "down" });
    scrollTo(100, { source: "key", key: "End", direction: "down" });
    scrollTo(100, { source: "touch" });
    scrollTo(100, { source: "pointer", onScrollbar: false });
    expect(load).not.toHaveBeenCalled();
    // A reader already at the very top who keeps wheeling up still asks (no scroll event can arrive there).
    scrollTo(0, { source: "wheel", direction: "up" });
    expect(load).toHaveBeenCalledTimes(1);
  });

  it("does not ask before the list is ready, and a failed page waits for Retry", () => {
    const { load, scrollTo, setGate } = harness({ ready: false });
    for (let step = 0; step < 10; step++) scrollTo(400 - step * 40);
    expect(load).not.toHaveBeenCalled();
    setGate({ ready: true, failed: true });
    for (let step = 0; step < 10; step++) {
      scrollTo(step % 2 === 0 ? 300 : EARLIER_HISTORY_REARM_PX + 10);
      runFrame();
    }
    expect(load).not.toHaveBeenCalled();
  });

  it("asks again when the request never started, or after the reader left the top and came back", () => {
    const { load, scrollTo } = harness();
    scrollTo(300);
    expect(load).toHaveBeenCalledTimes(1);
    scrollTo(250);
    expect(load).toHaveBeenCalledTimes(1);
    // Two frames on, nothing is loading and the oldest entry is the same: the request was refused before it left.
    runFrame();
    runFrame();
    scrollTo(200);
    expect(load).toHaveBeenCalledTimes(2);
    scrollTo(EARLIER_HISTORY_REARM_PX + 1, { source: "wheel", direction: "down" });
    scrollTo(150);
    expect(load).toHaveBeenCalledTimes(3);
  });

  it("stops listening when detached", () => {
    const { load, scrollTo, stop } = harness();
    stop();
    scrollTo(100);
    expect(load).not.toHaveBeenCalled();
  });
});

describe("captureTimelineAnchor", () => {
  it("names the first row still showing below the viewport's top edge, with its offset", () => {
    const node = document.createElement("div");
    node.getBoundingClientRect = () => ({ top: 100, bottom: 900 }) as DOMRect;
    const rows = [
      ["r-1", -200, 90],
      ["r-2", 90, 140],
      ["r-3", 140, 300],
    ] as const;
    for (const [id, top, bottom] of rows) {
      const row = document.createElement("div");
      row.setAttribute("data-timeline-row-id", id);
      row.getBoundingClientRect = () => ({ top, bottom, height: bottom - top }) as DOMRect;
      node.append(row);
    }
    expect(captureTimelineAnchor(node)).toEqual({ rowId: "r-2", top: -10 });
  });
});
