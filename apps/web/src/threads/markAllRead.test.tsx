// @vitest-environment jsdom
// "Mark all read" on a long Priority list (2026-12-24): each thread updated the UI store on its own, so 2,000 unread
// threads meant 2,000 copies of the read map, 2,000 localStorage writes of the whole UI state and 2,000 full passes over
// the sidebar's cards, and the tab froze. These tests press the real button in the real app and count.
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";

// Only the first rows are drawn, as in a window: what is counted here does not depend on how many rows are on screen.
vi.mock("@legendapp/list/react", () => ({
  LegendList: (props: {
    readonly data: ReadonlyArray<unknown>;
    readonly renderItem: (info: { readonly item: unknown; readonly index: number }) => unknown;
    readonly keyExtractor?: (item: unknown, index: number) => string;
  }) => {
    const { createElement: h, Fragment } = require("react");
    return h("div", null, props.data.slice(0, 8).map((item, index) =>
      h(Fragment, { key: props.keyExtractor ? props.keyExtractor(item, index) : String(index) }, props.renderItem({ item, index }))));
  },
}));

// Full passes over the whole list: the projection of the cards (listCards.ts), and the fold, sections and sorts
// (sidebarPartitionCache.ts). An update of only the changed cards is not one: it names them (changedCardKeys), or keeps
// the partition's signature.
const passes = vi.hoisted(() => ({ list: 0, partition: 0 }));
vi.mock("./listCards.ts", async (importOriginal) => {
  const actual = await importOriginal<typeof import("./listCards.ts")>();
  const { changedCardKeys } = await import("../host/cardRevisions.ts");
  return {
    ...actual,
    createListCardsProjector: (...args: Parameters<typeof actual.createListCardsProjector>) => {
      const project = actual.createListCardsProjector(...args);
      let last: ReturnType<typeof project> | undefined;
      return (...input: Parameters<typeof project>) => {
        const rows = project(...input);
        if (rows !== last && (last === undefined || changedCardKeys(last, rows) === null)) passes.list += 1;
        last = rows;
        return rows;
      };
    },
  };
});
vi.mock("../sidebar/sidebarPartitionCache.ts", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../sidebar/sidebarPartitionCache.ts")>();
  return {
    ...actual,
    deriveSidebarPartition: (input: Parameters<typeof actual.deriveSidebarPartition>[0]) => {
      const next = actual.deriveSidebarPartition(input);
      if (next !== input.previous && next.signature !== "" && next.signature !== input.previous?.signature) passes.partition += 1;
      return next;
    },
  };
});

import { preloadWorkspaceRoutes } from "../app/workspaceRoutes.tsx";
import { App } from "../App.tsx";
import { HostClient } from "../host/client.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import { memoryStorage } from "../host/outbox.ts";
import { threadKey } from "../host/threadIdentity.ts";
import type { ConnectionState, Transport } from "../host/transport.ts";
import type { ClientFrame, HostFrame, ThreadCard } from "../host/wire.ts";
import { UiStore } from "../ui-state/uiState.ts";

const UI_KEY = "test-ui-state";
const THREADS = 2000;
type MarkRead = Extract<ClientFrame, { type: "mark_read" }>;
type MarkReadMany = Extract<ClientFrame, { type: "mark_read_many" }>;

class StubTransport implements Transport {
  state: ConnectionState = "closed";
  readonly reads: MarkRead[] = [];
  readonly batches: MarkReadMany[] = [];
  /** Whether the host takes mark_read_many. */
  batch = false;
  /** Whether the host takes a read; null leaves it unanswered until `answer`. */
  verdict: (read: MarkRead) => boolean | null = () => true;
  /** The thread's card as the host sends it again when it takes the read. */
  refreshed: ((read: MarkRead) => ThreadCard) | null = null;
  private cardsSub = "";
  private readonly frameCbs = new Set<(f: HostFrame) => void>();
  private readonly stateCbs = new Set<(s: ConnectionState) => void>();
  send(frame: ClientFrame): void {
    if (frame.type === "subscribe_cards") this.cardsSub = frame.subId;
    if (frame.type === "subscribe_projects") this.emit({ type: "projects", subId: frame.subId, projects: [] });
    if (frame.type === "subscribe_host_status") this.emit({ type: "host_status", subId: frame.subId, remoteMarkRead: true, markReadMany: this.batch } as HostFrame);
    if (frame.type === "mark_read_many") {
      this.batches.push(frame);
      const answer = { type: "command_result", reqId: frame.reqId, ok: true, value: { markReadMany: { failed: [] } } } as unknown as HostFrame;
      queueMicrotask(() => this.emit(answer));
    }
    if (frame.type !== "mark_read") return;
    this.reads.push(frame);
    const verdict = this.verdict(frame);
    if (verdict !== null) queueMicrotask(() => this.answer(frame, verdict));
  }
  answer(read: MarkRead, ok: boolean): void {
    if (ok && this.refreshed) this.emit({ type: "card_changed", subId: this.cardsSub, card: this.refreshed(read) });
    this.emit({
      type: "command_result", reqId: read.reqId, ok,
      ...(ok ? {} : { error: { code: "internal", reason: "internal", message: "The read was refused.", retryable: false } }),
    } as HostFrame);
  }
  onFrame(cb: (f: HostFrame) => void): () => void {
    this.frameCbs.add(cb);
    return () => { this.frameCbs.delete(cb); };
  }
  onState(cb: (s: ConnectionState) => void): () => void {
    this.stateCbs.add(cb);
    return () => { this.stateCbs.delete(cb); };
  }
  open(): void {
    this.state = "open";
    for (const cb of this.stateCbs) cb("open");
  }
  emit(frame: HostFrame): void {
    for (const cb of this.frameCbs) cb(frame);
  }
  close(): void {}
  cards(cards: ReadonlyArray<ThreadCard>): void {
    for (const card of cards) this.emit({ type: "card_changed", subId: this.cardsSub, card });
    this.emit({ type: "cards_caught_up", subId: this.cardsSub, cursor: { epoch: "e1", cardSeq } });
  }
}

let cardSeq = 0;
const unreadCard = (id: string, extra: Partial<ThreadCard> = {}): ThreadCard => ({
  id, kind: "user", title: id, projectId: null, botId: null, parent: null,
  engine: { providerInstanceId: "codex", modelSelection: { instanceId: "codex", model: "gpt-6.1-sol" }, runtimeMode: "full-access", cwd: "/tmp/w" },
  engineRef: null, status: "idle", needsYou: null, latestAnswerExcerpt: "Done.", children: { running: 0, total: 0 },
  followUpMode: "steer", archivedAt: null, updatedAt: "2026-12-01T01:00:00Z", epoch: "e1", appliedSeq: 5, cardSeq: ++cardSeq,
  unread: true, ...extra,
}) as ThreadCard;
const range = (count: number, of: (index: number) => ThreadCard) => Array.from({ length: count }, (_, index) => of(index));

let root: Root | null = null;
let host: HTMLDivElement | null = null;

beforeAll(() => preloadWorkspaceRoutes());

beforeEach(() => {
  Object.defineProperty(globalThis, "IS_REACT_ACT_ENVIRONMENT", { configurable: true, value: true });
  window.localStorage.clear();
  Object.defineProperty(document, "fonts", { configurable: true, value: { addEventListener() {}, removeEventListener() {}, ready: Promise.resolve() } });
  Object.defineProperty(window, "ResizeObserver", { configurable: true, value: class { observe() {} unobserve() {} disconnect() {} } });
  Object.defineProperty(window, "matchMedia", {
    configurable: true,
    value: (query: string) => ({ matches: false, media: query, onchange: null, addListener() {}, removeListener() {}, addEventListener() {}, removeEventListener() {}, dispatchEvent: () => false }),
  });
  Element.prototype.getAnimations = () => [];
});

afterEach(() => {
  if (root) act(() => root!.unmount());
  root = null;
  host?.remove();
  host = null;
  vi.restoreAllMocks();
  window.localStorage.clear();
});

// The client publishes cards on animation frames, and the sidebar takes them at most every 100 ms.
const settle = () => act(async () => {
  for (let i = 0; i < 2; i++) await new Promise<void>((resolve) => requestAnimationFrame(() => resolve()));
});

/** Settles until the condition holds; the assertion after it says what is missing. */
async function until(condition: () => boolean) {
  for (let i = 0; i < 1000 && !condition(); i++) await settle();
}

async function mountThreads(cards: ReadonlyArray<ThreadCard>, batch = false) {
  const transport = new StubTransport();
  transport.batch = batch;
  const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: null });
  transport.open();
  transport.cards(cards);
  const store = new UiStore({ mode: "threads", threadId: null, sidebarOpen: true, threadsFoldOpen: false }, UI_KEY);
  host = document.createElement("div");
  document.body.append(host);
  root = createRoot(host);
  await act(async () => {
    root!.render(createElement(HostProvider, {
      value: { client, desktop: false, build: null, now: () => new Date("2026-12-01T02:00:00Z") },
      children: createElement(App, { ui: store, scene: null }),
    }));
  });
  await settle();
  const priority = () => host!.querySelector("[data-testid=sidebar-priority-header]")?.textContent ?? "";
  await until(() => priority().includes(String(cards.length)));
  expect(priority()).toContain(String(cards.length));
  return { transport, client, store, priority };
}

/** Presses a button and counts from the press on. */
async function press(button: HTMLButtonElement) {
  expect(button.disabled).toBe(false);
  const setItem = vi.spyOn(Storage.prototype, "setItem");
  passes.list = 0;
  passes.partition = 0;
  await act(async () => { button.click(); });
  return () => ({ writes: setItem.mock.calls.map(([key]) => key), list: passes.list, partition: passes.partition });
}
async function markAllRead() {
  await act(async () => { host!.querySelector<HTMLButtonElement>("[data-testid=sidebar-priority-header] [data-sidebar-organize-trigger]")!.click(); });
  return press(document.querySelector<HTMLButtonElement>("[data-organize-mark-all-read]")!);
}
const ONCE = { writes: [UI_KEY], list: 1, partition: 1 };

// ThreadMode keeps the reads the host took for the whole session, so every test has thread ids of its own.
describe("Mark all read", { timeout: 120_000 }, () => {
  it("reads 2,000 local threads with one storage write and one full list pass", async () => {
    const { transport, store } = await mountThreads(range(THREADS, (i) => unreadCard("t-" + i)));
    const counted = await markAllRead();
    await until(() => transport.reads.length === THREADS);
    await settle();
    store.flush();
    expect(transport.reads).toHaveLength(THREADS);
    expect(Object.keys(store.get().readPositions ?? {})).toHaveLength(THREADS);
    expect(new Set(transport.reads.map((read) => read.threadId)).size).toBe(THREADS);
    expect(counted()).toEqual(ONCE);
    expect(host!.querySelector("[data-testid=sidebar-priority-header]")).toBeNull();
  });

  it("reads 2,000 local threads with four commands where the host takes batches", async () => {
    const { transport, store } = await mountThreads(range(THREADS, (i) => unreadCard("batch-" + i)), true);
    const counted = await markAllRead();
    await until(() => transport.batches.length === 4);
    await settle();
    store.flush();
    expect(transport.batches.map(({ entries }) => entries.length)).toEqual([500, 500, 500, 500]);
    expect(new Set(transport.batches.flatMap(({ entries }) => entries.map(({ threadId }) => threadId))).size).toBe(THREADS);
    expect(transport.reads).toHaveLength(0);
    expect(Object.keys(store.get().readPositions ?? {})).toHaveLength(THREADS);
    expect(counted()).toEqual(ONCE);
  });

  it("writes once and draws the list a few times while the host sends every card again as read", async () => {
    const { transport, client, store } = await mountThreads(range(THREADS, (i) => unreadCard("again-" + i)));
    transport.refreshed = (read) => unreadCard(read.threadId, { unread: false });
    const counted = await markAllRead();
    const unread = () => Object.values(client.getSnapshot().state.cards).filter((card) => card.unread === true).length;
    await until(() => unread() === 0);
    expect(unread()).toBe(0);
    // Longer than the 100 ms the sidebar may hold cards back.
    for (let i = 0; i < 10; i++) await settle();
    store.flush();
    expect(counted().writes).toEqual([UI_KEY]);
    // The sidebar draws streaming cards at most every 100 ms: a handful of passes, whatever the number of threads.
    expect(counted().list).toBeLessThan(10);
    expect(host!.querySelector("[data-testid=sidebar-priority-header]")).toBeNull();
  });

  it("reads 2,000 threads of another machine with one storage write and one full list pass, through the remote read sync", async () => {
    const machine = { nodeId: "air", name: "Air" };
    const { transport, store } = await mountThreads(range(THREADS, (i) => unreadCard("r-" + i, { machine })));
    const counted = await markAllRead();
    await until(() => transport.reads.length === THREADS);
    await settle();
    store.flush();
    expect(transport.reads).toHaveLength(THREADS);
    expect(store.get().readPositions?.[threadKey("r-0", machine)]).toMatchObject({ seq: 5 });
    expect(transport.reads.every((read) => (read as { machine?: { nodeId: string } }).machine?.nodeId === "air")).toBe(true);
    expect(counted()).toEqual(ONCE);
  });

  it("brings back only the threads the host refused, with at most one debounced write and two list passes", async () => {
    const { transport, store, priority } = await mountThreads(range(40, (i) => unreadCard("refused-" + i)));
    const refused = new Set(["refused-3", "refused-17", "refused-39"]);
    transport.verdict = (read) => !refused.has(read.threadId);
    const counted = await markAllRead();
    await until(() => Object.keys(store.get().readPositions ?? {}).length === 37);
    store.flush();
    const positions = store.get().readPositions ?? {};
    expect(Object.keys(positions)).toHaveLength(37);
    for (const id of refused) expect(positions[id]).toBeUndefined();
    expect(counted()).toEqual({ writes: [UI_KEY], list: 2, partition: 2 });
    expect(priority()).toMatch(/\b3\b/);
  });

  it("keeps a thread unread when a new message reaches it while the reads are on their way", async () => {
    const { transport, store, priority } = await mountThreads(range(12, (i) => unreadCard("newer-" + i)));
    transport.verdict = () => null;
    await markAllRead();
    expect(host!.querySelector("[data-testid=sidebar-priority-header]")).toBeNull();
    expect(transport.reads).toHaveLength(12);
    await act(async () => { transport.cards([unreadCard("newer-11", { appliedSeq: 9, latestAnswerExcerpt: "Newer." })]); });
    // The list shows it again before the host has answered.
    await until(() => priority() !== "");
    expect(priority()).toMatch(/\b1\b/);
    await act(async () => { for (const read of transport.reads) transport.answer(read, true); });
    await settle();
    expect(transport.reads.find((read) => read.threadId === "newer-11")?.seq).toBe(5);
    expect(store.get().readPositions?.["newer-11"]?.seq).toBe(5);
    expect(priority()).toMatch(/\b1\b/);
    // Back in Priority it is a row like any other: reading it keeps it there while the list stays open.
    await act(async () => { transport.cards([unreadCard("newer-11", { appliedSeq: 9, latestAnswerExcerpt: "Newer.", unread: false })]); });
    for (let i = 0; i < 10; i++) await settle();
    expect(priority()).toMatch(/\b1\b/);
  });

  it("sends every read at the press and holds none back", async () => {
    const { transport } = await mountThreads(range(40, (i) => unreadCard("sent-" + i)));
    transport.verdict = () => null;
    await markAllRead();
    expect(transport.reads).toHaveLength(40);
  });

  it("Clear read takes the same one update", async () => {
    const { transport, store } = await mountThreads(range(40, (i) => unreadCard("clear-" + i)));
    const counted = await press(host!.querySelector<HTMLButtonElement>("[data-testid=sidebar-priority-header] [aria-label='Clear read threads']")!);
    await settle();
    store.flush();
    expect(transport.reads).toHaveLength(40);
    expect(counted()).toEqual(ONCE);
  });
});
