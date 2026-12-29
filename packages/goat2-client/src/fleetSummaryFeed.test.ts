import { describe, expect, it } from "vitest";
import type { ClientFrame, HostFrame } from "@goat2/contracts-rs";
import type { FleetFeed } from "./clientSharedTypes.ts";
import { createMachineCounterStore } from "./fleetCounters.ts";
import { FleetSummaryFeedController } from "./fleetSummaryFeed.ts";

describe("FleetSummaryFeedController", () => {
  it("subscribes via subscribe_fleet_summary, folds fleet_summary + fleet_delta, and unsubscribes when last watcher leaves", () => {
    const sent: ClientFrame[] = [];
    let nextId = 0;
    const feed = new FleetSummaryFeedController(
      (frame) => sent.push(frame),
      (prefix) => `${prefix}-${++nextId}`,
      createMachineCounterStore(),
      () => 1_000,
    );
    feed.onOpen();

    const seen: FleetFeed[] = [];
    const stop1 = feed.watch((f) => seen.push(f));
    const stop2 = feed.watch(() => {});
    expect(sent).toEqual([{ type: "subscribe_fleet_summary", subId: "fleet-summary-1" }]);

    expect(
      feed.onFrame({
        type: "fleet_summary",
        subId: "fleet-summary-1",
        seq: 1,
        alertCount: 0,
        homeNodeId: "node-a",
        machines: [
          { machine: { nodeId: "node-a", name: "Studio" }, state: "online", running: 1, waiting: 0 },
        ],
      } as unknown as HostFrame),
    ).toBe(true);

    expect(seen).toHaveLength(1);
    expect(seen[0]?.snapshot?.machines.map((m) => m.status.machine.name)).toEqual(["Studio"]);
    expect(seen[0]?.snapshot?.home?.nodeId).toBe("node-a");

    expect(
      feed.onFrame({
        type: "fleet_delta",
        subId: "fleet-summary-1",
        seq: 2,
        updated: [
          { machine: { nodeId: "node-b", name: "Mini" }, state: "online", path: "direct", running: 2, waiting: 1 },
        ],
      } as unknown as HostFrame),
    ).toBe(true);

    expect(seen).toHaveLength(2);
    expect(seen[1]?.snapshot?.machines.map((m) => m.status.machine.nodeId)).toEqual(["node-a", "node-b"]);

    // Seq gap triggers clean resubscribe.
    expect(
      feed.onFrame({
        type: "fleet_delta",
        subId: "fleet-summary-1",
        seq: 9,
        updated: [],
      } as unknown as HostFrame),
    ).toBe(true);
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
    const sent: ClientFrame[] = [];
    let nextId = 0;
    const feed = new FleetSummaryFeedController(
      (frame) => sent.push(frame),
      (prefix) => `${prefix}-${++nextId}`,
      createMachineCounterStore(),
      () => 1_000,
    );
    feed.onOpen();

    const seen: FleetFeed[] = [];
    const stop = feed.watch((f) => seen.push(f));
    expect(sent[0]).toEqual({ type: "subscribe_fleet_summary", subId: "fleet-summary-1" });

    // Older host returns unscoped bad_frame naming subscribe_fleet_summary.
    expect(
      feed.onFrame({
        type: "error",
        code: "bad_frame",
        message: "unknown variant `subscribe_fleet_summary`",
      } as unknown as HostFrame),
    ).toBe(true);

    expect(sent[1]).toEqual({ type: "subscribe_fleet", subId: "fleet-summary-fallback-2" });

    expect(
      feed.onFrame({
        type: "fleet",
        subId: "fleet-summary-fallback-2",
        snapshot: {
          machines: [{ status: { machine: { nodeId: "node-old", name: "OldHost" }, state: "online" } }],
        },
      } as unknown as HostFrame),
    ).toBe(true);

    expect(seen).toHaveLength(1);
    expect(seen[0]?.snapshot?.machines[0]?.status.machine.name).toBe("OldHost");
    stop();
  });

  it("purges cached fleet summary on onRefusal and on subscription access-denial errors (P1-01.5)", () => {
    const sent: ClientFrame[] = [];
    let nextId = 0;
    const feed = new FleetSummaryFeedController(
      (frame) => sent.push(frame),
      (prefix) => `${prefix}-${++nextId}`,
      createMachineCounterStore(),
      () => 1_000,
    );
    feed.onOpen();

    const seen: FleetFeed[] = [];
    const stop = feed.watch((f) => seen.push(f));
    feed.onFrame({
      type: "fleet_summary",
      subId: "fleet-summary-1",
      seq: 1,
      alertCount: 0,
      machines: [{ machine: { nodeId: "node-a", name: "SecretStudio" }, state: "online" }],
    } as unknown as HostFrame);
    expect(seen.at(-1)?.snapshot?.machines).toHaveLength(1);

    // Subscription access denial must drop cached snapshot immediately (not retain pre-denial history).
    feed.onFrame({
      type: "error",
      subId: "fleet-summary-1",
      code: "permission_denied",
      message: "forbidden",
    } as unknown as HostFrame);
    expect(seen.at(-1)).toEqual({ snapshot: null, unavailable: "forbidden" });

    // A later watcher after refusal/denial must never receive pre-refusal machines.
    const lateSeen: FleetFeed[] = [];
    const stopLate = feed.watch((f) => lateSeen.push(f));
    expect(lateSeen).toEqual([{ snapshot: null, unavailable: "forbidden" }]);
    stopLate();

    // Reopen, populate again, then trigger transport-level onRefusal -> clears snapshot for current and future watchers.
    feed.onOpen();
    feed.onFrame({
      type: "fleet_summary",
      subId: "fleet-summary-2",
      seq: 1,
      alertCount: 0,
      machines: [{ machine: { nodeId: "node-b", name: "SecretMini" }, state: "online" }],
    } as unknown as HostFrame);
    expect(seen.at(-1)?.snapshot?.machines).toHaveLength(1);

    feed.onRefusal("authentication");
    expect(seen.at(-1)).toEqual({ snapshot: null, unavailable: "authentication" });
    const postRefusal: FleetFeed[] = [];
    const stopPost = feed.watch((f) => postRefusal.push(f));
    expect(postRefusal).toEqual([{ snapshot: null, unavailable: "authentication" }]);
    stopPost();
    stop();
  });
});
