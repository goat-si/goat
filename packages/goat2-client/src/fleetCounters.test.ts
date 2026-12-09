import type { FleetMachine, FleetMachineWork } from "@goat2/contracts-rs";
import { describe, expect, it } from "vitest";
import {
  COUNTER_LIVE_MS,
  COUNTER_RECENT_MS,
  aggregateFleetCounts,
  applyMachineCounterUpdate,
  counterFreshness,
  createMachineCounterStore,
  hostCountedRemoteMachines,
  machineCountsOfWork,
  orderFleetMachines,
  resolveAuthoritativeMachineCounts,
  type MachineCounterEntry,
  type MachineThreadCounts,
} from "./fleetCounters.ts";
import { applyFleetSummaryFrame, createFleetSummaryState } from "./fleet.ts";
import { COUNTER_SCENARIO, COUNTER_SCENARIO_PEER } from "./testing/fleetCounterScenario.ts";

const entry = (counts: MachineThreadCounts, receivedAtMs = 0, offline = false): MachineCounterEntry => ({
  nodeId: "m1",
  counts,
  receivedAtMs,
  offline,
});

describe("applyMachineCounterUpdate", () => {
  it("takes the first update", () => {
    const next = entry({ running: 1, attention: 0, storeEpoch: "e1", counterSeq: 3 });
    expect(applyMachineCounterUpdate(undefined, next)).toBe(next);
  });

  it("accepts an equal or higher counterSeq in one epoch, lower counts included", () => {
    const prev = entry({ running: 3, attention: 2, storeEpoch: "e1", counterSeq: 5 });
    const same = entry({ running: 2, attention: 2, storeEpoch: "e1", counterSeq: 5 }, 10);
    const higher = entry({ running: 0, attention: 0, storeEpoch: "e1", counterSeq: 6 }, 20);
    expect(applyMachineCounterUpdate(prev, same)).toBe(same);
    expect(applyMachineCounterUpdate(same, higher)).toBe(higher);
  });

  it("rejects a lower counterSeq in one epoch, higher counts included, and returns the previous entry", () => {
    const prev = entry({ running: 1, attention: 0, storeEpoch: "e1", counterSeq: 9 });
    const stale = entry({ running: 7, attention: 4, storeEpoch: "e1", counterSeq: 8 }, 50);
    expect(applyMachineCounterUpdate(prev, stale)).toBe(prev);
  });

  it("orders by counterSeq when neither update has an epoch", () => {
    const prev = entry({ running: 1, attention: 0, counterSeq: 4 });
    expect(applyMachineCounterUpdate(prev, entry({ running: 5, attention: 0, counterSeq: 3 }))).toBe(prev);
    const next = entry({ running: 0, attention: 0, counterSeq: 4 });
    expect(applyMachineCounterUpdate(prev, next)).toBe(next);
  });

  it("adopts a new storeEpoch whole, even with a lower counterSeq", () => {
    const prev = entry({ running: 4, attention: 1, completed: 9, storeEpoch: "e1", counterSeq: 40 });
    const rebuilt = entry({ running: 0, attention: 0, storeEpoch: "e2", counterSeq: 1 });
    const held = applyMachineCounterUpdate(prev, rebuilt);
    expect(held).toBe(rebuilt);
    expect(held.counts.completed).toBeUndefined();
  });

  it("accepts every update from a host without counter fields, lower counts included", () => {
    const prev = entry({ running: 3, attention: 1 });
    const next = entry({ running: 0, attention: 0 }, 5);
    expect(applyMachineCounterUpdate(prev, next)).toBe(next);
  });

  it("accepts the first sequenced update after unsequenced ones", () => {
    const prev = entry({ running: 3, attention: 1 });
    const next = entry({ running: 1, attention: 0, storeEpoch: "e1", counterSeq: 1 });
    expect(applyMachineCounterUpdate(prev, next)).toBe(next);
  });

  it("rejects an unsequenced update in the epoch of a sequenced store", () => {
    const prev = entry({ running: 2, attention: 0, storeEpoch: "e1", counterSeq: 3 });
    expect(applyMachineCounterUpdate(prev, entry({ running: 9, attention: 9, storeEpoch: "e1" }))).toBe(prev);
    expect(applyMachineCounterUpdate(prev, entry({ running: 9, attention: 9, counterSeq: 2 }))).toBe(prev);
  });

  it("accepts an update without any counter field after a sequenced one (a host downgraded to a pre-counter build)", () => {
    const prev = entry({ running: 2, attention: 0, storeEpoch: "e1", counterSeq: 3 });
    const legacy = entry({ running: 0, attention: 0 });
    expect(applyMachineCounterUpdate(prev, legacy)).toBe(legacy);
  });

  it("never mixes counts of two updates", () => {
    let held: MachineCounterEntry | undefined;
    const updates = [
      { running: 5, attention: 0, storeEpoch: "e", counterSeq: 1 },
      { running: 0, attention: 3, storeEpoch: "e", counterSeq: 2 },
      { running: 9, attention: 9, storeEpoch: "e", counterSeq: 1 },
    ];
    for (const counts of updates) held = applyMachineCounterUpdate(held, entry(counts));
    expect(held?.counts).toEqual({ running: 0, attention: 3, storeEpoch: "e", counterSeq: 2 });
  });
});

describe("counterFreshness", () => {
  it("is live up to 5 s, recent up to 60 s, then stale", () => {
    const e = entry({ running: 0, attention: 0 }, 1_000);
    expect(counterFreshness(e, 1_000)).toBe("live");
    expect(counterFreshness(e, 1_000 + COUNTER_LIVE_MS)).toBe("live");
    expect(counterFreshness(e, 1_001 + COUNTER_LIVE_MS)).toBe("recent");
    expect(counterFreshness(e, 1_000 + COUNTER_RECENT_MS)).toBe("recent");
    expect(counterFreshness(e, 1_001 + COUNTER_RECENT_MS)).toBe("stale");
  });

  it("is stale for an offline machine however new its update", () => {
    expect(counterFreshness(entry({ running: 1, attention: 0 }, 1_000, true), 1_000)).toBe("stale");
  });
});

describe("resolveAuthoritativeMachineCounts", () => {
  it("uses the host's counts whatever the loaded cards say", () => {
    const host = entry({ running: 0, attention: 0, counterSeq: 2 });
    expect(resolveAuthoritativeMachineCounts(host, { running: 4, attention: 2 })).toEqual({
      counts: host.counts,
      source: "host",
    });
    const busy = entry({ running: 2, attention: 1 });
    expect(resolveAuthoritativeMachineCounts(busy, { running: 0, attention: 0 }).counts).toBe(busy.counts);
  });

  it("falls back to loaded counts only for a host that reports none", () => {
    const loaded = { running: 1, attention: 1 };
    expect(resolveAuthoritativeMachineCounts(undefined, loaded)).toEqual({ counts: loaded, source: "loaded" });
  });
});

describe("aggregateFleetCounts", () => {
  it("sums live and recent machines and counts stale ones apart", () => {
    const now = 100_000;
    const aggregate = aggregateFleetCounts(
      [
        entry({ running: 2, attention: 1, completed: 4, completedUnread: 1 }, now - 1_000),
        entry({ running: 1, attention: 0 }, now - 30_000),
        entry({ running: 7, attention: 7, completed: 7 }, now - 61_000),
        entry({ running: 5, attention: 5, completedUnread: 5 }, now, true),
      ],
      now,
    );
    expect(aggregate).toEqual({ running: 3, attention: 1, completed: 4, completedUnread: 1, staleMachines: 2 });
  });

  it("omits completed counts when no current machine reports them", () => {
    expect(aggregateFleetCounts([entry({ running: 1, attention: 0 }, 0)], 0)).toEqual({
      running: 1,
      attention: 0,
      staleMachines: 0,
    });
    expect(aggregateFleetCounts([], 0)).toEqual({ running: 0, attention: 0, staleMachines: 0 });
  });
});

describe("machineCountsOfWork", () => {
  it("reads the base work counts of a host before Plane ① counters", () => {
    expect(machineCountsOfWork({ running: 2, attention: 1, agents: [] })).toEqual({ running: 2, attention: 1 });
  });

  // #4495 wire shape (fixtures.gen.ts fleet_machine_work__with_counters): the counters ride nested in work.counters.
  it("reads the host's ThreadCounters from work.counters", () => {
    const work: FleetMachineWork = {
      agents: [{ attention: 1, instanceId: "codex", running: 1 }],
      attention: 1,
      counters: {
        attention: 1,
        completed: 5,
        completedUnread: 2,
        counterSeq: 42,
        failed: 1,
        running: 1,
        storeEpoch: "store-epoch-1",
        total: 9,
      },
      running: 1,
    };
    expect(machineCountsOfWork(work)).toEqual({
      running: 1,
      attention: 1,
      completed: 5,
      completedUnread: 2,
      failed: 1,
      total: 9,
      storeEpoch: "store-epoch-1",
      counterSeq: 42,
    });
  });

  it("takes running and attention from the counters when they differ from the top-level counts", () => {
    const work: FleetMachineWork = {
      running: 4,
      attention: 3,
      agents: [],
      counters: { storeEpoch: "e1", counterSeq: 2, running: 1, attention: 0, completed: 0, completedUnread: 0, failed: 0, total: 1 },
    };
    expect(machineCountsOfWork(work)).toMatchObject({ running: 1, attention: 0, counterSeq: 2 });
  });

  it("ignores flat counter fields no host sends", () => {
    const work = { running: 1, attention: 0, agents: [], completed: 6, storeEpoch: "e7", counterSeq: 12 } as FleetMachineWork;
    expect(machineCountsOfWork(work)).toEqual({ running: 1, attention: 0 });
  });

  it("drops malformed counters whole and keeps the top-level counts", () => {
    const malformed = (counters: Record<string, unknown>) =>
      machineCountsOfWork({ running: 1, attention: 0, agents: [], counters } as unknown as FleetMachineWork);
    const valid = { storeEpoch: "e1", counterSeq: 1, running: 0, attention: 0, completed: 0, completedUnread: 0, failed: 0, total: 0 };
    expect(malformed({ ...valid, completed: -1 })).toEqual({ running: 1, attention: 0 });
    expect(malformed({ ...valid, failed: 1.5 })).toEqual({ running: 1, attention: 0 });
    expect(malformed({ ...valid, total: "8" })).toEqual({ running: 1, attention: 0 });
    expect(malformed({ ...valid, storeEpoch: "" })).toEqual({ running: 1, attention: 0 });
    expect(malformed({ ...valid, counterSeq: Number.NaN })).toEqual({ running: 1, attention: 0 });
    const { running: _dropped, ...missing } = valid;
    expect(malformed(missing)).toEqual({ running: 1, attention: 0 });
  });
});

describe("createMachineCounterStore", () => {
  it("holds the newest entry per key through out-of-order updates", () => {
    const store = createMachineCounterStore();
    const first = store.apply("a", entry({ running: 3, attention: 0, storeEpoch: "e", counterSeq: 2 }));
    expect(store.apply("a", entry({ running: 1, attention: 0, storeEpoch: "e", counterSeq: 1 }))).toBe(first);
    const other = store.apply("b", entry({ running: 1, attention: 0 }));
    expect(store.get("a")).toBe(first);
    expect([...store.entries()].map(([key]) => key)).toEqual(["a", "b"]);
    store.delete("a");
    expect(store.get("a")).toBeUndefined();
    expect(store.get("b")).toBe(other);
  });

  it("makes 0 count changes over 1,000 repeated host frames with constant counts", () => {
    const store = createMachineCounterStore();
    let changes = 0;
    let previous: MachineCounterEntry | undefined;
    for (let n = 0; n < 1_000; n += 1) {
      const held = store.apply("a", entry({ running: 2, attention: 1, storeEpoch: "e", counterSeq: 5 }, n));
      if (previous !== undefined && (held.counts.running !== previous.counts.running || held.counts.attention !== previous.counts.attention)) {
        changes += 1;
      }
      previous = held;
    }
    expect(changes).toBe(0);
  });

  it("never returns to a retired storeEpoch", () => {
    const store = createMachineCounterStore();
    store.apply("a", entry({ running: 4, attention: 0, storeEpoch: "e1", counterSeq: 10 }));
    const rebuilt = store.apply("a", entry({ running: 0, attention: 0, storeEpoch: "e2", counterSeq: 1 }));
    expect(store.apply("a", entry({ running: 9, attention: 9, storeEpoch: "e1", counterSeq: 11 }))).toBe(rebuilt);
    const next = store.apply("a", entry({ running: 1, attention: 0, storeEpoch: "e2", counterSeq: 2 }));
    expect(next.counts.running).toBe(1);
    expect(store.apply("a", entry({ running: 9, attention: 9, storeEpoch: "e1", counterSeq: 12 }))).toBe(next);
  });

  it("forgets a deleted key's retired epochs", () => {
    const store = createMachineCounterStore();
    store.apply("a", entry({ running: 1, attention: 0, storeEpoch: "e1", counterSeq: 1 }));
    store.apply("a", entry({ running: 0, attention: 0, storeEpoch: "e2", counterSeq: 1 }));
    store.delete("a");
    const fresh = entry({ running: 2, attention: 0, storeEpoch: "e1", counterSeq: 1 });
    expect(store.apply("a", fresh)).toBe(fresh);
  });

  // Review round 1 P2: a legacy or malformed frame in between must not erase the sequence the store already reached.
  it("rejects a delayed lower counterSeq of the same epoch after a legacy update in between", () => {
    const store = createMachineCounterStore();
    const running = (counts: MachineThreadCounts) => store.apply("a", entry(counts)).counts.running;
    expect(running({ running: 1, attention: 0, storeEpoch: "e1", counterSeq: 10 })).toBe(1);
    expect(running({ running: 5, attention: 0 })).toBe(5);
    expect(running({ running: 7, attention: 0, storeEpoch: "e1", counterSeq: 9 })).toBe(5);
    expect(running({ running: 2, attention: 0, storeEpoch: "e1", counterSeq: 11 })).toBe(2);
    expect(running({ running: 3, attention: 0, storeEpoch: "e2", counterSeq: 1 })).toBe(3);
  });

  it("forgets a deleted key's sequence", () => {
    const store = createMachineCounterStore();
    store.apply("a", entry({ running: 1, attention: 0, storeEpoch: "e1", counterSeq: 10 }));
    store.delete("a");
    store.apply("a", entry({ running: 0, attention: 0 }));
    const lower = entry({ running: 4, attention: 0, storeEpoch: "e1", counterSeq: 3 });
    expect(store.apply("a", lower)).toBe(lower);
  });

  it("keeps following an epoch after a legacy update in between", () => {
    const store = createMachineCounterStore();
    const running = (counts: MachineThreadCounts) => store.apply("a", entry(counts)).counts.running;
    expect(running({ running: 1, attention: 0, storeEpoch: "e1", counterSeq: 10 })).toBe(1);
    expect(running({ running: 0, attention: 0 })).toBe(0);
    expect(running({ running: 2, attention: 0, storeEpoch: "e1", counterSeq: 11 })).toBe(2);
    expect(running({ running: 3, attention: 0, storeEpoch: "e1", counterSeq: 12 })).toBe(3);
  });
});

describe("orderFleetMachines", () => {
  it("keeps the counter order through a frame with malformed counters", () => {
    const store = createMachineCounterStore();
    const frame = (counters: Record<string, unknown>, running: number) =>
      [{ status: { machine: { nodeId: "a", name: "a" }, state: "online" }, work: { running, attention: 0, agents: [], counters } }] as unknown as FleetMachine[];
    const tally = (counterSeq: number, running: number) => ({ storeEpoch: "e1", counterSeq, running, attention: 0, completed: 0, completedUnread: 0, failed: 0, total: 9 });
    orderFleetMachines(store, frame(tally(10, 1), 1), 0);
    orderFleetMachines(store, frame({ ...tally(11, 2), completed: -1 }, 2), 1);
    const late = orderFleetMachines(store, frame(tally(9, 6), 6), 2);
    expect(late[0]?.work?.running).toBe(2);
    expect(late[0]?.work?.counters).toBeUndefined();
  });


  const machine = (nodeId: string, work?: Record<string, unknown>) =>
    ({
      status: { machine: { nodeId, name: nodeId }, state: "online" },
      ...(work ? { work: { agents: [], ...work } } : {}),
    }) as unknown as FleetMachine;

  it("keeps accepted machines as they are and shows the held counts for an out-of-order one", () => {
    const store = createMachineCounterStore();
    const tally = (counterSeq: number, running: number, attention: number) => ({
      running,
      attention,
      counters: { storeEpoch: "e", counterSeq, running, attention, completed: 2, completedUnread: 1, failed: 0, total: 5 },
    });
    const first = [machine("a", tally(10, 0, 0)), machine("b")];
    expect(orderFleetMachines(store, first, 0)).toBe(first);
    const stale = [machine("a", tally(7, 1, 1)), machine("b")];
    const ordered = orderFleetMachines(store, stale, 1);
    expect(ordered[0]?.work).toEqual({ ...tally(10, 0, 0), agents: [] });
    expect(ordered[1]).toBe(stale[1]);
  });

  it("drops the counters of nodes the update no longer lists", () => {
    const store = createMachineCounterStore();
    orderFleetMachines(store, [machine("a", { running: 1, attention: 0 }), machine("b", { running: 1, attention: 0 })], 0);
    orderFleetMachines(store, [machine("a", { running: 1, attention: 0 })], 1);
    expect([...store.entries()].map(([key]) => key)).toEqual(["a"]);
  });

  it("holds a machine switched Off here (#4778) as offline, so its counts read stale", () => {
    const store = createMachineCounterStore();
    const off = machine("a", { running: 2, attention: 1 });
    orderFleetMachines(store, [{ ...off, status: { ...off.status, enabled: false } }], 0);
    expect(store.get("a")?.offline).toBe(true);
    orderFleetMachines(store, [{ ...off, status: { ...off.status, enabled: true } }], 1);
    expect(store.get("a")?.offline).toBe(false);
  });
});

describe("hostCountedRemoteMachines", () => {
  const counted = (enabled?: boolean) =>
    hostCountedRemoteMachines(
      [
        {
          status: { machine: { nodeId: "peer", name: "Peer" }, state: "online", ...(enabled !== undefined ? { enabled } : {}) },
          work: {
            running: 2,
            attention: 1,
            agents: [],
            counters: { storeEpoch: "e", counterSeq: 1, running: 2, attention: 1, completed: 0, completedUnread: 0, failed: 0, total: 3 },
          },
        } as FleetMachine,
      ],
      "local",
    );

  it("leaves out a peer switched Off here (#4778): its tally is from before the switch", () => {
    expect([...counted(false).keys()]).toEqual([]);
    expect([...counted(true).keys()]).toEqual(["peer"]);
    expect([...counted().keys()]).toEqual(["peer"]);
  });
});

// FLEET-WIRE-1: the shared #4495 wire scenario through the summary reducer and the counter order, as every client runs it.
describe("the shared counter scenario", () => {
  it("holds the expected counters after every frame", () => {
    const state = createFleetSummaryState();
    const store = createMachineCounterStore();
    for (const [n, step] of COUNTER_SCENARIO.entries()) {
      const machines = orderFleetMachines(store, applyFleetSummaryFrame(state, step.frame)!.machines, n);
      const peer = machines.find(({ status }) => status.machine.nodeId === COUNTER_SCENARIO_PEER.nodeId);
      expect(peer?.work?.counters, step.label).toEqual(step.expected);
      expect(peer?.work && machineCountsOfWork(peer.work), step.label).toEqual(step.expected);
    }
  });
});
