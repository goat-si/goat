// Which cards the local cache may keep while machines of the mesh start over (cards_reset with a machine).
import { describe, expect, it, vi } from "vitest";
import { CARDS_REPLAY_HOLD_MS, type CacheSnapshot } from "../clientSharedTypes.ts";
import { card, setup } from "./coreSetup.test-utils.ts";

describe("machines that start over at the same time", () => {
  const onMachine = (nodeId: string, id: string) => ({ ...card(id), machine: { nodeId, name: nodeId } });
  const reset = (nodeId: string) => ({ type: "cards_reset", subId: "cards-1", machine: { nodeId, name: nodeId }, reason: "epoch_changed", epoch: "g2" });
  const caughtUp = (cardSeq: number, remotes: Readonly<Record<string, number>>) => ({
    type: "cards_caught_up", subId: "cards-1",
    cursor: { epoch: "e", cardSeq, remotes: Object.entries(remotes).map(([nodeId, seq]) => ({ nodeId, epoch: "g2", cardSeq: seq })) },
  });
  function twoMachines() {
    const lazy: Array<() => CacheSnapshot | null> = [];
    const world = setup({ cache: { load: () => null, save: () => {}, saveLazily: (build) => { lazy.push(build); } } });
    for (const each of [card("t1"), onMachine("a", "a1"), onMachine("b", "b1")]) world.deliver({ type: "card_changed", subId: "cards-1", card: each });
    world.deliver(caughtUp(1, { a: 1, b: 1 }));
    world.deliver(caughtUp(2, { a: 1, b: 1 }));
    return { ...world, build: () => lazy.at(-1)!() };
  }

  it("stores nothing while one of them still has to send its cards, whichever part catches up first", () => {
    const { deliver, build } = twoMachines();
    expect(Object.keys(build()!.cards)).toHaveLength(3);
    deliver(reset("a"));
    deliver(reset("b"));
    // A push of this host's own cards: the cursor names both machines, with nothing of them delivered yet.
    deliver(caughtUp(3, { a: 0, b: 0 }));
    expect(build(), "a local push covers neither machine").toBeNull();
    deliver({ type: "card_changed", subId: "cards-1", card: onMachine("a", "a1") });
    deliver(caughtUp(3, { a: 1, b: 0 }));
    expect(build(), "the first machine does not vouch for the second").toBeNull();
    deliver({ type: "card_changed", subId: "cards-1", card: onMachine("b", "b1") });
    deliver(caughtUp(3, { a: 1, b: 1 }));
    expect(Object.keys(build()!.cards)).toHaveLength(3);
  });

  it("stops waiting for a machine that left the mesh", () => {
    const { deliver, build } = twoMachines();
    deliver(reset("b"));
    deliver(caughtUp(3, { a: 1 }));
    expect(Object.keys(build()!.cards)).toHaveLength(2);
  });

  it("waits a limited time for a machine without cards, whose entry never moves", () => {
    vi.useFakeTimers();
    try {
      const { deliver, build } = twoMachines();
      deliver(reset("b"));
      deliver(caughtUp(3, { a: 1, b: 0 }));
      vi.advanceTimersByTime(CARDS_REPLAY_HOLD_MS - 1);
      expect(build()).toBeNull();
      vi.advanceTimersByTime(1);
      expect(Object.keys(build()!.cards)).toHaveLength(2);
    } finally {
      vi.useRealTimers();
    }
  });
});
