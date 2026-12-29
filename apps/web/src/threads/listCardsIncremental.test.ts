import { expect, it } from "vitest";
import { blankCard } from "../host/fakeHost.ts";
import { changedCardKeys, publishCardRevision } from "../host/cardRevisions.ts";
import { createListCardsProjector, listCardsOf } from "./listCards.ts";
import { threadKey } from "../host/threadIdentity.ts";

it("updates only changed rows and agrees with a full projection", () => {
  const ui = { readPositions: {}, firstSeenAnswers: {}, hostReadState: false, threadId: null };
  const unread = new Set<string>();
  const a = blankCard("a", "user", "A", "2026-12-01", { botId: null, parent: null, model: "m", cwd: "/w" });
  const b = { ...a, id: "b" };
  const first = { a, b };
  const accesses: string[] = [];
  const second = new Proxy({ ...first, a: { ...a, title: "new" } }, { get(target, key, receiver) { if (typeof key === "string") accesses.push(key); return Reflect.get(target, key, receiver); } });
  publishCardRevision(first, second, new Set(["a"]));
  const project = createListCardsProjector();
  const previousRows = project(first, ui, unread, false, first);
  const actual = project(second, ui, unread, false, second);
  expect(accesses).not.toContain("b");
  expect(actual.b).toBe(first.b);
  expect(changedCardKeys(previousRows, actual)).toEqual(["a"]);
  expect(accesses).toEqual(["a"]);
  expect(actual).toEqual(listCardsOf(second, ui, unread, false, second));
});

it("matches fresh rebuilds through seeded changes, missed generations, resets and settings", () => {
  const root = blankCard("root", "user", "root", "2026-12-01", { botId: null, parent: null, model: "m", cwd: "/w" });
  let cards: Record<string, typeof root> = { root, child: { ...root, id: "child", parent: { threadId: "root", byItemId: "i" } } };
  let ui = { readPositions: {}, firstSeenAnswers: {}, hostReadState: false, threadId: null as string | null };
  let manual = new Set<string>();
  let show = false;
  let seed = 42;
  const rnd = () => ((seed = (seed * 1664525 + 1013904223) >>> 0) >>> 8);
  const project = createListCardsProjector();
  for (let i = 0; i < 1000; i++) {
    const previous = cards;
    cards = { ...cards };
    const key = ["root", "child", "other", "remote"][rnd() % 4]!;
    const op = rnd() % 8;
    if (op === 0) delete cards[key];
    else if (op === 1) { delete cards[key]; cards[key] = { ...root, id: key }; }
    else if (op === 2) cards[key] = { ...(cards[key] ?? { ...root, id: key }), archivedAt: rnd() % 2 ? null : "2026-12-01" };
    else if (op === 3) cards[key] = { ...(cards[key] ?? { ...root, id: key }), kind: rnd() % 2 ? "bot" : "user" };
    else cards[key] = { ...(cards[key] ?? { ...root, id: key }), title: String(i) };
    if (op !== 0 && op !== 1 && previous[key]) publishCardRevision(previous, cards, new Set([key]));
    if (i % 31 === 0) show = !show;
    if (i % 37 === 0) ui = { ...ui, threadId: ui.threadId ? null : "root" };
    if (i % 41 === 0) manual = new Set(manual.size ? [] : ["root"]);
    if (i % 13 === 0) continue;
    const actual = project(cards, ui, manual, show, cards);
    const expected = listCardsOf(cards, ui, manual, show, cards);
    expect(Object.entries(actual), `step ${i}`).toEqual(Object.entries(expected));
  }
});

it("preserves remote collisions and quiet/live unread behavior across changes", () => {
  const local = blankCard("same", "user", "local", "2026-12-01", { botId: null, parent: null, model: "m", cwd: "/w" });
  const remote = { ...local, title: "remote", machine: { nodeId: "remote", name: "Remote" } };
  const remoteKey = threadKey(remote.id, remote.machine);
  const cards = { same: local, [remoteKey]: remote };
  const ui = { readPositions: {}, firstSeenAnswers: {}, hostReadState: false, threadId: null };
  const manual = new Set([remoteKey]);
  const project = createListCardsProjector();
  const live = { ...cards, [remoteKey]: { ...remote, latestAnswerExcerpt: "new" } };
  expect(Object.entries(project(cards, ui, manual, false, live))).toEqual(Object.entries(listCardsOf(cards, ui, manual, false, live)));
  const next = { ...live, same: { ...local, title: "changed" } };
  publishCardRevision(live, next, new Set(["same"]));
  expect(Object.entries(project(next, ui, manual, false, next))).toEqual(Object.entries(listCardsOf(next, ui, manual, false, next)));
});

it("updates descendants when their coding-work ancestor starts a run", () => {
  // With bot conversations shown: the running coding thread and its subagents move to the fold (hidden, bot
  // conversations stay out whether the work runs or not, so the run would change nothing there).
  const base = blankCard("root", "user", "coding", "2026-12-01", { botId: null, parent: null, model: "m", cwd: "/w" });
  const root = { ...base, botWorkKind: "coding" as const };
  const child = { ...base, id: "child", parent: { threadId: "root", byItemId: "task" } };
  const cards = { root, child };
  const ui = { readPositions: {}, firstSeenAnswers: {}, hostReadState: false, threadId: null };
  const manual = new Set<string>();
  const project = createListCardsProjector();
  expect(Object.keys(project(cards, ui, manual, true, cards))).toEqual(["root", "child"]);
  const running = { ...cards, root: { ...root, activeRunId: "new-run" } };
  publishCardRevision(cards, running, new Set(["root"]));
  expect(Object.keys(project(running, ui, manual, true, running))).toEqual([]);
});

it("does not retain old raw maps or projected results", async () => {
  const { setFlagsFromString } = await import("node:v8");
  const { runInNewContext } = await import("node:vm");
  setFlagsFromString("--expose_gc");
  const gc = runInNewContext("gc") as () => void;
  const ui = { readPositions: {}, firstSeenAnswers: {}, hostReadState: false, threadId: null };
  const unread = new Set<string>();
  const root = blankCard("a", "user", "A", "2026-12-01", { botId: null, parent: null, model: "m", cwd: "/w" });
  let cards = { a: root };
  const project = createListCardsProjector();
  const refs: Array<[WeakRef<object>, WeakRef<object>]> = [];
  for (let i = 0; i < 30; i++) {
    const next = { a: { ...cards.a, title: String(i) } };
    publishCardRevision(cards, next, new Set(["a"]));
    cards = next;
    refs.push([new WeakRef(cards), new WeakRef(project(cards, ui, unread, false, cards))]);
  }
  for (let i = 0; i < 3; i++) { await new Promise((resolve) => setTimeout(resolve, 0)); gc(); }
  expect(refs.slice(0, 25).filter(([raw, projected]) => raw.deref() || projected.deref())).toHaveLength(0);
  expect(cards.a.title).toBe("29");
});

it("stays on the incremental path during live streaming ticks (live !== cards) and threadId switches", () => {
  const ui = { readPositions: {}, firstSeenAnswers: {}, hostReadState: true, threadId: null as string | null };
  const unread = new Set<string>();
  const a = blankCard("a", "user", "A", "2026-12-01", { botId: null, parent: null, model: "m", cwd: "/w" });
  const b = { ...a, id: "b", title: "B" };
  const c = { ...a, id: "c", title: "C" };
  const first = { a, b, c };
  const project = createListCardsProjector();
  const rows1 = project(first, ui, unread, false, first);

  // Live moves ahead with an unread update on "a" while displayed `cards` stays `first`.
  const live2Raw = { ...first, a: { ...a, unread: true, latestAnswerExcerpt: "streaming answer" } };
  const live2Accesses: string[] = [];
  const live2 = new Proxy(live2Raw, {
    get(target, key, receiver) {
      if (typeof key === "string") live2Accesses.push(key);
      return Reflect.get(target, key, receiver);
    },
  });
  publishCardRevision(first, live2, new Set(["a"]));
  const rows2 = project(first, ui, unread, false, live2);
  expect(live2Accesses).not.toContain("b");
  expect(live2Accesses).not.toContain("c");
  expect(rows2.b).toBe(rows1.b);
  expect(rows2.c).toBe(rows1.c);
  expect(rows2.a?.unread).toBe(true);
  expect(changedCardKeys(rows1, rows2)).toEqual(["a"]);
  expect(rows2).toEqual(listCardsOf(first, ui, unread, false, live2));

  // Switching ui.threadId to "a" clears "a"'s unread without scanning "b" or "c".
  const firstAccesses: string[] = [];
  const live2SwitchAccesses: string[] = [];
  const live3 = new Proxy(live2Raw, {
    get(target, key, receiver) {
      if (typeof key === "string") live2SwitchAccesses.push(key);
      return Reflect.get(target, key, receiver);
    },
  });
  publishCardRevision(live2, live3, new Set());
  const cardsWatch = new Proxy(first, {
    get(target, key, receiver) {
      if (typeof key === "string") firstAccesses.push(key);
      return Reflect.get(target, key, receiver);
    },
  });
  publishCardRevision(first, cardsWatch, new Set());
  const uiSwitched = { ...ui, threadId: "a" };
  const rows3 = project(cardsWatch, uiSwitched, unread, false, live3);
  expect(firstAccesses).not.toContain("b");
  expect(firstAccesses).not.toContain("c");
  expect(live2SwitchAccesses).not.toContain("b");
  expect(live2SwitchAccesses).not.toContain("c");
  expect(rows3.b).toBe(rows2.b);
  expect(rows3.c).toBe(rows2.c);
  expect(rows3.a).toBe(a);
  expect(changedCardKeys(rows2, rows3)).toEqual(["a"]);
  expect(rows3).toEqual(listCardsOf(first, uiSwitched, unread, false, live2Raw));

  // When `live` later converges back to `cards` after having diverged, stale unread must be recomputed.
  const rowsDiverged = project(first, ui, unread, false, live2Raw);
  expect(rowsDiverged.a?.unread).toBe(true);
  const rowsConverged = project(first, ui, unread, false, first);
  expect(rowsConverged.a?.unread ?? false).toBe(false);
  expect(rowsConverged).toEqual(listCardsOf(first, ui, unread, false, first));
});
