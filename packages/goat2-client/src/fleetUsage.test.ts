import { describe, expect, it } from "vitest";
import type { FleetMachineUsage } from "@goat2/contracts-rs";
import {
  applyFleetUsageFrame,
  createFleetUsageState,
  fleetUsageMachines,
  type FleetUsageFrame,
  type FleetUsageState,
} from "./fleetUsage.ts";

function machine(
  nodeId: string,
  state: FleetMachineUsage["state"],
  usedPercent: number,
  lastSeenAt?: string,
): FleetMachineUsage {
  return {
    machine: { nodeId, name: nodeId.toUpperCase() },
    state,
    ...(lastSeenAt !== undefined ? { lastSeenAt } : {}),
    providers: [
      {
        instanceId: "codex",
        driver: "codex",
        usage: { windows: [{ kind: "session", usedPercent }] } as unknown as FleetMachineUsage["providers"][number]["usage"],
      },
    ],
  };
}

const snapshot = (seq: number, machines: FleetMachineUsage[]): FleetUsageFrame => ({
  type: "fleet_usage",
  subId: "s1",
  seq,
  machines,
});

function delta(
  seq: number,
  updated?: FleetMachineUsage[],
  removed?: string[],
): FleetUsageFrame {
  return {
    type: "fleet_usage_delta",
    subId: "s1",
    seq,
    ...(updated !== undefined ? { updated } : {}),
    ...(removed !== undefined ? { removed } : {}),
  };
}

function nodes(state: FleetUsageState): string[] {
  return fleetUsageMachines(state).map((m) => m.machine.nodeId);
}

function seeded(): FleetUsageState {
  return applyFleetUsageFrame(
    createFleetUsageState(),
    snapshot(1, [machine("b", "online", 20), machine("a", "online", 10)]),
  );
}

describe("fleet usage reducer", () => {
  it("starts empty and unsynced", () => {
    const state = createFleetUsageState();
    expect(state.seq).toBe(0);
    expect(state.hasSnapshot).toBe(false);
    expect(state.needsResync).toBe(false);
    expect(fleetUsageMachines(state)).toEqual([]);
  });

  it("a snapshot replaces the state and lists machines by node id", () => {
    const state = seeded();
    expect(state.seq).toBe(1);
    expect(state.hasSnapshot).toBe(true);
    expect(nodes(state)).toEqual(["a", "b"]);
  });

  it("seq gap requests resync; offline machine keeps providers", () => {
    const offline = machine("a", "offline", 10, "2026-12-08T10:00:00Z");
    let state = applyFleetUsageFrame(seeded(), delta(2, [offline]));
    expect(state.seq).toBe(2);
    const a = fleetUsageMachines(state)[0];
    expect(a?.state).toBe("offline");
    expect(a?.lastSeenAt).toBe("2026-12-08T10:00:00Z");
    expect(a?.providers).toEqual(offline.providers);

    const before = state;
    state = applyFleetUsageFrame(state, delta(4, [machine("b", "online", 99)]));
    expect(state.needsResync).toBe(true);
    expect(state.seq).toBe(2);
    expect(state.byNode).toBe(before.byNode);
    expect(fleetUsageMachines(state)[0]?.providers).toEqual(offline.providers);
  });

  it("a machine missing from a delta keeps its last reading", () => {
    const state = applyFleetUsageFrame(seeded(), delta(2, [machine("b", "online", 50)]));
    expect(state.byNode.get("a")).toEqual(machine("a", "online", 10));
    expect(state.byNode.get("b")).toEqual(machine("b", "online", 50));
  });

  it("applies an update-only delta", () => {
    const state = applyFleetUsageFrame(seeded(), delta(2, [machine("c", "online", 5)]));
    expect(nodes(state)).toEqual(["a", "b", "c"]);
  });

  it("applies a removal-only delta", () => {
    const state = applyFleetUsageFrame(seeded(), delta(2, undefined, ["a"]));
    expect(nodes(state)).toEqual(["b"]);
  });

  it("a delta with both lists omitted only moves seq", () => {
    const start = seeded();
    const state = applyFleetUsageFrame(start, delta(2));
    expect(state.seq).toBe(2);
    expect(nodes(state)).toEqual(["a", "b"]);
    expect(state.needsResync).toBe(false);
  });

  it("applies updates and removals from one delta", () => {
    const state = applyFleetUsageFrame(seeded(), delta(2, [machine("c", "online", 5)], ["b"]));
    expect(nodes(state)).toEqual(["a", "c"]);
  });

  it("ignores a duplicate or older delta and returns the same state", () => {
    const start = applyFleetUsageFrame(seeded(), delta(2, [machine("c", "online", 5)]));
    expect(applyFleetUsageFrame(start, delta(2, [machine("c", "online", 77)]))).toBe(start);
    expect(applyFleetUsageFrame(start, delta(1, undefined, ["a"]))).toBe(start);
  });

  it("a delta before any snapshot requests resync", () => {
    const state = applyFleetUsageFrame(createFleetUsageState(), delta(1, [machine("a", "online", 1)]));
    expect(state.needsResync).toBe(true);
    expect(fleetUsageMachines(state)).toEqual([]);
  });

  it("stays frozen after a gap until a new snapshot", () => {
    const gap = applyFleetUsageFrame(seeded(), delta(3, [machine("c", "online", 5)]));
    expect(gap.needsResync).toBe(true);
    expect(applyFleetUsageFrame(gap, delta(2, [machine("c", "online", 5)]))).toBe(gap);
    expect(applyFleetUsageFrame(gap, delta(4, [machine("c", "online", 5)]))).toBe(gap);
  });

  it("a new snapshot resets after resync, even with a lower seq", () => {
    const gap = applyFleetUsageFrame(seeded(), delta(5, [machine("c", "online", 5)]));
    const state = applyFleetUsageFrame(gap, snapshot(1, [machine("z", "offline", 3, "2026-12-08T09:00:00Z")]));
    expect(state.needsResync).toBe(false);
    expect(state.seq).toBe(1);
    expect(nodes(state)).toEqual(["z"]);
  });

  it("never mutates the previous state", () => {
    const start = seeded();
    const map = start.byNode;
    applyFleetUsageFrame(start, delta(2, [machine("c", "online", 5)], ["a"]));
    expect([...map.keys()].sort()).toEqual(["a", "b"]);
    expect(start.seq).toBe(1);
  });
});
