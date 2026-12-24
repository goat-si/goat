// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it, vi } from "vitest";
import { blankCard } from "../host/fakeHost.ts";
import type { HostClient } from "../host/client.ts";
import type { ThreadCard } from "../host/wire.ts";
import { useSidebarCards } from "./useSidebarCards.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
afterEach(() => { vi.useRealTimers(); document.body.innerHTML = ""; });

it("coalesces nonquiet host publications before waking the visual parent, and flushes on props, read and visibility", () => {
  vi.useFakeTimers();
  let visibility = "visible";
  const visibilitySpy = vi.spyOn(document, "visibilityState", "get").mockImplementation(() => visibility as DocumentVisibilityState);
  let card = { ...blankCard("t", "user", "initial", "2026-01-01", { botId: null, parent: null, model: "m", cwd: "/w" }), status: "running" as const, latestAnswerExcerpt: "answer" };
  let snapshot = { state: { cards: { t: card } } };
  const listeners = new Set<() => void>();
  const client = { getSnapshot: () => snapshot, subscribe: (fn: () => void) => { listeners.add(fn); return () => listeners.delete(fn); } } as unknown as HostClient;
  let renders = 0;
  let flush = () => {};
  function Parent({ selection }: { selection: string }) {
    renders++;
    const result = useSidebarCards(client, [selection]);
    flush = result.flush;
    return createElement("span", null, result.cards.t?.title);
  }
  const container = document.createElement("div");
  const root = createRoot(container);
  act(() => root.render(createElement(Parent, { selection: "a" })));
  const publish = (title: string) => { card = { ...card, title }; snapshot = { state: { cards: { t: card } } }; act(() => listeners.forEach((fn) => fn())); };
  const original = snapshot.state.cards;
  card = { ...card, appliedSeq: card.appliedSeq + 1 };
  snapshot = { state: { cards: { t: card } } };
  act(() => listeners.forEach((fn) => fn()));
  expect(renders).toBe(1);
  expect(original.t.title).toBe("initial");
  publish("first");
  expect(container.textContent).toBe("first");
  const afterFirst = renders;
  publish("second"); publish("third");
  // A fourth draft is readable before its frame notification. The timer must draw that latest card.
  card = { ...card, title: "fourth" };
  snapshot = { state: { cards: { t: card } } };
  expect(renders).toBe(afterFirst);
  act(() => vi.advanceTimersByTime(99));
  expect(container.textContent).toBe("first");
  act(() => vi.advanceTimersByTime(1));
  expect(container.textContent).toBe("fourth");
  publish("selection");
  act(() => root.render(createElement(Parent, { selection: "b" })));
  expect(container.textContent).toBe("selection");
  visibility = "hidden";
  act(() => document.dispatchEvent(new Event("visibilitychange")));
  publish("read");
  expect(container.textContent).toBe("selection");
  act(() => flush());
  expect(container.textContent).toBe("read");
  publish("return");
  visibility = "visible";
  act(() => document.dispatchEvent(new Event("visibilitychange")));
  act(() => vi.advanceTimersByTime(100));
  expect(container.textContent).toBe("return");
  publish("unmount");
  act(() => root.unmount());
  expect(listeners.size).toBe(0);
  act(() => vi.advanceTimersByTime(100));
  visibilitySpy.mockRestore();
});

it("accumulates authoritative replacement keys across held publications for the actual projector", async () => {
  const { publishCardRevision } = await import("../host/cardRevisions.ts");
  vi.useFakeTimers();
  const make = (id: string) => blankCard(id, "user", id, "2026-01-01", { botId: null, parent: null, model: "m", cwd: "/w" });
  let cards = Object.fromEntries(Array.from({ length: 40 }, (_, i) => [`t${i}`, make(`t${i}`)]));
  let snapshot = { state: { cards } };
  const listeners = new Set<() => void>();
  const client = { getSnapshot: () => snapshot, subscribe: (fn: () => void) => { listeners.add(fn); return () => listeners.delete(fn); } } as unknown as HostClient;
  const manual = new Set<string>();
  const ui = { threadId: null, readPositions: {}, firstSeenAnswers: {}, hostReadState: false };
  let rows: Record<string, ThreadCard> = {};
  let reads: string[] = [];
  function Parent() {
    const result = useSidebarCards(client, []);
    rows = result.project(result.cards, ui, manual, true, snapshot.state.cards);
    return null;
  }
  const root = createRoot(document.createElement("div"));
  act(() => root.render(createElement(Parent)));
  const publish = (key: string, last = false) => {
    const before = cards;
    const copy = { ...before, [key]: { ...before[key]!, title: `changed ${key}` } };
    cards = last ? new Proxy(copy, { get(target, property, receiver) { if (typeof property === "string") reads.push(property); return Reflect.get(target, property, receiver); } }) : copy;
    publishCardRevision(before, cards, new Set([key]));
    snapshot = { state: { cards } };
    act(() => listeners.forEach((fn) => fn()));
  };
  publish("t0");
  publish("t1"); publish("t2"); publish("t3"); publish("t4", true);
  reads = [];
  act(() => vi.advanceTimersByTime(100));
  expect(rows.t1?.title).toBe("changed t1");
  expect(rows.t4?.title).toBe("changed t4");
  expect(reads).not.toContain("t39");
  expect(new Set(reads)).toEqual(new Set(["t1", "t2", "t3", "t4"]));
  act(() => root.unmount());
});

it("does not cancel the pending wake when a prop render suspends before commit", async () => {
  const { Suspense, startTransition } = await import("react");
  vi.useFakeTimers();
  let cards = { t: blankCard("t", "user", "initial", "2026-01-01", { botId: null, parent: null, model: "m", cwd: "/w" }) };
  let snapshot = { state: { cards } };
  const listeners = new Set<() => void>();
  const client = { getSnapshot: () => snapshot, subscribe: (fn: () => void) => { listeners.add(fn); return () => listeners.delete(fn); } } as unknown as HostClient;
  const never = new Promise<void>(() => {});
  function Parent({ selection }: { selection: string }) {
    const result = useSidebarCards(client, [selection]);
    if (selection === "suspend") throw never;
    return createElement("span", null, result.cards.t?.title);
  }
  const container = document.createElement("div");
  const root = createRoot(container);
  const render = (selection: string) => createElement(Suspense, { fallback: "loading" }, createElement(Parent, { selection }));
  act(() => root.render(render("a")));
  const publish = (title: string) => { cards = { t: { ...cards.t, title } }; snapshot = { state: { cards } }; act(() => listeners.forEach((fn) => fn())); };
  publish("first"); publish("pending");
  act(() => startTransition(() => root.render(render("suspend"))));
  act(() => vi.advanceTimersByTime(100));
  expect(container.textContent).toBe("pending");
  act(() => root.unmount());
});

it("keeps quiet-selected display fields when a quiet frame follows a held selection", () => {
  vi.useFakeTimers();
  const initial = { ...blankCard("t", "user", "initial", "2026-01-01", { botId: null, parent: null, model: "m", cwd: "/w" }), status: "running" as const, latestAnswerExcerpt: "one" };
  let cards = { t: initial };
  let snapshot = { state: { cards } };
  const listeners = new Set<() => void>();
  const client = { getSnapshot: () => snapshot, subscribe: (fn: () => void) => { listeners.add(fn); return () => listeners.delete(fn); } } as unknown as HostClient;
  let shown: Readonly<Record<string, ThreadCard>> = cards;
  function Parent() { shown = useSidebarCards(client, []).cards; return null; }
  const root = createRoot(document.createElement("div"));
  act(() => root.render(createElement(Parent)));
  const publish = (next: typeof initial) => { cards = { t: next }; snapshot = { state: { cards } }; act(() => listeners.forEach((fn) => fn())); };
  publish({ ...initial, title: "first" });
  const held = { ...initial, title: "held", appliedSeq: 10 };
  publish(held);
  publish({ ...held, appliedSeq: 11 });
  act(() => vi.advanceTimersByTime(100));
  expect(shown.t).toBe(held);
  expect(snapshot.state.cards.t.appliedSeq).toBe(11);
  act(() => root.unmount());
});

it("does not retain intermediate selected maps", async () => {
  const { setFlagsFromString } = await import("node:v8");
  const { runInNewContext } = await import("node:vm");
  const { publishCardRevision } = await import("../host/cardRevisions.ts");
  setFlagsFromString("--expose_gc");
  const gc = runInNewContext("gc") as () => void;
  vi.useFakeTimers();
  let cards = { t: blankCard("t", "user", "initial", "2026-01-01", { botId: null, parent: null, model: "m", cwd: "/w" }) };
  let snapshot = { state: { cards } };
  const listeners = new Set<() => void>();
  const client = { getSnapshot: () => snapshot, subscribe: (fn: () => void) => { listeners.add(fn); return () => listeners.delete(fn); } } as unknown as HostClient;
  let flush = () => {};
  function Parent() { flush = useSidebarCards(client, []).flush; return null; }
  const root = createRoot(document.createElement("div"));
  act(() => root.render(createElement(Parent)));
  const refs: WeakRef<object>[] = [];
  for (let i = 0; i < 30; i++) {
    const next = { t: { ...cards.t, title: String(i) } };
    publishCardRevision(cards, next, new Set(["t"]));
    cards = next; snapshot = { state: { cards } };
    act(() => listeners.forEach((fn) => fn()));
    refs.push(new WeakRef(cards));
  }
  act(() => flush());
  vi.useRealTimers();
  for (let i = 0; i < 3; i++) { await new Promise((resolve) => setTimeout(resolve, 0)); gc(); }
  expect(refs.slice(1, 25).filter((ref) => ref.deref())).toHaveLength(0);
  act(() => root.unmount());
});

it("reads unannounced cards for a read action or changed selection", () => {
  const base = blankCard("t", "user", "initial", "2026-01-01", { botId: null, parent: null, model: "m", cwd: "/w" });
  let cards = { t: base };
  const client = {
    subscribe: () => () => {},
    getSnapshot: () => ({ state: { cards } }),
  } as unknown as HostClient;
  const container = document.createElement("div");
  const root = createRoot(container);
  let flush = () => {};
  function Probe({ selected }: { selected: string }) {
    const result = useSidebarCards(client, [selected]);
    flush = result.flush;
    return createElement("span", null, result.cards.t!.title);
  }
  try {
    act(() => root.render(createElement(Probe, { selected: "a" })));
    cards = { t: { ...base, title: "read immediately" } };
    act(() => flush());
    expect(container.textContent).toBe("read immediately");
    cards = { t: { ...base, title: "selected immediately" } };
    act(() => root.render(createElement(Probe, { selected: "b" })));
    expect(container.textContent).toBe("selected immediately");
  } finally {
    act(() => root.unmount());
  }
});

// PERF-P0-05: the list names the launched threads it folds out of sight; their routine frames keep the sidebar's cards.
it("holds a folded running thread's routine frame and takes it when its group opens", () => {
  vi.useFakeTimers();
  const make = (id: string) => ({ ...blankCard(id, "user", id, "2026-01-01", { botId: null, parent: null, model: "m", cwd: "/w" }), status: "running" as const, latestAnswerExcerpt: "answer" });
  let snapshot = { state: { cards: { child: make("child"), row: make("row") } as Record<string, ThreadCard> } };
  const listeners = new Set<() => void>();
  const client = { getSnapshot: () => snapshot, subscribe: (fn: () => void) => { listeners.add(fn); return () => listeners.delete(fn); } } as unknown as HostClient;
  let renders = 0;
  let setFolded: (keys: ReadonlySet<string>) => void = () => {};
  let shown: Readonly<Record<string, ThreadCard>> = {};
  function Parent() {
    renders++;
    const result = useSidebarCards(client, []);
    setFolded = result.setFolded;
    shown = result.cards;
    return null;
  }
  const root = createRoot(document.createElement("div"));
  act(() => root.render(createElement(Parent)));
  act(() => setFolded(new Set(["child"])));
  const change = (key: string, patch: Partial<ThreadCard>) => {
    const old = snapshot.state.cards[key]!;
    snapshot = { state: { cards: { ...snapshot.state.cards, [key]: { ...old, updatedAt: "2026-01-02", cardSeq: old.cardSeq + 1, ...patch } } } };
    act(() => listeners.forEach((fn) => fn()));
    act(() => vi.advanceTimersByTime(100));
  };
  const before = renders;
  change("child", { contextUsage: { usedTokens: 10 } as NonNullable<ThreadCard["contextUsage"]> });
  expect(renders).toBe(before);
  expect(shown.child?.contextUsage ?? null).toBeNull();
  // Opening the group takes the held card at once, without waiting for the next frame.
  act(() => setFolded(new Set()));
  expect(renders).toBe(before + 1);
  expect(shown.child?.contextUsage?.usedTokens).toBe(10);
  // The same frame for a thread with a row of its own is taken.
  act(() => setFolded(new Set(["child"])));
  change("row", { contextUsage: { usedTokens: 11 } as NonNullable<ThreadCard["contextUsage"]> });
  expect(renders).toBe(before + 2);
  expect(shown.row?.contextUsage?.usedTokens).toBe(11);
  // A folded thread's status change is never held.
  change("child", { status: "needs_you" });
  expect(shown.child?.status).toBe("needs_you");
  act(() => root.unmount());
});

it("follows a new client with a store of its own and lets go of the old one", () => {
  const clientWith = (title: string) => {
    const card = blankCard("t", "user", title, "2026-01-01", { botId: null, parent: null, model: "m", cwd: "/w" });
    const listeners = new Set<() => void>();
    const snapshot = { state: { cards: { t: card } } };
    return { listeners, client: { getSnapshot: () => snapshot, subscribe: (fn: () => void) => { listeners.add(fn); return () => listeners.delete(fn); } } as unknown as HostClient };
  };
  const first = clientWith("first host");
  const second = clientWith("second host");
  const flushes = new Set<() => void>();
  function Parent({ client }: { client: HostClient }) {
    const result = useSidebarCards(client, ["a"]);
    flushes.add(result.flush);
    return createElement("span", null, result.cards.t?.title);
  }
  const container = document.createElement("div");
  const root = createRoot(container);
  act(() => root.render(createElement(Parent, { client: first.client })));
  act(() => root.render(createElement(Parent, { client: first.client })));
  expect(flushes.size).toBe(1);
  act(() => root.render(createElement(Parent, { client: second.client })));
  expect(container.textContent).toBe("second host");
  expect([first.listeners.size, second.listeners.size, flushes.size]).toEqual([0, 1, 2]);
  act(() => root.unmount());
  expect(second.listeners.size).toBe(0);
});
