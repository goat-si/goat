import type { FleetLiveHeads, FleetMachine, FleetMachineSummary } from "@goat2/contracts-rs";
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
import { fleetMachineOnline, fleetMachineState } from "./fleetMachineState.ts";
import { liveScenarioPeer } from "./testing/fleetLiveHeadsScenario.ts";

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

  it("keeps the summary's switch (#4778): a machine switched Off reads switched off from the first summary frame", () => {
    const off = fleetMachineOfSummary(summary("m1", "online", { enabled: false }));
    expect(off.status).toEqual({ machine: { nodeId: "m1", name: "M1" }, state: "online", enabled: false });
    expect(fleetMachineState(off.status)).toBe("switched_off");
    expect(fleetMachineOnline(off.status)).toBe(false);
    expect(fleetMachineOfSummary(summary("m2", "online", { enabled: true })).status.enabled).toBe(true);
    // An older host sends no switch: the status carries none and keeps its presence state.
    const legacy = fleetMachineOfSummary(summary("m3"));
    expect("enabled" in legacy.status).toBe(false);
    expect(fleetMachineState(legacy.status)).toBe("online");
  });

  it("keeps the summary's hidden flag (#4438), and a hide alone republishes", () => {
    const hidden = fleetMachineOfSummary(summary("m1", "online", { hidden: true }));
    expect(hidden.status.hidden).toBe(true);
    expect("hidden" in fleetMachineOfSummary(summary("m2")).status).toBe(false);
    expect(sameFleetMembers([fleetMachineOfSummary(summary("m1"))], [hidden])).toBe(false);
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

  it("republishes when only a machine's switch here flips (#4778): presence stays online", () => {
    const withSwitch = (enabled?: boolean): FleetMachine => {
      const base = fleetMachineOfSummary(summary("m1"));
      return { ...base, status: { ...base.status, ...(enabled !== undefined ? { enabled } : {}) } };
    };
    expect(sameFleetMembers([withSwitch(true)], [withSwitch(false)])).toBe(false);
    expect(sameFleetMembers([withSwitch(true)], [withSwitch()])).toBe(true);
  });

  // P0-A (subscribe_fleet_summary work drop): the compact summary's host counts become `work` so busy machines rank
  // first; with neither count on the wire `work` stays omitted (never a fabricated measured 0).
  it("carries the summary's running and waiting counts into work and omits work when both are unknown", () => {
    expect(fleetMachineOfSummary(summary("m1", "online", { running: 2, waiting: 1, threads: 3, agents: 4 })).work).toEqual({
      running: 2,
      attention: 1,
      agents: [],
    });
    expect(fleetMachineOfSummary(summary("m2", "online", { running: 0, waiting: 0 })).work).toEqual({
      running: 0,
      attention: 0,
      agents: [],
    });
    expect(fleetMachineOfSummary(summary("m3", "online", { running: 1 })).work).toEqual({ running: 1, attention: 0, agents: [] });
    expect(fleetMachineOfSummary(summary("m4", "online", { waiting: 1 })).work).toEqual({ running: 0, attention: 1, agents: [] });
    const unknown = fleetMachineOfSummary(summary("m5", "online", { threads: 3, agents: 2 }));
    expect("work" in unknown).toBe(false);
    expect(fleetMachineBusy(unknown)).toBe(false);
  });

  // FLEET-WIRE-1 (#4495): the summary's ThreadCounters reach work.counters, and a frame that changes only the counter
  // order still compares changed so subscribers republish it.
  it("carries the summary's ThreadCounters into work.counters and compares counter-only changes", () => {
    const tally = (storeEpoch: string, counterSeq: number) => ({
      storeEpoch,
      counterSeq,
      running: 0,
      attention: 0,
      completed: 3,
      completedUnread: 1,
      failed: 0,
      total: 4,
    });
    const counted = (storeEpoch: string, counterSeq: number) =>
      fleetMachineOfSummary(summary("m1", "online", { running: 0, waiting: 0, counters: tally(storeEpoch, counterSeq) }));
    expect(counted("e1", 5).work).toEqual({ running: 0, attention: 0, agents: [], counters: tally("e1", 5) });
    expect(sameFleetMembers([counted("e1", 5)], [counted("e1", 5)])).toBe(true);
    expect(sameFleetMembers([counted("e1", 5)], [counted("e1", 10)])).toBe(false);
    expect(sameFleetMembers([counted("e1", 5)], [counted("e2", 5)])).toBe(false);
    expect(sameFleetMembers([counted("e1", 5)], [fleetMachineOfSummary(summary("m1", "online", { running: 0, waiting: 0 }))])).toBe(false);
  });

  it("knows a summary's work from its counters alone and takes running and waiting from them", () => {
    const counters = { storeEpoch: "e1", counterSeq: 3, running: 2, attention: 1, completed: 0, completedUnread: 0, failed: 0, total: 3 };
    const work = fleetMachineOfSummary(summary("m1", "online", { counters })).work;
    expect(work).toEqual({ running: 2, attention: 1, agents: [], counters });
    expect(fleetMachineBusy(fleetMachineOfSummary(summary("m1", "online", { counters })))).toBe(true);
  });

  it("promotes busy machines past the eighth idle slot from fleet_summary and fleet_delta frames", () => {
    const state = createFleetSummaryState();
    const node = (n: number) => `m${String(n).padStart(2, "0")}`;
    const idleFleet = Array.from({ length: 12 }, (_, n) => summary(node(n), "online", { running: 0, waiting: 0 }));
    const visibleIds = (machines: ReadonlyArray<FleetMachine>) =>
      visibleFleetMachines(machines, "local").map((m) => m.status.machine.nodeId);

    const first = applyFleetSummaryFrame(state, {
      type: "fleet_summary",
      machines: [summary("local"), ...idleFleet.slice(0, 10), summary(node(10), "online", { running: 2 }), summary(node(11), "online", { waiting: 1 })],
    });
    expect(visibleIds(first!.machines)).toEqual(["m10", "m11", "m00", "m01", "m02", "m03", "m04", "m05"]);

    // m09 starts running: it is promoted at once and the fleet compares changed so subscribers re-rank.
    const promoted = applyFleetSummaryFrame(state, { type: "fleet_delta", updated: [summary(node(9), "online", { running: 1, waiting: 0 })] });
    expect(sameFleetMembers(first!.machines, promoted!.machines)).toBe(false);
    expect(visibleIds(promoted!.machines)).toEqual(["m09", "m10", "m11", "m00", "m01", "m02", "m03", "m04"]);

    // m09 goes idle again: it drops back behind the idle machines that come first in fleet order.
    const demoted = applyFleetSummaryFrame(state, { type: "fleet_delta", updated: [summary(node(9), "online", { running: 0, waiting: 0 })] });
    expect(sameFleetMembers(promoted!.machines, demoted!.machines)).toBe(false);
    expect(visibleIds(demoted!.machines)).toEqual(visibleIds(first!.machines));
  });
});

// FLEET-WIRE-3 (#4502): the summary's live heads ride along to every client, and a heads-only change republishes.
describe("fleet summary live heads", () => {
  const digest = (heads: FleetLiveHeads["heads"], contentHash = "c"): FleetLiveHeads => ({
    storeEpoch: 1,
    digestSeq: 1,
    heads,
    overflow: 0,
    contentHash: contentHash.repeat(64),
  });

  it("keeps the summary's liveHeads through fleetMachineOfSummary, and omits them for an older host", () => {
    const heads = digest([{ threadId: "t", titleShort: "T", status: "running", providerInstanceId: "codex", activityBucket30s: 1 }]);
    expect(fleetMachineOfSummary(liveScenarioPeer(heads)).liveHeads).toEqual(heads);
    expect("liveHeads" in fleetMachineOfSummary(liveScenarioPeer(undefined))).toBe(false);
  });

  it("republishes when only the heads change and not when only readings change", () => {
    const a = digest([{ threadId: "t", titleShort: "T", status: "running", providerInstanceId: "codex", activityBucket30s: 1 }], "a");
    const b = digest([{ threadId: "t", titleShort: "T", status: "needs_you", providerInstanceId: "codex", activityBucket30s: 1 }], "b");
    const before = [fleetMachineOfSummary(liveScenarioPeer(a))];
    const reading = [fleetMachineOfSummary(liveScenarioPeer(a, "2026-12-08T00:09:00Z"))];
    // Same running/waiting counts on purpose: a status flip with unchanged totals must still republish.
    const flipped = [fleetMachineOfSummary({ ...liveScenarioPeer(b), running: 1, waiting: 0 })];
    expect(sameFleetMembers(before, reading)).toBe(true);
    expect(sameFleetMembers(before, flipped)).toBe(false);
    expect(sameFleetMembers(before, [fleetMachineOfSummary(liveScenarioPeer(undefined))])).toBe(false);
  });
});
