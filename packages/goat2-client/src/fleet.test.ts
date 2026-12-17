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
    expect(empty).toEqual({ answered: true, machines: [], homeNodeId: null });
  });

  it("retains Home until a delta clears it or a fresh summary replaces it", () => {
    const state = createFleetSummaryState();
    const first = applyFleetSummaryFrame(state, { type: "fleet_summary", machines: [summary("a")], homeNodeId: "a" });
    expect(first?.homeNodeId).toBe("a");
    expect(applyFleetSummaryFrame(state, { type: "fleet_delta" })?.homeNodeId).toBe("a");
    expect(applyFleetSummaryFrame(state, { type: "fleet_delta", homeNodeId: null })?.homeNodeId).toBeNull();
    expect(applyFleetSummaryFrame(state, { type: "fleet_delta", homeNodeId: "b" })?.homeNodeId).toBe("b");
    expect(applyFleetSummaryFrame(state, { type: "fleet_summary", machines: [] })?.homeNodeId).toBeNull();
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

  it("keeps every machine a fleet_delta does not name as the same object: 100 deltas over 25 machines make at most 100 new ones", () => {
    const state = createFleetSummaryState();
    const node = (n: number) => `m${String(n).padStart(2, "0")}`;
    const fleet = Array.from({ length: 25 }, (_, n) => summary(node(n), n < 15 ? "online" : "offline", { running: 0, waiting: 0 }));
    let previous = applyFleetSummaryFrame(state, { type: "fleet_summary", machines: fleet })!.machines;
    let fresh = 0;
    let kept = 0;
    for (let tick = 0; tick < 100; tick++) {
      const target = tick % 15;
      const update = summary(node(target), "online", { running: (tick % 3) + 1, waiting: 0 });
      const next = applyFleetSummaryFrame(state, { type: "fleet_delta", updated: [update] })!;
      expect(next.answered).toBe(false);
      expect(next.machines).not.toBe(previous);
      expect(next.machines).toHaveLength(25);
      for (let i = 0; i < next.machines.length; i++) {
        if (next.machines[i] === previous[i]) kept += 1;
        else fresh += 1;
        // Only the named machine is a new object, and it is the projection of the delta's summary.
        expect(next.machines[i] === previous[i]).toBe(i !== target);
      }
      expect(next.machines[target]).toEqual(fleetMachineOfSummary(update));
      expect(state.byNode.get(node(target))).toBe(update);
      previous = next.machines;
    }
    expect(fresh + kept).toBe(2_500);
    expect(fresh).toBeLessThanOrEqual(100);
    expect(kept).toBe(2_400);
    // The cached list is what a full projection of the summaries gives.
    const sorted = [...state.byNode.values()].sort((a, b) => (a.machine.nodeId < b.machine.nodeId ? -1 : 1));
    expect(previous).toEqual(sorted.map(fleetMachineOfSummary));
  });

  it("keeps untouched machines across added, removed and empty deltas, and sorts an added machine into place", () => {
    const state = createFleetSummaryState();
    const first = applyFleetSummaryFrame(state, { type: "fleet_summary", machines: [summary("d"), summary("b"), summary("f")] })!.machines;
    const [b, d, f] = first;
    expect(first.map((m) => m.status.machine.nodeId)).toEqual(["b", "d", "f"]);

    // Nothing named: a new list (the delta still publishes) of the same three objects.
    const empty = applyFleetSummaryFrame(state, { type: "fleet_delta" })!.machines;
    expect(empty).not.toBe(first);
    expect(empty.every((m, i) => m === first[i])).toBe(true);

    // A new machine sorts between the others (code-unit order, so "B" comes first); the others keep their objects.
    const added = applyFleetSummaryFrame(state, { type: "fleet_delta", updated: [summary("e"), summary("B")] })!.machines;
    expect(added.map((m) => m.status.machine.nodeId)).toEqual(["B", "b", "d", "e", "f"]);
    expect([added[1], added[2], added[4]]).toEqual([b, d, f]);
    expect(added[1]).toBe(b);
    expect(added[2]).toBe(d);
    expect(added[4]).toBe(f);

    // A removal drops only that machine; an unknown id changes nothing.
    const removed = applyFleetSummaryFrame(state, { type: "fleet_delta", removed: ["d", "never-seen"] })!.machines;
    expect(removed.map((m) => m.status.machine.nodeId)).toEqual(["B", "b", "e", "f"]);
    expect(removed.every((m) => added.includes(m))).toBe(true);
    expect([...state.byNode.keys()].sort()).toEqual(["B", "b", "e", "f"]);

    // Update and removal in one delta: updated runs first, removed wins, and the update of a kept machine lands.
    const mixed = applyFleetSummaryFrame(state, {
      type: "fleet_delta",
      updated: [summary("e", "offline"), summary("b", "offline"), summary("z")],
      removed: ["e", "z"],
    })!.machines;
    expect(mixed.map((m) => [m.status.machine.nodeId, m.status.state])).toEqual([["B", "online"], ["b", "offline"], ["f", "online"]]);
    expect(mixed[0]).toBe(removed[0]);
    expect(mixed[1]).not.toBe(b);
    expect(mixed[2]).toBe(f);

    // A summary frame starts over: a removed machine that comes back is listed once, in order.
    const reset = applyFleetSummaryFrame(state, { type: "fleet_summary", machines: [summary("f"), summary("d"), summary("d", "offline")] })!;
    expect(reset.answered).toBe(true);
    expect(reset.machines.map((m) => [m.status.machine.nodeId, m.status.state])).toEqual([["d", "offline"], ["f", "online"]]);
    expect(applyFleetSummaryFrame(state, { type: "fleet_delta" })!.machines.every((m, i) => m === reset.machines[i])).toBe(true);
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
