import type { FleetMachine, MachineInterest, MachineRef } from "@goat2/contracts-rs";
import { afterEach, describe, expect, it } from "vitest";
import {
  FleetInterestSession,
  getMobileFleetSnapshots,
  holdMobileMachineInterest,
  selectMobileFleetMachine,
  setMobileFleetHidden,
  subscribeMobileFleetSnapshots,
} from "./fleetInterest.ts";

const machine = (nodeId: string): FleetMachine => ({ status: { machine: { nodeId, name: nodeId }, state: "online" } });

function recordingSink() {
  const levels = new Map<string, MachineInterest>();
  const opened: string[] = [];
  return {
    levels,
    opened,
    sink: {
      openMachine: (ref: MachineRef) => void opened.push(ref.nodeId),
      setMachineInterest: (ref: MachineRef, level: MachineInterest) => void levels.set(ref.nodeId, level),
    },
  };
}

const open: FleetInterestSession[] = [];
function session(environmentId: string, sink: ReturnType<typeof recordingSink>["sink"]) {
  const created = new FleetInterestSession(environmentId, "local", sink);
  open.push(created);
  return created;
}

afterEach(() => {
  for (const created of open.splice(0)) created.close();
  selectMobileFleetMachine(null);
  setMobileFleetHidden(false);
});

describe("FleetInterestSession", () => {
  it("invalidates an overlapping socket before the replacement fleet arrives and ignores late frames", () => {
    const first = session("paired", recordingSink().sink);
    first.update([], "old");
    const second = session("paired", recordingSink().sink);
    expect(getMobileFleetSnapshots()).toEqual([]);
    first.update([], "stale");
    expect(getMobileFleetSnapshots()).toEqual([]);
    second.update([], "new");
    first.close();
    expect(getMobileFleetSnapshots().map((fleet) => fleet.homeNodeId)).toEqual(["new"]);
  });

  it("keeps a second host's fleet unknown until that host answers", () => {
    const first = session("first", recordingSink().sink);
    session("waiting", recordingSink().sink);
    first.update([], null);
    expect(getMobileFleetSnapshots().map((fleet) => fleet.environmentId)).toEqual(["first"]);
  });

  it("publishes Home changes and clears even when membership stays the same", () => {
    const fleet = session("paired", recordingSink().sink);
    const machines = [machine("local"), machine("peer")];
    const homes: Array<string | null | undefined> = [];
    const stop = subscribeMobileFleetSnapshots(() => homes.push(getMobileFleetSnapshots()[0]?.homeNodeId));
    try {
      fleet.update(machines, "local");
      fleet.update(machines, "peer");
      fleet.update(machines, "peer");
      fleet.update(machines, null);
      expect(homes).toEqual(["local", "peer", null]);
    } finally {
      stop();
    }
  });

  it("holds remote fleet members visible, focuses and opens the selected one, and drops to summary while hidden", () => {
    const { levels, opened, sink } = recordingSink();
    const fleet = session("env-a", sink);
    fleet.update([machine("local"), machine("peer-1"), machine("peer-2")]);
    expect(levels.get("local")).toBeUndefined();
    expect(levels.get("peer-1")).toBe("visible");
    expect(levels.get("peer-2")).toBe("visible");

    selectMobileFleetMachine({ environmentId: "env-a", nodeId: "peer-2" });
    expect(levels.get("peer-2")).toBe("focus");
    expect(opened).toEqual(["peer-2"]);

    setMobileFleetHidden(true);
    expect(levels.get("peer-1")).toBe("summary");
    expect(levels.get("peer-2")).toBe("summary");
    setMobileFleetHidden(false);
    expect(levels.get("peer-2")).toBe("focus");
    // The phone opens a machine once per connection: coming back restores its level only.
    expect(opened).toEqual(["peer-2"]);

    fleet.update([machine("local"), machine("peer-2")]);
    expect(levels.get("peer-1")).toBe("summary");
  });

  it("publishes one snapshot per session and drops it on close", () => {
    let changes = 0;
    const stop = subscribeMobileFleetSnapshots(() => void (changes += 1));
    try {
      const fleet = session("env-b", recordingSink().sink);
      fleet.update([machine("local"), machine("peer")]);
      expect(getMobileFleetSnapshots().map(({ environmentId, machines }) => [environmentId, machines.length])).toEqual([
        ["env-b", 2],
      ]);
      fleet.update([machine("local"), machine("peer")]);
      const published = changes;
      fleet.close();
      open.splice(open.indexOf(fleet), 1);
      expect(changes).toBe(published + 1);
      expect(getMobileFleetSnapshots()).toEqual([]);
    } finally {
      stop();
    }
  });

  it("applies a screen hold to the matching environment's sessions, including ones opened later, until released", () => {
    const first = recordingSink();
    session("env-c", first.sink);
    const ref = { nodeId: "relayed", name: "Relayed" };
    const release = holdMobileMachineInterest("env-c", ref, "visible");
    expect(first.levels.get("relayed")).toBe("visible");

    const other = recordingSink();
    session("env-other", other.sink);
    const reconnect = recordingSink();
    session("env-c", reconnect.sink);
    expect(other.levels.get("relayed")).toBeUndefined();
    expect(reconnect.levels.get("relayed")).toBe("visible");

    release();
    expect(first.levels.get("relayed")).toBe("summary");
    expect(reconnect.levels.get("relayed")).toBe("summary");
    release();
  });
});
