import type { FleetMachine, FleetMachineSummary } from "@goat2/contracts-rs";
import { describe, expect, it } from "vitest";
import {
  FLEET_SUMMARY_FIRST_FRAME_MS,
  VISIBLE_IDLE_MACHINES,
  VISIBLE_MACHINES_MAX,
  applyFleetSummaryFrame,
  createFleetSummaryState,
  fleetMachineBusy,
  fleetMachineOfSummary,
  sameFleetMembers,
  visibleFleetMachines,
} from "./fleet.ts";

function summary(
  nodeId: string,
  state: FleetMachineSummary["state"] = "online",
  extra: Partial<FleetMachineSummary> = {},
): FleetMachineSummary {
  return {
    machine: { nodeId, name: nodeId.toUpperCase() },
    state,
    ...extra,
  } as FleetMachineSummary;
}

function machine(
  nodeId: string,
  state: FleetMachine["status"]["state"] = "online",
  extra: Record<string, unknown> = {},
): FleetMachine {
  return {
    status: { machine: { nodeId, name: nodeId.toUpperCase() }, state },
    ...extra,
  } as unknown as FleetMachine;
}

describe("fleet helpers", () => {
  it("projects FleetMachineSummary optional fields accurately", () => {
    expect(FLEET_SUMMARY_FIRST_FRAME_MS).toBe(5_000);
    const minimal = fleetMachineOfSummary(summary("m1"));
    expect(minimal).toEqual({ status: { machine: { nodeId: "m1", name: "M1" }, state: "online" } });
    expect("cached" in minimal).toBe(false);
    expect("path" in minimal.status).toBe(false);
    expect("lastSeenAt" in minimal.status).toBe(false);
    expect("version" in minimal.status).toBe(false);

    const full = fleetMachineOfSummary(
      summary("m2", "offline", {
        path: "relay",
        lastSeenAt: "2026-12-08T00:00:00Z",
        version: "2.1.0",
        cached: true,
      }),
    );
    expect(full).toEqual({
      status: {
        machine: { nodeId: "m2", name: "M2" },
        state: "offline",
        path: "relay",
        lastSeenAt: "2026-12-08T00:00:00Z",
        version: "2.1.0",
      },
      cached: true,
    });

    const cachedFalse = fleetMachineOfSummary(summary("m3", "online", { cached: false }));
    expect("cached" in cachedFalse).toBe(false);
  });

  it("handles fleet_summary reset, code-unit sorting, and empty summaries", () => {
    const state = createFleetSummaryState();
    const first = applyFleetSummaryFrame(state, {
      type: "fleet_summary",
      machines: [summary("b"), summary("B"), summary("a")],
    });
    expect(first?.answered).toBe(true);
    expect(first?.machines.map((m) => m.status.machine.nodeId)).toEqual(["B", "a", "b"]);

    const empty = applyFleetSummaryFrame(state, {
      type: "fleet_summary",
      machines: [],
    });
    expect(empty).toEqual({ answered: true, machines: [] });
  });

  it("applies fleet_delta updates before removals, keeps answered=false, and publishes on empty/absent arrays", () => {
    const state = createFleetSummaryState();
    // Delta arriving before any fleet_summary does NOT mark answered.
    const early = applyFleetSummaryFrame(state, {
      type: "fleet_delta",
      updated: [summary("x")],
    });
    expect(early?.answered).toBe(false);
    expect(early?.machines.map((m) => m.status.machine.nodeId)).toEqual(["x"]);

    // Overlapping update + removal for the same nodeId: updated runs first, removed wins.
    const overlap = applyFleetSummaryFrame(state, {
      type: "fleet_delta",
      updated: [summary("a"), summary("x", "offline")],
      removed: ["x"],
    });
    expect(overlap?.answered).toBe(false);
    expect(overlap?.machines.map((m) => m.status.machine.nodeId)).toEqual(["a"]);

    // Empty / omitted arrays still publish with answered=false.
    const emptyDelta = applyFleetSummaryFrame(state, { type: "fleet_delta" });
    expect(emptyDelta?.answered).toBe(false);
    expect(emptyDelta?.machines.map((m) => m.status.machine.nodeId)).toEqual(["a"]);

    // Unrelated frames return null.
    expect(applyFleetSummaryFrame(state, { type: "ping" })).toBeNull();
  });

  it("detects busy machines, caps visible remote holds, and compares member visibility", () => {
    const idleM = machine("m-idle");
    const workRunning = machine("m-run", "online", { work: { running: 1, attention: 0, agents: [] } });
    const workAttention = machine("m-att", "online", { work: { running: 0, attention: 1, agents: [] } });
    const admissionWaiting = machine("m-adm", "online", {
      sample: { admission: { running: 0, waiting: 1 } },
    });

    expect(fleetMachineBusy(idleM)).toBe(false);
    expect(fleetMachineBusy(workRunning)).toBe(true);
    expect(fleetMachineBusy(workAttention)).toBe(true);
    expect(fleetMachineBusy(admissionWaiting)).toBe(true);

    const idleList = Array.from({ length: 12 }, (_, i) => machine(`idle-${String(i).padStart(2, "0")}`));
    const visibleDefault = visibleFleetMachines([machine("local"), ...idleList], "local");
    expect(visibleDefault).toHaveLength(VISIBLE_IDLE_MACHINES);
    expect(visibleDefault.every((m) => m.status.machine.nodeId !== "local")).toBe(true);

    const manyBusy = Array.from({ length: VISIBLE_MACHINES_MAX + 5 }, (_, i) =>
      machine(`busy-${i}`, "online", { work: { running: 1, attention: 0, agents: [] } }),
    );
    expect(visibleFleetMachines([machine("local"), ...manyBusy, idleM], "local")).toHaveLength(VISIBLE_MACHINES_MAX);

    // Reading-only changes (lastSeenAt) compare equal; state/name/work/busy changes do not.
    const a1 = [machine("m1", "online", { status: { machine: { nodeId: "m1", name: "M1" }, state: "online", lastSeenAt: "t1" } })];
    const a2 = [machine("m1", "online", { status: { machine: { nodeId: "m1", name: "M1" }, state: "online", lastSeenAt: "t2" } })];
    expect(sameFleetMembers(a1, a2)).toBe(true);
    expect(sameFleetMembers(a1, [machine("m1", "offline")])).toBe(false);
    expect(sameFleetMembers([idleM], [admissionWaiting])).toBe(false);
    expect(sameFleetMembers([machine("m1")], [machine("m1"), machine("m2")])).toBe(false);
  });
});
