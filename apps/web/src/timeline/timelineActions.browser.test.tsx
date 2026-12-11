import { act, createElement, Fragment, useLayoutEffect } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import { scopedThreadKey, scopeThreadRef } from "~/runtime-overrides/client-runtime/environment/index.ts";
import { RunId, ThreadId } from "@goat2/contracts";
import { GOAT2_ENVIRONMENT_ID } from "../environment.ts";
import { line } from "../host/fakeHost.ts";
import { deriveTimelineEntriesFromVisibleTurnItems } from "../session-logic.ts";
import { projectGoat2Lines } from "./projectThread.ts";

const calls = vi.hoisted(() => ({ pr: [] as Array<unknown>, rowRenders: 0 }));
vi.mock("../lib/openPullRequestLink.ts", async (importOriginal) => ({
  ...await importOriginal<typeof import("../lib/openPullRequestLink.ts")>(),
  useOpenPrLink: (threadRef: unknown) => (_event: unknown, url: string) => {
    calls.pr.push({ threadRef, url });
    return true;
  },
}));
vi.mock("@legendapp/list/react", () => ({
  LegendList: (props: {
    data: ReadonlyArray<unknown>;
    renderItem: (info: { item: unknown; index: number }) => React.ReactNode;
    keyExtractor: (item: unknown, index: number) => string;
    ref?: ((value: unknown) => void) | { current: unknown };
  }) => {
    useLayoutEffect(() => {
      const handle = {
        scrollToEnd: () => {}, scrollToIndex: () => {}, scrollToOffset: () => {},
        getScrollableNode: () => null,
        getState: () => ({ listen: () => () => {}, scroll: 0, scrollLength: 0, contentLength: 0, isAtEnd: true }),
      };
      if (typeof props.ref === "function") props.ref(handle);
      else if (props.ref) props.ref.current = handle;
    }, [props.ref]);
    return createElement("div", null, props.data.map((item, index) =>
      createElement(Fragment, { key: props.keyExtractor(item, index) }, props.renderItem({ item, index }))));
  },
}));

// The memoized probe consumes the actual provider and invokes its action boundary.
vi.mock("../components/chat/TimelineUserMessageRow.tsx", async () => {
  const { createElement: h, memo, useContext } = await import("react");
  const { TimelineRowCtx } = await import("../components/chat/timelineRowContext.ts");
  const ProbeRow = memo(function ProbeRow({ row }: { row: import("../components/chat/timelineRowContext.ts").TimelineRow }) {
    const ctx = useContext(TimelineRowCtx);
    calls.rowRenders++;
    if (row.kind !== "message") return null;
    return h("div", { "data-row": row.message.id },
      h("button", { "data-action": "revert", onClick: () => ctx.onRevertToTurnCount(3, row.message.id) }),
      h("button", { "data-action": "pr", onClick: (event: React.MouseEvent<HTMLElement>) => ctx.openPullRequest(event, "https://github.com/example/repo/pull/7") }),
      h("button", { "data-action": "rollback", onClick: () => ctx.onRollbackCheckpoint({ checkpointId: row.message.id, scopeId: ctx.routeThreadKey }) }),
      ctx.onForkFromRun && h("button", { "data-action": "fork", onClick: () => void ctx.onForkFromRun!({ sourceThreadId: ThreadId.make("source"), runId: RunId.make(row.message.id) }) }),
      ctx.onRetryWorkspacePreparation && h("button", { "data-action": "retry", onClick: () => ctx.onRetryWorkspacePreparation!(RunId.make(row.message.id)) }),
    );
  });
  return { UserMessageRow: ProbeRow };
});

import { MessagesTimeline } from "../components/chat/MessagesTimeline.tsx";
(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
if (!globalThis.ResizeObserver) globalThis.ResizeObserver = class ResizeObserver { observe() {} unobserve() {} disconnect() {} };
if (!window.matchMedia) window.matchMedia = () => ({ matches: false, media: "", onchange: null, addListener() {}, removeListener() {}, addEventListener() {}, removeEventListener() {}, dispatchEvent: () => false });

const at = "2026-12-01T00:00:00.000Z";
function entries(thread: string, message: string) {
  const lines = [
    line(1, at, { type: "input.accepted", inputId: message, text: "hello", from: { kind: "user" }, mode: "followup", clientRequestId: "" } as unknown as Parameters<typeof line>[2]),
    line(2, at, { type: "run.started", runId: "run", inputIds: [message], generation: 1, engineRef: null }),
  ];
  const projection = projectGoat2Lines(thread, lines);
  return deriveTimelineEntriesFromVisibleTurnItems({ visibleTurnItems: projection.visibleTurnItems, optimisticMessages: [] });
}
const key = (thread: string) => scopedThreadKey(scopeThreadRef(GOAT2_ENVIRONMENT_ID, ThreadId.make(thread)));
const noop = () => {};
let root: ReturnType<typeof createRoot> | undefined;
let host: HTMLDivElement | undefined;
afterEach(() => { if (root) act(() => root!.unmount()); host?.remove(); root = undefined; host = undefined; calls.pr.length = 0; });

describe("MessagesTimeline row action identity", () => {
  it("keeps unchanged row consumers quiet, dispatches committed handlers, and updates availability and row target", async () => {
    host = document.createElement("div"); document.body.append(host); root = createRoot(host); calls.rowRenders = 0;
    const firstEntries = entries("one", "message-one");
    const secondEntries = entries("two", "message-two");
    const first = { revert: vi.fn(), rollback: vi.fn(), fork: vi.fn(async () => {}), retry: vi.fn() };
    const latest = { revert: vi.fn(), rollback: vi.fn(), fork: vi.fn(async () => {}), retry: vi.fn() };
    const listRef = { current: null };
    const base: React.ComponentProps<typeof MessagesTimeline> = {
      isWorking: false, activeTurnInProgress: false, listRef,
      timelineEntries: firstEntries, latestRun: null, turnDiffSummaries: [], routeThreadKey: key("one"),
      onOpenThread: noop, supportsConversationRollback: true, isRevertingCheckpoint: false,
      onImageExpand: noop, activeThreadEnvironmentId: GOAT2_ENVIRONMENT_ID,
      markdownCwd: undefined, resolvedTheme: "light", timestampFormat: "locale", workspaceRoot: undefined,
      runs: [], anchorMessageId: null, onAnchorReady: noop, onAnchorSizeChanged: noop,
      contentInsetEndAdjustment: 0, onIsAtEndChange: noop, liveFollowEnabled: false, emptyPlaceholderInset: 0,
      onRevertToTurnCount: first.revert, onRollbackCheckpoint: first.rollback,
      onForkFromRun: first.fork, onRetryWorkspacePreparation: first.retry,
    };
    const render = async (props: React.ComponentProps<typeof MessagesTimeline>) => { await act(async () => root!.render(createElement(MessagesTimeline, props))); };
    const click = async (action: string) => { const node = host!.querySelector<HTMLButtonElement>(`[data-action="${action}"]`); expect(node).not.toBeNull(); await act(async () => node!.click()); };
    await render(base);
    expect(host.querySelector('[data-row="message-one"]')).not.toBeNull();
    const initial = calls.rowRenders;
    await render({ ...base, onRevertToTurnCount: latest.revert, onRollbackCheckpoint: latest.rollback, onForkFromRun: latest.fork, onRetryWorkspacePreparation: latest.retry });
    expect(calls.rowRenders).toBe(initial);
    await click("revert"); await click("rollback"); await click("fork"); await click("retry"); await click("pr");
    expect(first.revert).not.toHaveBeenCalled(); expect(first.rollback).not.toHaveBeenCalled(); expect(first.fork).not.toHaveBeenCalled(); expect(first.retry).not.toHaveBeenCalled();
    expect(latest.revert).toHaveBeenCalledWith(3, "message-one");
    expect(latest.rollback).toHaveBeenCalledWith({ checkpointId: "message-one", scopeId: key("one") });
    expect(latest.fork).toHaveBeenCalledWith({ sourceThreadId: "source", runId: "message-one" });
    expect(latest.retry).toHaveBeenCalledWith("message-one");
    expect(calls.pr.at(-1)).toEqual({ threadRef: scopeThreadRef(GOAT2_ENVIRONMENT_ID, ThreadId.make("one")), url: "https://github.com/example/repo/pull/7" });
    const current = { ...base, onRevertToTurnCount: latest.revert, onRollbackCheckpoint: latest.rollback, onForkFromRun: latest.fork, onRetryWorkspacePreparation: latest.retry };
    await render({ ...current, onForkFromRun: undefined, onRetryWorkspacePreparation: undefined } as unknown as Parameters<typeof render>[0]);
    expect(host.querySelector('[data-action="fork"]')).toBeNull(); expect(host.querySelector('[data-action="retry"]')).toBeNull();
    await render(current);
    await click("fork"); await click("retry");
    expect(latest.fork).toHaveBeenCalledTimes(2); expect(latest.retry).toHaveBeenCalledTimes(2);
    await render({ ...current, routeThreadKey: key("two"), timelineEntries: secondEntries });
    expect(host.querySelector('[data-row="message-two"]')).not.toBeNull();
    await click("rollback"); await click("fork"); await click("retry"); await click("pr");
    expect(latest.rollback).toHaveBeenLastCalledWith({ checkpointId: "message-two", scopeId: key("two") });
    expect(latest.fork).toHaveBeenLastCalledWith({ sourceThreadId: "source", runId: "message-two" });
    expect(latest.retry).toHaveBeenLastCalledWith("message-two");
    expect(calls.pr.at(-1)).toEqual({ threadRef: scopeThreadRef(GOAT2_ENVIRONMENT_ID, ThreadId.make("two")), url: "https://github.com/example/repo/pull/7" });
  });
});
