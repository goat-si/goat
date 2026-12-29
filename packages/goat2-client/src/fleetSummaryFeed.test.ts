import { describe, expect, it } from "vitest";
import type { ClientFrame, HostFrame } from "@goat2/contracts-rs";
import type { FleetFeed } from "./clientSharedTypes.ts";
import { createMachineCounterStore } from "./fleetCounters.ts";
import { FleetSummaryFeedController } from "./fleetSummaryFeed.ts";

function setup() {
  const sent: ClientFrame[] = [];
  const seen: FleetFeed[] = [];
  let nextId = 0;
  const feed = new FleetSummaryFeedController(
    (frame) => sent.push(frame),
    (prefix) => prefix + "-" + ++nextId,
    createMachineCounterStore(),
    () => 1_000,
  );
  feed.onOpen();
  const stop = feed.watch((f) => seen.push(f));
  const deliver = (frame: Record<string, unknown>) => feed.onFrame(frame as unknown as HostFrame);
  return { sent, seen, feed, stop, deliver };
}

describe("FleetSummaryFeedController", () => {
  it("purges cached fleet summary on onRefusal and on subscription access-denial errors (P1-01.5)", () => {
    const { seen, feed, stop, deliver } = setup();
    const populate = (subId: string, nodeId: string, name: string) => deliver({
      type: "fleet_summary", subId, seq: 1, alertCount: 0, machines: [{ machine: { nodeId, name }, state: "online" }],
    });
    const expectCleared = (unavailable: string) => {
      const expected = { snapshot: null, unavailable };
      expect(seen.at(-1)).toEqual(expected);
      const late: FleetFeed[] = [];
      const release = feed.watch((f) => late.push(f));
      expect(late).toEqual([expected]);
      release();
    };

    populate("fleet-summary-1", "node-a", "SecretStudio");
    expect(seen.at(-1)?.snapshot?.machines).toHaveLength(1);

    deliver({ type: "error", subId: "fleet-summary-1", code: "permission_denied", message: "forbidden" });
    expectCleared("forbidden");

    feed.onOpen();
    populate("fleet-summary-2", "node-b", "SecretMini");
    expect(seen.at(-1)?.snapshot?.machines).toHaveLength(1);
    feed.onRefusal("authentication");
    expectCleared("authentication");
    stop();
  });
});
