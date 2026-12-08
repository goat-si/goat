// FLEET-WIRE-3 (#4502): Mobile's Home lists an unlinked busy machine's running and needs-you threads from its live
// heads, opened as the remote thread a loaded shell would be, and never twice once that shell has loaded.
import { applyFleetSummaryFrame, createFleetSummaryState, encodeRemoteMachineThreadId } from "@goat2/client";
import type { MobileFleetSnapshot } from "@goat/client-runtime/goat2/fleet-interest";
import { LIVE_SCENARIO, LIVE_SCENARIO_LOCAL, LIVE_SCENARIO_PEER, liveScenarioPeer } from "@goat2/client/testing/fleetLiveHeads";
import { EnvironmentId, ThreadId } from "@goat/contracts";
import { describe, expect, it } from "vite-plus/test";

import { mobileLiveHeadRows } from "./fleetLiveHeads";
import { remoteMachineKey } from "./threadMachine";

const HUB = EnvironmentId.make("env-hub");
const shell = (environmentId: EnvironmentId, id: string) => ({ environmentId, id: ThreadId.make(id) });
const peerShell = (threadId: string) => shell(HUB, encodeRemoteMachineThreadId(LIVE_SCENARIO_PEER.nodeId, threadId));

describe("mobileLiveHeadRows", () => {
  it("replays the shared scenario as remote thread refs, a loaded shell winning over its head", () => {
    const state = createFleetSummaryState();
    for (const step of LIVE_SCENARIO) {
      const snapshot: MobileFleetSnapshot = {
        environmentId: HUB,
        localNodeId: LIVE_SCENARIO_LOCAL.nodeId,
        machines: applyFleetSummaryFrame(state, step.frame)!.machines,
      };
      const rows = mobileLiveHeadRows([snapshot], step.hydrated.map(peerShell), null);
      expect(
        rows.map(({ nodeId, threadId, title, status }) => ({ nodeId, threadId, title, status })),
        step.label,
      ).toEqual(step.expected);
      for (const row of rows) {
        expect(row.environmentId, step.label).toBe(HUB);
        expect(row.id, step.label).toBe(encodeRemoteMachineThreadId(row.nodeId, row.threadId));
      }
    }
  });

  const peerSnapshot = (environmentId: EnvironmentId, localNodeId: string): MobileFleetSnapshot => ({
    environmentId,
    localNodeId,
    machines: applyFleetSummaryFrame(createFleetSummaryState(), LIVE_SCENARIO[0]!.frame)!.machines,
  });

  it("lists a peer two paired hubs both relay once, through the first hub", () => {
    const other = EnvironmentId.make("env-other");
    const rows = mobileLiveHeadRows([peerSnapshot(HUB, LIVE_SCENARIO_LOCAL.nodeId), peerSnapshot(other, "other-node")], [], null);
    expect(rows.map((row) => [row.environmentId, row.threadId])).toEqual([
      [HUB, "t-ask"],
      [HUB, "t-build"],
    ]);
  });

  it("picks for each peer the first hub that the filter keeps and that holds its heads, and dedups loaded threads across hubs", () => {
    const other = EnvironmentId.make("env-other");
    const a = peerSnapshot(HUB, LIVE_SCENARIO_LOCAL.nodeId);
    const b = peerSnapshot(other, "other-node");
    // Selecting the peer through hub B lists it through B, though hub A relays it too.
    expect(mobileLiveHeadRows([a, b], [], remoteMachineKey(other, LIVE_SCENARIO_PEER.nodeId)).map((row) => row.environmentId)).toEqual([other, other]);
    // Hub A holds no heads for the peer (an older hub): hub B's heads list.
    const bare: MobileFleetSnapshot = { ...a, machines: a.machines.map((m) => ({ ...m, liveHeads: undefined })) };
    expect(mobileLiveHeadRows([bare, b], [], null).map((row) => [row.environmentId, row.threadId])).toEqual([
      [other, "t-ask"],
      [other, "t-build"],
    ]);
    // A shell loaded through hub B hides the head hub A would list.
    const loadedViaB = [{ environmentId: other, id: encodeRemoteMachineThreadId(LIVE_SCENARIO_PEER.nodeId, "t-ask") }];
    expect(mobileLiveHeadRows([a, b], loadedViaB, null).map((row) => row.threadId)).toEqual(["t-build"]);
  });

  it("never lists a machine the phone is paired with directly: its threads load as its own shells", () => {
    const direct = EnvironmentId.make("env-direct");
    const rows = mobileLiveHeadRows([peerSnapshot(HUB, LIVE_SCENARIO_LOCAL.nodeId), peerSnapshot(direct, LIVE_SCENARIO_PEER.nodeId)], [], null);
    expect(rows).toEqual([]);
  });

  it("follows the machine filter: the peer's own key or its hub shows it, another machine hides it", () => {
    const snapshot = peerSnapshot(HUB, LIVE_SCENARIO_LOCAL.nodeId);
    expect(mobileLiveHeadRows([snapshot], [], remoteMachineKey(HUB, LIVE_SCENARIO_PEER.nodeId))).toHaveLength(2);
    expect(mobileLiveHeadRows([snapshot], [], HUB)).toHaveLength(2);
    expect(mobileLiveHeadRows([snapshot], [], remoteMachineKey(HUB, "someone-else"))).toEqual([]);
    expect(mobileLiveHeadRows([snapshot], [], EnvironmentId.make("env-unrelated"))).toEqual([]);
  });

  it("lists nothing for a host before #4502", () => {
    const machines = applyFleetSummaryFrame(createFleetSummaryState(), {
      type: "fleet_summary",
      machines: [{ machine: LIVE_SCENARIO_LOCAL, state: "online" }, liveScenarioPeer(undefined)],
    })!.machines;
    expect(mobileLiveHeadRows([{ environmentId: HUB, localNodeId: LIVE_SCENARIO_LOCAL.nodeId, machines }], [], null)).toEqual([]);
  });
});
