// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { LegendListRef } from "@legendapp/list/react";
import { MessageId } from "@goat/contracts";
import {
  deriveTimelineEntriesFromVisibleTurnItemsWithState,
  type TimelineEntry,
} from "../../../session-logic.ts";
import type { MessagesTimelineHistoryControls } from "../../../components/chat/MessagesTimeline.tsx";
import {
  computeStableMessagesTimelineRows,
  deriveMessagesTimelineRows,
  type MessagesTimelineRow,
} from "../../../components/chat/MessagesTimeline.logic.ts";
import {
  attachTimelineViewport,
  type TimelineViewport,
} from "../../../components/chat/timelineViewport.ts";
import { item, line } from "../../../../host/fakeHost.ts";
import type { LogLine } from "../../../../host/wire.ts";
import { projectGoat2Lines } from "./projectThread.ts";
import {
  computeEstimatedTimelineItemSize,
  estimateTimelineRowHeight,
  getTimelineRowSizeBucket,
  MAX_TIMELINE_ROW_ESTIMATE_PX,
} from "./timelineItemSizeEstimate.ts";
import {
  capturePrependScrollAnchor,
  restorePrependScrollPosition,
} from "./timelinePrependAnchor.ts";
import {
  computeInitialTailStartSeq,
  INITIAL_TAIL_TURNS,
  LOAD_EARLIER_TURN_STEP,
  sliceTailLines,
} from "./timelineTailWindow.ts";

interface CapturedMessagesTimelineProps {
  readonly listRef: React.RefObject<LegendListRef | null>;
  readonly timelineEntries: ReadonlyArray<TimelineEntry>;
  readonly liveFollowEnabled: boolean;
  readonly historyControls?: MessagesTimelineHistoryControls | undefined;
  readonly getRowItemType?: (row: MessagesTimelineRow, index: number) => string;
  readonly resolveEstimatedItemSize?: (rows: ReadonlyArray<MessagesTimelineRow>) => number;
  readonly onViewportAttach?: (viewport: TimelineViewport) => () => void;
  readonly onIsAtEndChange: (isAtEnd: boolean) => void;
  readonly onContentOverflowChange?: (overflows: boolean) => void;
}

let latestProps: CapturedMessagesTimelineProps | null = null;
const scrollToEndMock = vi.fn();

vi.mock("../../../components/chat/MessagesTimeline.tsx", () => ({
  MessagesTimeline: (props: CapturedMessagesTimelineProps) => {
    latestProps = props;
    if (!props.listRef.current) {
      props.listRef.current = {
        scrollToEnd: scrollToEndMock,
        getScrollableNode: () => null,
      } as unknown as LegendListRef;
    }
    return createElement("div", {
      "data-testid": "mock-messages-timeline",
      "data-entry-count": String(props.timelineEntries.length),
      "data-live-follow": String(props.liveFollowEnabled),
    });
  },
}));

import { V1ThreadTimeline } from "./V1ThreadTimeline.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const BASE_MS = Date.parse("2026-12-01T12:00:00.000Z");
const isoAt = (sec: number) => new Date(BASE_MS + sec * 1000).toISOString();

function buildSyntheticTurns(threadId: string, turnCount: number, startTurn = 1): LogLine[] {
  const result: LogLine[] = [];
  for (let t = startTurn; t < startTurn + turnCount; t++) {
    const seqBase = (t - 1) * 6;
    const inputId = `in-${t}`;
    const runId = `run-${t}`;
    result.push(
      line(seqBase + 1, isoAt(seqBase + 1), {
        type: "input.accepted",
        inputId,
        from: { kind: "user" },
        mode: "followup",
        text: `Turn ${t} prompt: inspect module ${t % 12}`,
        clientRequestId: `req-${t}`,
      }),
      line(seqBase + 2, isoAt(seqBase + 2), {
        type: "run.started",
        runId,
        inputIds: [inputId],
        generation: t,
        engineRef: null,
      }),
      line(seqBase + 3, isoAt(seqBase + 3), {
        type: "item.completed",
        runId,
        engineLocator: null,
        item: item(threadId, runId, `cmd-${t}`, isoAt(seqBase + 3), {
          type: "command_execution",
          input: `rg "symbol_${t}" src/`,
          status: "completed",
        } as never),
      }),
      line(seqBase + 4, isoAt(seqBase + 4), {
        type: "item.completed",
        runId,
        engineLocator: null,
        item: item(threadId, runId, `msg-${t}`, isoAt(seqBase + 4), {
          type: "assistant_message",
          messageId: `m-a-${t}`,
          text:
            t % 25 === 0
              ? `Detailed report for turn ${t}\n\n\`\`\`ts\n${"const line = 1;\n".repeat(45)}\`\`\``
              : `Completed turn ${t} successfully.`,
          streaming: false,
        } as never),
      }),
      line(seqBase + 5, isoAt(seqBase + 5), {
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
    setMetrics(next: Partial<{ scrollTop: number; scrollHeight: number; clientHeight: number }>) {
      if (next.scrollTop !== undefined) scrollTop = next.scrollTop;
      if (next.scrollHeight !== undefined) scrollHeight = next.scrollHeight;
      if (next.clientHeight !== undefined) clientHeight = next.clientHeight;
    },
  };
}

function makeMessageRow(id: string, role: "user" | "assistant", text: string): MessagesTimelineRow {
  return {
    kind: "message",
    id,
    createdAt: "2026-12-01T12:00:00.000Z",
    message: {
      id: MessageId.make(id),
      role,
      text,
      runId: null,
      streaming: false,
      createdAt: "2026-12-01T12:00:00.000Z",
      updatedAt: "2026-12-01T12:00:00.000Z",
    },
    durationStart: "2026-12-01T12:00:00.000Z",
    showAssistantMeta: role === "assistant",
    showAssistantCopyButton: role === "assistant",
    assistantCopyStreaming: false,
  };
}

let cleanups: Array<() => void> = [];

function mountTimeline(props: React.ComponentProps<typeof V1ThreadTimeline>) {
  const host = document.createElement("div");
  document.body.appendChild(host);
  const root = createRoot(host);
  act(() => root.render(createElement(V1ThreadTimeline, props)));
  cleanups.push(() => {
    act(() => root.unmount());
    host.remove();
  });
  return {
    host,
    rerender(next: React.ComponentProps<typeof V1ThreadTimeline>) {
      act(() => root.render(createElement(V1ThreadTimeline, next)));
    },
  };
}

beforeEach(() => {
  latestProps = null;
  scrollToEndMock.mockReset();
  cleanups = [];
});

afterEach(() => {
  for (const fn of cleanups.splice(0).reverse()) fn();
  vi.restoreAllMocks();
  document.body.innerHTML = "";
});

describe("desktop tail hydration, size-bucketed virtualizer, follow-pin & prepend anchoring", () => {
  it("hydrates a synthetic 300-turn thread to a compact bottom tail with fast initial mount while keeping small threads untouched", () => {
    const threadId = "t-300-turns";
    const lines300 = buildSyntheticTurns(threadId, 300);

    // Baseline (before): projecting all 300 turns eagerly.
    const tFullStart = performance.now();
    const fullProjected = projectGoat2Lines(threadId, lines300);
    const fullMs = performance.now() - tFullStart;

    // Optimized (after): bottom-tail initial hydration in V1ThreadTimeline.
    const tTailStart = performance.now();
    const { rerender } = mountTimeline({
      threadId,
      lines: lines300,
      streaming: {},
      onOpenThread: () => {},
    });
    const tailMountMs = performance.now() - tTailStart;

    const startSeq = computeInitialTailStartSeq(lines300);
    expect(startSeq).not.toBeNull();
    const sliced = sliceTailLines(lines300, startSeq);
    expect(sliced.hiddenLineCount).toBeGreaterThan(1_000);

    const tTailProjStart = performance.now();
    const tailProjected = projectGoat2Lines(threadId, sliced.visibleLines, undefined, {
      hiddenPrefixLines: lines300.slice(0, sliced.startIndex),
    });
    const tailProjMs = performance.now() - tTailProjStart;
    expect(tailProjected.visibleTurnItems.length).toBe(INITIAL_TAIL_TURNS * 3);

    // 300 turns * 3 items/turn = 900 items full vs bounded tail (16 turns * 3 = 48 items).
    expect(fullProjected.visibleTurnItems.length).toBe(900);
    expect(latestProps?.timelineEntries.length).toBe(INITIAL_TAIL_TURNS * 3);
    expect(latestProps?.timelineEntries.length).toBeLessThan(80);
    expect(latestProps?.historyControls?.hasMoreHistory).toBe(true);
    expect(latestProps?.getRowItemType).toBe(getTimelineRowSizeBucket);
    expect(latestProps?.resolveEstimatedItemSize).toBe(computeEstimatedTimelineItemSize);
    expect(tailMountMs).toBeLessThan(Math.max(fullMs * 5 + 500, 1_500));
    console.info(
      `[desktopTailBench] 300-turn thread (${lines300.length} lines): before=${fullProjected.visibleTurnItems.length} items (${fullMs.toFixed(2)}ms projection), after=${latestProps?.timelineEntries.length} items (${tailProjMs.toFixed(2)}ms tail projection, ${tailMountMs.toFixed(2)}ms full React mount)`,
    );

    // Small/medium threads (<= 20 turns) render every item directly with no local hiding.
    const lines12 = buildSyntheticTurns("t-small-12", 12);
    rerender({
      threadId: "t-small-12",
      lines: lines12,
      streaming: {},
      onOpenThread: () => {},
    });
    expect(latestProps?.timelineEntries.length).toBe(36);
    expect(latestProps?.historyControls).toBeUndefined();
  });

  it("buckets row estimates by kind and size so a single huge assistant report never inflates sibling estimates", () => {
    const shortRows: MessagesTimelineRow[] = [];
    for (let i = 0; i < 30; i++) {
      shortRows.push(makeMessageRow(`u-${i}`, "user", `Short question ${i}`));
      shortRows.push(makeMessageRow(`a-${i}`, "assistant", `Concise answer ${i}.`));
    }

    const hugeReport = makeMessageRow(
      "a-huge",
      "assistant",
      `# Massive Architecture Report\n\n${"```ts\nexport function step() { return 42; }\n```\n".repeat(120)}\n${"| col1 | col2 |\n".repeat(40)}`,
    );

    const baselineWindowEstimate = computeEstimatedTimelineItemSize(shortRows);
    const withHugeOutlier = computeEstimatedTimelineItemSize([...shortRows, hugeReport]);
    const evenLargerReport = makeMessageRow(
      "a-gigantic",
      "assistant",
      `${hugeReport.kind === "message" ? hugeReport.message.text : ""}\n${"extra line\n".repeat(1000)}`,
    );
    const withGiganticOutlier = computeEstimatedTimelineItemSize([...shortRows, evenLargerReport]);

    // Huge report is safely capped and lands in its own xl bucket, leaving short rows and window median uninflated.
    const hugeHeight = estimateTimelineRowHeight(hugeReport);
    expect(hugeHeight).toBe(MAX_TIMELINE_ROW_ESTIMATE_PX);
    expect(estimateTimelineRowHeight(evenLargerReport)).toBe(MAX_TIMELINE_ROW_ESTIMATE_PX);
    expect(getTimelineRowSizeBucket(hugeReport)).toBe("message:assistant:xl");
    expect(getTimelineRowSizeBucket(shortRows[1]!)).not.toBe(getTimelineRowSizeBucket(hugeReport));
    expect(withHugeOutlier).toBeLessThanOrEqual(estimateTimelineRowHeight(shortRows[1]!));
    expect(withGiganticOutlier).toBe(withHugeOutlier);
    expect(Math.abs(withHugeOutlier - baselineWindowEstimate)).toBeLessThanOrEqual(10);

    // Compact vs expanded work groups map to distinct buckets.
    const compactWork: MessagesTimelineRow = {
      kind: "work",
      id: "w-compact",
      createdAt: "2026-12-01T12:00:00.000Z",
      groupedEntries: [{ id: "e1" } as never],
      isExpandedToolGroup: false,
    };
    const expandedWork: MessagesTimelineRow = {
      kind: "work",
      id: "w-expanded",
      createdAt: "2026-12-01T12:00:00.000Z",
      groupedEntries: Array.from({ length: 14 }, (_, idx) => ({ id: `e-${idx}` }) as never),
      isExpandedToolGroup: true,
    };
    expect(getTimelineRowSizeBucket(compactWork)).not.toBe(getTimelineRowSizeBucket(expandedWork));
    expect(estimateTimelineRowHeight(expandedWork)).toBeLessThanOrEqual(MAX_TIMELINE_ROW_ESTIMATE_PX);
  });

  it("holds follow-pin through 80px+ tall streaming height jumps and releases immediately on intentional scroll-up", () => {
    const threadId = "t-tall-stream-follow";
    const lines = buildSyntheticTurns(threadId, 2);
    const { rerender } = mountTimeline({
      threadId,
      lines,
      streaming: { live1: "Starting..." },
      onOpenThread: () => {},
    });

    const scroller = makeScrollNode({ scrollTop: 1200, scrollHeight: 2000, clientHeight: 800 });
    const viewport = attachTimelineViewport(scroller.node);
    const detach = latestProps!.onViewportAttach!(viewport);
    cleanups.push(() => {
      detach();
      viewport.dispose();
      scroller.node.remove();
    });

    expect(latestProps?.liveFollowEnabled).toBe(true);

    // Tall streaming growth: +120px chunk arrives, transiently pushing distanceFromEnd > 40px.
    scroller.setMetrics({ scrollHeight: 2120 });
    act(() => {
      latestProps!.onIsAtEndChange(false);
    });
    expect(latestProps?.liveFollowEnabled).toBe(true);

    // Minor virtualizer reflow scrollTop drift (12px) during simultaneous +140px growth must NOT release follow.
    scroller.setMetrics({ scrollHeight: 2260, scrollTop: 1188 });
    act(() => {
      scroller.node.dispatchEvent(new Event("scroll"));
    });
    expect(latestProps?.liveFollowEnabled).toBe(true);

    // Non-upward interaction (click inside message or PageDown) while pinned during tall +100px jump holds follow.
    scroller.setMetrics({ scrollTop: 1460, scrollHeight: 2260 });
    act(() => {
      latestProps!.onIsAtEndChange(true);
    });
    scroller.setMetrics({ scrollHeight: 2380 });
    act(() => {
      scroller.node.dispatchEvent(new MouseEvent("pointerdown", { clientX: 300, bubbles: true }));
      scroller.node.dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowDown", bubbles: true }));
    });
    expect(latestProps?.liveFollowEnabled).toBe(true);

    // Rerender with tall streamed code block keeps follow pinned.
    rerender({
      threadId,
      lines,
      streaming: { live1: `Starting...\n\`\`\`ts\n${"const x = 1;\n".repeat(20)}\`\`\`` },
      onOpenThread: () => {},
    });
    expect(latestProps?.liveFollowEnabled).toBe(true);

    // Intentional user scroll-up (wheel up) IMMEDIATELY releases follow-pin.
    act(() => {
      scroller.node.dispatchEvent(new WheelEvent("wheel", { deltaY: -80, bubbles: true }));
    });
    expect(latestProps?.liveFollowEnabled).toBe(false);

    // Re-arm at bottom, then verify PageUp immediately releases follow-pin too.
    scroller.setMetrics({ scrollTop: 1580, scrollHeight: 2380 });
    act(() => {
      latestProps!.onIsAtEndChange(false);
      latestProps!.onIsAtEndChange(true);
    });
    expect(latestProps?.liveFollowEnabled).toBe(true);
    act(() => {
      scroller.node.dispatchEvent(new KeyboardEvent("keydown", { key: "PageUp", bubbles: true }));
    });
    expect(latestProps?.liveFollowEnabled).toBe(false);
  });

  it("preserves exact reading scroll position (zero jump) on Load earlier local expansion and host page prepend", () => {
    const threadId = "t-load-earlier-anchor";
    const localLines = buildSyntheticTurns(threadId, 45, 11); // turns 11..55 locally
    const onLoadOlder = vi.fn();

    const { rerender } = mountTimeline({
      threadId,
      lines: localLines,
      streaming: {},
      history: { hasOlder: true, loading: false, error: null, onLoadOlder },
      onOpenThread: () => {},
    });

    const scroller = makeScrollNode({ scrollTop: 120, scrollHeight: 1600, clientHeight: 800 });
    const viewport = attachTimelineViewport(scroller.node);
    latestProps!.listRef.current = {
      scrollToEnd: scrollToEndMock,
      getScrollableNode: () => scroller.node,
    } as unknown as LegendListRef;
    const detach = latestProps!.onViewportAttach!(viewport);
    cleanups.push(() => {
      detach();
      viewport.dispose();
      scroller.node.remove();
    });

    // Initial tail shows 16 turns (48 entries).
    expect(latestProps?.timelineEntries.length).toBe(INITIAL_TAIL_TURNS * 3);

    // Clicking "Load earlier" expands local hidden turns first (zero host RPC yet!) and releases follow.
    // Simulate older rows increasing scrollHeight by 1,800px as React commits.
    const prevScrollTop = scroller.node.scrollTop;
    const prependHeightDelta = 1_800;
    act(() => {
      latestProps!.historyControls!.onLoadEarlier();
      scroller.setMetrics({ scrollHeight: 1600 + prependHeightDelta });
    });

    expect(onLoadOlder).not.toHaveBeenCalled();
    expect(latestProps?.liveFollowEnabled).toBe(false);
    expect(latestProps?.timelineEntries.length).toBe((INITIAL_TAIL_TURNS + LOAD_EARLIER_TURN_STEP) * 3);
    // Exact zero-jump scroll compensation: scrollTop moved down by exact prepended height delta!
    expect(scroller.node.scrollTop).toBe(prevScrollTop + prependHeightDelta);

    // Second "Load earlier" reveals remaining local turns (all 45 local turns visible -> 135 entries).
    const beforeSecond = scroller.node.scrollTop;
    act(() => {
      latestProps!.historyControls!.onLoadEarlier();
      scroller.setMetrics({ scrollHeight: 3400 + 900 });
    });
    expect(onLoadOlder).not.toHaveBeenCalled();
    expect(latestProps?.timelineEntries.length).toBe(45 * 3);
    expect(scroller.node.scrollTop).toBe(beforeSecond + 900);

    // Third "Load earlier" now delegates seamlessly to host history.onLoadOlder!
    const beforeHostPage = scroller.node.scrollTop;
    act(() => {
      latestProps!.historyControls!.onLoadEarlier();
    });
    expect(onLoadOlder).toHaveBeenCalledTimes(1);

    // Host responds with turns 1..10 prepended: scroll anchor restores exact position with zero jump.
    const olderHostLines = buildSyntheticTurns(threadId, 10, 1);
    scroller.setMetrics({ scrollHeight: 4300 + 1_100 });
    rerender({
      threadId,
      lines: [...olderHostLines, ...localLines],
      streaming: {},
      history: { hasOlder: false, loading: false, error: null, onLoadOlder },
      onOpenThread: () => {},
    });
    expect(latestProps?.timelineEntries.length).toBe(55 * 3);
    expect(scroller.node.scrollTop).toBe(beforeHostPage + 1_100);

    // Also verify DOM row-level anchor restoration directly (pinning topmost visible row to its exact viewport offset).
    const domScroller = makeScrollNode({ scrollTop: 300, scrollHeight: 2000, clientHeight: 800 });
    cleanups.push(() => domScroller.node.remove());
    let anchorTop = 24;
    const rowEl = document.createElement("div");
    rowEl.dataset.timelineRowId = "row-anchor-42";
    rowEl.getBoundingClientRect = () =>
      ({
        left: 0,
        top: anchorTop,
        right: 780,
        bottom: anchorTop + 60,
        width: 780,
        height: 60,
        x: 0,
        y: anchorTop,
        toJSON: () => ({}),
      }) as DOMRect;
    domScroller.node.appendChild(rowEl);

    const captured = capturePrependScrollAnchor(domScroller.node, 100, 20);
    expect(captured?.anchorRowId).toBe("row-anchor-42");
    expect(captured?.anchorViewportOffset).toBe(24);

    // Simulate prepended rows pushing the anchor row down by 950px before scroll correction.
    anchorTop = 24 + 950;
    domScroller.setMetrics({ scrollHeight: 2950 });
    const restored = restorePrependScrollPosition(domScroller.node, captured!);
    expect(restored.adjusted).toBe(true);
    expect(restored.delta).toBe(950);
    expect(domScroller.node.scrollTop).toBe(300 + 950);
  });

  it("preserves 100% row key & memoized reference stability across Load earlier prepends (including reused item ids) and keeps follow-pin released", () => {
    const threadId = "t-prepend-stability";
    const lines = buildSyntheticTurns(threadId, 45, 1);
    // Simulate an engine reusing the same raw item id in an older hidden run (turn 5) and a tail run (turn 40).
    const olderReuseIdx = lines.findIndex(
      (l) => l.type === "item.completed" && l.runId === "run-5" && l.item.type === "assistant_message",
    );
    const tailReuseIdx = lines.findIndex(
      (l) => l.type === "item.completed" && l.runId === "run-40" && l.item.type === "assistant_message",
    );
    expect(olderReuseIdx).toBeGreaterThanOrEqual(0);
    expect(tailReuseIdx).toBeGreaterThanOrEqual(0);
    const olderLine = lines[olderReuseIdx]!;
    const tailLine = lines[tailReuseIdx]!;
    if (olderLine.type === "item.completed" && tailLine.type === "item.completed") {
      lines[olderReuseIdx] = {
        ...olderLine,
        item: { ...olderLine.item, id: "acp-reused-msg" },
      };
      lines[tailReuseIdx] = {
        ...tailLine,
        item: { ...tailLine.item, id: "acp-reused-msg" },
      };
    }

    mountTimeline({
      threadId,
      lines,
      streaming: {},
      onOpenThread: () => {},
    });

    const scroller = makeScrollNode({ scrollTop: 1200, scrollHeight: 2000, clientHeight: 800 });
    const viewport = attachTimelineViewport(scroller.node);
    latestProps!.listRef.current = {
      scrollToEnd: scrollToEndMock,
      getScrollableNode: () => scroller.node,
    } as unknown as LegendListRef;
    const detach = latestProps!.onViewportAttach!(viewport);
    cleanups.push(() => {
      detach();
      viewport.dispose();
      scroller.node.remove();
    });

    // Starts pinned at bottom.
    expect(latestProps?.liveFollowEnabled).toBe(true);

    // Snapshot initial tail entries and stabilized MessagesTimelineRow objects.
    const beforeEntries = latestProps!.timelineEntries;
    const beforeRawRows = deriveMessagesTimelineRows({
      timelineEntries: beforeEntries,
      isWorking: false,
      turnDiffSummaries: [],
      supportsConversationRollback: false,
      expandedRunIds: new Set(),
    });
    const beforeStable = computeStableMessagesTimelineRows(beforeRawRows, {
      byId: new Map(),
      result: [],
    });
    const beforeMessageRowsById = new Map(
      beforeStable.result
        .filter((row) => row.kind === "message")
        .map((row) => [row.id, row] as const),
    );
    expect(beforeMessageRowsById.size).toBeGreaterThanOrEqual(INITIAL_TAIL_TURNS * 2);

    // Verify reused tail item already carries its permanent qualified key before Load earlier runs.
    const beforeTailReusedEntry = beforeEntries.find(
      (e) => e.kind === "message" && e.message.role === "assistant" && e.message.text.includes("turn 40"),
    );
    expect(beforeTailReusedEntry).toBeDefined();
    expect(beforeTailReusedEntry!.id).toContain("@run:run-40");
    if (beforeTailReusedEntry?.kind === "message") {
      expect(beforeTailReusedEntry.projectedItem?.sourceItemId).toBe("acp-reused-msg@run:run-40");
    }

    // Click "Load earlier" twice to reveal all older turns (including turn 5 with the reused item id).
    act(() => {
      latestProps!.historyControls!.onLoadEarlier();
      scroller.setMetrics({ scrollHeight: 4000 });
    });
    // Must release bottom follow-pin immediately and never snap back to end.
    expect(latestProps?.liveFollowEnabled).toBe(false);
    expect(scrollToEndMock).not.toHaveBeenCalled();

    act(() => {
      latestProps!.historyControls!.onLoadEarlier();
      scroller.setMetrics({ scrollHeight: 6000 });
    });
    expect(latestProps?.liveFollowEnabled).toBe(false);
    expect(scrollToEndMock).not.toHaveBeenCalled();

    const afterEntries = latestProps!.timelineEntries;
    const afterRawRows = deriveMessagesTimelineRows({
      timelineEntries: afterEntries,
      isWorking: false,
      turnDiffSummaries: [],
      supportsConversationRollback: false,
      expandedRunIds: new Set(),
    });
    const afterStable = computeStableMessagesTimelineRows(afterRawRows, beforeStable);
    const afterRowsById = new Map(afterStable.result.map((row) => [row.id, row] as const));

    // Every previously mounted tail message row MUST keep both its exact key AND exact object reference!
    let stableCount = 0;
    for (const [rowId, prevRow] of beforeMessageRowsById) {
      const nextRow = afterRowsById.get(rowId);
      expect(nextRow).toBeDefined();
      expect(nextRow).toBe(prevRow);
      stableCount += 1;
    }
    expect(stableCount).toBe(beforeMessageRowsById.size);

    // Reused tail entry still holds the exact same entry reference and key after turn 5 prepended.
    const afterTailReusedEntry = afterEntries.find((e) => e.id === beforeTailReusedEntry!.id);
    expect(afterTailReusedEntry).toBe(beforeTailReusedEntry);

    // Direct projection + incremental entries check: unchanged tail projectedItems are reference-identical.
    const startSeq = computeInitialTailStartSeq(lines);
    const sliced = sliceTailLines(lines, startSeq);
    const p1 = projectGoat2Lines(threadId, sliced.visibleLines, undefined, {
      hiddenPrefixLines: lines.slice(0, sliced.startIndex),
    });
    const p2 = projectGoat2Lines(threadId, lines, undefined, { previous: p1 });
    const e1 = deriveTimelineEntriesFromVisibleTurnItemsWithState({
      visibleTurnItems: p1.visibleTurnItems,
      optimisticMessages: [],
    });
    const e2 = deriveTimelineEntriesFromVisibleTurnItemsWithState(
      { visibleTurnItems: p2.visibleTurnItems, optimisticMessages: [] },
      e1,
    );
    const p2ById = new Map(p2.visibleTurnItems.map((it) => [it.sourceItemId, it] as const));
    for (const prevItem of p1.visibleTurnItems) {
      expect(p2ById.get(prevItem.sourceItemId)).toBe(prevItem);
    }
    const e2ById = new Map(e2.entries.map((entry) => [entry.id, entry] as const));
    for (const prevEntry of e1.entries) {
      if (prevEntry.kind === "message") {
        expect(e2ById.get(prevEntry.id)).toBe(prevEntry);
      }
    }
  });

  it("never snaps reader back on appended live lines after a failed or empty host Load earlier", () => {
    const threadId = "t-stale-anchor";
    const lines = buildSyntheticTurns(threadId, 12, 100);
    const onLoadOlder = vi.fn();

    const { rerender } = mountTimeline({
      threadId,
      lines,
      streaming: {},
      history: { hasOlder: true, loading: false, error: null, onLoadOlder },
      onOpenThread: () => {},
    });

    const scroller = makeScrollNode({ scrollTop: 220, scrollHeight: 1600, clientHeight: 800 });
    const viewport = attachTimelineViewport(scroller.node);
    latestProps!.listRef.current = {
      scrollToEnd: scrollToEndMock,
      getScrollableNode: () => scroller.node,
    } as unknown as LegendListRef;
    const detach = latestProps!.onViewportAttach!(viewport);
    cleanups.push(() => {
      detach();
      viewport.dispose();
      scroller.node.remove();
    });

    // Click "Load earlier" -> host starts loading then fails without prepending anything.
    act(() => {
      latestProps!.historyControls!.onLoadEarlier();
    });
    expect(onLoadOlder).toHaveBeenCalledTimes(1);

    rerender({
      threadId,
      lines,
      streaming: {},
      history: { hasOlder: true, loading: true, error: null, onLoadOlder },
      onOpenThread: () => {},
    });
    rerender({
      threadId,
      lines,
      streaming: {},
      history: { hasOlder: true, loading: false, error: "Temporary timeout", onLoadOlder },
      onOpenThread: () => {},
    });

    // User scrolls elsewhere; a live turn appends at the tail (visibleLineCount grows, firstVisibleSeq unchanged).
    scroller.setMetrics({ scrollTop: 640, scrollHeight: 2100 });
    const appended = buildSyntheticTurns(threadId, 1, 112);
    rerender({
      threadId,
      lines: [...lines, ...appended],
      streaming: {},
      history: { hasOlder: true, loading: false, error: null, onLoadOlder },
      onOpenThread: () => {},
    });

    // Must NOT snap back toward the stale 220 + delta offset!
    expect(scroller.node.scrollTop).toBe(640);
  });

  it("snaps tail window cuts to whole turns even when a follow-up input was queued mid-run", () => {
    const threadId = "t-queued-followup";
    const lines: LogLine[] = [];
    let seq = 1;
    // Build 25 turns where turn 10's input.accepted arrives BEFORE turn 9 finishes (queued mid-run!).
    for (let t = 1; t <= 25; t++) {
      const at = `2026-12-01T00:${String(Math.floor(t / 60)).padStart(2, "0")}:${String(t % 60).padStart(2, "0")}Z`;
      const runId = `run-${t}`;
      const inputId = `in-${t}`;
      if (t !== 10) {
        lines.push({
          seq: seq++,
          at,
          type: "input.accepted",
          inputId,
          from: { kind: "user" },
          mode: "followup",
          text: `Prompt ${t}`,
          attachments: [],
          clientRequestId: `cr-${t}`,
          startsRun: true,
        });
      }
      lines.push({
        seq: seq++,
        at,
        type: "run.started",
        runId,
        inputIds: [inputId],
        generation: 1,
        engineRef: null,
      });
      if (t === 9) {
        // Turn 10's follow-up is accepted while run-9 is still running!
        lines.push({
          seq: seq++,
          at,
          type: "input.accepted",
          inputId: "in-10",
          from: { kind: "user" },
          mode: "followup",
          text: "Queued follow-up 10",
          attachments: [],
          clientRequestId: "cr-10",
          startsRun: false,
        });
      }
      lines.push({
        seq: seq++,
        at,
        type: "item.completed",
        runId,
        engineLocator: null,
        item: {
          id: `msg-${t}`,
          threadId,
          runId,
          providerThreadId: null,
          providerTurnId: null,
          nativeItemRef: null,
          parentItemId: null,
          ordinal: 1,
          status: "completed",
          title: null,
          startedAt: at,
          completedAt: at,
          updatedAt: at,
          type: "assistant_message",
          text: `Answer ${t}`,
        },
      });
      lines.push({ seq: seq++, at, type: "run.finished", runId, outcome: "completed" });
    }

    // Request a 16-turn tail (which lands right on turn 10, whose input was queued inside run-9).
    const startSeq = computeInitialTailStartSeq(lines, { turnThreshold: 20, initialTurns: 16 });
    expect(startSeq).not.toBeNull();
    const { visibleLines } = sliceTailLines(lines, startSeq);

    // Every item.completed and run.finished in visibleLines MUST have its matching run.started present!
    const startedRuns = new Set(
      visibleLines
        .filter((l): l is Extract<LogLine, { type: "run.started" }> => l.type === "run.started")
        .map((l) => l.runId),
    );
    for (const line of visibleLines) {
      if (line.type === "item.completed" || line.type === "run.finished") {
        expect(startedRuns.has(line.runId)).toBe(true);
      }
    }
  });
});
