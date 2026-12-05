// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it, vi } from "vitest";
import { HostProvider, type HostContextValue } from "../../../../host/HostProvider.tsx";
import { emptyState, emptyThread } from "../../../../host/store.ts";
import { item, line } from "../../../../host/fakeHost.ts";
import { thread_card__example } from "../../../../../../../packages/contracts-rs/test/fixtures.gen.ts";
import { useComputerUseSessions } from "./useComputerUseSessions.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
afterEach(() => { vi.restoreAllMocks(); vi.useRealTimers(); });

it("uses one exact expiry timer only for recent completed targets and prunes cursors", async () => {
  vi.useFakeTimers();
  const at = "2026-12-03T00:00:00.000Z";
  vi.setSystemTime(new Date(at));
  const state = emptyState();
  const card = { ...thread_card__example, id: "t", title: "Thread", activeRunId: "r", status: "running", archivedAt: null, fenced: null, machine: null };
  state.cards.t = card as never;
  state.threads.t = emptyThread("t", null);
  let snapshot = { state, connection: "open" };
  const listeners = new Set<() => void>();
  let onCursor: ((event: { threadId: string; snapshot: { identity: { targetId: string; runId: string }; phase: string } }) => void) | undefined;
  const watchThread = vi.fn(() => () => {});
  const client = {
    setDocumentHidden: () => {},
    getSnapshot: () => snapshot,
    subscribe: (fn: () => void) => { listeners.add(fn); return () => listeners.delete(fn); },
    watchThread,
    subscribeAgentCursor: (fn: typeof onCursor) => { onCursor = fn; return () => { onCursor = undefined; }; },
    subscribeAgentCursorReset: () => () => {},
  };
  const container = document.createElement("div");
  const root = createRoot(container);
  let result: ReturnType<typeof useComputerUseSessions> | undefined;
  function Probe() { result = useComputerUseSessions(); return null; }
  const notify = () => { for (const listener of listeners) listener(); };
  try {
    await act(async () => root.render(<HostProvider value={{ client: client as never, now: () => new Date(), desktop: false, build: null } as HostContextValue}><Probe /></HostProvider>));
    expect(vi.getTimerCount()).toBe(0);
    const cursor = (phase: string, runId = "r") => onCursor?.({ threadId: "t", snapshot: { identity: { targetId: "app:Notes", runId }, phase } });
    await act(async () => cursor("acting"));
    expect(result?.desktopActive).toBe(true);
    await act(async () => cursor("hidden"));
    expect(result?.desktopActive).toBe(false);
    await act(async () => cursor("acting"));
    await act(async () => cursor("resting"));
    expect(result?.desktopActive).toBe(false);
    await act(async () => cursor("acting"));
    state.cards.t = { ...card, activeRunId: "next" } as never;
    snapshot = { ...snapshot, state: { ...state } };
    await act(async () => notify());
    expect(result?.desktopActive).toBe(false);
    state.cards.t = card as never;
    snapshot = { ...snapshot, state: { ...state, cards: { ...state.cards } } };
    await act(async () => notify());
    expect(result?.desktopActive).toBe(false);
    const call = item("t", "r", "call", at, { type: "dynamic_tool", toolName: "goat_screen_run", outputMeta: { screenRun: { targets: [{ kind: "app", label: "Notes" }] } } });
    state.threads.t = { ...emptyThread("t", null), lines: [line(1, at, { type: "item.completed", runId: "r", engineLocator: null, item: call })] };
    snapshot = { ...snapshot, state: { ...state, cards: { ...state.cards }, threads: { ...state.threads } } };
    const setTimeoutSpy = vi.spyOn(window, "setTimeout");
    await act(async () => notify());
    expect(result?.cards).toHaveLength(1);
    expect(vi.getTimerCount()).toBe(1);
    expect(setTimeoutSpy).toHaveBeenCalledTimes(1);
    expect(setTimeoutSpy.mock.calls[0]?.[1]).toBe(60_001);
    await act(async () => vi.advanceTimersByTime(60_000));
    expect(result?.cards).toHaveLength(1);
    await act(async () => vi.advanceTimersByTime(1));
    expect(result?.cards).toHaveLength(0);
    expect(vi.getTimerCount()).toBe(0);
    expect(watchThread).toHaveBeenCalledTimes(1);
  } finally { await act(async () => root.unmount()); }
});
