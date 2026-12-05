// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it, vi } from "vitest";
import { HostProvider, type HostContextValue } from "../../../../host/HostProvider.tsx";
import { emptyState, emptyThread } from "../../../../host/store.ts";
import { item, line } from "../../../../host/fakeHost.ts";
import { thread_card__example } from "../../../../../../../packages/contracts-rs/test/fixtures.gen.ts";
import { collectComputerUseSessions, createActiveProjection, hasActiveDesktopControl, useComputerUseSessions } from "./useComputerUseSessions.ts";
import { threadKey } from "../../../../host/threadIdentity.ts";
import { publishCardRevision } from "../../../../host/cardRevisions.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
afterEach(() => { vi.restoreAllMocks(); vi.useRealTimers(); });

it("matches a full ordered active-card rebuild across direct, skipped and reset publications", () => {
  const project = createActiveProjection();
  let state = emptyState();
  for (let i = 0; i < 40; i++) state.cards[`t${i}`] = { ...thread_card__example, id: `t${i}`, activeRunId: null, archivedAt: null, fenced: null, machine: null } as never;
  state.cards[threadKey("t0", { nodeId: "remote" })] = { ...thread_card__example, id: "t0", activeRunId: "remote-run", archivedAt: null, fenced: null, machine: { nodeId: "remote" } } as never;
  let seed = 123456;
  const random = () => { seed = (Math.imul(seed, 1664525) + 1013904223) >>> 0; return seed; };
  for (let step = 0; step < 400; step++) {
    const key = `t${random() % 40}`;
    const previous = state.cards;
    const card = previous[key]!;
    const changed = { ...card, activeRunId: random() % 3 ? `r${random() % 5}` : null, archivedAt: random() % 7 ? null : "2026-01-01", fenced: random() % 9 ? null : true, title: `Title ${random() % 7}` };
    const cards = { ...previous, [key]: changed } as typeof previous;
    if (step % 13 !== 0) publishCardRevision(previous, cards, new Set([key]));
    state = { ...state, cards };
    if (step % 17 === 0) continue; // The subscriber missed a generation.
    const actual = project({ state });
    const expected = Object.values(cards).filter((entry) => entry.activeRunId && entry.archivedAt === null && !entry.fenced && !entry.machine);
    expect(actual.cards).toEqual(expected);
    expect(actual.ids).toBe(expected.map((entry) => entry.id).sort().join("\0"));
    expect(actual.runs).toBe(expected.map((entry) => JSON.stringify([entry.id, entry.activeRunId])).sort().join("\0"));
  }
});

it("preserves preview and desktop-control results over mixed card, view, cursor and expiry changes", () => {
  const project = createActiveProjection();
  const at = "2026-12-03T00:00:00.000Z";
  const machine = { nodeId: "peer", name: "Peer" };
  const twin = threadKey("t0", machine);
  let state = emptyState();
  const base = { ...thread_card__example, title: "local", status: "running", archivedAt: null, fenced: null, machine: null };
  for (let i = 0; i < 8; i++) state.cards["t" + i] = { ...base, id: "t" + i, activeRunId: "r0" } as never;
  state.cards[twin] = { ...base, id: "t0", activeRunId: "r0", machine } as never;
  let seed = 17;
  const next = (n: number) => { seed = (Math.imul(seed, 1664525) + 1013904223) >>> 0; return (seed >>> 8) % n; };
  for (let step = 0; step < 240; step++) {
    const id = "t" + next(8);
    const run = "r" + next(4);
    if (step % 3 !== 0) {
      const old = state.cards;
      const key = step % 9 === 1 ? twin : id;
      const cards = { ...old };
      if (step % 23 === 0) delete cards[key];
      else cards[key] = { ...base, id: key === twin ? "t0" : id, activeRunId: next(4) === 0 ? null : run,
        machine: key === twin ? machine : null, archivedAt: next(7) === 0 ? at : null } as never;
      if (old[key] && cards[key] && step % 11 !== 0) publishCardRevision(old, cards, new Set([key]));
      state = { ...state, cards };
    }
    const isTab = next(2) === 0;
    const call = item(id, run, "call", at, { type: "dynamic_tool", toolName: "goat_screen_run",
      outputMeta: { screenRun: { targets: [{ kind: isTab ? "tab" : "app", label: isTab ? "example.com" : "Notes" }] } } });
    state = { ...state, threads: { ...state.threads, [id]: { ...emptyThread(id, null),
      lines: [line(1, at, { type: "item.completed", runId: run, engineLocator: null, item: call })],
      running: next(2) ? { call } : {} } } };
    if (step % 19 === 0) continue;
    const cursor = { threadId: id, runId: run, targetId: isTab ? "tab:1" : "app:Notes",
      phase: ["hidden", "resting", "acting", "moving", "thinking"][next(5)]!, needsYou: next(4) === 0 };
    const now = Date.parse(at) + [1, 60_000, 60_001][next(3)]!;
    const stopped = next(5) === 0;
    const active = project({ state, computerUseState: { emergencyStopped: stopped } });
    expect(collectComputerUseSessions(active.state, [cursor], now)).toEqual(collectComputerUseSessions(state, [cursor], now));
    expect(hasActiveDesktopControl(active.state, [cursor])).toBe(hasActiveDesktopControl(state, [cursor]));
  }
});

it("does not enumerate unchanged cards on a direct card publication", async () => {
  const state = emptyState();
  for (let i = 0; i < 1000; i++) state.cards[`t${i}`] = { ...thread_card__example, id: `t${i}`, activeRunId: null, archivedAt: null, fenced: null, machine: null } as never;
  let enumerations = 0;
  const nextCards = new Proxy({ ...state.cards, t0: { ...state.cards.t0!, title: "changed" } }, {
    ownKeys(target) { enumerations++; return Reflect.ownKeys(target); },
  });
  publishCardRevision(state.cards, nextCards, new Set(["t0"]));
  let snapshot = { state, connection: "open" };
  const listeners = new Set<() => void>();
  const client = {
    setDocumentHidden: () => {}, getSnapshot: () => snapshot,
    subscribe: (fn: () => void) => { listeners.add(fn); return () => listeners.delete(fn); },
    watchThread: () => () => {}, subscribeAgentCursor: () => () => {}, subscribeAgentCursorReset: () => () => {},
  };
  const root = createRoot(document.createElement("div"));
  function Probe() { useComputerUseSessions(); return null; }
  try {
    await act(async () => root.render(<HostProvider value={{ client: client as never, now: () => new Date(), desktop: false, build: null } as HostContextValue}><Probe /></HostProvider>));
    snapshot = { ...snapshot, state: { ...state, cards: nextCards } };
    await act(async () => { for (const listener of listeners) listener(); });
    expect(enumerations).toBe(0);
    snapshot = { ...snapshot, state: { ...snapshot.state, threads: { ...snapshot.state.threads, t0: emptyThread("t0", null) } } };
    await act(async () => { for (const listener of listeners) listener(); });
    expect(enumerations, "a thread-only publication with the same immutable card map").toBe(0);
  } finally { await act(async () => root.unmount()); }
});

it("keeps the emergency stop subscriber quiet for active-thread text while responding to cursors", async () => {
  const state = emptyState();
  state.cards.t = { ...thread_card__example, id: "t", activeRunId: "r", archivedAt: null, fenced: null, machine: null } as never;
  state.threads.t = emptyThread("t", null);
  let snapshot = { state, connection: "open" };
  const listeners = new Set<() => void>();
  let onCursor: ((event: { threadId: string; snapshot: { identity: { targetId: string; runId: string }; phase: string } }) => void) | undefined;
  const client = {
    setDocumentHidden: () => {}, getSnapshot: () => snapshot,
    subscribe: (fn: () => void) => { listeners.add(fn); return () => listeners.delete(fn); },
    watchThread: () => () => {},
    subscribeAgentCursor: (fn: typeof onCursor) => { onCursor = fn; return () => { onCursor = undefined; }; },
    subscribeAgentCursorReset: () => () => {},
  };
  const root = createRoot(document.createElement("div"));
  let renders = 0;
  let desktopActive = false;
  function Probe() { renders++; desktopActive = useComputerUseSessions({ trackPreviewExpiry: false }).desktopActive; return null; }
  try {
    await act(async () => root.render(<HostProvider value={{ client: client as never, now: () => new Date(), desktop: false, build: null } as HostContextValue}><Probe /></HostProvider>));
    const before = renders;
    const view = state.threads.t;
    if (!view) throw new Error("missing view");
    snapshot = { ...snapshot, state: { ...state, threads: { ...state.threads, t: { ...view, lines: [...view.lines] } } } };
    await act(async () => { for (const listener of listeners) listener(); });
    expect(renders).toBe(before);
    await act(async () => onCursor?.({ threadId: "t", snapshot: { identity: { targetId: "app:Notes", runId: "r" }, phase: "acting" } }));
    expect(desktopActive).toBe(true);
    await act(async () => onCursor?.({ threadId: "t", snapshot: { identity: { targetId: "app:Notes", runId: "r" }, phase: "hidden" } }));
    expect(desktopActive).toBe(false);
  } finally { await act(async () => root.unmount()); }
});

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
