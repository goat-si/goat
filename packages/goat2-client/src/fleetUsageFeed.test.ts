import { describe, expect, it } from "vitest";
import type { ClientFrame, FleetMachineUsage, HostFrame, MachineRef } from "@goat2/contracts-rs";
import { FleetUsageFeedController, type FleetUsageFeed, type HostStatusSourceEvent } from "./fleetUsageFeed.ts";
import type { HostStatusFrame } from "./remoteCaps.ts";
import { RemoteProjectsFeedController, type MachineProjectsFeed } from "./remoteProjectsFeed.ts";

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

function feedSource() {
  const sent: ClientFrame[] = [];
  let n = 0;
  return {
    sent,
    status: fakeStatus(),
    send: (frame: ClientFrame) => { sent.push(frame); },
    nextId: (prefix: string) => `${prefix}-${++n}`,
  };
}

function usageSetup() {
  const { sent, status, send, nextId } = feedSource();
  const feed = new FleetUsageFeedController(send, nextId, status);
  const seen: FleetUsageFeed[] = [];
  const subIds = () => sent.filter((f) => f.type === "subscribe_fleet_usage").map((f) => (f as { subId: string }).subId);
  const snapshot = (seq: number, machines: FleetMachineUsage[], subId = subIds().at(-1)!) =>
    feed.onFrame({ type: "fleet_usage", subId, seq, machines } as unknown as HostFrame);
  const delta = (seq: number, machines: FleetMachineUsage[]) =>
    feed.onFrame({ type: "fleet_usage_delta", subId: subIds().at(-1)!, seq, updated: machines } as unknown as HostFrame);
  status.emit(hostStatus({ fleetUsage: true }), "status");
  feed.onOpen();
  return { sent, status, feed, seen, subIds, snapshot, delta, watch: () => feed.watch((f) => void seen.push(f)) };
}

describe("FleetUsageFeedController", () => {
  it("keeps readings but not liveness while disconnected", () => {
    const t = usageSetup();
    t.watch();
    t.snapshot(1, [usage("a")]);
    t.feed.onClosed();
    expect(t.seen.at(-1)).toMatchObject({ live: false, machines: [usage("a")] });
  });

  it("holds a refusal until the next connection", () => {
    const t = usageSetup();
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
    const t = usageSetup();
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

const studio: MachineRef = { nodeId: "node-studio", name: "Studio" } as MachineRef;
const mini: MachineRef = { nodeId: "node-mini", name: "  " } as MachineRef;

function projectsSetup() {
  const { sent, status, send, nextId } = feedSource();
  const feed = new RemoteProjectsFeedController(send, nextId, status);
  const subs = () => sent.filter((f) => f.type === "subscribe_projects") as Array<{ subId: string; machine: MachineRef }>;
  const watch = (machine: MachineRef) => {
    const seen: MachineProjectsFeed[] = [];
    const stop = feed.watch(machine, (f) => void seen.push(f));
    return { seen, stop };
  };
  status.emit(hostStatus({ remoteProjects: true }), "status");
  feed.onOpen();
  return { sent, status, feed, subs, watch };
}

describe("RemoteProjectsFeedController", () => {
  it("maps remote_outdated to outdated and other errors to refused, held until the next connection", () => {
    const t = projectsSetup();
    const a = t.watch(studio);
    const b = t.watch(mini);
    t.feed.onFrame({ type: "error", subId: "machine-projects-1", code: "remote_outdated", message: "" } as unknown as HostFrame);
    t.feed.onFrame({ type: "error", subId: "machine-projects-2", code: "unreachable", message: "owner offline" } as unknown as HostFrame);
    expect(a.seen.at(-1)).toEqual({ state: "outdated", projects: [], unavailable: "remote_outdated" });
    expect(b.seen.at(-1)).toEqual({ state: "refused", projects: [], unavailable: "owner offline" });
    t.status.emit(hostStatus({ remoteProjects: true }), "status");
    expect(t.subs()).toHaveLength(2);
    t.feed.onClosed();
    t.feed.onOpen();
    t.status.emit(hostStatus({ remoteProjects: true }), "status");
    expect(t.subs()).toHaveLength(4);
  });

  it("unsubscribes a machine with its last watcher and stops watching status with the last machine", () => {
    const t = projectsSetup();
    const a = t.watch(studio);
    const b = t.watch(mini);
    a.stop();
    expect(t.sent.at(-1)).toEqual({ type: "unsubscribe", subId: "machine-projects-1" });
    expect(t.status.watching()).toBe(1);
    b.stop();
    expect(t.status.watching()).toBe(0);
    const again = t.watch(studio);
    expect(again.seen).toEqual([{ state: "pending", projects: [], unavailable: null }]);
    expect(t.subs().at(-1)).toEqual({ type: "subscribe_projects", subId: "machine-projects-3", machine: studio });
  });
});
