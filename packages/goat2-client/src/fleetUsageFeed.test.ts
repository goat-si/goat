import { describe, expect, it } from "vitest";
import type { ClientFrame, FleetMachineUsage, HostFrame } from "@goat2/contracts-rs";
import { FleetUsageFeedController, type FleetUsageFeed, type HostStatusSourceEvent } from "./fleetUsageFeed.ts";
import type { HostStatusFrame } from "./remoteCaps.ts";

type Status = HostStatusFrame | null;
type Event = HostStatusSourceEvent;
/** A stand-in for the web HostStatusFeed: replays its latest status to a new watcher synchronously. */
function fakeStatus() {
  const watchers = new Set<(status: Status, event: Event) => void>();
  let latest: { status: Status; event: Event } | null = null;
  return {
    watching: () => watchers.size,
    emit(status: Status, event: Event) {
      latest = { status, event };
      for (const cb of [...watchers]) cb(status, event);
    },
    watch(cb: (status: Status, event: Event) => void) {
      watchers.add(cb);
      if (latest) cb(latest.status, latest.event);
      return () => void watchers.delete(cb);
    },
  };
}
const hostStatus = (fields: Record<string, unknown>) => ({ type: "host_status", ...fields }) as unknown as HostStatusFrame;

const usage = (nodeId: string): FleetMachineUsage =>
  ({ machine: { nodeId, name: nodeId.toUpperCase() }, state: "online", providers: [] }) as unknown as FleetMachineUsage;

function setup() {
  const sent: ClientFrame[] = [];
  let n = 0;
  const status = fakeStatus();
  const feed = new FleetUsageFeedController((f) => void sent.push(f), (prefix) => `${prefix}-${++n}`, status);
  const seen: FleetUsageFeed[] = [];
  const subIds = () => sent.filter((f) => f.type === "subscribe_fleet_usage").map((f) => (f as { subId: string }).subId);
  const snapshot = (seq: number, machines: FleetMachineUsage[], subId = subIds().at(-1)!) =>
    feed.onFrame({ type: "fleet_usage", subId, seq, machines } as unknown as HostFrame);
  const delta = (seq: number, machines: FleetMachineUsage[]) =>
    feed.onFrame({ type: "fleet_usage_delta", subId: subIds().at(-1)!, seq, updated: machines } as unknown as HostFrame);
  return { sent, status, feed, seen, subIds, snapshot, delta, watch: () => feed.watch((f) => void seen.push(f)) };
}

describe("FleetUsageFeedController", () => {
  it("gives a new watcher the empty feed and subscribes only once host_status says the host serves it", () => {
    const t = setup();
    t.feed.onOpen();
    t.watch();
    expect(t.seen).toEqual([{ supported: null, live: false, machines: [], refusal: null }]);
    expect(t.subIds()).toEqual([]);
    t.status.emit(hostStatus({ fleetUsage: true }), "status");
    expect(t.subIds()).toEqual(["fleet-usage-1"]);
    expect(t.seen.at(-1)).toMatchObject({ supported: true, live: false });
  });

  it("reports a host without the feed as unsupported and never subscribes", () => {
    const t = setup();
    t.feed.onOpen();
    t.watch();
    t.status.emit(hostStatus({}), "status");
    expect(t.seen.at(-1)!.supported).toBe(false);
    t.status.emit(null, "error");
    expect(t.subIds()).toEqual([]);
  });

  it("goes live on a snapshot, folds deltas, and resubscribes on a seq gap keeping readings", () => {
    const t = setup();
    t.status.emit(hostStatus({ fleetUsage: true }), "status");
    t.feed.onOpen();
    t.watch();
    expect(t.subIds()).toEqual(["fleet-usage-1"]);
    t.snapshot(1, [usage("a")]);
    expect(t.seen.at(-1)).toMatchObject({ live: true, machines: [usage("a")] });
    t.delta(2, [usage("b")]);
    expect(t.seen.at(-1)!.machines.map((m) => m.machine.nodeId)).toEqual(["a", "b"]);
    t.delta(5, [usage("c")]);
    expect(t.sent.slice(-2)).toEqual([
      { type: "unsubscribe", subId: "fleet-usage-1" },
      { type: "subscribe_fleet_usage", subId: "fleet-usage-2" },
    ]);
    expect(t.seen.at(-1)).toMatchObject({ live: false });
    expect(t.seen.at(-1)!.machines).toHaveLength(2);
  });

  it("keeps readings but not liveness while disconnected", () => {
    const t = setup();
    t.status.emit(hostStatus({ fleetUsage: true }), "status");
    t.feed.onOpen();
    t.watch();
    t.snapshot(1, [usage("a")]);
    t.feed.onClosed();
    expect(t.seen.at(-1)).toMatchObject({ live: false, machines: [usage("a")] });
  });

  it("holds a refusal until the next connection", () => {
    const t = setup();
    t.status.emit(hostStatus({ fleetUsage: true }), "status");
    t.feed.onOpen();
    t.watch();
    t.feed.onFrame({ type: "error", subId: "fleet-usage-1", code: "not_available", message: "no fleet" } as unknown as HostFrame);
    expect(t.seen.at(-1)!.refusal).toBe("no fleet");
    t.status.emit(hostStatus({ fleetUsage: true }), "status");
    expect(t.subIds()).toHaveLength(1);
    t.feed.onClosed();
    t.feed.onOpen();
    expect(t.seen.at(-1)!.refusal).toBeNull();
    t.status.emit(hostStatus({ fleetUsage: true }), "status");
    expect(t.subIds()).toHaveLength(2);
  });

  it("unsubscribes, stops watching status and resets when the last watcher leaves", () => {
    const t = setup();
    t.status.emit(hostStatus({ fleetUsage: true }), "status");
    t.feed.onOpen();
    const stop = t.watch();
    t.snapshot(1, [usage("a")]);
    expect(t.status.watching()).toBe(1);
    stop();
    expect(t.sent.at(-1)).toEqual({ type: "unsubscribe", subId: "fleet-usage-1" });
    expect(t.status.watching()).toBe(0);
    const later: FleetUsageFeed[] = [];
    t.status.emit(null, "reset");
    t.feed.watch((f) => void later.push(f));
    expect(later[0]).toEqual({ supported: null, live: false, machines: [], refusal: null });
  });
});
