// @vitest-environment jsdom
// What the consumers of one host client share, seen through the hook they use.
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it, vi } from "vitest";
import { GOAT2_ENVIRONMENT_ID } from "../environment.ts";
import { publishCardRevision } from "../host/cardRevisions.ts";
import { item } from "../host/fakeHost.ts";
import { HostProvider, type HostContextValue } from "../host/HostProvider.tsx";
import { emptyState, emptyThread } from "../host/store.ts";
import { noteIdleReclaimCandidate } from "../lib/idleMemoryReclaim.ts";
import { thread_card__example } from "../../../../packages/contracts-rs/test/fixtures.gen.ts";
import { MAX_RUN_WATCHES } from "./activeProjectionController.ts";
import { useAgentBrowserSessions } from "./agentBrowserSessions.ts";
import { useComputerUseSessions } from "./useComputerUseSessions.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
afterEach(() => { vi.restoreAllMocks(); });

/** A host client whose watches give a thread a live view and whose releases leave the view behind, as the real one does. */
function watchingClient(count: number, { catchesUp = true } = {}) {
  let state = emptyState();
  for (let i = 0; i < count; i++) {
    state.cards["t" + i] = { ...thread_card__example, id: "t" + i, status: "running", activeRunId: "r", archivedAt: null, fenced: null, machine: null, updatedAt: "2026-12-23T00:00:" + String(10 + i) + ".000Z" } as never;
  }
  let snapshot = { state, connection: "open" };
  const listeners = new Set<() => void>();
  let onCursor: ((event: unknown) => void) | undefined;
  let cursorSubscriptions = 0;
  const watched = new Set<string>();
  const setView = (id: string, patch: object) => {
    state = { ...state, threads: { ...state.threads, [id]: { ...(state.threads[id] ?? emptyThread(id, null)), ...patch } } };
    snapshot = { ...snapshot, state };
    for (const listener of [...listeners]) listener();
  };
  const client = {
    setDocumentHidden: () => {}, getSnapshot: () => snapshot,
    subscribe: (fn: () => void) => { listeners.add(fn); return () => listeners.delete(fn); },
    watchThread: (id: string) => {
      watched.add(id);
      setView(id, { subId: "s-" + id, caughtUp: catchesUp });
      return () => { watched.delete(id); setView(id, { subId: null }); };
    },
    subscribeAgentCursor: (fn: typeof onCursor) => { cursorSubscriptions++; onCursor = fn; return () => { onCursor = undefined; }; },
    subscribeAgentCursorReset: () => () => {},
    evictClosedThreads: vi.fn(),
  };
  const root = createRoot(document.createElement("div"));
  const render = (node: React.ReactNode) => act(async () => root.render(
    <HostProvider value={{ client: client as never, now: () => new Date(), desktop: false, build: null } as HostContextValue}>{node}</HostProvider>,
  ));
  return {
    client, watched, render, root,
    cursorSubscriptions: () => cursorSubscriptions,
    view: (id: string, patch: object) => act(async () => setView(id, patch)),
    end: (id: string) => act(async () => {
      state = { ...state, cards: { ...state.cards, [id]: { ...state.cards[id]!, status: "idle", activeRunId: null } as never } };
      snapshot = { ...snapshot, state };
      for (const listener of [...listeners]) listener();
    }),
    cursor: (threadId: string, phase = "acting") => act(async () => onCursor?.({ threadId, snapshot: { identity: { targetId: "app:Notes", runId: "r" }, phase } })),
  };
}
const screenCall = (id: string) => ({ call: item(id, "r", "call", "2026-12-23T00:00:00.000Z", { type: "dynamic_tool", toolName: "goat_screen_run",
  outputMeta: { screenRun: { targets: [{ kind: "app", label: "Notes" }] } } }) });

it("indexes the cards once and hears the cursors once for every consumer of a client", async () => {
  const host = watchingClient(2);
  const cards = host.client.getSnapshot().state.cards;
  let enumerations = 0;
  host.client.getSnapshot().state.cards = new Proxy(cards, { ownKeys(target) { enumerations++; return Reflect.ownKeys(target); } });
  publishCardRevision({}, host.client.getSnapshot().state.cards, new Set());
  function Probe({ stop }: { stop?: boolean }) { useComputerUseSessions({ trackPreviewExpiry: !stop }); return null; }
  try {
    await host.render(<><Probe stop /><Probe /><Probe /><Probe /><Probe /></>);
    expect(enumerations).toBe(1);
    expect(host.cursorSubscriptions()).toBe(1);
    expect([...host.watched]).toEqual(["t0", "t1"]);
    // One of them going away leaves the others their watches.
    await host.render(<Probe stop />);
    expect(host.watched.size).toBe(2);
  } finally { await act(async () => host.root.unmount()); }
  expect(host.watched.size).toBe(0);
});

it("gives the watches to threads that control a screen or a browser tab first, then to the newest", async () => {
  const host = watchingClient(12);
  function Probe() { useComputerUseSessions(); return null; }
  useAgentBrowserSessions.setState({ sessions: { b: { runtimeTabId: "b", tabId: "tab-1", threadId: "t1", environmentId: GOAT2_ENVIRONMENT_ID, url: null } as never } });
  try {
    await host.render(<Probe />);
    expect([...host.watched].sort()).toEqual(["t1", "t10", "t11", "t5", "t6", "t7", "t8", "t9"]);
    // A thread another view shows starts a screen call: it takes the place of the least important one.
    await host.view("t0", { subId: "timeline", caughtUp: true, running: screenCall("t0") });
    expect(host.watched.has("t0")).toBe(true);
    expect(host.watched.has("t1")).toBe(true);
    expect(host.watched.size).toBe(MAX_RUN_WATCHES);
    // The same for a cursor alone.
    await host.cursor("t2");
    expect(host.watched.has("t2")).toBe(true);
    expect(host.watched.size).toBe(MAX_RUN_WATCHES);
  } finally {
    await act(async () => host.root.unmount());
    useAgentBrowserSessions.setState({ sessions: {} });
  }
});

it("keeps the emergency stop armed while a running thread is unwatched, and only there", async () => {
  const host = watchingClient(MAX_RUN_WATCHES);
  let stop = false;
  let preview = false;
  function Stop() { stop = useComputerUseSessions({ trackPreviewExpiry: false }).desktopActive; return null; }
  function Preview() { preview = useComputerUseSessions().desktopActive; return null; }
  try {
    await host.render(<><Stop /><Preview /></>);
    expect([stop, preview]).toEqual([false, false]);
  } finally { await act(async () => host.root.unmount()); }

  const crowded = watchingClient(MAX_RUN_WATCHES + 1);
  try {
    await crowded.render(<><Stop /><Preview /></>);
    expect(crowded.watched.has("t0")).toBe(false);
    expect([stop, preview]).toEqual([true, false]);
    // Its own timeline watches it now, so nothing is unknown.
    await crowded.view("t0", { subId: "timeline", caughtUp: true });
    expect([stop, preview]).toEqual([false, false]);
    // The timeline goes away: the stored view looks the same but no longer follows the thread.
    await crowded.view("t0", { subId: null });
    expect([stop, preview]).toEqual([true, false]);
  } finally { await act(async () => crowded.root.unmount()); }
});

it("stays armed for the thread that was unwatched until its new watch has caught up", async () => {
  const host = watchingClient(MAX_RUN_WATCHES + 1, { catchesUp: false });
  let armed = false;
  function Stop() { armed = useComputerUseSessions({ trackPreviewExpiry: false }).desktopActive; return null; }
  try {
    await host.render(<Stop />);
    for (let i = 1; i <= MAX_RUN_WATCHES; i++) await host.view("t" + i, { caughtUp: true });
    expect(armed).toBe(true);
    // Eight run now and all are watched, but what t0 has been doing is not here yet.
    await host.end("t8");
    expect(host.watched.has("t0")).toBe(true);
    expect(armed).toBe(true);
    await host.view("t0", { caughtUp: true });
    expect(armed).toBe(false);
  } finally { await act(async () => host.root.unmount()); }
});

it("shows no card for a call that ran when its thread lost its watch", async () => {
  const host = watchingClient(MAX_RUN_WATCHES + 1);
  let cards: readonly unknown[] = [];
  function Probe() { cards = useComputerUseSessions().cards; return null; }
  try {
    await host.render(<Probe />);
    await host.view("t0", { subId: "timeline", caughtUp: true, running: screenCall("t0") });
    expect(cards).toHaveLength(1);
    // Eight others take control, then t0's timeline closes while its call still stands in the view.
    for (let i = 1; i <= MAX_RUN_WATCHES; i++) await host.cursor("t" + i);
    await host.view("t0", { running: {} });
    await host.view("t0", { subId: null, running: screenCall("t0") });
    expect(host.watched.has("t0")).toBe(false);
    expect(cards).toHaveLength(0);
  } finally { await act(async () => host.root.unmount()); }
});

it("gives closed transcripts back when the window hides and all of them on the watchdog, while it is mounted", async () => {
  const host = watchingClient(1);
  function Probe() { useComputerUseSessions(); return null; }
  const evict = host.client.evictClosedThreads;
  const hidden = vi.spyOn(document, "visibilityState", "get").mockReturnValue("visible");
  try {
    await host.render(<><Probe /><Probe /></>);
    noteIdleReclaimCandidate("thread-switch");
    noteIdleReclaimCandidate("window-blur");
    expect(evict).not.toHaveBeenCalled();
    noteIdleReclaimCandidate("window-hidden");
    expect(evict.mock.calls).toEqual([[2]]);
    // A blur queued just before the window hid runs its pass on a hidden page.
    hidden.mockReturnValue("hidden");
    noteIdleReclaimCandidate("window-blur");
    noteIdleReclaimCandidate("memory-watchdog");
    expect(evict.mock.calls).toEqual([[2], [2], [0]]);
  } finally { await act(async () => host.root.unmount()); }
  noteIdleReclaimCandidate("memory-watchdog");
  expect(evict).toHaveBeenCalledTimes(3);
});
