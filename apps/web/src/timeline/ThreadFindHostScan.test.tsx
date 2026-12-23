// @vitest-environment jsdom
import { act, createElement, type ContextType, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import { item, line } from "../host/fakeHost.ts";
import { closeThreadFind, openThreadFind, setThreadFindQuery } from "../components/chat/threadFindStore.ts";
import { ThreadFindTimelineContext } from "../components/chat/ThreadFindProvider.tsx";
import { projectGoat2Thread } from "./testing/projectGoat2Thread.ts";
import { ThreadFind, type HostThreadFindResult } from "./ThreadFind.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const time = "2026-12-13T01:00:00.000Z";

function makeProjected(texts: ReadonlyArray<{ id: string; text: string; seq: number }>) {
  const lines = [
    line(1, time, { type: "run.started", runId: "r-1", inputIds: [], generation: 1, engineRef: null }),
    ...texts.map((entry) =>
      line(entry.seq, time, {
        type: "item.completed",
        runId: "r-1",
        engineLocator: null,
        item: item("t", "r-1", `item-${entry.id}`, time, {
          type: "assistant_message",
          messageId: entry.id,
          text: entry.text,
          streaming: false,
        }),
      }),
    ),
  ];
  return projectGoat2Thread({ threadId: "t", lines, streaming: {} }).visibleTurnItems;
}

describe("ThreadFind host-side scan, on-demand paging, fallback, and counter layout", () => {
  afterEach(() => {
    vi.useRealTimers();
    closeThreadFind();
    document.body.innerHTML = "";
  });

  it("settles full-thread count without auto-looping onLoadOlder, and loads older page only on navigation", async () => {
    vi.useFakeTimers();
    const host = document.createElement("div");
    document.body.appendChild(host);
    const root = createRoot(host);
    const onLoadOlder = vi.fn();
    const onLoadOlderBatch = vi.fn();
    let activeMatch: { entryId: string; occurrence: number } | null = null;

    function CaptureActive() {
      return createElement(ThreadFindTimelineContext.Consumer, null, ((ctx: ContextType<typeof ThreadFindTimelineContext>) => {
        activeMatch = ctx?.activeFindMatch
          ? { entryId: ctx.activeFindMatch.entryId, occurrence: ctx.activeFindMatch.occurrence }
          : null;
        return null;
      }) as unknown as ReactNode);
    }

    const findInThread = vi.fn(async (): Promise<HostThreadFindResult> => ({
      matches: [
        { entryId: "m-old", runId: "r-0", occurrence: 0, seq: 2 },
        { entryId: "m-loaded-1", runId: "r-1", occurrence: 0, seq: 10 },
        { entryId: "m-loaded-2", runId: "r-1", occurrence: 0, seq: 11 },
      ],
      total: 3,
      scannedThroughSeq: 11,
    }));

    const loadedItems = makeProjected([
      { id: "m-loaded-1", text: "First loaded needle", seq: 10 },
      { id: "m-loaded-2", text: "Second loaded needle", seq: 11 },
    ]);

    const renderWith = (items: typeof loadedItems, hasOlder: boolean, oldestLoadedSeq: number) => {
      root.render(
        createElement(ThreadFind, {
          enabled: true,
          threadKey: "t",
          items,
          hasOlder,
          loading: false,
          pageError: null,
          onLoadOlder,
          onLoadOlderBatch,
          onFindInThread: findInThread,
          oldestLoadedSeq,
          connected: true,
          children: createElement(CaptureActive),
        }),
      );
    };

    try {
      act(() => {
        openThreadFind("t");
        setThreadFindQuery("t", "needle");
        renderWith(loadedItems, true, 10);
      });

      await act(async () => {
        await vi.advanceTimersByTimeAsync(150);
        await import("./threadFindHostMerge.ts");
      });

      // Zero blind auto-load calls on Cmd+F open!
      expect(onLoadOlder).toHaveBeenCalledTimes(0);
      expect(onLoadOlderBatch).toHaveBeenCalledTimes(0);
      expect(findInThread).toHaveBeenCalledTimes(1);

      // Total settles immediately to 3, anchored on first loaded match (index 1 -> "2/3").
      const countSpan = host.querySelector("[data-thread-find-count]");
      expect(countSpan?.textContent).toBe("2/3");
      expect(countSpan?.className).toContain("whitespace-nowrap");
      expect(countSpan?.className).toContain("shrink-0");
      expect(activeMatch).toEqual({ entryId: "m-loaded-1", occurrence: 0 });

      // Stepping Previous moves to the unloaded older match m-old -> triggers on-demand batch load ONCE!
      const prevBtn = host.querySelector<HTMLButtonElement>('button[aria-label="Previous match"]')!;
      act(() => prevBtn.click());
      expect(countSpan?.textContent).toBe("1/3");
      expect(activeMatch).toEqual({ entryId: "m-old", occurrence: 0 });
      expect(onLoadOlderBatch).toHaveBeenCalledTimes(1);

      // Once the older page arrives, selection remains anchored on m-old without jumping.
      const allItems = makeProjected([
        { id: "m-old", text: "Older page needle", seq: 2 },
        { id: "m-loaded-1", text: "First loaded needle", seq: 10 },
        { id: "m-loaded-2", text: "Second loaded needle", seq: 11 },
      ]);
      act(() => renderWith(allItems, false, 2));
      expect(countSpan?.textContent).toBe("1/3");
      expect(activeMatch).toEqual({ entryId: "m-old", occurrence: 0 });
      expect(onLoadOlderBatch).toHaveBeenCalledTimes(1);
    } finally {
      act(() => root.unmount());
      host.remove();
    }
  });

  it("falls back gracefully on older hosts with explicit bounded Load older button instead of auto-looping", async () => {
    vi.useFakeTimers();
    const host = document.createElement("div");
    document.body.appendChild(host);
    const root = createRoot(host);
    const onLoadOlder = vi.fn();
    const findInThread = vi.fn(async (): Promise<HostThreadFindResult> => {
      throw Object.assign(new Error("Older host"), { code: "remote_outdated" });
    });

    const loadedItems = makeProjected([{ id: "m-1", text: "Loaded needle", seq: 10 }]);

    try {
      act(() => {
        openThreadFind("t");
        setThreadFindQuery("t", "needle");
        root.render(
          createElement(ThreadFind, {
            enabled: true,
            threadKey: "t",
            items: loadedItems,
            hasOlder: true,
            loading: false,
            pageError: null,
            onLoadOlder,
            onFindInThread: findInThread,
            oldestLoadedSeq: 10,
            connected: true,
            children: null,
          }),
        );
      });

      await act(async () => {
        await vi.advanceTimersByTimeAsync(150);
        await import("./threadFindHostMerge.ts");
      });

      // Still zero auto-loads, shows loaded match 1/1, and exposes explicit Load older button.
      expect(onLoadOlder).toHaveBeenCalledTimes(0);
      expect(host.querySelector("[data-thread-find-count]")?.textContent).toBe("1/1");
      const loadBtn = host.querySelector<HTMLButtonElement>("[data-thread-find-load-older]");
      expect(loadBtn).not.toBeNull();
      act(() => loadBtn!.click());
      expect(onLoadOlder).toHaveBeenCalledTimes(1);
    } finally {
      act(() => root.unmount());
      host.remove();
    }
  });

  it("fires exactly one host scan for an async delayed response and never double-counts composed fork history", async () => {
    vi.useFakeTimers();
    const { composeGoat2History } = await import("./projectThread.ts");
    const host = document.createElement("div");
    document.body.appendChild(host);
    const root = createRoot(host);

    const parentLines = [
      line(1, time, { type: "run.started", runId: "r-parent", inputIds: [], generation: 1, engineRef: null }),
      line(2, time, {
        type: "item.completed",
        runId: "r-parent",
        engineLocator: null,
        item: item("t-parent", "r-parent", "item-p", time, {
          type: "assistant_message",
          messageId: "m-parent",
          text: "Inherited needle in parent",
          streaming: false,
        }),
      }),
    ];
    const childLines = [
      line(1, time, { type: "run.started", runId: "r-child", inputIds: [], generation: 1, engineRef: null }),
      line(2, time, {
        type: "item.completed",
        runId: "r-child",
        engineLocator: null,
        item: item("t-child", "r-child", "item-c", time, {
          type: "assistant_message",
          messageId: "m-child",
          text: "Own needle in child",
          streaming: false,
        }),
      }),
    ];
    const composed = composeGoat2History([
      { threadId: "t-parent", lines: parentLines, inherited: true },
      { threadId: "t-child", lines: childLines },
    ]);

    let resolveScan!: (value: HostThreadFindResult) => void;
    let abortedCount = 0;
    const findInThread = vi.fn((_q: string, signal: AbortSignal) => {
      signal.addEventListener("abort", () => { abortedCount += 1; });
      return new Promise<HostThreadFindResult>((resolve) => {
        resolveScan = resolve;
      });
    });

    try {
      act(() => {
        openThreadFind("t-child");
        setThreadFindQuery("t-child", "needle");
        root.render(
          createElement(ThreadFind, {
            enabled: true,
            threadKey: "t-child",
            items: composed.visibleTurnItems,
            hasOlder: false,
            loading: false,
            pageError: null,
            onLoadOlder: vi.fn(),
            onFindInThread: findInThread,
            oldestLoadedSeq: 1,
            composedThreadId: "t-child",
            connected: true,
            children: null,
          }),
        );
      });

      // Advance past debounce: starts ONE in-flight scan (must NOT abort when loading state commits).
      await act(async () => {
        await vi.advanceTimersByTimeAsync(150);
        await import("./threadFindHostMerge.ts");
      });
      expect(findInThread).toHaveBeenCalledTimes(1);
      expect(abortedCount).toBe(0);

      // Resolve with both inherited parent coord and own child coord.
      await act(async () => {
        resolveScan({
          matches: [
            { entryId: "m-parent", runId: "r-parent", occurrence: 0, seq: 2, sourceThreadId: "t-parent" },
            { entryId: "m-child", runId: "r-child", occurrence: 0, seq: 2 },
          ],
          total: 2,
          scannedThroughSeq: 2,
        });
        await Promise.resolve();
      });

      // Must deduplicate BOTH inherited and own matches (total 2, NOT 4!).
      expect(findInThread).toHaveBeenCalledTimes(1);
      expect(abortedCount).toBe(0);
      expect(host.querySelector("[data-thread-find-count]")?.textContent).toBe("1/2");
    } finally {
      act(() => root.unmount());
      host.remove();
    }
  });

  it("recovers cleanly instead of sticking in loading when a query is closed and reopened mid-scan", async () => {
    vi.useFakeTimers();
    const host = document.createElement("div");
    document.body.appendChild(host);
    const root = createRoot(host);

    const resolvers: Array<(value: HostThreadFindResult) => void> = [];
    const findInThread = vi.fn(() => new Promise<HostThreadFindResult>((resolve) => {
      resolvers.push(resolve);
    }));

    const renderBar = () =>
      root.render(
        createElement(ThreadFind, {
          enabled: true,
          threadKey: "t-recover",
          items: [],
          hasOlder: true,
          loading: false,
          pageError: null,
          onLoadOlder: vi.fn(),
          onFindInThread: findInThread,
          oldestLoadedSeq: 10,
          connected: true,
          children: null,
        }),
      );

    try {
      act(() => {
        openThreadFind("t-recover");
        setThreadFindQuery("t-recover", "foo");
        renderBar();
      });
      await act(async () => {
        await vi.advanceTimersByTimeAsync(150);
        await import("./threadFindHostMerge.ts");
      });
      expect(findInThread).toHaveBeenCalledTimes(1);

      // Close mid-scan and reopen with the exact same query: must start a fresh scan, never stick in loading.
      act(() => {
        closeThreadFind();
        renderBar();
      });
      act(() => {
        openThreadFind("t-recover");
        setThreadFindQuery("t-recover", "foo");
        renderBar();
      });
      await act(async () => {
        await vi.advanceTimersByTimeAsync(150);
        await import("./threadFindHostMerge.ts");
      });
      expect(findInThread).toHaveBeenCalledTimes(2);

      await act(async () => {
        resolvers[1]?.({
          matches: [{ entryId: "m-old", runId: "r-0", occurrence: 0, seq: 2 }],
          total: 1,
          scannedThroughSeq: 10,
        });
        await Promise.resolve();
      });
      expect(host.querySelector("[data-thread-find-count]")?.textContent).toBe("1/1");
    } finally {
      act(() => root.unmount());
      host.remove();
    }
  });
});
