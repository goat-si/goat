// FLEET-WIRE-3: live heads (#4502) from the fleet feed to the rows Web and Mobile list.
import type { FleetLiveHeads, FleetMachine, FleetMachineSummary } from "@goat2/contracts-rs";
import { describe, expect, it } from "vitest";
import { applyFleetSummaryFrame, createFleetSummaryState, fleetMachineOfSummary } from "./fleet.ts";
import { fleetLiveHeadRows, fleetLiveHeadsOf, keepFleetLiveHeadRows } from "./fleetLiveHeads.ts";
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

  it("lists nothing when the feed does not say which machine is this one", () => {
    const machines = [peer(digest([{ threadId: "t", titleShort: "T", status: "running", providerInstanceId: "codex", activityBucket30s: 1 }]))];
    expect(fleetLiveHeadRows(machines, { localNodeId: null, hydrated: () => false })).toEqual([]);
  });

  it("never lists this machine's own heads, nor a cached peer's", () => {
    const heads = digest([{ threadId: "t", titleShort: "T", status: "running", providerInstanceId: "codex", activityBucket30s: 1 }]);
    const local: FleetMachine = { status: { machine: LIVE_SCENARIO_LOCAL, state: "online" }, liveHeads: heads };
    const cached: FleetMachine = { ...peer(heads), cached: true };
    expect(fleetLiveHeadRows([local, cached], { localNodeId: LIVE_SCENARIO_LOCAL.nodeId, hydrated: () => false })).toEqual([]);
  });

  it("lifts a folded child's request onto its parent row and survives a parent cycle", () => {
    const machines = [
      peer(
        digest([
          { threadId: "p", titleShort: "Parent", status: "running", providerInstanceId: "codex", activityBucket30s: 5 },
          { threadId: "c", titleShort: "Child", status: "needs_you", providerInstanceId: "codex", activityBucket30s: 9, parentThreadId: "p", needsYouKind: "user_input" },
          { threadId: "x", titleShort: "X", status: "running", providerInstanceId: "codex", activityBucket30s: 1, parentThreadId: "y" },
          { threadId: "y", titleShort: "Y", status: "running", providerInstanceId: "codex", activityBucket30s: 1, parentThreadId: "x" },
        ]),
      ),
    ];
    const rows = fleetLiveHeadRows(machines, { localNodeId: LIVE_SCENARIO_LOCAL.nodeId, hydrated: () => false });
    expect(rows.map((row) => [row.threadId, row.status, row.foldedChildren, row.activityBucket30s])).toEqual([
      ["p", "needs_you", 1, 9],
      ["x", "running", 0, 1],
      ["y", "running", 0, 1],
    ]);
  });

  it("checks loaded cards before folding: a loaded child never lists twice, a loaded parent never hides its child's request", () => {
    const machines = [
      peer(
        digest([
          { threadId: "p", titleShort: "Parent", status: "running", providerInstanceId: "codex", activityBucket30s: 5 },
          { threadId: "c", titleShort: "Child", status: "needs_you", providerInstanceId: "codex", activityBucket30s: 6, parentThreadId: "p" },
        ]),
      ),
    ];
    const rows = (loaded: ReadonlyArray<string>) =>
      fleetLiveHeadRows(machines, { localNodeId: LIVE_SCENARIO_LOCAL.nodeId, hydrated: (_, id) => loaded.includes(id) }).map(
        (row) => [row.threadId, row.status, row.foldedChildren],
      );
    expect(rows([])).toEqual([["p", "needs_you", 1]]);
    // The child's card is loaded: the parent lists alone and does not take the child's request.
    expect(rows(["c"])).toEqual([["p", "running", 0]]);
    // The parent's card is loaded: the child's request keeps a row of its own.
    expect(rows(["p"])).toEqual([["c", "needs_you", 0]]);
    expect(rows(["p", "c"])).toEqual([]);
  });

  it("keeps the previous rows' identity while nothing a row shows changed", () => {
    const state = createFleetSummaryState();
    const [first, reading] = LIVE_SCENARIO;
    const before = rowsOf(applyFleetSummaryFrame(state, first!.frame)!.machines, []);
    const after = rowsOf(applyFleetSummaryFrame(state, reading!.frame)!.machines, []);
    expect(after).not.toBe(before);
    expect(keepFleetLiveHeadRows(before, after)).toBe(before);
    const linked = rowsOf(applyFleetSummaryFrame(state, reading!.frame)!.machines, ["t-build"]);
    expect(keepFleetLiveHeadRows(before, linked)).toBe(linked);
  });
});
