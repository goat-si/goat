// @vitest-environment jsdom
import { StrictMode, act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { LegendListRef } from "@legendapp/list/react";
import {
  attachTimelineViewport,
  type TimelineViewport,
} from "../../../components/chat/timelineViewport.ts";
import { rememberTimelinePosition } from "../../../components/chat/timelineScrollAnchoring.ts";
import { scopedThreadKey, scopeThreadRef } from "@goat2/client-runtime/environment";
import { ThreadId } from "@goat2/contracts";
import { GOAT2_ENVIRONMENT_ID } from "../environment.ts";
import { item, line } from "../../../../host/fakeHost.ts";
import type { LogLine } from "../../../../host/wire.ts";

interface CapturedTimelineProps {
  readonly listRef: React.RefObject<LegendListRef | null>;
  readonly liveFollowEnabled: boolean;
  readonly onViewportAttach?: (viewport: TimelineViewport) => () => void;
  readonly onIsAtEndChange: (isAtEnd: boolean) => void;
  readonly onContentOverflowChange?: (overflows: boolean) => void;
  readonly onToolOutputCollapsedAtEnd?: () => void;
}

let latestProps: CapturedTimelineProps | null = null;
const liveFollowHistory: boolean[] = [];
const scrollToEndMock = vi.fn();

vi.mock("../../../components/chat/MessagesTimeline.tsx", () => ({
  MessagesTimeline: (props: CapturedTimelineProps) => {
    latestProps = props;
    liveFollowHistory.push(props.liveFollowEnabled);
    props.listRef.current = {
      scrollToEnd: scrollToEndMock,
    } as unknown as LegendListRef;
    return createElement("div", {
      "data-testid": "mock-messages-timeline",
      "data-live-follow": String(props.liveFollowEnabled),
    });
  },
}));

import { V1ThreadTimeline } from "./V1ThreadTimeline.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const BASE_TIME = Date.parse("2026-12-01T19:00:00.000Z");
const at = (seconds: number) => new Date(BASE_TIME + seconds * 1000).toISOString();

function userTurnLines(
  threadId: string,
  turn: number,
  options?: { readonly runFinished?: boolean; readonly from?: "user" | "child" },
): LogLine[] {
  const inputId = `i-${turn}`;
  const runId = `r-${turn}`;
  const seqBase = turn * 10;
  const from =
    options?.from === "child"
      ? ({ kind: "child", threadId: `child-${turn}` } as const)
      : ({ kind: "user" } as const);
  const result: LogLine[] = [
    line(seqBase + 1, at(seqBase + 1), {
      type: "input.accepted",
      inputId,
      from,
      mode: "followup",
      text: `Prompt ${turn}`,
      clientRequestId: `req-${turn}`,
    }),
    line(seqBase + 2, at(seqBase + 2), {
      type: "run.started",
      runId,
      inputIds: [inputId],
      generation: 1,
      engineRef: null,
    }),
  ];
  if (options?.runFinished) {
    result.push(
      line(seqBase + 3, at(seqBase + 3), {
        type: "item.completed",
        runId,
        engineLocator: null,
        item: item(threadId, runId, `a-${turn}`, at(seqBase + 3), {
          type: "assistant_message",
          messageId: `m-a-${turn}`,
          text: `Answer ${turn}`,
          streaming: false,
        } as never),
      }),
      line(seqBase + 4, at(seqBase + 4), {
        type: "run.finished",
        runId,
        outcome: "completed",
      }),
    );
  }
  return result;
}

function makeScrollNode(metrics: { scrollTop: number; scrollHeight: number; clientHeight: number }) {
  const node = document.createElement("div");
  document.body.appendChild(node);
  let { scrollTop, scrollHeight, clientHeight } = metrics;
  Object.defineProperty(node, "scrollTop", {
    configurable: true,
    get: () => scrollTop,
    set: (v: number) => {
      scrollTop = v;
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
    setMetrics(next: Partial<{ scrollTop: number; scrollHeight: number; clientHeight: number }>) {
      if (next.scrollTop !== undefined) scrollTop = next.scrollTop;
      if (next.scrollHeight !== undefined) scrollHeight = next.scrollHeight;
      if (next.clientHeight !== undefined) clientHeight = next.clientHeight;
    },
  };
}

let cleanup: (() => void) | null = null;
let detachFns: Array<() => void> = [];

function mountTimeline(props: React.ComponentProps<typeof V1ThreadTimeline>) {
  const host = document.createElement("div");
  document.body.appendChild(host);
  const root = createRoot(host);
  act(() => root.render(createElement(V1ThreadTimeline, props)));
  cleanup = () => {
    for (const fn of detachFns.splice(0)) fn();
    act(() => root.unmount());
    host.remove();
  };
  return {
    host,
    rerender(next: React.ComponentProps<typeof V1ThreadTimeline>) {
      act(() => root.render(createElement(V1ThreadTimeline, next)));
    },
  };
}

function attachRealViewport(metrics: { scrollTop: number; scrollHeight: number; clientHeight: number }) {
  const scroller = makeScrollNode(metrics);
  const viewport = attachTimelineViewport(scroller.node);
  const onFollowReleased = vi.fn();
  const stopReleased = viewport.onFollowReleased(onFollowReleased);
  expect(latestProps?.onViewportAttach).toBeTypeOf("function");
  let detach: (() => void) | undefined;
  act(() => {
    detach = latestProps!.onViewportAttach!(viewport);
  });
  detachFns.push(() => {
    detach?.();
    stopReleased();
    viewport.dispose();
    scroller.node.remove();
  });
  return { scroller, viewport, onFollowReleased };
}

beforeEach(() => {
  latestProps = null;
  liveFollowHistory.length = 0;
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
      const { host, rerender } = mountTimeline({
        threadId,
        lines: baseLines,
        streaming: { a1: "Hello" },
        onOpenThread: () => {},
      });

      expect(latestProps?.liveFollowEnabled).toBe(true);
      const { scroller, onFollowReleased } = attachRealViewport({
        scrollTop: 1200,
        scrollHeight: 2000,
        clientHeight: 800,
      });
      act(() => latestProps!.onContentOverflowChange?.(true));

      // User wheels up while the provider streams.
      act(() => {
        scroller.node.dispatchEvent(new WheelEvent("wheel", { deltaY: -80, bubbles: true }));
      });
      expect(latestProps?.liveFollowEnabled).toBe(false);
      expect(onFollowReleased).toHaveBeenCalledTimes(1);

      // Additional upward wheel ticks while already released do not repeatedly emit followReleased.
      act(() => {
        scroller.node.dispatchEvent(new WheelEvent("wheel", { deltaY: -80, bubbles: true }));
      });
      expect(latestProps?.liveFollowEnabled).toBe(false);
      expect(onFollowReleased).toHaveBeenCalledTimes(1);

      // Viewport leaves end band; ScrollToEndButton stays hidden during 150ms debounce, then appears.
      scroller.setMetrics({ scrollTop: 900 });
      act(() => latestProps!.onIsAtEndChange(false));
      act(() => vi.advanceTimersByTime(149));
      expect(host.querySelector("[data-scroll-to-end]")).toBeNull();
      act(() => vi.advanceTimersByTime(1));
      expect(host.querySelector("[data-scroll-to-end]")).not.toBeNull();

      // Subsequent high-frequency streaming deltas MUST NOT re-enable liveFollowEnabled.
      for (let i = 1; i <= 5; i++) {
        scroller.setMetrics({ scrollHeight: 2000 + i * 120 });
        rerender({
          threadId,
          lines: baseLines,
          streaming: { a1: `Hello ${"streaming chunk ".repeat(i)}` },
          onOpenThread: () => {},
        });
        expect(latestProps?.liveFollowEnabled).toBe(false);
      }
      expect(host.querySelector("[data-scroll-to-end]")).not.toBeNull();
    } finally {
      vi.useRealTimers();
    }
  });

  it("does not release follow on streaming isAtEnd flicker or upward wheel when already at scrollTop 0", () => {
    const threadId = "t-no-spurious-release";
    const baseLines = userTurnLines(threadId, 1);
    const { host } = mountTimeline({
      threadId,
      lines: baseLines,
      streaming: { a1: "Short" },
      onOpenThread: () => {},
    });
    const { scroller } = attachRealViewport({
      scrollTop: 0,
      scrollHeight: 500,
      clientHeight: 800,
    });
    act(() => latestProps!.onContentOverflowChange?.(true));

    // Upward wheel at top of short thread cannot scroll up -> stays following.
    act(() => {
      scroller.node.dispatchEvent(new WheelEvent("wheel", { deltaY: -60, bubbles: true }));
    });
    expect(latestProps?.liveFollowEnabled).toBe(true);

    // Transient isAtEnd(false) during streaming growth does not release follow or flash ScrollToEndButton.
    act(() => latestProps!.onIsAtEndChange(false));
    expect(latestProps?.liveFollowEnabled).toBe(true);
    expect(host.querySelector("[data-scroll-to-end]")).toBeNull();

    // Downward wheel while following also keeps follow active.
    scroller.setMetrics({ scrollTop: 1200, scrollHeight: 2000, clientHeight: 800 });
    act(() => {
      scroller.node.dispatchEvent(new WheelEvent("wheel", { deltaY: 80, bubbles: true }));
    });
    expect(latestProps?.liveFollowEnabled).toBe(true);
  });

  it("re-arms follow when scrolling back to bottom edge or clicking ScrollToEndButton", () => {
    vi.useFakeTimers();
    try {
      const threadId = "t-rearm";
      const baseLines = userTurnLines(threadId, 1);
      const { host } = mountTimeline({
        threadId,
        lines: baseLines,
        streaming: { a1: "Chunk 1" },
        onOpenThread: () => {},
      });
      const { scroller } = attachRealViewport({
        scrollTop: 1200,
        scrollHeight: 2000,
        clientHeight: 800,
      });
      act(() => latestProps!.onContentOverflowChange?.(true));

      // 1) Release via upward wheel, stay inside 40px end band -> reachedEnd must NOT prematurely re-arm.
      act(() => {
        scroller.node.dispatchEvent(new WheelEvent("wheel", { deltaY: -20, bubbles: true }));
      });
      expect(latestProps?.liveFollowEnabled).toBe(false);
      act(() => latestProps!.onIsAtEndChange(true));
      expect(latestProps?.liveFollowEnabled).toBe(false);

      // 2) Leave end band, wait 150ms debounce, then scroll back down to bottom -> re-arms follow!
      scroller.setMetrics({ scrollTop: 800 });
      act(() => latestProps!.onIsAtEndChange(false));
      expect(latestProps?.liveFollowEnabled).toBe(false);
      act(() => vi.advanceTimersByTime(150));
      expect(host.querySelector("[data-scroll-to-end]")).not.toBeNull();

      scroller.setMetrics({ scrollTop: 1190 });
      act(() => latestProps!.onIsAtEndChange(true));
      expect(latestProps?.liveFollowEnabled).toBe(true);
      expect(host.querySelector("[data-scroll-to-end]")).toBeNull();

      // 3) Release again via scrollbar pointerdown, leave end, click ScrollToEndButton -> re-arms + scrolls to end!
      act(() => {
        scroller.node.dispatchEvent(new MouseEvent("pointerdown", { clientX: 795, bubbles: true }));
      });
      expect(latestProps?.liveFollowEnabled).toBe(false);
      scroller.setMetrics({ scrollTop: 400 });
      act(() => latestProps!.onIsAtEndChange(false));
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
    const baseLines = userTurnLines(threadId, 1);
    mountTimeline({
      threadId,
      lines: baseLines,
      streaming: { a1: "Chunk 1" },
      onOpenThread: () => {},
    });
    const { scroller } = attachRealViewport({
      scrollTop: 1200,
      scrollHeight: 2000,
      clientHeight: 800,
    });

    // Simulate LegendList's onScroll reporting isAtEnd=false BEFORE attachTimelineViewport's scroll listener fires.
    scroller.setMetrics({ scrollTop: 800 });
    act(() => {
      latestProps!.onIsAtEndChange(false);
      scroller.node.dispatchEvent(new Event("scroll"));
    });
    expect(latestProps?.liveFollowEnabled).toBe(false);

    // User scrolls directly back down to bottom in one jump -> MUST re-arm follow!
    scroller.setMetrics({ scrollTop: 1200 });
    act(() => latestProps!.onIsAtEndChange(true));
    expect(latestProps?.liveFollowEnabled).toBe(true);
  });

  it("re-arms follow and scrolls to end on a new human user message, but ignores older history prepends and child wakes", () => {
    const threadId = "t-user-send";
    const turn2 = userTurnLines(threadId, 2, { runFinished: true });
    const { rerender } = mountTimeline({
      threadId,
      lines: turn2,
      streaming: {},
      onOpenThread: () => {},
    });
    const { scroller } = attachRealViewport({
      scrollTop: 1200,
      scrollHeight: 2000,
      clientHeight: 800,
    });

    // User scrolls up to read history.
    act(() => {
      scroller.node.dispatchEvent(new WheelEvent("wheel", { deltaY: -100, bubbles: true }));
    });
    scroller.setMetrics({ scrollTop: 400 });
    act(() => latestProps!.onIsAtEndChange(false));
    expect(latestProps?.liveFollowEnabled).toBe(false);

    // Prepending older history via "Load earlier" MUST NOT re-arm follow.
    const turn1 = userTurnLines(threadId, 1, { runFinished: true });
    rerender({
      threadId,
      lines: [...turn1, ...turn2],
      streaming: {},
      onOpenThread: () => {},
    });
    expect(latestProps?.liveFollowEnabled).toBe(false);
    expect(scrollToEndMock).not.toHaveBeenCalled();

    // A child/agent wake or queued turn starting later in log lines MUST NOT yank a reading user to bottom.
    const childWake = userTurnLines(threadId, 3, { from: "child" });
    const queuedTurnStart = userTurnLines(threadId, 4);
    rerender({
      threadId,
      lines: [...turn1, ...turn2, ...childWake, ...queuedTurnStart],
      streaming: {},
      onOpenThread: () => {},
    });
    expect(latestProps?.liveFollowEnabled).toBe(false);
    expect(scrollToEndMock).not.toHaveBeenCalled();

    // Human sends a new message from composer (pending outbox) -> re-arms follow and pins the scroll node to its end.
    rerender({
      threadId,
      lines: [...turn1, ...turn2, ...childWake, ...queuedTurnStart],
      streaming: {},
      pending: [{ id: "outbox-1", text: "Follow up question", createdAt: at(100) }],
      onOpenThread: () => {},
    });
    expect(latestProps?.liveFollowEnabled).toBe(true);
    expect(scroller.node.scrollTop).toBe(1200);
    expect(scrollToEndMock).not.toHaveBeenCalled();
  });

  it("handles thread switches and pending sends cleanly under React StrictMode", () => {
    const host = document.createElement("div");
    document.body.appendChild(host);
    const root = createRoot(host);
    const renderStrict = (props: React.ComponentProps<typeof V1ThreadTimeline>) => {
      act(() => root.render(createElement(StrictMode, null, createElement(V1ThreadTimeline, props))));
    };
    cleanup = () => {
      for (const fn of detachFns.splice(0)) fn();
      act(() => root.unmount());
      host.remove();
    };

    const threadId = "t-strict-mode";
    const baseLines = userTurnLines(threadId, 1, { runFinished: true });
    renderStrict({ threadId, lines: baseLines, streaming: {}, onOpenThread: () => {} });
    const { scroller } = attachRealViewport({ scrollTop: 1200, scrollHeight: 2000, clientHeight: 800 });

    act(() => {
      scroller.node.dispatchEvent(new WheelEvent("wheel", { deltaY: -80, bubbles: true }));
    });
    scroller.setMetrics({ scrollTop: 400 });
    act(() => latestProps!.onIsAtEndChange(false));
    expect(latestProps?.liveFollowEnabled).toBe(false);

    renderStrict({
      threadId,
      lines: baseLines,
      streaming: {},
      pending: [{ id: "strict-req-1", text: "Hello", createdAt: at(200) }],
      onOpenThread: () => {},
    });
    expect(latestProps?.liveFollowEnabled).toBe(true);
    expect(scroller.node.scrollTop).toBe(1200);
    expect(scrollToEndMock).not.toHaveBeenCalled();
  });

  it("resets follow per threadKey (respecting remembered non-end positions) and re-arms on tool output collapse at end", () => {
    const threadA = "t-switch-a";
    const threadB = "t-switch-b";
    const threadBKey = scopedThreadKey(scopeThreadRef(GOAT2_ENVIRONMENT_ID, ThreadId.make(threadB)));
    rememberTimelinePosition(
      threadBKey,
      { rowId: "row-1", offsetWithinRow: 0, scrollOffset: 300, atEnd: false },
      false,
    );

    const { rerender } = mountTimeline({
      threadId: threadA,
      lines: userTurnLines(threadA, 1),
      streaming: {},
      onOpenThread: () => {},
    });
    const { scroller } = attachRealViewport({
      scrollTop: 1200,
      scrollHeight: 2000,
      clientHeight: 800,
    });
    expect(latestProps?.liveFollowEnabled).toBe(true);

    // Switch to threadB which was remembered away from end -> starts released!
    rerender({
      threadId: threadB,
      lines: userTurnLines(threadB, 1),
      streaming: {},
      onOpenThread: () => {},
    });
    expect(latestProps?.liveFollowEnabled).toBe(false);

    // Collapsing a tool output that settles at the end re-arms follow cleanly.
    act(() => latestProps!.onToolOutputCollapsedAtEnd?.());
    expect(latestProps?.liveFollowEnabled).toBe(true);

    // Switch back to fresh threadA -> starts following, and existing viewport listener targets threadA.
    rerender({
      threadId: threadA,
      lines: userTurnLines(threadA, 1),
      streaming: { a1: "Streaming..." },
      onOpenThread: () => {},
    });
    expect(latestProps?.liveFollowEnabled).toBe(true);
    act(() => {
      scroller.node.dispatchEvent(new WheelEvent("wheel", { deltaY: -60, bubbles: true }));
    });
    expect(latestProps?.liveFollowEnabled).toBe(false);
  });

  it("renders the parent history divider on forked threads and navigates on click (suppressed when parentThreadLink is set)", () => {
    const onOpenThread = vi.fn();
    const { host, rerender } = mountTimeline({
      threadId: "t-fork-child",
      lines: userTurnLines("t-fork-child", 1, { runFinished: true }),
      streaming: {},
      forkedFromLink: { threadId: "t-source-parent", title: "Original design thread" },
      onOpenThread,
    });

    const divider = host.querySelector("[data-forked-from-divider]");
    expect(divider).not.toBeNull();
    expect(divider?.textContent).toContain("Forked from");
    expect(divider?.textContent).toContain("Original design thread");

    const openBtn = divider?.querySelector<HTMLButtonElement>('button[aria-label="Open parent thread"]');
    expect(openBtn).not.toBeNull();
    act(() => openBtn?.click());
    expect(onOpenThread).toHaveBeenCalledWith("t-source-parent");

    // When parentThreadLink is present (subagent thread), forkedFrom divider is not duplicated.
    rerender({
      threadId: "t-fork-child",
      lines: userTurnLines("t-fork-child", 1, { runFinished: true }),
      streaming: {},
      parentThreadLink: { threadId: "t-subagent-parent", title: "Owner thread" },
      forkedFromLink: { threadId: "t-source-parent", title: "Original design thread" },
      onOpenThread,
    });
    expect(host.querySelector("[data-forked-from-divider]")).toBeNull();
  });

  it("keeps liveFollowEnabled released after PageUp during active streaming and shows ScrollToEndButton after 150ms", () => {
    vi.useFakeTimers();
    try {
      const threadId = "t-stream-pageup";
      const baseLines = userTurnLines(threadId, 1);
      const { host, rerender } = mountTimeline({
        threadId,
        lines: baseLines,
        streaming: { a1: "Initial" },
        onOpenThread: () => {},
      });
      const { scroller } = attachRealViewport({
        scrollTop: 1200,
        scrollHeight: 2000,
        clientHeight: 800,
      });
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
        rerender({
          threadId,
          lines: baseLines,
          streaming: { a1: `Initial ${"delta ".repeat(i)}` },
          onOpenThread: () => {},
        });
        expect(latestProps?.liveFollowEnabled).toBe(false);
      }

      act(() => vi.advanceTimersByTime(150));
      expect(host.querySelector("[data-scroll-to-end]")).not.toBeNull();
    } finally {
      vi.useRealTimers();
    }
  });
});
