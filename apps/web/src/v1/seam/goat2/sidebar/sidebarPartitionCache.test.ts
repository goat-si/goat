import { describe, expect, it } from "vitest";
import { setFlagsFromString } from "node:v8";
import { runInNewContext } from "node:vm";
import { scopeThreadRef, scopedThreadKey } from "@goat/client-runtime/environment";
import type { EnvironmentThreadShell } from "@goat/client-runtime/state/models";
import { resolveThreadPriorityRank } from "@goat/client-runtime/state/thread-list-priority";
import { demoWorld } from "../../../../host/demoWorld.ts";
import { withOwnerLoad } from "../../../../host/demoOwnerLoad.ts";
import { withMeshLoad } from "../../../../host/demoMeshLoad.ts";
import { threadKey } from "../../../../host/threadIdentity.ts";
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

function change(card: Goat2SidebarCard, random: () => number, step: number): Goat2SidebarCard {
  const at = new Date(Date.parse("2026-12-05T10:00:00.000Z") + step * 7_000 + Math.floor(random() * 5_000)).toISOString();
  const statuses = ["idle", "running", "queued", "needs_you", "failed"] as const;
  const pick = random();
  const next: Record<string, unknown> = { ...card, updatedAt: at, cardSeq: card.cardSeq + 1 };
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
      const plainKeys = Object.keys(cards).filter((k) => plain(cards[k]!, cards));
      let incrementalPasses = 0;
      for (let step = 0; step < 80; step++) {
        const next = { ...cards };
        const n = 1 + Math.floor(random() * 12);
        for (let i = 0; i < n; i++) {
          const key = plainKeys[Math.floor(random() * plainKeys.length)]!;
          next[key] = change(next[key]!, random, step);
        }
        cards = next;
        const fullHolds = { current: new Map(holds.current) };
        const fullReleased = { current: new Set(releasedKeys.current) };
        const fullReleasing = { current: new Map(releasingKeys.current) };
        const result: SidebarPartitionResult = deriveSidebarPartition({ ...base, previous, shellsData: deriveSidebarShells(cards, keyOf), holds, releasedKeys, releasingKeys });
        if (result.signature === "") incrementalPasses++;
        const full = deriveSidebarPartition({ ...base, previous: null, shellsData: deriveSidebarShells(cards, keyOf, { incremental: false }), holds: fullHolds, releasedKeys: fullReleased, releasingKeys: fullReleasing });
        expect(summary(result), "step " + step).toEqual(summary(full));
        expect([...holds.current].sort(), "holds at step " + step).toEqual([...fullHolds.current].sort());
        expect([...releasedKeys.current].sort()).toEqual([...fullReleased.current].sort());
        // The same shell objects (each card's shell is cached on the card), so rows keep their identity.
        result.threads.forEach((row, i) => expect(row).toBe(full.threads[i]));
        result.priorityRows.forEach((row, i) => expect(row).toBe(full.priorityRows[i]));
        previous = result;
      }
      expect(incrementalPasses).toBeGreaterThan(60);
    });
  }

  it("takes the full pass for a launch, subagent or side-chat link, an added or a removed card", () => {
    let cards = world();
    const holds = { current: new Map<string, EnvironmentThreadShell["settledOverride"]>() };
    const refs = { holds, releasedKeys: { current: new Set<string>() }, releasingKeys: { current: new Map<string, number>() } };
    const base = { scopedKeys: null, projectScopeKey: null, sidebarThreadSortOrder: "updated_at", releaseVersion: 0, keyOf, ownRank } as const;
    let previous = deriveSidebarPartition({ ...base, previous: null, shellsData: deriveSidebarShells(cards, keyOf), ...refs });
    const linked = Object.keys(cards).find((k) => cards[k]!.launchedBy != null || cards[k]!.parent != null)!;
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
      cards = { ...cards, [key]: { ...cards[key]!, updatedAt: new Date(Date.parse("2026-12-05T12:00:00.000Z") + i * 1000).toISOString(), cardSeq: cards[key]!.cardSeq + 1 } };
      data = deriveSidebarShells(cards, keyOf);
      expect(data.delta).toBeDefined();
      earlier.push({ data: new WeakRef(data), cards: new WeakRef(cards) });
    }
    // Only the latest derivation and cards map are held here (and the shells cache's last one); the 25 before the last
    // five must be gone after a collection.
    for (let round = 0; round < 3; round++) { await new Promise((r) => setTimeout(r, 0)); gc(); }
    const alive = earlier.slice(0, 25).filter((e) => e.data.deref() !== undefined || e.cards.deref() !== undefined).length;
    expect(alive).toBe(0);
    expect(data.delta).toBeDefined();
  });
});
