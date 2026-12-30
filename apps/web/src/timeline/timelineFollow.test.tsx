// @vitest-environment jsdom
import { StrictMode, act, createElement, type ComponentProps } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { LegendListRef } from "@legendapp/list/react";
import { attachTimelineViewport, type TimelineViewport } from "../components/chat/timelineViewport.ts";
import { rememberTimelinePosition } from "../components/chat/timelineScrollAnchoring.ts";
import { scopedThreadKey, scopeThreadRef } from "@goat2/client/scoped-refs";
import { ThreadId } from "@goat2/contracts";
import { GOAT2_ENVIRONMENT_ID } from "../environment.ts";
import { item, line } from "../host/fakeHost.ts";
import type { LogLine } from "../host/wire.ts";

interface CapturedTimelineProps {
  readonly listRef: React.RefObject<LegendListRef | null>;
  readonly liveFollowEnabled: boolean;
  readonly onViewportAttach?: (viewport: TimelineViewport) => () => void;
  readonly onIsAtEndChange: (isAtEnd: boolean) => void;
  readonly onContentOverflowChange?: (overflows: boolean) => void;
  readonly onToolOutputCollapsedAtEnd?: () => void;
}

let latestProps: CapturedTimelineProps | null = null;
const scrollToEndMock = vi.fn();

vi.mock("../components/chat/MessagesTimeline.tsx", () => ({
  MessagesTimeline: (props: CapturedTimelineProps) => {
    latestProps = props;
    props.listRef.current = { scrollToEnd: scrollToEndMock } as unknown as LegendListRef;
    return createElement("div", { "data-testid": "mock-messages-timeline", "data-live-follow": String(props.liveFollowEnabled) });
  },
}));

import { V1ThreadTimeline } from "./V1ThreadTimeline.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const BASE_TIME = Date.parse("2026-12-01T19:00:00.000Z");
const at = (seconds: number) => new Date(BASE_TIME + seconds * 1000).toISOString();
const DEFAULT_METRICS = { scrollTop: 1200, scrollHeight: 2000, clientHeight: 800 };

function userTurnLines(
  threadId: string,
  turn: number,
  options?: { readonly runFinished?: boolean; readonly from?: "user" | "child" },
): LogLine[] {
  const inputId = `i-${turn}`;
  const runId = `r-${turn}`;
  const seq = turn * 10;
  const from = options?.from === "child" ? ({ kind: "child", threadId: `child-${turn}` } as const) : ({ kind: "user" } as const);
  const result: LogLine[] = [
    line(seq + 1, at(seq + 1), { type: "input.accepted", inputId, from, mode: "followup", text: `Prompt ${turn}`, clientRequestId: `req-${turn}` }),
    line(seq + 2, at(seq + 2), { type: "run.started", runId, inputIds: [inputId], generation: 1, engineRef: null }),
  ];
  if (options?.runFinished) {
    result.push(
      line(seq + 3, at(seq + 3), {
        type: "item.completed",
        runId,
        engineLocator: null,
        item: item(threadId, runId, `a-${turn}`, at(seq + 3), { type: "assistant_message", messageId: `m-a-${turn}`, text: `Answer ${turn}`, streaming: false } as never),
      }),
      line(seq + 4, at(seq + 4), { type: "run.finished", runId, outcome: "completed" }),
    );
  }
  return result;
}

function makeScrollNode(metrics: { scrollTop: number; scrollHeight: number; clientHeight: number }) {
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
    setMetrics(next: Partial<{ scrollTop: number; scrollHeight: number; clientHeight: number }>) {
      if (next.scrollTop !== undefined) scrollTop = next.scrollTop;
      if (next.scrollHeight !== undefined) scrollHeight = next.scrollHeight;
      if (next.clientHeight !== undefined) clientHeight = next.clientHeight;
    },
  };
}

let cleanup: (() => void) | null = null;
let detachFns: Array<() => void> = [];

type TimelineProps = Partial<ComponentProps<typeof V1ThreadTimeline>> & { threadId: string; lines: LogLine[] };

function mountTimeline(initialProps: TimelineProps, options?: { strict?: boolean }) {
  const host = document.createElement("div");
  document.body.appendChild(host);
  const root = createRoot(host);
  const render = (p: TimelineProps) => {
    const el = createElement(V1ThreadTimeline, { streaming: {}, onOpenThread: () => {}, ...p });
    act(() => root.render(options?.strict ? createElement(StrictMode, null, el) : el));
  };
  render(initialProps);
  cleanup = () => {
    for (const fn of detachFns.splice(0)) fn();
    act(() => root.unmount());
    host.remove();
  };
  return { host, rerender: render };
}

function attachRealViewport(overrides: Partial<typeof DEFAULT_METRICS> = {}) {
  const scroller = makeScrollNode({ ...DEFAULT_METRICS, ...overrides });
  const viewport = attachTimelineViewport(scroller.node);
  const onFollowReleased = vi.fn();
  const stopReleased = viewport.onFollowReleased(onFollowReleased);
  expect(latestProps?.onViewportAttach).toBeTypeOf("function");
  let detach: (() => void) | undefined;
  act(() => { detach = latestProps!.onViewportAttach!(viewport); });
  detachFns.push(() => {
    detach?.();
    stopReleased();
    viewport.dispose();
    scroller.node.remove();
  });
  return {
    scroller,
    viewport,
    onFollowReleased,
    wheel: (deltaY: number) => act(() => { scroller.node.dispatchEvent(new WheelEvent("wheel", { deltaY, bubbles: true })); }),
    setAtEnd: (scrollTop: number, isAtEnd: boolean) => {
      scroller.setMetrics({ scrollTop });
      act(() => latestProps!.onIsAtEndChange(isAtEnd));
    },
  };
}

beforeEach(() => {
  latestProps = null;
  scrollToEndMock.mockReset();
});

afterEach(() => {
  cleanup?.();
  cleanup = null;
  document.body.innerHTML = "";
});

describe("V1ThreadTimeline follow-scroll state machine", () => {
  it("starts following, releases immediately on upward wheel while streaming, and stays released across deltas", () => {
    vi.useFakeTimers();
    try {
      const threadId = "t-stream-wheel";
      const baseLines = userTurnLines(threadId, 1);
      const { host, rerender } = mountTimeline({ threadId, lines: baseLines, streaming: { a1: "Hello" } });
      expect(latestProps?.liveFollowEnabled).toBe(true);

      const { scroller, onFollowReleased, wheel, setAtEnd } = attachRealViewport();
      act(() => latestProps!.onContentOverflowChange?.(true));

      wheel(-80);
      expect(latestProps?.liveFollowEnabled).toBe(false);
      expect(onFollowReleased).toHaveBeenCalledTimes(1);

      // Additional upward wheel ticks while released do not re-emit followReleased.
      wheel(-80);
      expect(latestProps?.liveFollowEnabled).toBe(false);
      expect(onFollowReleased).toHaveBeenCalledTimes(1);

      // ScrollToEndButton stays hidden during 150ms debounce, then appears.
      setAtEnd(900, false);
      act(() => vi.advanceTimersByTime(149));
      expect(host.querySelector("[data-scroll-to-end]")).toBeNull();
      act(() => vi.advanceTimersByTime(1));
      expect(host.querySelector("[data-scroll-to-end]")).not.toBeNull();

      // Streaming deltas must not re-enable liveFollowEnabled.
      for (let i = 1; i <= 5; i++) {
        scroller.setMetrics({ scrollHeight: 2000 + i * 120 });
        rerender({ threadId, lines: baseLines, streaming: { a1: `Hello ${"streaming chunk ".repeat(i)}` } });
        expect(latestProps?.liveFollowEnabled).toBe(false);
      }
      expect(host.querySelector("[data-scroll-to-end]")).not.toBeNull();
    } finally {
      vi.useRealTimers();
    }
  });

  it("does not release follow on streaming isAtEnd flicker or upward wheel when already at scrollTop 0", () => {
    const threadId = "t-no-spurious-release";
    const { host } = mountTimeline({ threadId, lines: userTurnLines(threadId, 1), streaming: { a1: "Short" } });
    const { scroller, wheel } = attachRealViewport({ scrollTop: 0, scrollHeight: 500 });
    act(() => latestProps!.onContentOverflowChange?.(true));

    wheel(-60);
    expect(latestProps?.liveFollowEnabled).toBe(true);

    act(() => latestProps!.onIsAtEndChange(false));
    expect(latestProps?.liveFollowEnabled).toBe(true);
    expect(host.querySelector("[data-scroll-to-end]")).toBeNull();

    scroller.setMetrics({ scrollTop: 1200, scrollHeight: 2000 });
    wheel(80);
    expect(latestProps?.liveFollowEnabled).toBe(true);
  });

  it("re-arms follow when scrolling back to bottom edge or clicking ScrollToEndButton", () => {
    vi.useFakeTimers();
    try {
      const threadId = "t-rearm";
      const { host } = mountTimeline({ threadId, lines: userTurnLines(threadId, 1), streaming: { a1: "Chunk 1" } });
      const { scroller, wheel, setAtEnd } = attachRealViewport();
      act(() => latestProps!.onContentOverflowChange?.(true));

      // 1) Release inside 40px end band -> reachedEnd must not prematurely re-arm.
      wheel(-20);
      expect(latestProps?.liveFollowEnabled).toBe(false);
      act(() => latestProps!.onIsAtEndChange(true));
      expect(latestProps?.liveFollowEnabled).toBe(false);

      // 2) Leave end band, wait 150ms, scroll back down -> re-arms follow.
      setAtEnd(800, false);
      expect(latestProps?.liveFollowEnabled).toBe(false);
      act(() => vi.advanceTimersByTime(150));
      expect(host.querySelector("[data-scroll-to-end]")).not.toBeNull();

      setAtEnd(1190, true);
      expect(latestProps?.liveFollowEnabled).toBe(true);
      expect(host.querySelector("[data-scroll-to-end]")).toBeNull();

      // 3) Scrollbar pointerdown -> leave end -> click ScrollToEndButton -> re-arms & scrolls.
      act(() => { scroller.node.dispatchEvent(new MouseEvent("pointerdown", { clientX: 795, bubbles: true })); });
      expect(latestProps?.liveFollowEnabled).toBe(false);
      setAtEnd(400, false);
      act(() => vi.advanceTimersByTime(150));
      const button = host.querySelector<HTMLButtonElement>("[data-scroll-to-end]");
      expect(button).not.toBeNull();

      act(() => button!.click());
      expect(latestProps?.liveFollowEnabled).toBe(true);
      expect(scroller.node.scrollTop).toBe(1200);
      expect(scrollToEndMock).not.toHaveBeenCalled();
      expect(host.querySelector("[data-scroll-to-end]")).toBeNull();
    } finally {
      vi.useRealTimers();
    }
  });

  it("handles Order-B scroll race where onIsAtEndChange(false) fires before viewport scroll navigation", () => {
    const threadId = "t-order-b-race";
    mountTimeline({ threadId, lines: userTurnLines(threadId, 1), streaming: { a1: "Chunk 1" } });
    const { scroller, setAtEnd } = attachRealViewport();

    scroller.setMetrics({ scrollTop: 800 });
    act(() => {
      latestProps!.onIsAtEndChange(false);
      scroller.node.dispatchEvent(new Event("scroll"));
    });
    expect(latestProps?.liveFollowEnabled).toBe(false);

    setAtEnd(1200, true);
    expect(latestProps?.liveFollowEnabled).toBe(true);
  });

  it("re-arms follow and scrolls to end on a new human user message, but ignores older history prepends and child wakes", () => {
    const threadId = "t-user-send";
    const turn2 = userTurnLines(threadId, 2, { runFinished: true });
    const { rerender } = mountTimeline({ threadId, lines: turn2 });
    const { scroller, wheel, setAtEnd } = attachRealViewport();

    wheel(-100);
    setAtEnd(400, false);
    expect(latestProps?.liveFollowEnabled).toBe(false);

    const turn1 = userTurnLines(threadId, 1, { runFinished: true });
    rerender({ threadId, lines: [...turn1, ...turn2] });
    expect(latestProps?.liveFollowEnabled).toBe(false);
    expect(scrollToEndMock).not.toHaveBeenCalled();

    const withWakes = [...turn1, ...turn2, ...userTurnLines(threadId, 3, { from: "child" }), ...userTurnLines(threadId, 4)];
    rerender({ threadId, lines: withWakes });
    expect(latestProps?.liveFollowEnabled).toBe(false);
    expect(scrollToEndMock).not.toHaveBeenCalled();

    rerender({ threadId, lines: withWakes, pending: [{ id: "outbox-1", text: "Follow up question", createdAt: at(100) }] });
    expect(latestProps?.liveFollowEnabled).toBe(true);
    expect(scroller.node.scrollTop).toBe(1200);
    expect(scrollToEndMock).not.toHaveBeenCalled();
  });

  it("handles thread switches and pending sends cleanly under React StrictMode", () => {
    const threadId = "t-strict-mode";
    const baseLines = userTurnLines(threadId, 1, { runFinished: true });
    const { rerender } = mountTimeline({ threadId, lines: baseLines }, { strict: true });
    const { scroller, wheel, setAtEnd } = attachRealViewport();

    wheel(-80);
    setAtEnd(400, false);
    expect(latestProps?.liveFollowEnabled).toBe(false);

    rerender({ threadId, lines: baseLines, pending: [{ id: "strict-req-1", text: "Hello", createdAt: at(200) }] });
    expect(latestProps?.liveFollowEnabled).toBe(true);
    expect(scroller.node.scrollTop).toBe(1200);
    expect(scrollToEndMock).not.toHaveBeenCalled();
  });

  it("resets follow per threadKey (respecting remembered non-end positions) and re-arms on tool output collapse at end", () => {
    const threadA = "t-switch-a";
    const threadB = "t-switch-b";
    rememberTimelinePosition(
      scopedThreadKey(scopeThreadRef(GOAT2_ENVIRONMENT_ID, ThreadId.make(threadB))),
      { rowId: "row-1", offsetWithinRow: 0, scrollOffset: 300, atEnd: false },
      false,
    );

    const { rerender } = mountTimeline({ threadId: threadA, lines: userTurnLines(threadA, 1) });
    const { wheel } = attachRealViewport();
    expect(latestProps?.liveFollowEnabled).toBe(true);

    rerender({ threadId: threadB, lines: userTurnLines(threadB, 1) });
    expect(latestProps?.liveFollowEnabled).toBe(false);

    act(() => latestProps!.onToolOutputCollapsedAtEnd?.());
    expect(latestProps?.liveFollowEnabled).toBe(true);

    rerender({ threadId: threadA, lines: userTurnLines(threadA, 1), streaming: { a1: "Streaming..." } });
    expect(latestProps?.liveFollowEnabled).toBe(true);
    wheel(-60);
    expect(latestProps?.liveFollowEnabled).toBe(false);
  });

  it("renders the parent history divider on forked threads and navigates on click (suppressed when parentThreadLink is set)", () => {
    const onOpenThread = vi.fn();
    const lines = userTurnLines("t-fork-child", 1, { runFinished: true });
    const forkedFromLink = { threadId: "t-source-parent", title: "Original design thread" };
    const { host, rerender } = mountTimeline({ threadId: "t-fork-child", lines, forkedFromLink, onOpenThread });

    const divider = host.querySelector("[data-forked-from-divider]");
    expect(divider?.textContent).toContain("Forked from");
    expect(divider?.textContent).toContain("Original design thread");

    const openBtn = divider?.querySelector<HTMLButtonElement>('button[aria-label="Open parent thread"]');
    expect(openBtn).not.toBeNull();
    act(() => openBtn?.click());
    expect(onOpenThread).toHaveBeenCalledWith("t-source-parent");

    rerender({ threadId: "t-fork-child", lines, parentThreadLink: { threadId: "t-subagent-parent", title: "Owner thread" }, forkedFromLink, onOpenThread });
    expect(host.querySelector("[data-forked-from-divider]")).toBeNull();
  });

  it("keeps liveFollowEnabled released after PageUp during active streaming and shows ScrollToEndButton after 150ms", () => {
    vi.useFakeTimers();
    try {
      const threadId = "t-stream-pageup";
      const baseLines = userTurnLines(threadId, 1);
      const { host, rerender } = mountTimeline({ threadId, lines: baseLines, streaming: { a1: "Initial" } });
      const { scroller } = attachRealViewport();
      act(() => latestProps!.onContentOverflowChange?.(true));

      act(() => {
        scroller.node.dispatchEvent(new KeyboardEvent("keydown", { key: "PageUp", bubbles: true }));
        scroller.setMetrics({ scrollTop: 700, scrollHeight: 2100 });
        latestProps!.onIsAtEndChange(false);
        latestProps!.onIsAtEndChange(true);
      });
      expect(latestProps?.liveFollowEnabled).toBe(false);

      for (let i = 1; i <= 3; i++) {
        scroller.setMetrics({ scrollHeight: 2100 + i * 100 });
        rerender({ threadId, lines: baseLines, streaming: { a1: `Initial ${"delta ".repeat(i)}` } });
        expect(latestProps?.liveFollowEnabled).toBe(false);
      }

      act(() => vi.advanceTimersByTime(150));
      expect(host.querySelector("[data-scroll-to-end]")).not.toBeNull();
    } finally {
      vi.useRealTimers();
    }
  });
});
