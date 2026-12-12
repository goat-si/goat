import { describe, expect, it } from "vitest";
import type { FleetMachine, FleetSnapshot } from "@goat2/contracts-rs";
import { machineStatusText } from "./NewThreadMachinePicker";
import { newThreadMachineRows } from "./newThreadMachines";

// #4778 follow-up: a machine switched Off here (status.enabled === false) still arrives as state "online" while Pen sees
// it, but this host keeps no link to it, so a new thread cannot start there.
const machine = (nodeId: string, name: string, status: Partial<FleetMachine["status"]> = {}): FleetMachine => ({
  status: { machine: { nodeId, name }, state: "online", ...status },
  work: { running: 0, attention: 0, agents: [] },
});
const t = (key: string) => key;

describe("new thread machine rows", () => {
  const snapshot: FleetSnapshot = {
    machines: [
      machine("local", "Laptop"),
      machine("alpha", "Alpha", { enabled: false, link: { phase: "idle" } }),
      machine("zulu", "Zulu", { enabled: true, link: { phase: "connected" } }),
      machine("bravo", "Bravo"),
    ],
  } as FleetSnapshot;

  it("never offers a switched-off machine for a new thread, lists it after the reachable ones and says it is switched off", () => {
    const [, ...others] = newThreadMachineRows(snapshot, true, "local", "This machine");
    expect(others.map((row) => [row.key, row.available])).toEqual([["bravo", true], ["zulu", true], ["alpha", false]]);
    const off = others.find((row) => row.key === "alpha")!;
    expect(off.state).toBe("switched_off");
    expect(machineStatusText(off, t as never)).toBe("fleet.status.switchedOff");
  });

  it("reads a machine switched back On from its own state again", () => {
    const on = { machines: [machine("local", "Laptop"), machine("alpha", "Alpha", { enabled: true })] } as FleetSnapshot;
    const [, alpha] = newThreadMachineRows(on, true, "local", "This machine");
    expect(alpha).toMatchObject({ state: "online", available: true });
  });

  it("keeps an online peer selectable when only its workload counters are cached", () => {
    const remote = {
      ...machine("studio", "Studio", { path: "direct", link: { phase: "connected" } }),
      cached: true,
      work: { running: 4, attention: 2, agents: [] },
    };
    const fleet = { machines: [remote] } as FleetSnapshot;
    const [, live] = newThreadMachineRows(fleet, true, null, "This machine");
    expect(live).toMatchObject({ available: true, running: 0, attention: 0 });
    expect(machineStatusText(live!, t as never)).toBe("settings.machines.status.online");

    const [, stale] = newThreadMachineRows(fleet, false, null, "This machine");
    expect(stale).toMatchObject({ reconnecting: true, available: false });

    const offlineFleet = { machines: [{ ...remote, status: { ...remote.status, state: "offline" } }] } as FleetSnapshot;
    const [, offline] = newThreadMachineRows(offlineFleet, true, null, "This machine");
    expect(offline).toMatchObject({ available: false });
    expect(machineStatusText(offline!, t as never)).toBe("fleet.status.offline");
  });
});
