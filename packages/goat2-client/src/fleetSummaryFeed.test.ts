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
  it("subscribes via subscribe_fleet_summary, folds fleet_summary + fleet_delta, and unsubscribes when last watcher leaves", () => {
    const { sent, seen, feed, stop: stop1, deliver } = setup();
    const stop2 = feed.watch(() => {});
    expect(sent).toEqual([{ type: "subscribe_fleet_summary", subId: "fleet-summary-1" }]);

    const subId = "fleet-summary-1";
    expect(deliver({
      type: "fleet_summary", subId, seq: 1, alertCount: 0, homeNodeId: "node-a",
      machines: [{ machine: { nodeId: "node-a", name: "Studio" }, state: "online", running: 1, waiting: 0 }],
    })).toBe(true);

    expect(seen).toHaveLength(1);
    expect(seen[0]?.snapshot?.machines.map((m) => m.status.machine.name)).toEqual(["Studio"]);
    expect(seen[0]?.snapshot?.home?.nodeId).toBe("node-a");

    expect(deliver({
      type: "fleet_delta", subId, seq: 2,
      updated: [{ machine: { nodeId: "node-b", name: "Mini" }, state: "online", path: "direct", running: 2, waiting: 1 }],
    })).toBe(true);

    expect(seen).toHaveLength(2);
    expect(seen[1]?.snapshot?.machines.map((m) => m.status.machine.nodeId)).toEqual(["node-a", "node-b"]);

    expect(deliver({ type: "fleet_delta", subId, seq: 9, updated: [] })).toBe(true);
    expect(sent.slice(1)).toEqual([
      { type: "unsubscribe", subId: "fleet-summary-1" },
      { type: "subscribe_fleet_summary", subId: "fleet-summary-2" },
    ]);

    stop1();
    expect(sent).toHaveLength(3);
    stop2();
    expect(sent[3]).toEqual({ type: "unsubscribe", subId: "fleet-summary-2" });
  });

  it("falls back to subscribe_fleet when an older host refuses subscribe_fleet_summary with bad_frame or unknown_frame", () => {
    const { sent, seen, stop, deliver } = setup();
    expect(sent[0]).toEqual({ type: "subscribe_fleet_summary", subId: "fleet-summary-1" });

    expect(deliver({ type: "error", code: "bad_frame", message: "unknown variant `subscribe_fleet_summary`" })).toBe(true);

    expect(sent[1]).toEqual({ type: "subscribe_fleet", subId: "fleet-summary-fallback-2" });

    expect(deliver({
      type: "fleet", subId: "fleet-summary-fallback-2",
      snapshot: { machines: [{ status: { machine: { nodeId: "node-old", name: "OldHost" }, state: "online" } }] },
    })).toBe(true);

    expect(seen).toHaveLength(1);
    expect(seen[0]?.snapshot?.machines[0]?.status.machine.name).toBe("OldHost");
    stop();
  });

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
