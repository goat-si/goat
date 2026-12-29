import { describe, expect, it } from "vitest";
import {
  createMachineCounterStore,
  machineCountsOfWork,
  orderFleetMachines,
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

describe("createMachineCounterStore", () => {
  it("never returns to a retired storeEpoch", () => {
    const store = createMachineCounterStore();
    store.apply("a", entry({ running: 4, attention: 0, storeEpoch: "e1", counterSeq: 10 }));
    const rebuilt = store.apply("a", entry({ running: 0, attention: 0, storeEpoch: "e2", counterSeq: 1 }));
    expect(store.apply("a", entry({ running: 9, attention: 9, storeEpoch: "e1", counterSeq: 11 }))).toBe(rebuilt);
    const next = store.apply("a", entry({ running: 1, attention: 0, storeEpoch: "e2", counterSeq: 2 }));
    expect(next.counts.running).toBe(1);
    expect(store.apply("a", entry({ running: 9, attention: 9, storeEpoch: "e1", counterSeq: 12 }))).toBe(next);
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

  it("keeps following an epoch after a legacy update in between", () => {
    const store = createMachineCounterStore();
    const running = (counts: MachineThreadCounts) => store.apply("a", entry(counts)).counts.running;
    expect(running({ running: 1, attention: 0, storeEpoch: "e1", counterSeq: 10 })).toBe(1);
    expect(running({ running: 0, attention: 0 })).toBe(0);
    expect(running({ running: 2, attention: 0, storeEpoch: "e1", counterSeq: 11 })).toBe(2);
    expect(running({ running: 3, attention: 0, storeEpoch: "e1", counterSeq: 12 })).toBe(3);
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
