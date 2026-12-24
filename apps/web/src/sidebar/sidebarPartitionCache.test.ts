import { describe, expect, it, vi } from "vitest";
import { setImmediate } from "node:timers";
import { setFlagsFromString } from "node:v8";
import { runInNewContext } from "node:vm";
import { scopeThreadRef, scopedThreadKey } from "@goat2/client/scoped-refs";
import type { EnvironmentThreadShell } from "@goat2/client/runtime/state/models";
import { resolveThreadPriorityRank } from "@goat2/client/runtime/state/threadListPriority";
import { demoWorld } from "../host/demoWorld.ts";
import { withOwnerLoad } from "../host/demoOwnerLoad.ts";
import { withMeshLoad } from "../host/demoMeshLoad.ts";
import { threadKey } from "../host/threadIdentity.ts";
import { noteIdleReclaimCandidate } from "../lib/idleMemoryReclaim.ts";
import type { Goat2SidebarCard } from "./cardShell.ts";
import { deriveSidebarPartition, deriveSidebarShells, type SidebarPartitionResult } from "./sidebarPartitionCache.ts";

// goat2_ts_web_perf slice 3: the incremental pass (a card frame that changed only plain threads) must order and place
// every row exactly as a full pass over the same cards, holds and releases included.
const keyOf = (thread: Pick<EnvironmentThreadShell, "environmentId" | "id">) => scopedThreadKey(scopeThreadRef(thread.environmentId, thread.id));
const ownRank = (thread: EnvironmentThreadShell) => resolveThreadPriorityRank({ thread: thread as never, wokeAt: null, hasChildAttention: false });

function world(): Record<string, Goat2SidebarCard> {
  const w = withMeshLoad(withOwnerLoad(demoWorld(), { longTurns: 2 }), { cards: 600, machines: 6 });
  return Object.fromEntries(Object.values(w.threads).map((t) => [threadKey(t.card.id, t.card.machine), t.card as unknown as Goat2SidebarCard]));
}

/** A deterministic pseudo-random sequence. */
function rng(seed: number) {
  let state = seed >>> 0;
  return () => { state = (state * 1664525 + 1013904223) >>> 0; return state / 2 ** 32; };
}

const plain = (card: Goat2SidebarCard, cards: Record<string, Goat2SidebarCard>) =>
  card.parent == null && card.launchedBy == null && card.sideChatOf == null &&
  !Object.values(cards).some((c) => c.parent?.threadId === card.id || c.launchedBy?.threadId === card.id || c.sideChatOf === card.id);

function plainKeysOf(cards: Record<string, Goat2SidebarCard>): string[] {
  const referenced = new Set<string>();
  for (const card of Object.values(cards)) {
    if (card.parent?.threadId) referenced.add(card.parent.threadId);
    if (card.launchedBy?.threadId) referenced.add(card.launchedBy.threadId);
    if (card.sideChatOf) referenced.add(card.sideChatOf);
  }
  return Object.keys(cards).filter((key) => {
    const card = cards[key]!;
    return card.parent == null && card.launchedBy == null && card.sideChatOf == null && !referenced.has(card.id);
  });
}

function expectSameRowIdentity(
  actual: readonly EnvironmentThreadShell[],
  expected: readonly EnvironmentThreadShell[],
  label: string,
) {
  expect(actual.length, label).toBe(expected.length);
  for (let i = 0; i < actual.length; i++) {
    if (actual[i] !== expected[i]) {
      expect(actual[i], `${label}[${i}]`).toBe(expected[i]);
    }
  }
}

function change(card: Goat2SidebarCard, random: () => number, step: number): Goat2SidebarCard {
  const at = new Date(Date.parse("2026-12-05T10:00:00.000Z") + step * 7_000 + Math.floor(random() * 5_000)).toISOString();
  const statuses = ["idle", "running", "queued", "needs_you", "failed"] as const;
  const pick = random();
  const next: Record<string, unknown> = { ...card, updatedAt: at, cardSeq: (card as Goat2SidebarCard & { cardSeq: number }).cardSeq + 1 };
  if (pick < 0.35) next.status = statuses[Math.floor(random() * statuses.length)];
  else if (pick < 0.5) next.latestAnswerExcerpt = random() < 0.3 ? "" : "Answer " + step;
  else if (pick < 0.6) next.pinnedAt = card.pinnedAt ? null : at;
  else if (pick < 0.68) next.snoozedUntil = card.snoozedUntil ? null : new Date(Date.now() + 3_600_000 + step).toISOString();
  else if (pick < 0.76) next.settledOverride = (["settled", "active", null] as const)[Math.floor(random() * 3)];
  else if (pick < 0.84) next.unread = !card.unread;
  else if (pick < 0.92) next.lastActivityAt = at;
  else next.title = card.title + " *";
  return next as unknown as Goat2SidebarCard;
}

const keysOf = (rows: readonly EnvironmentThreadShell[]) => rows.map(keyOf);
function summary(r: SidebarPartitionResult) {
  return {
    priority: keysOf(r.priorityRows), pins: keysOf(r.sortedPins), snoozed: keysOf(r.snoozedRows), active: keysOf(r.activeRows),
    threads: keysOf(r.threads), roots: keysOf(r.fold.roots), visible: r.visible.length,
    rank: [...r.rankOf].sort(), section: [...r.sectionByKey].sort(), state: [...r.fold.stateByKey].sort(), dots: [...r.dotStateByKey].sort(), urgent: [...r.urgentKeys].sort(), nextWakeMs: r.nextWakeMs,
  };
}

describe("incremental sidebar partition (mesh-30: 10,000 cards, 500 changes a second)", () => {
  for (const sortOrder of ["updated_at", "created_at"] as const) {
    it("orders and places rows exactly as a full pass over the same cards (" + sortOrder + ")", () => {
      const random = rng(sortOrder === "updated_at" ? 7 : 11);
      let cards = world();
      const holds = { current: new Map<string, EnvironmentThreadShell["settledOverride"]>() };
      const releasedKeys = { current: new Set<string>() };
      const releasingKeys = { current: new Map<string, number>() };
      const base = { scopedKeys: null, projectScopeKey: null, sidebarThreadSortOrder: sortOrder, releaseVersion: 0, keyOf, ownRank } as const;
      let previous: SidebarPartitionResult | null = deriveSidebarPartition({ ...base, previous: null, shellsData: deriveSidebarShells(cards, keyOf), holds, releasedKeys, releasingKeys });
      const plainKeys = plainKeysOf(cards);
      let incrementalPasses = 0;
      for (let step = 0; step < 80; step++) {
        const next = { ...cards };
        const n = 1 + Math.floor(random() * 12);
        for (let i = 0; i < n; i++) {
          const key = plainKeys[Math.floor(random() * plainKeys.length)]!;
          next[key] = change(next[key]!, random, step);
        }
        cards = next;
        const checkFull = step === 0 || step === 79 || step % 8 === 7;
        const fullHolds = checkFull ? { current: new Map(holds.current) } : null;
        const fullReleased = checkFull ? { current: new Set(releasedKeys.current) } : null;
        const fullReleasing = checkFull ? { current: new Map(releasingKeys.current) } : null;
        const result: SidebarPartitionResult = deriveSidebarPartition({ ...base, previous, shellsData: deriveSidebarShells(cards, keyOf), holds, releasedKeys, releasingKeys });
        if (result.signature === "") incrementalPasses++;
        if (checkFull && fullHolds && fullReleased && fullReleasing) {
          const full = deriveSidebarPartition({ ...base, previous: null, shellsData: deriveSidebarShells(cards, keyOf, { incremental: false }), holds: fullHolds, releasedKeys: fullReleased, releasingKeys: fullReleasing });
          expect(summary(result), "step " + step).toEqual(summary(full));
          expect([...holds.current].sort(), "holds at step " + step).toEqual([...fullHolds.current].sort());
          expect([...releasedKeys.current].sort()).toEqual([...fullReleased.current].sort());
          // The same shell objects (each card's shell is cached on the card), so rows keep their identity.
          expectSameRowIdentity(result.threads, full.threads, "threads at step " + step);
          expectSameRowIdentity(result.priorityRows, full.priorityRows, "priorityRows at step " + step);
        }
        previous = result;
      }
      expect(incrementalPasses).toBeGreaterThan(60);
    });
  }

  it("takes the full pass for a subagent, a changed launch link, an added or a removed card", () => {
    let cards = world();
    const holds = { current: new Map<string, EnvironmentThreadShell["settledOverride"]>() };
    const refs = { holds, releasedKeys: { current: new Set<string>() }, releasingKeys: { current: new Map<string, number>() } };
    const base = { scopedKeys: null, projectScopeKey: null, sidebarThreadSortOrder: "updated_at", releaseVersion: 0, keyOf, ownRank } as const;
    let previous = deriveSidebarPartition({ ...base, previous: null, shellsData: deriveSidebarShells(cards, keyOf), ...refs });
    const linked = Object.keys(cards).find((k) => cards[k]!.parent != null)!;
    const plainKey = Object.keys(cards).find((k) => plain(cards[k]!, cards))!;
    const variants: Array<Record<string, Goat2SidebarCard>> = [
      { ...cards, [linked]: { ...cards[linked]!, updatedAt: "2026-12-05T11:00:00.000Z" } },
      { ...cards, [plainKey]: { ...cards[plainKey]!, launchedBy: { kind: "launch", threadId: "owner-thread-2", environmentId: null, environmentLabel: null, threadTitle: "x", via: "thread_launch" } } as Goat2SidebarCard },
      { ...cards, added: { ...cards[plainKey]!, id: "added" } },
      Object.fromEntries(Object.entries(cards).filter(([k]) => k !== plainKey)),
    ];
    for (const variant of variants) {
      const shellsData = deriveSidebarShells(variant, keyOf);
      expect(shellsData.delta).toBeUndefined();
      previous = deriveSidebarPartition({ ...base, previous, shellsData, ...refs });
      expect(previous.signature).not.toBe("");
      cards = variant;
    }
  });
});


describe("shells deltas hold no history (light check P1s on 3939c6caf and 6faecb0b1)", () => {
  it("lets earlier derivations and cards maps be collected after many deltas", async () => {
    setFlagsFromString("--expose_gc");
    const gc = runInNewContext("gc") as () => void;
    let cards = world();
    let data = deriveSidebarShells(cards, keyOf);
    const key = Object.keys(cards).find((k) => plain(cards[k]!, cards))!;
    const earlier: Array<{ data: WeakRef<object>; cards: WeakRef<object> }> = [];
    for (let i = 0; i < 30; i++) {
      cards = { ...cards, [key]: { ...cards[key]!, updatedAt: new Date(Date.parse("2026-12-05T12:00:00.000Z") + i * 1000).toISOString(), cardSeq: (cards[key]! as Goat2SidebarCard & { cardSeq: number }).cardSeq + 1 } as Goat2SidebarCard };
      data = deriveSidebarShells(cards, keyOf);
      expect(data.delta).toBeDefined();
      earlier.push({ data: new WeakRef(data), cards: new WeakRef(cards) });
    }
    // Only the latest derivation and cards map are held here (and the shells cache's last one); the 25 before the last
    // five must be gone after a collection.
    for (let round = 0; round < 3; round++) { await new Promise<void>((r) => setImmediate(r)); gc(); }
    const alive = earlier.slice(0, 25).filter((e) => e.data.deref() !== undefined || e.cards.deref() !== undefined).length;
    expect(alive).toBe(0);
    expect(data.delta).toBeDefined();
  });
});


describe("settled section sorting", () => {
  it("does not repeatedly parse unchanged timestamps on a 10,000-row delta", () => {
    const world10k = withMeshLoad(demoWorld(), { cards: 10_000, machines: 1, now: Date.parse("2026-01-01T00:00:00.000Z") });
    const cards = Object.fromEntries(Object.values(world10k.threads).filter((t) => t.card.id.startsWith("mesh30-"))
      .map((t, i) => [threadKey(t.card.id, t.card.machine), { ...t.card, status: "idle", needsYou: null,
        settledOverride: "settled", updatedAt: new Date(Date.parse("2026-01-01T00:00:00.000Z") + ((i * 7919) % 10000) * 1000).toISOString(),
      } as unknown as Goat2SidebarCard]));
    const refs = { holds: { current: new Map<string, EnvironmentThreadShell["settledOverride"]>() }, releasedKeys: { current: new Set<string>() }, releasingKeys: { current: new Map<string, number>() } };
    const base = { scopedKeys: null, projectScopeKey: null, sidebarThreadSortOrder: "updated_at", releaseVersion: 0, keyOf, ownRank } as const;
    const shellsData = deriveSidebarShells(cards, keyOf);
    const first = deriveSidebarPartition({ ...base, previous: null, shellsData, ...refs });
    expect(first.threads.length).toBe(10_000);
    const oldOrder = keysOf(first.threads);
    const key = Object.keys(cards)[5000]!;
    const nextCards = { ...cards, [key]: { ...cards[key]!, updatedAt: "2026-01-02T00:00:00.000Z" } };
    const nextShells = deriveSidebarShells(nextCards, keyOf);
    const oldParse = Date.parse;
    const dateSpy = vi.spyOn(Date, "parse");
    let unchangedParses = 0;
    dateSpy.mockImplementation((value) => { if (value.startsWith("2026-01-01T")) unchangedParses++; return oldParse(value); });
    let actual: SidebarPartitionResult;
    try { actual = deriveSidebarPartition({ ...base, previous: first, shellsData: nextShells, ...refs }); }
    finally { dateSpy.mockRestore(); }
    expect(unchangedParses).toBeLessThan(1000);
    expect(keysOf(first.threads)).toEqual(oldOrder);
    const full = deriveSidebarPartition({ ...base, previous: null, shellsData: deriveSidebarShells(nextCards, keyOf, { incremental: false }),
      holds: { current: new Map() }, releasedKeys: { current: new Set() }, releasingKeys: { current: new Map() } });
    expect(summary(actual)).toEqual(summary(full));
  });
});

describe("settled sort fallbacks", () => {
  it("parses each full-sort row once and retains the original invalid and tie semantics", async () => {
    const { sortSettledSidebarThreads } = await import("./sidebarProjects.ts");
    const { toSortableTimestamp } = await import("@goat2/client/thread-sort");
    const rows = Array.from({ length: 5000 }, (_, i) => ({
      id: "id-" + String(i).padStart(5, "0"),
      createdAt: new Date(1_700_000_000_000 + ((i * 3571) % 5000) * 1000).toISOString(),
      updatedAt: new Date(1_700_000_000_000 + ((i * 3571) % 5000) * 1000).toISOString(),
    }));
    for (const sortOrder of ["created_at", "updated_at"] as const) {
      const actual = [...rows];
      const parse = Date.parse;
      const spy = vi.spyOn(Date, "parse");
      spy.mockImplementation((value) => parse(value));
      try {
        sortSettledSidebarThreads(actual, new Map(), (row) => row.id, sortOrder);
        expect(spy.mock.calls.length).toBeLessThanOrEqual(rows.length);
      } finally { spy.mockRestore(); }
      const expected = [...rows].sort((a, b) => {
        const at = toSortableTimestamp(sortOrder === "created_at" ? a.createdAt : a.updatedAt) ?? Number.NEGATIVE_INFINITY;
        const bt = toSortableTimestamp(sortOrder === "created_at" ? b.createdAt : b.updatedAt) ?? Number.NEGATIVE_INFINITY;
        const diff = bt - at;
        if (diff !== 0) return diff;
        return b.updatedAt.localeCompare(a.updatedAt) || (a.id < b.id ? -1 : a.id > b.id ? 1 : 0);
      });
      expect(actual).toEqual(expected);
    }
    const invalid = [
      { id: "z", createdAt: "bad", updatedAt: "bad" },
      { id: "a", createdAt: "bad", updatedAt: "bad" },
      { id: "t", createdAt: "2026-01-01T00:00:00Z", updatedAt: "bad" },
      { id: "b", createdAt: "bad", updatedAt: "bad" },
    ];
    for (const order of ["created_at", "updated_at"] as const) {
      const expected = [...invalid].sort((a, b) => {
        const timestamp = (r: typeof a) => order === "created_at"
          ? toSortableTimestamp(r.createdAt) ?? toSortableTimestamp(r.updatedAt) ?? Number.NEGATIVE_INFINITY
          : toSortableTimestamp(r.updatedAt) ?? Number.NEGATIVE_INFINITY;
        const diff = timestamp(b) - timestamp(a);
        return diff !== 0 ? diff : b.updatedAt.localeCompare(a.updatedAt) || (a.id < b.id ? -1 : a.id > b.id ? 1 : 0);
      });
      const actual = [...invalid];
      sortSettledSidebarThreads(actual, new Map(), (row) => row.id, order);
      expect(actual).toEqual(expected);
    }
  });
});

describe("settled delta ordering and lifetime", () => {
  it("matches full rebuilds through ties, multi-row moves, removal, scope, sort mode and clock changes", () => {
    vi.useFakeTimers();
    vi.setSystemTime(new Date("2026-12-06T00:00:00Z"));
    try {
      let cards = world();
      const keys = Object.keys(cards).filter((k) => plain(cards[k]!, cards)).slice(0, 45);
      const random = rng(981);
      const refs = { holds: { current: new Map<string, EnvironmentThreadShell["settledOverride"]>() }, releasedKeys: { current: new Set<string>() }, releasingKeys: { current: new Map<string, number>() } };
      let previous: SidebarPartitionResult | null = null;
      for (let step = 0; step < 40; step++) {
        const next = { ...cards };
        for (let j = 0; j < 5; j++) {
          const key = keys[Math.floor(random() * keys.length)]!;
          const card = next[key];
          if (!card) continue;
          const at = new Date(Date.parse("2026-12-05T00:00:00Z") + Math.floor(random() * 3) * 1000).toISOString();
          next[key] = { ...card, createdAt: step % 7 === 0 ? null : at, updatedAt: at,
            settledOverride: (["active", "settled", null] as const)[Math.floor(random() * 3)],
            snoozedUntil: step % 8 === 0 ? new Date(Date.now() + 1000).toISOString() : null,
            status: step % 5 === 0 ? "running" : "idle" };
        }
        if (step === 20) delete next[keys[0]!];
        cards = next;
        const order = step % 4 < 2 ? "created_at" : "updated_at";
        const scopedKeys = step % 9 === 0 ? new Set<string>() : null;
        const base = { scopedKeys, projectScopeKey: scopedKeys ? "empty" : null, sidebarThreadSortOrder: order, releaseVersion: Math.floor(step / 13), keyOf, ownRank } as const;
        const oracleRefs = { holds: { current: new Map(refs.holds.current) }, releasedKeys: { current: new Set(refs.releasedKeys.current) }, releasingKeys: { current: new Map(refs.releasingKeys.current) } };
        const priorSummary = previous && summary(previous);
        const actual = deriveSidebarPartition({ ...base, previous, shellsData: deriveSidebarShells(cards, keyOf), ...refs });
        const full = deriveSidebarPartition({ ...base, previous: null, shellsData: deriveSidebarShells(cards, keyOf, { incremental: false }), ...oracleRefs });
        expect(summary(actual), `step ${step}`).toEqual(summary(full));
        expect([...refs.holds.current].sort()).toEqual([...oracleRefs.holds.current].sort());
        expect([...refs.releasedKeys.current].sort()).toEqual([...oracleRefs.releasedKeys.current].sort());
        if (previous) expect(summary(previous)).toEqual(priorSummary);
        previous = actual;
        vi.advanceTimersByTime(1500);
      }
    } finally { vi.useRealTimers(); }
  });

  it("does not retain old partitions or replaced card maps", async () => {
    setFlagsFromString("--expose_gc");
    const gc = runInNewContext("gc") as () => void;
    let cards = world();
    const key = Object.keys(cards).find((k) => plain(cards[k]!, cards))!;
    const refs = { holds: { current: new Map<string, EnvironmentThreadShell["settledOverride"]>() }, releasedKeys: { current: new Set<string>() }, releasingKeys: { current: new Map<string, number>() } };
    const base = { scopedKeys: null, projectScopeKey: null, sidebarThreadSortOrder: "updated_at", releaseVersion: 0, keyOf, ownRank } as const;
    let previous = deriveSidebarPartition({ ...base, previous: null, shellsData: deriveSidebarShells(cards, keyOf), ...refs });
    const earlier: Array<{ partition: WeakRef<object>; cards: WeakRef<object> }> = [];
    for (let i = 0; i < 30; i++) {
      cards = { ...cards, [key]: { ...cards[key]!, settledOverride: "settled", updatedAt: new Date(Date.parse("2026-12-05T12:00:00Z") + i * 1000).toISOString() } };
      previous = deriveSidebarPartition({ ...base, previous, shellsData: deriveSidebarShells(cards, keyOf), ...refs });
      earlier.push({ partition: new WeakRef(previous), cards: new WeakRef(cards) });
    }
    for (let i = 0; i < 3; i++) { await new Promise((resolve) => setTimeout(resolve, 0)); gc(); }
    expect(earlier.slice(0, 25).filter((v) => v.partition.deref() || v.cards.deref())).toHaveLength(0);
    expect(previous.threads.length).toBeGreaterThan(0);
  });
});

it("keeps the full root order for equal local and remote IDs in a nonempty project scope", () => {
  const example = demoWorld().threads["t-copy"]?.card;
  if (!example) throw new Error("Missing ordinary card fixture");
  const at = "2026-01-01T00:00:00Z";
  const make = (id: string, nodeId: string | null, projectId = "in-scope"): Goat2SidebarCard => ({
    ...example, id, projectId, createdAt: at, updatedAt: at,
    machine: nodeId ? { nodeId, name: nodeId } : null, parent: null, launchedBy: null,
    status: "idle", settledOverride: "settled", needsYou: null, activeRunId: null,
  });
  const ordered = [make("twin", "peer-b"), make("twin", null), make("skip", null, "other"), make("twin", "peer-a")];
  let cards = Object.fromEntries(ordered.map(c => [threadKey(c.id, c.machine), c]));
  const first = deriveSidebarShells(cards, keyOf);
  const scopedKeys = new Set(first.shells.filter(row => row.id === "twin").map(row => `${row.environmentId}:${row.projectId}`));
  const base = { projectScopeKey: "three physical projects", scopedKeys, sidebarThreadSortOrder: "updated_at", releaseVersion: 0, keyOf,
    ownRank: () => null } as const;
  const marks = () => ({ holds: { current: new Map<string, EnvironmentThreadShell["settledOverride"]>() }, releasedKeys: { current: new Set<string>() }, releasingKeys: { current: new Map<string, number>() } });
  const refs = marks();
  let result = deriveSidebarPartition({ ...base, ...refs, previous: null, shellsData: first });
  const initialOrder = keysOf(result.threads);
  expect(initialOrder).toHaveLength(3);
  expect(new Set(initialOrder).size).toBe(3);
  const local = threadKey("twin", null);
  for (const updatedAt of ["2025-10-01T00:00:00Z", at, "2027-01-01T00:00:00Z", at]) {
    const oldResult = result;
    const oldOrder = keysOf(oldResult.threads);
    cards = { ...cards, [local]: { ...cards[local]!, updatedAt } };
    const shellsData = deriveSidebarShells(cards, keyOf);
    expect(shellsData.delta?.previousGeneration).toBe(oldResult.inputsKey.shellsData.generation);
    result = deriveSidebarPartition({ ...base, ...refs, previous: oldResult, shellsData });
    const rebuilt = deriveSidebarPartition({ ...base, ...marks(), previous: null, shellsData: deriveSidebarShells(cards, keyOf, { incremental: false }) });
    expect(keysOf(result.threads)).toEqual(keysOf(rebuilt.threads));
    expect(keysOf(oldResult.threads)).toEqual(oldOrder);
    if (updatedAt === at) expect(keysOf(result.threads)).toEqual(initialOrder);
  }
});

it("excludes out-of-scope pinned cards from allSortedPins during incremental deltas", () => {
  const example = demoWorld().threads["t-copy"]?.card;
  if (!example) throw new Error("Missing ordinary card fixture");
  const at = "2026-01-01T00:00:00Z";
  const inScopePin: Goat2SidebarCard = {
    ...example,
    id: "pin-in",
    projectId: "proj-in",
    createdAt: at,
    updatedAt: at,
    machine: null,
    parent: null,
    launchedBy: null,
    status: "idle",
    settledOverride: null,
    needsYou: null,
    activeRunId: null,
    pinnedAt: at,
    pinOrderKey: "a0",
  };
  const outScopePin: Goat2SidebarCard = {
    ...example,
    id: "pin-out",
    projectId: "proj-out",
    createdAt: at,
    updatedAt: at,
    machine: null,
    parent: null,
    launchedBy: null,
    status: "idle",
    settledOverride: null,
    needsYou: null,
    activeRunId: null,
    pinnedAt: at,
    pinOrderKey: "a1",
  };
  let cards: Record<string, Goat2SidebarCard> = {
    [threadKey("pin-in", null)]: inScopePin,
    [threadKey("pin-out", null)]: outScopePin,
  };
  const first = deriveSidebarShells(cards, keyOf);
  const inShell = first.shells.find((row) => row.id === "pin-in")!;
  const scopedKeys = new Set([`${inShell.environmentId}:${inShell.projectId}`]);
  const base = {
    projectScopeKey: "proj-in-only",
    scopedKeys,
    sidebarThreadSortOrder: "updated_at" as const,
    releaseVersion: 0,
    keyOf,
    ownRank: () => null,
  };
  const marks = () => ({
    holds: { current: new Map<string, EnvironmentThreadShell["settledOverride"]>() },
    releasedKeys: { current: new Set<string>() },
    releasingKeys: { current: new Map<string, number>() },
  });
  const refs = marks();
  const initial = deriveSidebarPartition({ ...base, ...refs, previous: null, shellsData: first });
  expect(keysOf(initial.allSortedPins)).toEqual([keyOf(inShell)]);

  // Incrementally mutate the out-of-scope pinned card (e.g., pinOrderKey / updatedAt change).
  const outKey = threadKey("pin-out", null);
  cards = {
    ...cards,
    [outKey]: { ...outScopePin, pinOrderKey: "a2", updatedAt: "2026-01-02T00:00:00Z" },
  };
  const nextShells = deriveSidebarShells(cards, keyOf);
  expect(nextShells.delta?.previousGeneration).toBe(initial.inputsKey.shellsData.generation);
  const delta = deriveSidebarPartition({ ...base, ...refs, previous: initial, shellsData: nextShells });
  const rebuilt = deriveSidebarPartition({
    ...base,
    ...marks(),
    previous: null,
    shellsData: deriveSidebarShells(cards, keyOf, { incremental: false }),
  });

  expect(keysOf(delta.allSortedPins)).toEqual([keyOf(inShell)]);
  expect(keysOf(delta.allSortedPins)).toEqual(keysOf(rebuilt.allSortedPins));
});

it("keeps pinned threads in Pinned (above Priority) while running, unread, or with unread children, and returns them to Priority on unpin", () => {
  const example = demoWorld().threads["t-copy"]?.card;
  if (!example) throw new Error("Missing ordinary card fixture");
  const at = "2026-12-16T08:00:00Z";
  const childAt = "2026-12-16T08:05:00Z";
  const runningCard: Goat2SidebarCard = {
    ...example,
    id: "pin-running",
    projectId: "proj-a",
    createdAt: at,
    updatedAt: at,
    machine: null,
    parent: null,
    launchedBy: null,
    status: "running",
    activeRunId: "run_1",
    settledOverride: null,
    needsYou: null,
    pinnedAt: undefined,
    pinOrderKey: undefined,
    snoozedUntil: null,
  };
  const parentWithUnreadChild: Goat2SidebarCard = {
    ...example,
    id: "pin-parent",
    projectId: "proj-a",
    createdAt: at,
    updatedAt: at,
    machine: null,
    parent: null,
    launchedBy: null,
    status: "idle",
    activeRunId: null,
    settledOverride: null,
    needsYou: null,
    pinnedAt: at,
    pinOrderKey: "a0",
    snoozedUntil: null,
  };
  const unreadChild: Goat2SidebarCard = {
    ...example,
    id: "pin-child",
    projectId: "proj-a",
    createdAt: childAt,
    updatedAt: childAt,
    latestRunCompletedAt: childAt,
    lastVisitedAt: at,
    unread: true,
    machine: null,
    parent: null,
    launchedBy: { kind: "launch", threadId: "pin-parent", environmentId: null, environmentLabel: null, threadTitle: "Parent", via: "thread_launch" },
    status: "idle",
    activeRunId: null,
    settledOverride: null,
    needsYou: null,
    pinnedAt: undefined,
    pinOrderKey: undefined,
    snoozedUntil: null,
  } as Goat2SidebarCard;

  const base = {
    scopedKeys: null,
    projectScopeKey: null,
    sidebarThreadSortOrder: "updated_at",
    releaseVersion: 0,
    keyOf,
    ownRank,
  } as const;
  const marks = () => ({
    holds: { current: new Map<string, EnvironmentThreadShell["settledOverride"]>() },
    releasedKeys: { current: new Set<string>() },
    releasingKeys: { current: new Map<string, number>() },
  });
  const refs = marks();

  let cards: Record<string, Goat2SidebarCard> = {
    [threadKey("pin-running", null)]: runningCard,
    [threadKey("pin-parent", null)]: parentWithUnreadChild,
    [threadKey("pin-child", null)]: unreadChild,
  };
  const firstShells = deriveSidebarShells(cards, keyOf);
  const runningShellKey = keyOf(firstShells.shells.find((s) => s.id === "pin-running")!);
  const parentShellKey = keyOf(firstShells.shells.find((s) => s.id === "pin-parent")!);

  const initial = deriveSidebarPartition({ ...base, ...refs, previous: null, shellsData: firstShells });
  // Pinned parent with unread child sits in Pinned (not Priority); unpinned running thread sits in Priority.
  expect(keysOf(initial.sortedPins)).toEqual([parentShellKey]);
  expect(keysOf(initial.priorityRows)).toEqual([runningShellKey]);
  expect(initial.sectionByKey.get(parentShellKey)).toBe("pinned");

  // Pinning the running thread (incremental delta) immediately moves it from Priority to Pinned while keeping its live rank.
  cards = {
    ...cards,
    [threadKey("pin-running", null)]: { ...runningCard, pinnedAt: childAt, pinOrderKey: "a1" },
  };
  const pinnedShells = deriveSidebarShells(cards, keyOf);
  expect(pinnedShells.delta?.previousGeneration).toBe(initial.inputsKey.shellsData.generation);
  const afterPin = deriveSidebarPartition({ ...base, ...refs, previous: initial, shellsData: pinnedShells });
  expect(keysOf(afterPin.sortedPins)).toEqual([parentShellKey, runningShellKey]);
  expect(keysOf(afterPin.priorityRows)).toEqual([]);
  expect(afterPin.rankOf.get(runningShellKey)).toBe(1);
  expect(afterPin.urgentKeys.has(runningShellKey)).toBe(true);
  expect(summary(afterPin)).toEqual(summary(deriveSidebarPartition({ ...base, ...marks(), previous: null, shellsData: deriveSidebarShells(cards, keyOf, { incremental: false }) })));

  // Unpinning while still running moves it cleanly back into Priority.
  cards = {
    ...cards,
    [threadKey("pin-running", null)]: { ...runningCard, pinnedAt: undefined, pinOrderKey: undefined },
  };
  const unpinnedShells = deriveSidebarShells(cards, keyOf);
  const afterUnpin = deriveSidebarPartition({ ...base, ...refs, previous: afterPin, shellsData: unpinnedShells });
  expect(keysOf(afterUnpin.sortedPins)).toEqual([parentShellKey]);
  expect(keysOf(afterUnpin.priorityRows)).toEqual([runningShellKey]);

  // Snoozing a pinned thread still puts it in Snoozed until wake.
  cards = {
    ...cards,
    [threadKey("pin-running", null)]: {
      ...runningCard,
      pinnedAt: childAt,
      pinOrderKey: "a1",
      snoozedUntil: new Date(Date.now() + 3_600_000).toISOString(),
    },
  };
  const snoozedResult = deriveSidebarPartition({ ...base, ...refs, previous: afterUnpin, shellsData: deriveSidebarShells(cards, keyOf) });
  expect(keysOf(snoozedResult.snoozedRows)).toEqual([runningShellKey]);
  expect(keysOf(snoozedResult.sortedPins)).toEqual([parentShellKey]);
});

describe("incremental sidebar partition for launch families (one launch with 1,000 launched threads)", () => {
  const example = demoWorld().threads["t-copy"]!.card as unknown as Goat2SidebarCard;
  const at = (seconds: number) => new Date(Date.parse("2026-12-18T00:00:00.000Z") + seconds * 1000).toISOString();
  const card = (id: string, index: number, fields: Partial<Goat2SidebarCard> = {}): Goat2SidebarCard => ({
    ...example, id, title: "Thread " + id, projectId: "p", createdAt: at(index), updatedAt: at(index), machine: null, parent: null,
    launchedBy: null, sideChatOf: null, status: "idle", activeRunId: null, settledOverride: null, needsYou: null, pinnedAt: undefined,
    snoozedUntil: null, unread: false, cardSeq: 1, ...fields,
  } as Goat2SidebarCard);
  const launchedBy = (threadId: string, via: "thread_launch" | "delegate_task") =>
    ({ kind: "launch", threadId, environmentId: null, environmentLabel: null, threadTitle: "Launcher", via }) as Goat2SidebarCard["launchedBy"];
  function family(): Record<string, Goat2SidebarCard> {
    const cards: Record<string, Goat2SidebarCard> = { [threadKey("launcher", null)]: card("launcher", 0, { status: "running", activeRunId: "run-l" }) };
    for (let i = 0; i < 1000; i++) {
      const running = i % 50 === 0;
      cards[threadKey("child-" + i, null)] = card("child-" + i, i + 1, {
        launchedBy: launchedBy("launcher", i % 3 === 0 ? "delegate_task" : "thread_launch"),
        ...(running ? { status: "running", activeRunId: "run-" + i } : {}),
      });
    }
    for (let i = 0; i < 200; i++) cards[threadKey("plain-" + i, null)] = card("plain-" + i, 2000 + i);
    return cards;
  }
  const fold = (r: SidebarPartitionResult) => [...r.fold.childrenByParentKey].map(([parent, rows]) => [parent, keysOf(rows)]);

  it("keeps a streaming launched thread incremental and matches a full pass through status, title and launcher changes", () => {
    const random = rng(4242);
    let cards = family();
    const refs = { holds: { current: new Map<string, EnvironmentThreadShell["settledOverride"]>() }, releasedKeys: { current: new Set<string>() }, releasingKeys: { current: new Map<string, number>() } };
    const base = { scopedKeys: null, projectScopeKey: null, sidebarThreadSortOrder: "updated_at", releaseVersion: 0, keyOf, ownRank } as const;
    let previous = deriveSidebarPartition({ ...base, previous: null, shellsData: deriveSidebarShells(cards, keyOf), ...refs });
    const keys = Object.keys(cards).filter((key) => key.includes("child-") || key.includes("launcher"));
    let deltas = 0;
    for (let step = 0; step < 200; step++) {
      const key = keys[Math.floor(random() * keys.length)]!;
      const old = cards[key]!;
      const pick = random();
      const next: Record<string, unknown> = { ...old, cardSeq: (old as Goat2SidebarCard & { cardSeq: number }).cardSeq + 1 };
      // Mostly streaming ticks (no sort input changes); sometimes a status, title, read or prompt change.
      if (pick < 0.6) next.latestAnswerExcerpt = "Streaming " + step;
      else if (pick < 0.75) { next.status = old.status === "running" ? "idle" : "running"; next.activeRunId = old.status === "running" ? null : "run-x" + step; }
      else if (pick < 0.85) next.title = old.title + " *";
      else if (pick < 0.92) next.unread = !old.unread;
      else next.updatedAt = at(5000 + step);
      cards = { ...cards, [key]: next as unknown as Goat2SidebarCard };
      const oracle = { holds: { current: new Map(refs.holds.current) }, releasedKeys: { current: new Set(refs.releasedKeys.current) }, releasingKeys: { current: new Map(refs.releasingKeys.current) } };
      const shellsData = deriveSidebarShells(cards, keyOf);
      if (shellsData.delta) deltas++;
      const result = deriveSidebarPartition({ ...base, previous, shellsData, ...refs });
      const full = deriveSidebarPartition({ ...base, previous: null, shellsData: deriveSidebarShells(cards, keyOf, { incremental: false }), ...oracle });
      expect(summary(result), "step " + step).toEqual(summary(full));
      expect(fold(result), "groups at step " + step).toEqual(fold(full));
      const shown = result.fold.childrenByParentKey.get(threadKey("launcher", null) === key ? key : keyOf(result.fold.roots.find((row) => row.id === "launcher")!));
      shown?.forEach((row) => expect(row).toBe(result.inputsKey.shellsData.shellByKey.get(keyOf(row))));
      previous = result;
    }
    // Streaming ticks dominate, and each one stays off the full shells rebuild.
    expect(deltas).toBeGreaterThan(100);
    // About 400 full derivations of a 1,200-card sidebar as the reference: slow on a loaded machine.
  }, 30_000);

  it("rebuilds in full when a delegated thread starts or a launcher is renamed", () => {
    const cards = family();
    const base = { scopedKeys: null, projectScopeKey: null, sidebarThreadSortOrder: "updated_at", releaseVersion: 0, keyOf, ownRank } as const;
    deriveSidebarShells(cards, keyOf);
    const delegated = threadKey("child-3", null);
    const started = { ...cards, [delegated]: { ...cards[delegated]!, status: "running", activeRunId: "run-3" } as Goat2SidebarCard };
    expect(deriveSidebarShells(started, keyOf).delta).toBeUndefined();
    const launcher = threadKey("launcher", null);
    const renamed = { ...started, [launcher]: { ...started[launcher]!, title: "Renamed" } };
    const shellsData = deriveSidebarShells(renamed, keyOf);
    expect(shellsData.delta).toBeUndefined();
    const child = shellsData.shellByKey.get(keyOf(shellsData.shells.find((row) => row.id === "child-1")!))!;
    expect(child.source.launchedBy?.threadTitle).toBe("Renamed");
    expect(deriveSidebarPartition({ ...base, previous: null, shellsData, holds: { current: new Map() }, releasedKeys: { current: new Set() }, releasingKeys: { current: new Map() } }).fold.roots.length).toBeGreaterThan(0);
  });
});

it("keeps the launch summary map when a full pass changes no launch group", () => {
  const example = demoWorld().threads["t-copy"]!.card as unknown as Goat2SidebarCard;
  const at = "2026-12-18T00:00:00.000Z";
  const make = (id: string, fields: Partial<Goat2SidebarCard> = {}) => ({ ...example, id, projectId: "p", createdAt: at, updatedAt: at, machine: null,
    parent: null, launchedBy: null, status: "idle", activeRunId: null, settledOverride: null, needsYou: null, ...fields }) as Goat2SidebarCard;
  const cards: Record<string, Goat2SidebarCard> = { [threadKey("launcher", null)]: make("launcher") };
  for (let i = 0; i < 3; i++) cards[threadKey("child-" + i, null)] = make("child-" + i, { launchedBy: { kind: "launch", threadId: "launcher", environmentId: null, environmentLabel: null, threadTitle: "L", via: "thread_launch" } as Goat2SidebarCard["launchedBy"] });
  const refs = { holds: { current: new Map<string, EnvironmentThreadShell["settledOverride"]>() }, releasedKeys: { current: new Set<string>() }, releasingKeys: { current: new Map<string, number>() } };
  const base = { scopedKeys: null, projectScopeKey: null, sidebarThreadSortOrder: "updated_at", releaseVersion: 0, keyOf, ownRank } as const;
  const first = deriveSidebarPartition({ ...base, previous: null, shellsData: deriveSidebarShells(cards, keyOf), ...refs });
  // An added plain thread takes the full pass but touches no launch group.
  const next = { ...cards, [threadKey("other", null)]: make("other") };
  const second = deriveSidebarPartition({ ...base, previous: first, shellsData: deriveSidebarShells(next, keyOf), ...refs });
  expect(second.signature).not.toBe(first.signature);
  expect(second.launchSummaryByParentKey).toBe(first.launchSummaryByParentKey);
});

it("folds a launched thread under its launcher again when it is unpinned", () => {
  const example = demoWorld().threads["t-copy"]!.card as unknown as Goat2SidebarCard;
  const at = "2026-12-18T00:00:00.000Z";
  const make = (id: string, fields: Partial<Goat2SidebarCard> = {}) => ({ ...example, id, projectId: "p", createdAt: at, updatedAt: at, machine: null,
    parent: null, launchedBy: null, status: "idle", activeRunId: null, settledOverride: null, needsYou: null, ...fields }) as Goat2SidebarCard;
  const launch = { kind: "launch", threadId: "launcher", environmentId: null, environmentLabel: null, threadTitle: "L", via: "thread_launch" } as Goat2SidebarCard["launchedBy"];
  let cards: Record<string, Goat2SidebarCard> = {
    [threadKey("launcher", null)]: make("launcher"),
    [threadKey("child", null)]: make("child", { launchedBy: launch, pinnedAt: at, pinOrderKey: "a0" } as Partial<Goat2SidebarCard>),
    [threadKey("other", null)]: make("other", { launchedBy: launch }),
  };
  const refs = { holds: { current: new Map<string, EnvironmentThreadShell["settledOverride"]>() }, releasedKeys: { current: new Set<string>() }, releasingKeys: { current: new Map<string, number>() } };
  const base = { scopedKeys: null, projectScopeKey: null, sidebarThreadSortOrder: "updated_at", releaseVersion: 0, keyOf, ownRank } as const;
  const first = deriveSidebarPartition({ ...base, previous: null, shellsData: deriveSidebarShells(cards, keyOf), ...refs });
  expect(keysOf(first.fold.roots).some((key) => key.endsWith(":child"))).toBe(true);
  const key = threadKey("child", null);
  cards = { ...cards, [key]: { ...cards[key]!, pinnedAt: undefined, pinOrderKey: undefined } as Goat2SidebarCard };
  const next = deriveSidebarPartition({ ...base, previous: first, shellsData: deriveSidebarShells(cards, keyOf), ...refs });
  const full = deriveSidebarPartition({ ...base, previous: null, shellsData: deriveSidebarShells(cards, keyOf, { incremental: false }),
    holds: { current: new Map() }, releasedKeys: { current: new Set() }, releasingKeys: { current: new Map() } });
  expect(keysOf(next.fold.roots)).toEqual(keysOf(full.fold.roots));
  expect([...next.fold.childrenByParentKey].map(([parent, rows]) => [parent, keysOf(rows)])).toEqual([...full.fold.childrenByParentKey].map(([parent, rows]) => [parent, keysOf(rows)]));
});

describe("what a delta keeps of the last full build", () => {
  const at = "2026-12-23T08:00:00.000Z";
  const peer = { nodeId: "node-peer", name: "Peer" };
  const make = (id: string, patch: Partial<Goat2SidebarCard> = {}): Goat2SidebarCard => ({
    ...demoWorld().threads["t-copy"]!.card, id, title: id, createdAt: at, updatedAt: at, machine: null, parent: null, launchedBy: null, status: "idle", activeRunId: null,
    needsYou: null, settledOverride: null, snoozedUntil: null, ...patch,
  } as unknown as Goat2SidebarCard);
  const record = (...cards: Goat2SidebarCard[]) => Object.fromEntries(cards.map((card) => [threadKey(card.id, card.machine), card]));
  const shellOf = (data: ReturnType<typeof deriveSidebarShells>, id: string) => data.shells.find((shell) => shell.id === id)!;
  const delegated = (threadId: string, environmentId: string | null) =>
    ({ kind: "launch", threadId, environmentId, environmentLabel: null, threadTitle: "launcher", via: "delegate_task" }) as Goat2SidebarCard["launchedBy"];

  it("still lists the running child on another machine when the launcher's own turn ends", () => {
    let cards = record(
      make("launcher", { status: "running", activeRunId: "r" }),
      make("same-machine", { machine: peer }),
      make("child", { machine: peer, status: "running", activeRunId: "r", launchedBy: delegated("launcher", "goat2-local") }),
      make("plain"),
    );
    deriveSidebarShells(cards, keyOf);
    cards = { ...cards, launcher: { ...cards.launcher!, status: "idle", activeRunId: null, updatedAt: "2026-12-23T08:01:00.000Z" } };
    const next = deriveSidebarShells(cards, keyOf);
    expect(next.delta).toBeDefined();
    expect(shellOf(next, "launcher").pendingBackgroundTasks).toHaveLength(1);
    expect(shellOf(next, "launcher")).toEqual(shellOf(deriveSidebarShells(cards, keyOf, { incremental: false }), "launcher"));
  });

  it("places a launcher by a machine only unrelated cards come from, and leaves an ambiguous one unplaced", () => {
    const third = { nodeId: "node-third", name: "Third" };
    const fourth = { nodeId: "node-fourth", name: "Fourth" };
    let cards = record(
      make("unrelated", { machine: peer }),
      // Another machine holds a thread with the launcher's id; the launcher named its own.
      make("same-id", { machine: third }),
      make("by-machine", { launchedBy: delegated("same-id", "node-peer") }),
      make("twin", { machine: third }),
      make("twin", { machine: fourth }),
      make("by-id", { launchedBy: delegated("twin", "device-unknown") }),
    );
    deriveSidebarShells(cards, keyOf);
    for (const id of ["by-machine", "by-id"]) {
      cards = { ...cards, [id]: { ...cards[id]!, latestAnswerExcerpt: "Changed", updatedAt: "2026-12-23T08:02:00.000Z" } };
      const next = deriveSidebarShells(cards, keyOf);
      expect(next.delta).toBeDefined();
      expect(shellOf(next, id).source.launchedBy).toEqual(shellOf(deriveSidebarShells(cards, keyOf, { incremental: false }), id).source.launchedBy);
    }
    expect(shellOf(deriveSidebarShells(cards, keyOf), "by-machine").source.launchedBy?.environmentId).toBe("node-peer");
  });

  it("lets go of the full build's cards map, and shares the row maps instead of copying them", async () => {
    setFlagsFromString("--expose_gc");
    const gc = runInNewContext("gc") as () => void;
    let cards = record(...Array.from({ length: 400 }, (_, i) => make("c" + i)));
    const full = new WeakRef(cards);
    const change = (i: number) => {
      const id = "c" + i;
      cards = { ...cards, [id]: { ...cards[id]!, title: "Title " + i, updatedAt: "2026-12-23T09:00:00.000Z" } };
      return deriveSidebarShells(cards, keyOf);
    };
    deriveSidebarShells(cards, keyOf);
    const copies = vi.spyOn(Map.prototype, "set");
    let data = change(0);
    // Two patches of one row each, none of the 400 rows.
    expect(copies.mock.calls.length).toBeLessThan(20);
    copies.mockRestore();
    const before = data.shellByKey;
    const key = keyOf(shellOf(data, "c1"));
    const old = before.get(key);
    data = change(1);
    expect(before.get(key)).toBe(old);
    expect(data.shellByKey.get(key)).not.toBe(old);
    // Past the share the patch folds into a new base; the content is the full build's all along.
    for (let i = 2; i < 80; i++) data = change(i);
    const rebuilt = deriveSidebarShells(cards, keyOf, { incremental: false });
    expect(data.delta).toBeDefined();
    expect([...data.shellByKey]).toEqual([...rebuilt.shellByKey]);
    expect([...data.cardByKey.values()]).toEqual([...rebuilt.cardByKey.values()]);
    expect([data.cardByKey.size, [...data.cardByKey.keys()].length, data.cardByKey.has(key)]).toEqual([400, 400, true]);
    for (let round = 0; round < 3; round++) { await new Promise<void>((r) => setImmediate(r)); gc(); }
    expect(full.deref()).toBeUndefined();
  });

  it("drops the base when the window hides or memory runs low, and builds the same rows again", () => {
    let cards = record(make("a"), make("b"));
    let data = deriveSidebarShells(cards, keyOf);
    for (const reason of ["window-hidden", "memory-watchdog"] as const) {
      noteIdleReclaimCandidate("thread-switch");
      expect(deriveSidebarShells(cards, keyOf)).toBe(data);
      noteIdleReclaimCandidate(reason);
      const again = deriveSidebarShells(cards, keyOf);
      expect(again).not.toBe(data);
      expect(again.shells).toEqual(data.shells);
      noteIdleReclaimCandidate(reason);
      cards = { ...cards, a: { ...cards.a!, title: "a " + reason } };
      data = deriveSidebarShells(cards, keyOf);
      expect(data.delta).toBeUndefined();
    }
  });
});
