// @vitest-environment jsdom
import { createElement, useCallback, useState } from "react";
import { createRoot } from "react-dom/client";
import { act } from "react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { UiStore, useUi, type UiState } from "../ui-state/uiState.ts";
import { threadKey } from "../host/threadIdentity.ts";
import { publishCardRevision } from "../host/cardRevisions.ts";

const machine = { nodeId: "air", name: "MacBook Air" };
const card = (id: string, excerpt: string, remote = false) => ({ id, kind: "user", appliedSeq: 3, latestAnswerExcerpt: excerpt, ...(remote ? { machine } : {}) });
const both = { t1: card("t1", "local answer"), [threadKey("t1", machine)]: card("t1", "remote answer", true) };
const feed: { cards: Record<string, unknown>; caughtUp: boolean; fromCache: boolean; replaying: string[] } = { cards: both, caughtUp: true, fromCache: false, replaying: [] };
const listeners = new Set<() => void>();
const notify = () => { for (const listener of listeners) listener(); };
const client = {
  projectPages: { partial: false },
  lookupProjectCards: vi.fn(async () => true),
  getSnapshot: () => ({ state: { cards: feed.cards, cardsCaughtUp: feed.caughtUp, machinesReplaying: feed.replaying }, fromCache: feed.fromCache }),
  subscribe: (callback: () => void) => { listeners.add(callback); return () => listeners.delete(callback); },
};
vi.mock("../host/HostProvider.tsx", () => ({ useClient: () => client }));
const { useReadBaselines, markThreadUnread, isThreadManuallyUnread, resetManualUnreadForTests } = await import("./useReadBaselines.ts");
const { isThreadUnread, excerptKey } = await import("./readState.ts");

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
let root: ReturnType<typeof createRoot> | null = null;
afterEach(() => { act(() => root?.unmount()); root = null; resetManualUnreadForTests(); });

describe("useReadBaselines with a remote card (store key, never the bare id)", () => {
  it("does not enumerate cards for a direct stable replacement", () => {
    const previous = { t1: card("t1", "a"), t2: card("t2", "b") };
    let enumerations = 0;
    const next = new Proxy({ ...previous, t1: card("t1", "changed") }, {
      ownKeys(target) { enumerations++; return Reflect.ownKeys(target); },
    });
    publishCardRevision(previous as never, next as never, new Set(["t1"]));
    feed.cards = previous;
    const ui = { hostReadState: false, readBaselineDone: true, firstSeenAnswers: { t1: "a", t2: "b" }, readPositions: {}, readMarks: {} } as unknown as UiState;
    const setUi = vi.fn();
    function Probe() { useReadBaselines(ui, setUi as never); return null; }
    act(() => { root = createRoot(document.createElement("div")); root.render(createElement(Probe)); });
    feed.cards = next;
    act(notify);
    expect(enumerations).toBe(0);
  });
  it("matches full recomputation across seeded card and read-state changes", () => {
    function run(incremental: boolean) {
      let current: Record<string, ReturnType<typeof card>> = { a: card("a", "one"), b: card("b", "two") };
      let latest: UiState = {} as UiState;
      let update!: (patch: Partial<UiState>) => void;
      function Probe() {
        const [ui, setState] = useState<UiState>({ hostReadState: false } as UiState);
        latest = ui;
        update = (patch) => setState((st) => ({ ...st, ...patch }));
        const setUi = useCallback((patch: Partial<UiState> | ((st: UiState) => Partial<UiState>)) => setState((st) => ({ ...st, ...(typeof patch === "function" ? patch(st) : patch) })), []);
        useReadBaselines(ui, setUi as never);
        return null;
      }
      feed.cards = current;
      feed.caughtUp = false; feed.fromCache = true; feed.replaying = [];
      act(() => { root = createRoot(document.createElement("div")); root.render(createElement(Probe)); });
      let seed = 1234;
      const results = [];
      for (let i = 0; i < 120; i++) {
        seed = (Math.imul(seed, 1664525) + 1013904223) >>> 0;
        const key = ["a", "b", "c", threadKey("a", machine)][seed % 4]!;
        const remote = key === threadKey("a", machine);
        const id = remote ? "a" : key;
        const previous = current;
        current = { ...previous };
        const op = (seed >>> 8) % 6;
        if (op === 0) delete current[key];
        else if (op === 1) current[key] = { ...card(id, `${i}`, remote), kind: "bot" };
        else current[key] = card(id, `${i}`, remote);
        if (i === 80) current[key] = { ...card(id, `${i}`, remote), unread: true } as ReturnType<typeof card>;
        if (incremental) publishCardRevision(previous as never, current as never, previous[key] && current[key] ? new Set([key]) : null);
        feed.cards = current;
        feed.caughtUp = i >= 5;
        feed.fromCache = i < 3;
        feed.replaying = i >= 30 && i < 35 ? [machine.nodeId] : [];
        act(() => {
          if (op === 2) update({ firstSeenAnswers: { ...latest.firstSeenAnswers, [key]: "manual" } });
          if (op === 3) update({ readMarks: { stale: "legacy" } });
          if (op === 4) update({ readPositions: { ...latest.readPositions, [key]: { seq: i, excerpt: "read" } } });
          if (i === 90) update({ hostReadState: false });
          notify();
        });
        results.push(JSON.stringify(latest));
      }
      act(() => root!.unmount()); root = null;
      feed.caughtUp = true; feed.fromCache = false; feed.replaying = [];
      return results;
    }
    const actual = run(true);
    expect(actual).toEqual(run(false));
    expect(JSON.parse(actual[80]!).hostReadState).toBe(true);
  });

  it("keeps store order for new baselines and discovers unread across a skipped publication", () => {
    const b = { ...card("b", "B"), kind: "bot" };
    const a = { ...card("a", "A"), kind: "bot" };
    const initial = { a, b };
    feed.cards = initial;
    let latest: UiState = { readBaselineDone: true, firstSeenAnswers: {} } as unknown as UiState;
    function Probe() {
      const [ui, update] = useState(latest);
      latest = ui;
      const setUi = useCallback((patch: Partial<UiState> | ((st: UiState) => Partial<UiState>)) => {
        update((st) => ({ ...st, ...(typeof patch === "function" ? patch(st) : patch) }));
      }, []);
      useReadBaselines(ui, setUi as never);
      return null;
    }
    act(() => { root = createRoot(document.createElement("div")); root.render(createElement(Probe)); });
    const next = { a: card("a", "A"), b: card("b", "B") };
    publishCardRevision(initial as never, next as never, new Set(["b", "a"]));
    feed.cards = next;
    act(notify);
    expect(Object.keys(latest.firstSeenAnswers ?? {})).toEqual(["a", "b"]);

    const skipped = { ...next, a: { ...next.a, unread: true } };
    const shown = { ...skipped, b: card("b", "updated") };
    publishCardRevision(next as never, skipped as never, new Set(["a"]));
    publishCardRevision(skipped as never, shown as never, new Set(["b"]));
    feed.cards = shown;
    act(notify);
    expect(latest.hostReadState).toBe(true);
  });

  it("keeps the first sync's answer when two card publications precede the next React commit", () => {
    const store = new UiStore({}, null);
    function Probe() {
      const [ui, setUi] = useUi(store);
      useReadBaselines(ui, setUi);
      return null;
    }
    feed.caughtUp = false;
    feed.cards = {};
    act(() => { root = createRoot(document.createElement("div")); root.render(createElement(Probe)); });
    act(() => {
      feed.caughtUp = true;
      feed.cards = { t: card("t", "first") };
      notify();
      feed.cards = { t: card("t", "updated"), new: card("new", "arrived later") };
      notify();
    });
    expect(store.get().firstSeenAnswers).toEqual({ t: excerptKey("first"), new: "" });
  });

  it("prunes a newly added stale manual mark on the next replacement", () => {
    let current = { t1: card("t1", "answer") };
    feed.cards = current;
    const ui = { hostReadState: false, readBaselineDone: true, firstSeenAnswers: { t1: "x" } } as unknown as UiState;
    function Probe() { useReadBaselines(ui, vi.fn() as never); return null; }
    act(() => { root = createRoot(document.createElement("div")); root.render(createElement(Probe)); });
    markThreadUnread("missing");
    const next = { t1: card("t1", "new") };
    publishCardRevision(current as never, next as never, new Set(["t1"]));
    current = next; feed.cards = current;
    act(notify);
    expect(isThreadManuallyUnread("missing")).toBe(false);
  });
  it("does not retain older published card maps", async () => {
    const { setFlagsFromString } = await import("node:v8");
    const { runInNewContext } = await import("node:vm");
    setFlagsFromString("--expose_gc");
    const gc = runInNewContext("gc") as () => void;
    let current = { t1: card("t1", "answer") };
    feed.cards = current;
    const ui = { hostReadState: false, readBaselineDone: true, firstSeenAnswers: { t1: "x" } } as unknown as UiState;
    const setUi = vi.fn();
    function Probe() { useReadBaselines(ui, setUi as never); return null; }
    act(() => { root = createRoot(document.createElement("div")); root.render(createElement(Probe)); });
    const refs: WeakRef<object>[] = [];
    for (let i = 0; i < 30; i++) {
      const next = { t1: card("t1", String(i)) };
      publishCardRevision(current as never, next as never, new Set(["t1"]));
      current = next; feed.cards = current; refs.push(new WeakRef(current));
      act(notify);
    }
    for (let i = 0; i < 3; i++) { await new Promise((resolve) => setTimeout(resolve, 0)); gc(); }
    expect(refs.slice(0, 25).filter((ref) => ref.deref())).toHaveLength(0);
  });
  it("settles when only a remote card is linked (the white-screen loop)", () => {
    feed.cards = { [threadKey("r9", machine)]: card("r9", "remote only", true) };
    let calls = 0;
    let latest: UiState = { hostReadState: false } as unknown as UiState;
    function Probe() {
      const [ui, setState] = useState<UiState>({ hostReadState: false } as UiState);
      latest = ui;
      const setUi = useCallback((patch: Partial<UiState> | ((s: UiState) => Partial<UiState>)) => {
        calls += 1;
        if (calls > 50) throw new Error("useReadBaselines did not settle");
        setState((s) => ({ ...s, ...(typeof patch === "function" ? patch(s) : patch) }));
      }, []);
      useReadBaselines(ui, setUi as never);
      return null;
    }
    const el = document.createElement("div");
    act(() => { root = createRoot(el); root.render(createElement(Probe)); });
    expect(calls).toBeLessThanOrEqual(3);
    expect(Object.keys(latest.firstSeenAnswers ?? {})).toEqual([threadKey("r9", machine)]);
    feed.cards = both;
  });

  it("settles and gives a local and a remote card with the same id separate baselines", () => {
    let calls = 0;
    let latest: UiState = { hostReadState: false } as unknown as UiState;
    function Probe() {
      const [ui, setState] = useState<UiState>({ hostReadState: false } as UiState);
      latest = ui;
      const setUi = useCallback((patch: Partial<UiState> | ((s: UiState) => Partial<UiState>)) => {
        calls += 1;
        if (calls > 50) throw new Error("useReadBaselines did not settle");
        setState((s) => ({ ...s, ...(typeof patch === "function" ? patch(s) : patch) }));
      }, []);
      useReadBaselines(ui, setUi as never);
      return null;
    }
    const el = document.createElement("div");
    act(() => { root = createRoot(el); root.render(createElement(Probe)); });
    expect(calls).toBeLessThanOrEqual(3);
    const seen = latest.firstSeenAnswers ?? {};
    expect(Object.keys(seen).sort()).toEqual(["t1", threadKey("t1", machine)].sort());
    expect(seen.t1).not.toEqual(seen[threadKey("t1", machine)]);
    const marks = { positions: {}, firstSeen: seen, hostReadState: false };
    expect(isThreadUnread(card("t1", "local answer"), null, marks)).toBe(false);
    expect(isThreadUnread(card("t1", "remote answer", true), null, marks)).toBe(false);
    expect(isThreadUnread(card("t1", "new remote answer", true), null, marks)).toBe(true);
    expect(isThreadUnread(card("t1", "remote answer", true), threadKey("t1", machine), marks)).toBe(false);
  });
  it("keeps an offline machine's read state and prunes a bare leftover id", () => {
    feed.cards = { t1: card("t1", "local answer") };
    const remoteKey = threadKey("r9", machine);
    let latest: UiState = {} as unknown as UiState;
    function Probe() {
      const [ui, setState] = useState<UiState>({ hostReadState: false, readBaselineDone: true, firstSeenAnswers: { t1: "x", [remoteKey]: "y", r9: "stale" }, readPositions: { [remoteKey]: { seq: 3, excerpt: "y" } } } as unknown as UiState);
      latest = ui;
      const setUi = useCallback((patch: Partial<UiState> | ((s: UiState) => Partial<UiState>)) => {
        setState((s) => ({ ...s, ...(typeof patch === "function" ? patch(s) : patch) }));
      }, []);
      useReadBaselines(ui, setUi as never);
      return null;
    }
    const el = document.createElement("div");
    act(() => { root = createRoot(el); root.render(createElement(Probe)); });
    expect(Object.keys(latest.firstSeenAnswers ?? {}).sort()).toEqual([remoteKey, "t1"].sort());
    expect(Object.keys(latest.readPositions ?? {})).toEqual([remoteKey]);
    feed.cards = both;
  });
});

it("keeps read positions and requests a manual unread beyond a partial project window", () => {
  client.projectPages.partial = true;
  try {
    feed.cards = both;
    feed.caughtUp = true;
    feed.replaying = [];
    feed.fromCache = false;
    markThreadUnread("outside");
    const store = new UiStore({ readPositions: { outside: { seq: 1, excerpt: "saved" } } }, null);
    function Probe() {
      const [ui, setUi] = useUi(store);
      useReadBaselines(ui, setUi);
      return null;
    }
    act(() => { root = createRoot(document.createElement("div")); root.render(createElement(Probe)); });
    expect(isThreadManuallyUnread("outside")).toBe(true);
    expect(store.get().readPositions?.outside?.seq).toBe(1);
    expect(client.lookupProjectCards).toHaveBeenCalledWith(["outside"]);
  } finally {
    client.projectPages.partial = false;
  }
});

it("keeps every unsent read of a machine that is away, however many there are", () => {
  vi.useFakeTimers();
  const unsent = Object.fromEntries(Array.from({ length: 300 }, (_, i) => [threadKey("r" + i, machine), { seq: 3, excerpt: "" }]));
  let latest: UiState = {} as UiState;
  function Probe() {
    const [ui, setState] = useState<UiState>({ hostReadState: true, readBaselineDone: true, readPositions: unsent } as unknown as UiState);
    latest = ui;
    const setUi = useCallback((patch: Partial<UiState> | ((st: UiState) => Partial<UiState>)) => setState((st) => ({ ...st, ...(typeof patch === "function" ? patch(st) : patch) })), []);
    useReadBaselines(ui, setUi as never);
    return null;
  }
  feed.cards = { t1: card("t1", "local answer") }; feed.caughtUp = true; feed.fromCache = false; feed.replaying = [];
  try {
    act(() => { root = createRoot(document.createElement("div")); root.render(createElement(Probe)); });
    act(() => { vi.advanceTimersByTime(1_000); });
    expect(Object.keys(latest.readPositions ?? {})).toHaveLength(300);
  } finally { vi.useRealTimers(); }
});
