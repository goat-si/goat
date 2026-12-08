// FLEET-WIRE-1 (#4495): HostClient orders the fleet feed's ThreadCounters before it publishes a snapshot.
import { applyFleetSummaryFrame, createFleetSummaryState } from "@goat2/client";
import { COUNTER_SCENARIO, COUNTER_SCENARIO_PEER } from "@goat2/client/testing/fleetCounters";
import { describe, expect, it } from "vitest";
import { setup, tick } from "./client.test-utils.ts";

describe("fleet feed counter order (FLEET-WIRE-1, #4495)", () => {
  it("publishes each machine's ThreadCounters in (storeEpoch, counterSeq) order", async () => {
    const { client, fake } = setup();
    await tick(5);
    const seen: Array<{ snapshot: { machines: ReadonlyArray<{ status: { machine: { nodeId: string } }; work?: { counters?: unknown } }> } | null }> = [];
    const stop = client.watchFleet((feed) => seen.push(feed as never));
    await tick(5);
    const hidden = fake as unknown as { fleetSubs: Set<string>; emit: (f: unknown) => void };
    const [subId] = [...hidden.fleetSubs];
    const state = createFleetSummaryState();
    for (const step of COUNTER_SCENARIO) {
      hidden.emit({ type: "fleet", subId, snapshot: { machines: applyFleetSummaryFrame(state, step.frame)!.machines, alerts: [] } });
      await tick(5);
      const peer = seen.at(-1)?.snapshot?.machines.find((m) => m.status.machine.nodeId === COUNTER_SCENARIO_PEER.nodeId);
      expect(peer?.work?.counters, step.label).toEqual(step.expected);
    }
    stop();
  });
});
