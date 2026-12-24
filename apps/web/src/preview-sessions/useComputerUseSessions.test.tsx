// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it, vi } from "vitest";
import { HostProvider, type HostContextValue } from "../host/HostProvider.tsx";
import { emptyState, emptyThread } from "../host/store.ts";
import { item, line } from "../host/fakeHost.ts";
import { thread_card__example } from "../../../../packages/contracts-rs/test/fixtures.gen.ts";
import { createActiveProjection, MAX_RUN_WATCHES } from "./activeProjectionController.ts";
import { CELL_END_LINGER_MS, collectComputerUseSessions, displayBrowserTarget, hasActiveBrowserControl, hasActiveDesktopControl, normalizeBrowserDomain, useComputerUseSessions } from "./useComputerUseSessions.ts";
import { useAgentBrowserSessions } from "./agentBrowserSessions.ts";
import { GOAT2_ENVIRONMENT_ID } from "../environment.ts";
import { threadKey } from "../host/threadIdentity.ts";
import { publishCardRevision } from "../host/cardRevisions.ts";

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
    // Remote active cards are projected too (their machine relays the live picture); only local ones are watched (ids).
    const expected = Object.values(cards).filter((entry) => entry.activeRunId && entry.archivedAt === null && !entry.fenced);
    expect(actual.cards).toEqual(expected);
    expect(actual.ids).toBe(expected.filter((entry) => !entry.machine).map((entry) => entry.id).sort().join("\0"));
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

it("classifies 4-tuple runtimeTabId cursors as browser tabs without arming desktop control and extracts tabId for deduplication", () => {
  const at = "2026-12-03T00:00:00.000Z";
  const state = emptyState();
  state.cards.t = { ...thread_card__example, id: "t", title: "Web task", activeRunId: "r", status: "running", archivedAt: null, fenced: null, machine: null } as never;
  const browserCall = item("t", "r", "call", at, {
    type: "dynamic_tool",
    toolName: "goat_screen_run",
    outputMeta: { screenRun: { targets: [{ kind: "tab", label: "example.com" }] } },
  });
  state.threads.t = {
    ...emptyThread("t", null),
    lines: [line(1, at, { type: "item.completed", runId: "r", engineLocator: null, item: browserCall })],
    running: {},
  };
  const runtimeTabId = JSON.stringify(["goat2-local", "t", null, "12345678-1234-1234-1234-123456789abc"]);
  const cursors = [{ threadId: "t", runId: "r", targetId: runtimeTabId, label: "GOAT · example.com · acting", phase: "acting" }];

  expect(hasActiveDesktopControl(state, cursors)).toBe(false);
  const sessions = collectComputerUseSessions(state, cursors, Date.parse(at) + 1_000);
  expect(sessions).toHaveLength(1);
  expect(sessions[0]?.kind).toBe("browser");
  expect(sessions[0]?.tabId).toBe("12345678-1234-1234-1234-123456789abc");
  expect(sessions[0]?.runtimeTabId).toBe(runtimeTabId);
});

it("suppresses unresolved fallback cards when a resolved card exists and merges desktop cards when bundleId arrives later", () => {
  const at = "2026-12-03T00:00:00.000Z";
  const state = emptyState();
  state.cards.t = { ...thread_card__example, id: "t", title: "Calc task", activeRunId: "r", status: "running", archivedAt: null, fenced: null, machine: null } as never;
  const img = { attachmentId: "img-1", mimeType: "image/png", width: 100, height: 100, byteLen: 10 };
  const call1 = item("t", "r", "call-1", at, {
    type: "dynamic_tool",
    toolName: "goat_screen_run",
    outputMeta: { screenRun: { targets: [{ kind: "app", label: "Calculator" }] } },
  });
  const cell1 = item("t", "r", "cell-1", at, {
    type: "screen_cell",
    cellStatus: "completed",
    action: "observe",
    durationMs: 1,
    images: [img],
  });
  const runningUnresolved = item("t", "r", "call-2", at, {
    type: "dynamic_tool",
    toolName: "goat_screen_run",
  });
  state.threads.t = {
    ...emptyThread("t", null),
    lines: [
      line(1, at, { type: "item.completed", runId: "r", engineLocator: null, item: call1 }),
      line(2, at, { type: "item.completed", runId: "r", engineLocator: null, item: cell1 }),
    ],
    running: { "call-2": runningUnresolved },
  };

  // Unresolved running call must not emit a duplicate "Screen activity" card when Calculator is already resolved.
  const whileRunning = collectComputerUseSessions(state, [], Date.parse(at) + 1_000);
  expect(whileRunning).toHaveLength(1);
  expect(whileRunning[0]?.kind).toBe("desktop");
  expect(whileRunning[0]?.target).toBe("Calculator");

  // Later cell arrives with bundleId for the same Calculator label -> merged into 1 desktop card preserving imageRef.
  const at2 = "2026-12-03T00:00:01.000Z";
  const call2WithBundle = item("t", "r", "call-2", at2, {
    type: "dynamic_tool",
    toolName: "goat_screen_run",
    outputMeta: { screenRun: { targets: [{ kind: "app", label: "Calculator", bundleId: "com.apple.calculator" }] } },
  });
  state.threads.t = {
    ...state.threads.t,
    lines: [
      ...state.threads.t.lines,
      line(3, at2, { type: "item.completed", runId: "r", engineLocator: null, item: call2WithBundle }),
    ],
    running: {},
  };
  const afterBundle = collectComputerUseSessions(state, [], Date.parse(at) + 2_000);
  expect(afterBundle).toHaveLength(1);
  expect(afterBundle[0]?.bundleId).toBe("com.apple.calculator");
  expect(afterBundle[0]?.imageRef?.attachmentId).toBe("img-1");
  // Completed cell with no active running tool call or cursor must not falsely report "working" (DF-506).
  expect(afterBundle[0]?.status).toBe("stopped");
});

it("marks completed-only screen cells as stopped, running cells as working, and surfaces waiting handoffReason (DF-506, DF-509)", () => {
  const at = "2026-12-03T00:00:00.000Z";
  const state = emptyState();
  state.cards.t = { ...thread_card__example, id: "t", title: "Notes task", activeRunId: "r", status: "running", archivedAt: null, fenced: null, machine: null } as never;
  const completedCall = item("t", "r", "call-1", at, {
    type: "dynamic_tool",
    toolName: "goat_screen_run",
    outputMeta: { screenRun: { targets: [{ kind: "app", label: "Notes", bundleId: "com.apple.Notes" }] } },
  });
  state.threads.t = {
    ...emptyThread("t", null),
    lines: [line(1, at, { type: "item.completed", runId: "r", engineLocator: null, item: completedCall })],
    running: {},
  };

  // Completed cell with no running call -> stopped (dimmed post-step state).
  const completedOnly = collectComputerUseSessions(state, [], Date.parse(at) + 1_000);
  expect(completedOnly).toHaveLength(1);
  expect(completedOnly[0]?.status).toBe("stopped");
  expect(completedOnly[0]?.keepLive).toBe(true);

  // Running call on the same target -> working.
  state.threads.t = { ...state.threads.t, running: { "call-2": { ...completedCall, id: "call-2" } } };
  const whileRunning = collectComputerUseSessions(state, [], Date.parse(at) + 1_000);
  expect(whileRunning[0]?.status).toBe("working");

  // Open handoff request -> waiting + handoffReason attached.
  state.threads.t = {
    ...state.threads.t,
    lines: [
      ...state.threads.t.lines,
      line(2, at, {
        type: "request.opened",
        runId: "r",
        requestId: "req-h1",
        kind: "handoff",
        summary: "Finish 2FA sign-in",
        handoff: {
          title: "Complete 2FA in Notes",
          reason: "auth",
        },
      } as never),
    ],
  };
  const waiting = collectComputerUseSessions(state, [], Date.parse(at) + 1_000);
  expect(waiting[0]?.status).toBe("waiting");
  expect(waiting[0]?.handoffReason).toBe("Complete 2FA in Notes");
});

it("deduplicates a single tab across domain navigations by tabId, updates its live header, and evicts immediately on close (BD-211)", async () => {
  expect(displayBrowserTarget("https://www.naver.com/search?q=goat")).toBe("naver.com");
  expect(normalizeBrowserDomain("https://www.naver.com/")).toBe("naver.com");
  expect(normalizeBrowserDomain("naver.com")).toBe("naver.com");
  expect(normalizeBrowserDomain("https://m.news.naver.com/")).toBe("naver.com");

  const at = "2026-12-06T00:00:00.000Z";
  vi.useFakeTimers();
  vi.setSystemTime(new Date(at));
  const state = emptyState();
  state.cards.t = { ...thread_card__example, id: "t", title: "Browse task", activeRunId: "r", status: "running", archivedAt: null, fenced: null, machine: null } as never;
  const openCall = item("t", "r", "call-open", at, {
    type: "dynamic_tool",
    toolName: "goat_screen_run",
    outputMeta: { screenRun: { targets: [{ kind: "tab", label: "example.com", tabId: "tab-1" }] } },
  });
  const navCall = item("t", "r", "call-nav", at, {
    type: "dynamic_tool",
    toolName: "goat_screen_run",
    outputMeta: { screenRun: { targets: [{ kind: "tab", label: "naver.com", tabId: "tab-1" }] } },
  });
  // Legacy domain-only screen_run target on the same domain should also collapse cleanly into the 1 live session.
  const legacyCall = item("t", "r", "call-legacy", at, {
    type: "dynamic_tool",
    toolName: "goat_screen_run",
    outputMeta: { screenRun: { targets: [{ kind: "tab", label: "naver.com" }] } },
  });
  state.threads.t = {
    ...emptyThread("t", null),
    lines: [
      line(1, at, { type: "item.completed", runId: "r", engineLocator: null, item: openCall }),
      line(2, at, { type: "item.completed", runId: "r", engineLocator: null, item: navCall }),
      line(3, at, { type: "item.completed", runId: "r", engineLocator: null, item: legacyCall }),
    ],
    running: {},
  };

  // Pure collector collapses openCall + navCall + legacyCall into 1 browser card carrying tabId="tab-1" and latest label "naver.com".
  const collected = collectComputerUseSessions(state, [], Date.parse(at) + 1_000);
  expect(collected).toHaveLength(1);
  expect(collected[0]).toMatchObject({ kind: "browser", target: "naver.com", tabId: "tab-1" });

  // Mount hook with a live hosted browser session; navigate live URL -> header updates immediately, 1 card total.
  const runtimeTabId = JSON.stringify([GOAT2_ENVIRONMENT_ID, "t", null, "tab-1"]);
  const snapshot = { state, connection: "open" };
  const client = {
    setDocumentHidden: () => {},
    getSnapshot: () => snapshot,
    subscribe: () => () => {},
    watchThread: () => () => {},
    subscribeAgentCursor: () => () => {},
    subscribeAgentCursorReset: () => () => {},
  };
  const root = createRoot(document.createElement("div"));
  let latest: ReturnType<typeof useComputerUseSessions> | undefined;
  function Probe() { latest = useComputerUseSessions(); return null; }
  try {
    useAgentBrowserSessions.setState({ sessions: {}, closedTabs: {} });
    await act(async () => {
      useAgentBrowserSessions.getState().open({
        environmentId: GOAT2_ENVIRONMENT_ID,
        threadId: "t",
        tabId: "tab-1",
        runtimeTabId,
        url: "https://example.com/",
      });
      root.render(<HostProvider value={{ client: client as never, now: () => new Date(), desktop: false, build: null } as HostContextValue}><Probe /></HostProvider>);
    });
    expect(latest?.cards).toHaveLength(1);
    expect(latest?.cards[0]).toMatchObject({ kind: "browser", tabId: "tab-1", runtimeTabId, target: "example.com", status: "working" });

    // Live tab navigates to www.naver.com -> header updates immediately to naver.com (still 1 card, no locked duplicate).
    await act(async () => {
      useAgentBrowserSessions.getState().updateUrl(runtimeTabId, "https://www.naver.com/");
    });
    expect(latest?.cards).toHaveLength(1);
    expect(latest?.cards[0]).toMatchObject({ kind: "browser", tabId: "tab-1", runtimeTabId, target: "naver.com", status: "working" });

    // Agent closes tab -> evicted immediately (0 zombie cards even though screen_run completed < 60s ago).
    await act(async () => {
      useAgentBrowserSessions.getState().close(runtimeTabId);
    });
    expect(latest?.cards).toHaveLength(0);
  } finally {
    await act(async () => {
      root.unmount();
      useAgentBrowserSessions.setState({ sessions: {}, closedTabs: {} });
    });
  }
});

it("suppresses completed ghost prior-domain browser cards without tabId and binds open popup cards to their live opener until closed", async () => {
  const at = "2026-12-07T00:00:00.000Z";
  vi.useFakeTimers();
  vi.setSystemTime(new Date(at));
  const state = emptyState();
  state.cards.t = {
    ...thread_card__example,
    id: "t",
    title: "Daum news",
    activeRunId: "r",
    status: "running",
    archivedAt: null,
    fenced: null,
    machine: null,
  } as never;
  const runtimeTabId = JSON.stringify([GOAT2_ENVIRONMENT_ID, "t", null, "tab-1"]);
  const popupRuntimeTabId = `${runtimeTabId}:popup:1`;
  const ghostNoTabIdCall = item("t", "r", "call-ghost", at, {
    type: "dynamic_tool",
    toolName: "goat_screen_run",
    outputMeta: { screenRun: { targets: [{ kind: "tab", label: "kakao.com" }] } },
  });
  const popupCall = item("t", "r", "call-popup", at, {
    type: "dynamic_tool",
    toolName: "goat_screen_run",
    outputMeta: { screenRun: { targets: [{ kind: "tab", label: "accounts.kakaocorp.com", tabId: popupRuntimeTabId }] } },
  });
  state.threads.t = {
    ...emptyThread("t", null),
    lines: [
      line(1, at, { type: "item.completed", runId: "r", engineLocator: null, item: ghostNoTabIdCall }),
      line(2, at, { type: "item.completed", runId: "r", engineLocator: null, item: popupCall }),
    ],
    running: {},
  };

  // Pure collector: the tabId-less completed browser card never keeps watching (unscoped); the completed
  // :popup: card lingers on its scoped live picture for CELL_END_LINGER_MS after its cell ends, then lets go.
  const collected = collectComputerUseSessions(state, [], Date.parse(at) + 1_000);
  const ghostCard = collected.find((card) => card.target === "kakao.com");
  const popupCard = collected.find((card) => card.tabId === "tab-1:popup:1");
  expect(ghostCard?.keepLive).toBe(false);
  expect(popupCard).toMatchObject({ kind: "browser", status: "stopped", tabId: "tab-1:popup:1", keepLive: true });
  const afterLinger = collectComputerUseSessions(state, [], Date.parse(at) + CELL_END_LINGER_MS + 1);
  expect(afterLinger.find((card) => card.target === "kakao.com")?.keepLive).toBe(false);
  expect(afterLinger.find((card) => card.tabId === "tab-1:popup:1")).toMatchObject({ status: "stopped", keepLive: false });

  // Hook with a live hosted v.daum.net session: ghost tabId-less kakao.com card is suppressed completely,
  // and the open popup card keeps its scoped live binding until closed.
  const snapshot = { state, connection: "open" };
  const client = {
    setDocumentHidden: () => {},
    getSnapshot: () => snapshot,
    subscribe: () => () => {},
    watchThread: () => () => {},
    subscribeAgentCursor: () => () => {},
    subscribeAgentCursorReset: () => () => {},
  };
  const root = createRoot(document.createElement("div"));
  let latest: ReturnType<typeof useComputerUseSessions> | undefined;
  function Probe() { latest = useComputerUseSessions(); return null; }
  try {
    useAgentBrowserSessions.setState({ sessions: {}, closedTabs: {} });
    await act(async () => {
      useAgentBrowserSessions.getState().open({
        environmentId: GOAT2_ENVIRONMENT_ID,
        threadId: "t",
        tabId: "tab-1",
        runtimeTabId,
        url: "https://v.daum.net/v/12345",
      });
      root.render(
        <HostProvider value={{ client: client as never, now: () => new Date(), desktop: false, build: null } as HostContextValue}>
          <Probe />
        </HostProvider>,
      );
    });
    expect(latest?.cards.some((card) => card.target === "kakao.com" && !card.tabId)).toBe(false);
    expect(latest?.cards.find((card) => card.tabId === "tab-1")).toMatchObject({
      kind: "browser",
      target: "v.daum.net",
      status: "working",
    });
    const remainingPopup = latest?.cards.find((card) => card.tabId === "tab-1:popup:1");
    // UI-BR-1: an open popup whose opener session is live keeps its scoped live binding instead of stalling on a blank grey globe.
    expect(remainingPopup?.keepLive).toBe(true);

    // Closing the popup evicts it immediately, leaving only v.daum.net.
    await act(async () => {
      useAgentBrowserSessions.getState().close(popupRuntimeTabId, "t");
    });
    expect(latest?.cards).toHaveLength(1);
    expect(latest?.cards[0]).toMatchObject({ kind: "browser", tabId: "tab-1", target: "v.daum.net" });

    // Closing the main tab leaves 0 cards (the tabId-less ghost stays suppressed because closedTabs exists for thread t).
    await act(async () => {
      useAgentBrowserSessions.getState().close(runtimeTabId);
    });
    expect(latest?.cards).toHaveLength(0);
  } finally {
    await act(async () => {
      root.unmount();
      useAgentBrowserSessions.setState({ sessions: {}, closedTabs: {} });
    });
  }
});

// PERF-P0-05 (docs/lanes/goat2_mac_measure.md, real-host folded-child proof): a running local thread's routine card
// frame (updatedAt, seqs, latest answer, context usage) changes nothing the preview stack or the emergency stop reads,
// so the projection keeps its result and PreviewSessionStack, its surface, its cards and AgentScreenCardsToggle stay quiet.
it("keeps the projection through a routine frame of an active card and changes it for a field the sessions read", () => {
  const project = createActiveProjection();
  const at = "2026-12-08T00:00:00.000Z";
  const base = { ...thread_card__example, id: "t", status: "running", activeRunId: "r", archivedAt: null, fenced: null, machine: null, title: "Task" } as never as ReturnType<typeof emptyState>["cards"][string];
  let state = emptyState();
  state.cards.t = base;
  state.threads.t = { ...emptyThread("t", null), lines: [] };
  const publish = (card: typeof base) => {
    const cards = { ...state.cards, t: card };
    publishCardRevision(state.cards, cards, new Set(["t"]));
    state = { ...state, cards };
    return project({ state });
  };
  const first = project({ state });
  const routine = JSON.parse(JSON.stringify({ ...base, updatedAt: at, appliedSeq: base.appliedSeq + 3, cardSeq: base.cardSeq + 3, latestAnswerExcerpt: "Next answer.", contextUsage: { usedTokens: 4321 } })) as typeof base;
  expect(publish(routine)).toBe(first);
  const renamed = publish({ ...routine, title: "Renamed" });
  expect(renamed).not.toBe(first);
  expect(renamed.cards[0]?.title).toBe("Renamed");
  const archived = publish({ ...state.cards.t!, archivedAt: at });
  expect(archived.cards).toEqual([]);
});

it("keeps the projection while text streams and changes it for the lines, running items or checkpoint the sessions read", () => {
  const project = createActiveProjection();
  let state = emptyState();
  state.cards.t = { ...thread_card__example, id: "t", status: "running", activeRunId: "r", archivedAt: null, fenced: null, machine: null } as never;
  state.threads.t = emptyThread("t", null);
  const view = (patch: Partial<ReturnType<typeof emptyThread>>) => {
    state = { ...state, threads: { ...state.threads, t: { ...state.threads.t!, ...patch } } };
    return project({ state });
  };
  let last = project({ state });
  expect(view({ streaming: { m: "Hel" } })).toBe(last);
  expect(view({ streaming: { m: "Hello" } })).toBe(last);
  for (const patch of [{ lines: [] }, { running: {} }, { checkpointFold: {} as never }]) {
    const next = view(patch);
    expect(next).not.toBe(last);
    last = next;
  }
  const { t: _gone, ...threads } = state.threads;
  state = { ...state, threads };
  expect(project({ state })).not.toBe(last);
});

it("shares one watch per thread, caps them, and moves one only when a run starts, ends or takes control", async () => {
  let state = emptyState();
  const running = (id: string, activeRunId: string | null = "r") => ({ ...thread_card__example, id, status: activeRunId ? "running" : "idle", activeRunId, archivedAt: null, fenced: null, machine: null }) as never as ReturnType<typeof emptyState>["cards"][string];
  for (let i = 0; i < 7; i++) state.cards["t" + i] = running("t" + i);
  let snapshot = { state, connection: "open" };
  const listeners = new Set<() => void>();
  const calls: string[] = [];
  const client = {
    setDocumentHidden: () => {}, getSnapshot: () => snapshot,
    subscribe: (fn: () => void) => { listeners.add(fn); return () => listeners.delete(fn); },
    watchThread: (id: string) => { calls.push("+" + id); return () => calls.push("-" + id); },
    subscribeAgentCursor: () => () => {}, subscribeAgentCursorReset: () => () => {},
  };
  const put = async (card: ReturnType<typeof running>) => {
    state = { ...state, cards: { ...state.cards, [card.id]: card } };
    snapshot = { ...snapshot, state };
    await act(async () => { for (const listener of listeners) listener(); });
  };
  const root = createRoot(document.createElement("div"));
  function Probe() { useComputerUseSessions({ trackPreviewExpiry: false }); return null; }
  try {
    await act(async () => root.render(<HostProvider value={{ client: client as never, now: () => new Date(), desktop: false, build: null } as HostContextValue}><Probe /><Probe /><Probe /></HostProvider>));
    // Three consumers, one watch each thread.
    expect(calls).toHaveLength(7);
    calls.length = 0;
    await put(running("t7"));
    expect(calls).toEqual(["+t7"]);
    calls.length = 0;
    // Past the limit a new run waits, however new it is.
    await put({ ...running("t8"), updatedAt: "2030-01-01T00:00:00.000Z" });
    expect(calls).toEqual([]);
    await put(running("t3", null));
    expect(calls).toEqual(["-t3", "+t8"]);
    calls.length = 0;
  } finally { await act(async () => root.unmount()); }
  expect(calls).toHaveLength(MAX_RUN_WATCHES);
  expect(calls.every((call) => call.startsWith("-"))).toBe(true);
});

it("preserves :popup:<n> imageRef on multi-target cells and keeps live opener popup binding until closed (UI-BR-1)", async () => {
  const at = "2026-12-08T00:00:00.000Z";
  vi.useFakeTimers();
  vi.setSystemTime(new Date(at));
  const state = emptyState();
  state.cards.t = {
    ...thread_card__example,
    id: "t",
    title: "Popup flow",
    activeRunId: "r",
    status: "running",
    archivedAt: null,
    fenced: null,
    machine: null,
  } as never;
  const runtimeTabId = JSON.stringify([GOAT2_ENVIRONMENT_ID, "t", null, "tab-1"]);
  const popupRuntimeTabId = `${runtimeTabId}:popup:1`;
  const popupImg = { attachmentId: "img-popup-1", mimeType: "image/png", width: 800, height: 600, byteLen: 42 };
  const multiTargetCall = item("t", "r", "call-multi", at, {
    type: "dynamic_tool",
    toolName: "goat_screen_run",
    outputMeta: {
      screenRun: {
        targets: [
          { kind: "tab", label: "daum.net", tabId: runtimeTabId },
          { kind: "tab", label: "accounts.kakaocorp.com", tabId: popupRuntimeTabId },
        ],
      },
    },
  });
  const multiTargetCell = item("t", "r", "cell-multi", at, {
    type: "screen_cell",
    cellStatus: "completed",
    action: "screenshot",
    durationMs: 12,
    images: [popupImg],
  });
  state.threads.t = {
    ...emptyThread("t", null),
    lines: [
      line(1, at, { type: "item.completed", runId: "r", engineLocator: null, item: multiTargetCall }),
      line(2, at, { type: "item.completed", runId: "r", engineLocator: null, item: multiTargetCell }),
    ],
    running: {},
  };

  // Multi-target cell (opener + single :popup:1) preserves the captured imageRef on :popup:1.
  const collected = collectComputerUseSessions(state, [], Date.parse(at) + 1_000);
  const popupCard = collected.find((card) => card.tabId === "tab-1:popup:1");
  expect(popupCard?.imageRef?.attachmentId).toBe("img-popup-1");

  // Multi-target cell with an unrelated second tab ([tab-1, tab-2, tab-1:popup:1]) must NOT guess image ownership.
  const unrelatedRuntimeTab2 = JSON.stringify([GOAT2_ENVIRONMENT_ID, "t", null, "tab-2"]);
  const unrelatedCall = item("t", "r", "call-unrelated", at, {
    type: "dynamic_tool",
    toolName: "goat_screen_run",
    outputMeta: {
      screenRun: {
        targets: [
          { kind: "tab", label: "daum.net", tabId: runtimeTabId },
          { kind: "tab", label: "other.example", tabId: unrelatedRuntimeTab2 },
          { kind: "tab", label: "accounts.kakaocorp.com", tabId: popupRuntimeTabId },
        ],
      },
    },
  });
  const unrelatedCell = item("t", "r", "cell-unrelated", at, {
    type: "screen_cell",
    cellStatus: "completed",
    action: "screenshot",
    durationMs: 10,
    images: [popupImg],
  });
  const unrelatedState = {
    ...state,
    threads: {
      t: {
        ...emptyThread("t", null),
        lines: [
          line(1, at, { type: "item.completed", runId: "r", engineLocator: null, item: unrelatedCall }),
          line(2, at, { type: "item.completed", runId: "r", engineLocator: null, item: unrelatedCell }),
        ],
        running: {},
      },
    },
  };
  const unrelatedCollected = collectComputerUseSessions(unrelatedState, [], Date.parse(at) + 1_000);
  expect(unrelatedCollected.find((card) => card.tabId === "tab-1:popup:1")?.imageRef).toBeUndefined();

  // With a live opener tab-1 session, :popup:1 retains both imageRef and keepLive: true until closed.
  const snapshot = { state, connection: "open" };
  const client = {
    setDocumentHidden: () => {},
    getSnapshot: () => snapshot,
    subscribe: () => () => {},
    watchThread: () => () => {},
    subscribeAgentCursor: () => () => {},
    subscribeAgentCursorReset: () => () => {},
  };
  const root = createRoot(document.createElement("div"));
  let latest: ReturnType<typeof useComputerUseSessions> | undefined;
  function Probe() { latest = useComputerUseSessions(); return null; }
  try {
    useAgentBrowserSessions.setState({ sessions: {}, closedTabs: {} });
    await act(async () => {
      useAgentBrowserSessions.getState().open({
        environmentId: GOAT2_ENVIRONMENT_ID,
        threadId: "t",
        tabId: "tab-1",
        runtimeTabId,
        url: "https://daum.net/",
      });
      root.render(
        <HostProvider value={{ client: client as never, now: () => new Date(), desktop: false, build: null } as HostContextValue}>
          <Probe />
        </HostProvider>,
      );
    });
    const livePopup = latest?.cards.find((card) => card.tabId === "tab-1:popup:1");
    expect(livePopup).toMatchObject({
      kind: "browser",
      tabId: "tab-1:popup:1",
      keepLive: true,
      imageRef: popupImg,
    });
  } finally {
    await act(async () => {
      root.unmount();
      useAgentBrowserSessions.setState({ sessions: {}, closedTabs: {} });
    });
  }
});

it("preserves PiP card order in place when a card upgrades from domain-only to tabId or navigates across domains (UI-BR-2)", async () => {
  const at = "2026-12-08T00:00:00.000Z";
  vi.useFakeTimers();
  vi.setSystemTime(new Date(at));
  const state = emptyState();
  state.cards.t = {
    ...thread_card__example,
    id: "t",
    title: "Multi-tab task",
    activeRunId: "r",
    status: "running",
    archivedAt: null,
    fenced: null,
    machine: null,
  } as never;
  // Tab A initially appears domain-only at slot 0, Tab B appears at slot 1, then Tab A upgrades to tabId="tab-a".
  const callA1 = item("t", "r", "call-a1", at, {
    type: "dynamic_tool",
    toolName: "goat_screen_run",
    outputMeta: { screenRun: { targets: [{ kind: "tab", label: "alpha.example" }] } },
  });
  const callB1 = item("t", "r", "call-b1", at, {
    type: "dynamic_tool",
    toolName: "goat_screen_run",
    outputMeta: { screenRun: { targets: [{ kind: "tab", label: "beta.example", tabId: "tab-b" }] } },
  });
  const callA2 = item("t", "r", "call-a2", at, {
    type: "dynamic_tool",
    toolName: "goat_screen_run",
    outputMeta: { screenRun: { targets: [{ kind: "tab", label: "alpha.example", tabId: "tab-a" }] } },
  });
  state.threads.t = {
    ...emptyThread("t", null),
    lines: [
      line(1, at, { type: "item.completed", runId: "r", engineLocator: null, item: callA1 }),
      line(2, at, { type: "item.completed", runId: "r", engineLocator: null, item: callB1 }),
      line(3, at, { type: "item.completed", runId: "r", engineLocator: null, item: callA2 }),
    ],
    running: {},
  };

  // Pure collector must keep [tab-a, tab-b] order instead of deleting + re-appending tab-a after tab-b.
  const collected = collectComputerUseSessions(state, [], Date.parse(at) + 1_000);
  expect(collected.map((card) => card.tabId)).toEqual(["tab-a", "tab-b"]);

  // Hook across live navigation & cell expiry: tab-a navigates to gamma.example and its old cell expires -> order stays [tab-a, tab-b].
  const runtimeA = JSON.stringify([GOAT2_ENVIRONMENT_ID, "t", null, "tab-a"]);
  const runtimeB = JSON.stringify([GOAT2_ENVIRONMENT_ID, "t", null, "tab-b"]);
  const atLater = "2026-12-08T00:00:50.000Z";
  const callB2 = item("t", "r", "call-b2", atLater, {
    type: "dynamic_tool",
    toolName: "goat_screen_run",
    outputMeta: { screenRun: { targets: [{ kind: "tab", label: "beta.example", tabId: "tab-b" }] } },
  });
  state.threads.t = {
    ...state.threads.t,
    lines: [
      ...state.threads.t.lines,
      line(4, atLater, { type: "item.completed", runId: "r", engineLocator: null, item: callB2 }),
    ],
  };
  let snapshot = { state, connection: "open" };
  const listeners = new Set<() => void>();
  const client = {
    setDocumentHidden: () => {},
    getSnapshot: () => snapshot,
    subscribe: (fn: () => void) => { listeners.add(fn); return () => listeners.delete(fn); },
    watchThread: () => () => {},
    subscribeAgentCursor: () => () => {},
    subscribeAgentCursorReset: () => () => {},
  };
  const root = createRoot(document.createElement("div"));
  let latest: ReturnType<typeof useComputerUseSessions> | undefined;
  function Probe() { latest = useComputerUseSessions(); return null; }
  try {
    useAgentBrowserSessions.setState({ sessions: {}, closedTabs: {} });
    await act(async () => {
      useAgentBrowserSessions.getState().open({
        environmentId: GOAT2_ENVIRONMENT_ID,
        threadId: "t",
        tabId: "tab-a",
        runtimeTabId: runtimeA,
        url: "https://alpha.example/",
      });
      useAgentBrowserSessions.getState().open({
        environmentId: GOAT2_ENVIRONMENT_ID,
        threadId: "t",
        tabId: "tab-b",
        runtimeTabId: runtimeB,
        url: "https://beta.example/",
      });
      root.render(
        <HostProvider value={{ client: client as never, now: () => new Date(), desktop: false, build: null } as HostContextValue}>
          <Probe />
        </HostProvider>,
      );
    });
    expect(latest?.cards.map((card) => card.tabId)).toEqual(["tab-a", "tab-b"]);

    // Tab A navigates to gamma.example AND time advances past callA1/callA2 RECENT_MS while callB2 is still recent.
    await act(async () => {
      useAgentBrowserSessions.getState().updateUrl(runtimeA, "https://gamma.example/top");
      vi.advanceTimersByTime(61_000);
      snapshot = { ...snapshot, state: { ...state } };
      for (const listener of listeners) listener();
    });
    expect(latest?.cards.map((card) => [card.tabId, card.target])).toEqual([
      ["tab-a", "gamma.example"],
      ["tab-b", "beta.example"],
    ]);
  } finally {
    await act(async () => {
      root.unmount();
      useAgentBrowserSessions.setState({ sessions: {}, closedTabs: {} });
    });
  }
});

// H6 UI: a thread on another machine that runs screen.app() gets a live desktop card routed to that machine.
const REMOTE = { nodeId: "mac-studio", name: "Mac Studio" };
function remoteScreenState(at: string) {
  const key = threadKey("rt", REMOTE);
  const state = emptyState();
  state.cards[key] = { ...thread_card__example, id: "rt", title: "Remote task", activeRunId: "r", status: "running", archivedAt: null, fenced: null, machine: REMOTE } as never;
  const app = item(key, "r", "app-call", at, { type: "dynamic_tool", toolName: "goat_screen_run", outputMeta: { screenRun: { targets: [{ kind: "app", label: "Notes", bundleId: "com.apple.Notes" }] } } });
  const tab = item(key, "r", "tab-call", at, { type: "dynamic_tool", toolName: "goat_screen_run", outputMeta: { screenRun: { targets: [{ kind: "tab", label: "example.com", tabId: "tab-1" }] } } });
  state.threads[key] = { ...emptyThread(key, null), running: { "app-call": app, "tab-call": tab } };
  return { key, state };
}

it("collects a remote thread's running screen.app() as a desktop card keyed to its machine, local stop state untouched", () => {
  const at = "2026-12-09T00:00:00.000Z";
  const { key, state } = remoteScreenState(at);
  const cards = collectComputerUseSessions(state, [], Date.parse(at));
  expect(cards).toHaveLength(1);
  expect(cards[0]).toMatchObject({ kind: "desktop", threadId: key, target: "Notes", bundleId: "com.apple.Notes", status: "working", machine: REMOTE });
  // The local emergency-stop coordinator only ever reacts to this machine's desktop.
  expect(hasActiveDesktopControl(state, [{ threadId: key, runId: "r", targetId: "app:Notes", phase: "acting" }])).toBe(false);
});

it("keeps a remote active card in the projection without watching it again", () => {
  const at = "2026-12-09T00:00:00.000Z";
  const { key, state } = remoteScreenState(at);
  state.cards.local = { ...thread_card__example, id: "local", activeRunId: "lr", archivedAt: null, fenced: null, machine: null } as never;
  const active = createActiveProjection()({ state });
  expect(active.cards.map((card) => card.id).sort()).toEqual(["local", "rt"]);
  expect(active.state.threads[key]).toBe(state.threads[key]);
  expect(active.ids).toBe("local");
});

it("useComputerUseSessions shows the remote desktop card and never subscribes the remote thread itself", async () => {
  const at = "2026-12-09T00:00:00.000Z";
  vi.useFakeTimers();
  vi.setSystemTime(new Date(at));
  const { key, state } = remoteScreenState(at);
  const watchThread = vi.fn(() => () => {});
  const client = {
    setDocumentHidden: () => {},
    getSnapshot: () => ({ state, connection: "open", computerUseState: { emergencyStopped: true } }),
    subscribe: () => () => {},
    watchThread,
    subscribeAgentCursor: () => () => {},
    subscribeAgentCursorReset: () => () => {},
  };
  const container = document.createElement("div");
  const root = createRoot(container);
  let result: ReturnType<typeof useComputerUseSessions> | undefined;
  function Probe() { result = useComputerUseSessions(); return null; }
  try {
    await act(async () => root.render(<HostProvider value={{ client: client as never, now: () => new Date(), desktop: false, build: null } as HostContextValue}><Probe /></HostProvider>));
    expect(result?.cards).toEqual([expect.objectContaining({ kind: "desktop", threadId: key, machine: REMOTE })]);
    expect(watchThread).not.toHaveBeenCalled();
  } finally { await act(async () => root.unmount()); }
});

it("reports active browser control only while a browser screen cell runs or a browser cursor acts", () => {
  const at = "2026-12-09T00:00:00.000Z";
  const state = emptyState();
  state.cards.t = { ...thread_card__example, id: "t", title: "T", activeRunId: "r", status: "running", archivedAt: null, fenced: null, machine: null } as never;
  const tabCall = item("t", "r", "call", at, { type: "dynamic_tool", toolName: "goat_screen_run", outputMeta: { screenRun: { targets: [{ kind: "tab", label: "example.test" }] } } });
  state.threads.t = { ...emptyThread("t", null), lines: [], running: { call: tabCall } };
  expect(hasActiveBrowserControl(state, [])).toBe(true);
  expect(hasActiveDesktopControl(state, [])).toBe(false);
  state.threads.t = { ...emptyThread("t", null), lines: [line(1, at, { type: "item.completed", runId: "r", engineLocator: null, item: tabCall })], running: {} };
  expect(hasActiveBrowserControl(state, [])).toBe(false);
  const runtimeTabId = JSON.stringify([GOAT2_ENVIRONMENT_ID, "t", null, "tab-1"]);
  expect(hasActiveBrowserControl(state, [{ threadId: "t", targetId: runtimeTabId, phase: "acting", runId: "r" }])).toBe(true);
  expect(hasActiveBrowserControl(state, [{ threadId: "t", targetId: runtimeTabId, phase: "acting", runId: "old" }])).toBe(false);
  expect(CELL_END_LINGER_MS).toBe(5_000);
});

it("Track 6A-3: a browser card carries the engine and EngineChoice its screen_run cell recorded", () => {
  const at = new Date().toISOString();
  const choice = { device: "mac-studio", engine: "aside", reason: "Signed in to the site in Aside", attempts: [{ engine: "aside", ok: true }] };
  const state = emptyState();
  state.cards.t = { ...thread_card__example, id: "t", title: "Web task", status: "running", activeRunId: "r1", archivedAt: null, fenced: null, machine: null } as never;
  const call = item("t", "r1", "call-1", at, {
    type: "dynamic_tool",
    toolName: "goat_screen_run",
    completedAt: at,
    outputMeta: { screenRun: { targets: [{ kind: "tab", label: "example.com", tabId: "tab-1" }] } },
    output: { structuredContent: { status: "ok", value: { cellId: "cell-1", engine: choice } } },
  });
  state.threads.t = { ...emptyThread("t", null), lines: [line(1, at, { type: "item.completed", runId: "r1", engineLocator: null, item: call })] } as never;
  const [card] = collectComputerUseSessions(state, [], Date.parse(at) + 1);
  expect(card).toMatchObject({ kind: "browser", tabId: "tab-1", engine: "aside", engineChoice: choice });
});
