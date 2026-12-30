// FLEET-WIRE-3: live heads (#4502) from the fleet feed to the rows Web and Mobile list.
import type { FleetLiveHeads, FleetMachine, FleetMachineSummary } from "@goat2/contracts-rs";
import { describe, expect, it } from "vitest";
import { applyFleetSummaryFrame, createFleetSummaryState, fleetMachineOfSummary } from "./fleet.ts";
import { fleetLiveHeadRows, fleetLiveHeadsOf } from "./fleetLiveHeads.ts";
import { threadKey } from "./threadIdentity.ts";
import { LIVE_SCENARIO, LIVE_SCENARIO_LOCAL, LIVE_SCENARIO_PEER } from "./testing/fleetLiveHeadsScenario.ts";

const rowsOf = (machines: ReadonlyArray<FleetMachine>, hydrated: ReadonlyArray<string>) =>
  fleetLiveHeadRows(machines, {
    localNodeId: LIVE_SCENARIO_LOCAL.nodeId,
    hydrated: (nodeId, threadId) => nodeId === LIVE_SCENARIO_PEER.nodeId && hydrated.includes(threadId),
  });

const digest = (heads: FleetLiveHeads["heads"], contentHash = "c"): FleetLiveHeads => ({
  storeEpoch: 1,
  digestSeq: 1,
  heads,
  overflow: 0,
  contentHash: contentHash.repeat(64),
});

const peer = (liveHeads: unknown): FleetMachine =>
  fleetMachineOfSummary({ machine: LIVE_SCENARIO_PEER, state: "online", liveHeads } as FleetMachineSummary);

describe("fleet live heads (FLEET-WIRE-3)", () => {
  it("replays the shared scenario: unlinked heads list, a loaded card wins, an older host lists none", () => {
    const state = createFleetSummaryState();
    for (const step of LIVE_SCENARIO) {
      const machines = applyFleetSummaryFrame(state, step.frame)!.machines;
      const rows = rowsOf(machines, step.hydrated);
      expect(
        rows.map(({ nodeId, threadId, title, status }) => ({ nodeId, threadId, title, status })),
        step.label,
      ).toEqual(step.expected);
      for (const row of rows) {
        expect(row.key, step.label).toBe(threadKey(row.threadId, { nodeId: row.nodeId }));
        expect(row.machine, step.label).toEqual(LIVE_SCENARIO_PEER);
      }
    }
  });

  it("lists no heads of a peer switched Off here (#4778), and lists them again once it is On", () => {
    const head = { threadId: "t", titleShort: "T", status: "running", providerInstanceId: "codex", activityBucket30s: 1 };
    const online = peer(digest([head as never]));
    const switched = (enabled: boolean): FleetMachine => ({ ...online, status: { ...online.status, enabled } });
    expect(rowsOf([switched(false)], [])).toEqual([]);
    expect(rowsOf([switched(true)], []).map((row) => row.threadId)).toEqual(["t"]);
  });

  it("takes a digest whole or not at all", () => {
    const good = { threadId: "t", titleShort: "T", status: "running", providerInstanceId: "codex", activityBucket30s: 1 };
    expect(fleetLiveHeadsOf({ liveHeads: digest([good as never]) })).toBeDefined();
    for (const bad of [
      { ...good, status: "idle" },
      { ...good, threadId: "" },
      { ...good, activityBucket30s: -1 },
      { ...good, titleShort: 3 },
      { ...good, parentThreadId: 5 },
    ]) {
      expect(fleetLiveHeadsOf({ liveHeads: digest([good as never, bad as never]) }), JSON.stringify(bad)).toBeUndefined();
      expect("liveHeads" in peer(digest([bad as never])), JSON.stringify(bad)).toBe(false);
    }
    expect(fleetLiveHeadsOf({ liveHeads: { ...digest([]), heads: "nope" } })).toBeUndefined();
    expect(fleetLiveHeadsOf({ liveHeads: { ...digest([]), contentHash: 1 } })).toBeUndefined();
    expect(fleetLiveHeadsOf({})).toBeUndefined();
  });

  it("never lists this machine's own heads, nor a cached peer's", () => {
    const heads = digest([{ threadId: "t", titleShort: "T", status: "running", providerInstanceId: "codex", activityBucket30s: 1 }]);
    const local: FleetMachine = { status: { machine: LIVE_SCENARIO_LOCAL, state: "online" }, liveHeads: heads };
    const cached: FleetMachine = { ...peer(heads), cached: true };
    expect(fleetLiveHeadRows([local, cached], { localNodeId: LIVE_SCENARIO_LOCAL.nodeId, hydrated: () => false })).toEqual([]);
  });
});
