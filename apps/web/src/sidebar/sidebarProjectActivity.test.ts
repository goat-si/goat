import { expect, it } from "vitest";
import { setFlagsFromString } from "node:v8";
import { runInNewContext } from "node:vm";
import type { Project } from "@goat2/contracts-rs";
import type { ThreadCard } from "../host/wire.ts";
import { publishCardRevision } from "../host/cardRevisions.ts";
import { blankCard } from "../host/fakeHost.ts";
import { createListCardsProjector } from "../threads/listCards.ts";
import { environmentProjectsOf, sidebarProjectGroupsOf } from "./sidebarProjects.ts";
import type { Goat2SidebarCard } from "./cardShell.ts";

it("updates independent raw and projected project activity without enumerating either successor", () => {
  const at = "2026-11-29T00:00:00Z";
  const project = (id: string) => ({ id, title: id, workspaceRoot: `/work/${id}`, defaultModelSelection: null, scripts: [], createdAt: at, updatedAt: at, deletedAt: null }) as unknown as Project;
  const projects = environmentProjectsOf([project("a"), project("b")]);
  const grouping = { sidebarProjectGroupingMode: "separate" as const, sidebarProjectGroupingOverrides: {} };
  const card = (id: string, projectId: string, updatedAt: string) => ({ id, kind: "user", projectId, machine: null, archivedAt: null, updatedAt }) as unknown as Goat2SidebarCard;
  let visits = 0;
  const tracked = (cards: Record<string, Goat2SidebarCard>) => new Proxy(cards, { ownKeys(target) { visits++; return Reflect.ownKeys(target); } });
  const raw = tracked({ a: card("a", "a", at), b: card("b", "b", at) });
  const filtered = tracked({ a: raw.a! });
  const read = (cards: Record<string, Goat2SidebarCard>) => sidebarProjectGroupsOf(projects, { grouping, sortOrder: "updated_at", cards });
  read(raw); read(filtered);
  const rawNext = tracked({ ...raw, b: card("b", "b", "2026-12-01T00:00:00Z") });
  const filteredNext = tracked({ a: card("a", "a", "2026-12-02T00:00:00Z") });
  publishCardRevision(raw as unknown as Record<string, ThreadCard>, rawNext as unknown as Record<string, ThreadCard>, new Set(["b"]));
  publishCardRevision(filtered as unknown as Record<string, ThreadCard>, filteredNext as unknown as Record<string, ThreadCard>, new Set(["a"]));
  visits = 0;
  expect(read(rawNext).map((p) => p.displayName)).toEqual(["b", "a"]);
  expect(read(filteredNext).map((p) => p.displayName)).toEqual(["a", "b"]);
  expect(visits).toBe(0);
});

it("uses revisions emitted by the real list projector", () => {
  const at = "2026-11-29T00:00:00Z";
  const projects = environmentProjectsOf([{ id: "a", title: "a", workspaceRoot: "/work/a", defaultModelSelection: null, scripts: [], createdAt: at, updatedAt: at, deletedAt: null } as unknown as Project]);
  const grouping = { sidebarProjectGroupingMode: "separate" as const, sidebarProjectGroupingOverrides: {} };
  let reads = 0;
  const root = blankCard("a", "user", "a", at, { botId: null, parent: null, model: "m", cwd: "/work/a" });
  const unchanged = new Proxy({ ...root, id: "b", projectId: "a" }, { get(target, key, receiver) { if (key === "updatedAt") reads++; return Reflect.get(target, key, receiver); } });
  const cards = { a: { ...root, projectId: "a" }, b: unchanged };
  const next = { ...cards, a: { ...cards.a, updatedAt: "2026-12-01T00:00:00Z" } };
  const ui = { readPositions: {}, firstSeenAnswers: {}, hostReadState: false, threadId: null };
  const projectList = createListCardsProjector();
  const manual = new Set<string>();
  const first = projectList(cards, ui, manual, false, cards);
  sidebarProjectGroupsOf(projects, { grouping, sortOrder: "updated_at", cards: first });
  publishCardRevision(cards, next, new Set(["a"]));
  const second = projectList(next, ui, manual, false, next);
  reads = 0;
  sidebarProjectGroupsOf(projects, { grouping, sortOrder: "updated_at", cards: second });
  expect(reads).toBe(0);
});

it("matches fresh rebuilds for multi-key changes, ties, removals, skipped revisions and snapshots", () => {
  const at = "2026-11-29T00:00:00Z";
  const project = (id: string) => ({ id, title: id, workspaceRoot: `/work/${id}`, defaultModelSelection: null, scripts: [], createdAt: at, updatedAt: at, deletedAt: null }) as unknown as Project;
  const projects = environmentProjectsOf([project("a"), project("b"), project("c")]);
  const grouping = { sidebarProjectGroupingMode: "separate" as const, sidebarProjectGroupingOverrides: {} };
  const card = (id: string, n: number): Goat2SidebarCard => ({ id, kind: n % 13 === 0 ? "bot" : "user", projectId: ["a", "b", "c"][n % 3], machine: n % 4 === 0 ? { nodeId: "remote" } : null, engine: { cwd: `/remote/${["a", "b", "c"][n % 3]}` }, workspace: { root: `/remote/${["a", "b", "c"][n % 3]}` }, archivedAt: n % 11 === 0 ? at : null, sideChatOf: n % 17 === 0 ? "side" : null, createdAt: n % 4 ? at : null, updatedAt: new Date(Date.parse(at) + (n % 5) * 1000).toISOString(), latestUserMessageAt: n % 2 ? at : null }) as unknown as Goat2SidebarCard;
  let cards: Record<string, Goat2SidebarCard> = Object.fromEntries(Array.from({ length: 30 }, (_, i) => [String(i), card(String(i), i)]));
  let seed = 2468;
  const random = () => (seed = (seed * 1664525 + 1013904223) >>> 0);
  const read = (p: typeof projects, c: typeof cards, sortOrder: "updated_at" | "created_at" | "manual") => sidebarProjectGroupsOf(p, { grouping, sortOrder, cards: c });
  const snapshots: Array<{ groups: ReturnType<typeof read>; keys: string[] }> = [];
  for (let step = 0; step < 120; step++) {
    const previous = cards;
    cards = { ...cards };
    const keys = new Set<string>();
    for (let i = 0; i < 4; i++) {
      const key = String(random() % 30); keys.add(key);
      if (random() % 4 === 0) delete cards[key];
      else cards[key] = card(key, random() % 50);
    }
    if (step % 9 !== 0) publishCardRevision(previous as unknown as Record<string, ThreadCard>, cards as unknown as Record<string, ThreadCard>, keys);
    for (const order of ["updated_at", "created_at", "manual"] as const) {
      const actual = read(projects, cards, order);
      const fresh = read([...projects], cards, order);
      expect(actual.map((g) => g.projectKey), `${step} ${order}`).toEqual(fresh.map((g) => g.projectKey));
      if (step % 20 === 0) snapshots.push({ groups: actual, keys: actual.map((g) => g.projectKey) });
    }
  }
  for (const snapshot of snapshots) expect(snapshot.groups.map((g) => g.projectKey)).toEqual(snapshot.keys);
});

it("recomputes group maxima after ties, decreases, removals and reinsertion", () => {
  const at = "2026-11-29T00:00:00Z";
  const project = (id: string) => ({ id, title: id, workspaceRoot: `/work/${id}`, defaultModelSelection: null, scripts: [], createdAt: at, updatedAt: at, deletedAt: null }) as unknown as Project;
  const projects = environmentProjectsOf([project("a"), project("b")]);
  const grouping = { sidebarProjectGroupingMode: "separate" as const, sidebarProjectGroupingOverrides: {} };
  const card = (id: string, projectId: string, day: number) => ({ id, kind: "user", projectId, machine: null, archivedAt: null, updatedAt: `2026-12-0${day}T00:00:00Z` }) as unknown as Goat2SidebarCard;
  let cards: Record<string, Goat2SidebarCard> = { a1: card("a1", "a", 5), a2: card("a2", "a", 5), b: card("b", "b", 4) };
  const groups = () => sidebarProjectGroupsOf(projects, { grouping, sortOrder: "updated_at", cards });
  const read = () => groups().map((g) => g.displayName);
  const initial = groups();
  expect(read()).toEqual(["a", "b"]);
  const update = (key: string, value?: Goat2SidebarCard) => {
    const previous = cards; cards = { ...cards };
    if (value) cards[key] = value; else delete cards[key];
    publishCardRevision(previous as unknown as Record<string, ThreadCard>, cards as unknown as Record<string, ThreadCard>, new Set([key]));
  };
  update("a1", card("a1", "a", 1)); expect(read()).toEqual(["a", "b"]);
  expect(groups()).toBe(initial);
  update("a2"); expect(read()).toEqual(["b", "a"]);
  const reordered = groups();
  update("b", card("b", "b", 5));
  expect(groups()).toBe(reordered);
  expect(initial.map((g) => g.displayName)).toEqual(["a", "b"]);
  update("a2", card("a2", "a", 6)); expect(read()).toEqual(["a", "b"]);
  update("a2"); update("a1"); expect(read()).toEqual(["b", "a"]);
});

it("rebuilds correctly when an older snapshot forks after its index advanced", () => {
  const at = "2026-11-29T00:00:00Z";
  const projects = environmentProjectsOf(["a", "b"].map((id) => ({ id, title: id, workspaceRoot: `/work/${id}`, defaultModelSelection: null, scripts: [], createdAt: at, updatedAt: at, deletedAt: null }) as unknown as Project));
  const grouping = { sidebarProjectGroupingMode: "separate" as const, sidebarProjectGroupingOverrides: {} };
  const card = (id: string, updatedAt: string) => ({ id, kind: "user", projectId: id, machine: null, archivedAt: null, updatedAt }) as unknown as Goat2SidebarCard;
  const base = { a: card("a", at), b: card("b", at) };
  const left = { ...base, a: card("a", "2026-12-02T00:00:00Z") };
  const right = { ...base, b: card("b", "2026-12-03T00:00:00Z") };
  const read = (cards: typeof base) => sidebarProjectGroupsOf(projects, { grouping, sortOrder: "updated_at", cards }).map((g) => g.displayName);
  expect(read(base)).toEqual(["a", "b"]);
  publishCardRevision(base as unknown as Record<string, ThreadCard>, left as unknown as Record<string, ThreadCard>, new Set(["a"]));
  expect(read(left)).toEqual(["a", "b"]);
  publishCardRevision(base as unknown as Record<string, ThreadCard>, right as unknown as Record<string, ThreadCard>, new Set(["b"]));
  expect(read(right)).toEqual(["b", "a"]);
  expect(read(base)).toEqual(["a", "b"]);
});

it("does not retain superseded maps or cards during incremental updates", async () => {
  setFlagsFromString("--expose_gc");
  const gc = runInNewContext("gc") as () => void;
  const at = "2026-11-29T00:00:00Z";
  const projects = environmentProjectsOf([{ id: "a", title: "a", workspaceRoot: "/work/a", defaultModelSelection: null, scripts: [], createdAt: at, updatedAt: at, deletedAt: null } as unknown as Project]);
  const grouping = { sidebarProjectGroupingMode: "separate" as const, sidebarProjectGroupingOverrides: {} };
  let cards = { a: { id: "a", kind: "user", projectId: "a", machine: null, archivedAt: null, updatedAt: at } as unknown as Goat2SidebarCard };
  const refs: Array<[WeakRef<object>, WeakRef<object>]> = [];
  sidebarProjectGroupsOf(projects, { grouping, sortOrder: "updated_at", cards });
  for (let i = 0; i < 30; i++) {
    const previous = cards;
    refs.push([new WeakRef(previous), new WeakRef(previous.a)]);
    cards = { a: { ...previous.a, updatedAt: new Date(Date.parse(at) + i * 1000).toISOString() } };
    publishCardRevision(previous as unknown as Record<string, ThreadCard>, cards as unknown as Record<string, ThreadCard>, new Set(["a"]));
    sidebarProjectGroupsOf(projects, { grouping, sortOrder: "updated_at", cards });
  }
  for (let i = 0; i < 3; i++) { await new Promise((resolve) => setTimeout(resolve, 0)); gc(); }
  expect(refs.slice(0, 25).filter(([map, card]) => map.deref() || card.deref())).toHaveLength(0);
  expect(cards.a).toBeDefined();
});

it("releases the final activity snapshot after its last consumer closes", async () => {
  setFlagsFromString("--expose_gc");
  const gc = runInNewContext("gc") as () => void;
  const at = "2026-11-29T00:00:00Z";
  const projects = environmentProjectsOf(["a", "b"].map(id => ({
    id, title: id, workspaceRoot: "/work/" + id, defaultModelSelection: null,
    scripts: [], createdAt: at, updatedAt: at, deletedAt: null,
  }) as unknown as Project));
  const preferences = {
    grouping: { sidebarProjectGroupingMode: "separate", sidebarProjectGroupingOverrides: {} },
    sortOrder: "updated_at",
  } as const;
  const released = (() => {
    const card = {
      ...blankCard("thread-b", "user", "B", at, { botId: null, parent: null, model: "m", cwd: "/work/b" }),
      projectId: "b", latestUserMessageAt: "2026-12-02T00:00:00Z",
    };
    const cards = { "thread-b": card };
    expect(sidebarProjectGroupsOf(projects, { ...preferences, cards }).map(group => group.displayName)).toEqual(["b", "a"]);
    return [new WeakRef(cards), new WeakRef(card)];
  })();

  for (let attempt = 0; attempt < 8; attempt++) {
    await new Promise(resolve => setTimeout(resolve, 0));
    gc();
  }
  expect(released.map(ref => ref.deref() === undefined)).toEqual([true, true]);
  expect(sidebarProjectGroupsOf(projects, preferences).map(group => group.displayName)).toEqual(["a", "b"]);
});

it("excludes pinned threads from project activity order for updated_at and created_at", () => {
  const at = "2026-11-29T00:00:00Z";
  const project = (id: string) => ({
    id,
    title: id,
    workspaceRoot: `/work/${id}`,
    defaultModelSelection: null,
    scripts: [],
    createdAt: at,
    updatedAt: at,
    deletedAt: null,
  }) as unknown as Project;
  const projects = environmentProjectsOf([project("a"), project("b")]);
  const grouping = { sidebarProjectGroupingMode: "separate" as const, sidebarProjectGroupingOverrides: {} };
  const makeCard = (
    id: string,
    projectId: string,
    timestamps: { readonly createdAt: string; readonly updatedAt: string; readonly pinnedAt?: string },
  ) => ({
    id,
    kind: "user",
    projectId,
    machine: null,
    archivedAt: null,
    ...timestamps,
  }) as unknown as Goat2SidebarCard;

  // Project B has a newer unpinned thread than Project A's unpinned thread.
  // Project A has a pinned thread with a much newer updatedAt & createdAt.
  let cards: Record<string, Goat2SidebarCard> = {
    "a-unpinned": makeCard("a-unpinned", "a", {
      createdAt: "2026-12-01T00:00:00Z",
      updatedAt: "2026-12-01T00:00:00Z",
    }),
    "a-pinned": makeCard("a-pinned", "a", {
      createdAt: "2026-12-05T00:00:00Z",
      updatedAt: "2026-12-05T00:00:00Z",
      pinnedAt: "2026-12-05T00:00:00Z",
    }),
    "b-unpinned": makeCard("b-unpinned", "b", {
      createdAt: "2026-12-03T00:00:00Z",
      updatedAt: "2026-12-03T00:00:00Z",
    }),
  };

  const read = (sortOrder: "updated_at" | "created_at") =>
    sidebarProjectGroupsOf(projects, { grouping, sortOrder, cards }).map((g) => g.displayName);

  expect(read("updated_at")).toEqual(["b", "a"]);
  expect(read("created_at")).toEqual(["b", "a"]);

  // Incremental update to the pinned thread in Project A must NOT pull Project A above Project B.
  const prev = cards;
  cards = {
    ...cards,
    "a-pinned": makeCard("a-pinned", "a", {
      createdAt: "2026-12-06T00:00:00Z",
      updatedAt: "2026-12-06T12:00:00Z",
      pinnedAt: "2026-12-05T00:00:00Z",
    }),
  };
  publishCardRevision(prev as unknown as Record<string, ThreadCard>, cards as unknown as Record<string, ThreadCard>, new Set(["a-pinned"]));
  expect(read("updated_at")).toEqual(["b", "a"]);
  expect(read("created_at")).toEqual(["b", "a"]);

  // Unpinning the thread in Project A restores its timestamp to Project A's heap, moving Project A first.
  const beforeUnpin = cards;
  cards = {
    ...cards,
    "a-pinned": makeCard("a-pinned", "a", {
      createdAt: "2026-12-06T00:00:00Z",
      updatedAt: "2026-12-06T12:00:00Z",
    }),
  };
  publishCardRevision(beforeUnpin as unknown as Record<string, ThreadCard>, cards as unknown as Record<string, ThreadCard>, new Set(["a-pinned"]));
  expect(read("updated_at")).toEqual(["a", "b"]);
  expect(read("created_at")).toEqual(["a", "b"]);

  // Re-pinning the thread removes it from Project A's heap again, returning Project B to the top.
  const beforeRepin = cards;
  cards = {
    ...cards,
    "a-pinned": makeCard("a-pinned", "a", {
      createdAt: "2026-12-06T00:00:00Z",
      updatedAt: "2026-12-06T12:00:00Z",
      pinnedAt: "2026-12-06T12:05:00Z",
    }),
  };
  publishCardRevision(beforeRepin as unknown as Record<string, ThreadCard>, cards as unknown as Record<string, ThreadCard>, new Set(["a-pinned"]));
  expect(read("updated_at")).toEqual(["b", "a"]);
  expect(read("created_at")).toEqual(["b", "a"]);
});
