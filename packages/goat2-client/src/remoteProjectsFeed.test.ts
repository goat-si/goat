import { describe, expect, it } from "vitest";
import type { ClientFrame, HostFrame, MachineRef } from "@goat2/contracts-rs";
import type { HostStatusSourceEvent } from "./fleetUsageFeed.ts";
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

const studio: MachineRef = { nodeId: "node-studio", name: "Studio" } as MachineRef;
const mini: MachineRef = { nodeId: "node-mini", name: "  " } as MachineRef;

function setup() {
  const sent: ClientFrame[] = [];
  let n = 0;
  const status = fakeStatus();
  const feed = new RemoteProjectsFeedController((f) => void sent.push(f), (prefix) => `${prefix}-${++n}`, status);
  const subs = () => sent.filter((f) => f.type === "subscribe_projects") as Array<{ subId: string; machine: MachineRef }>;
  const watch = (machine: MachineRef) => {
    const seen: MachineProjectsFeed[] = [];
    const stop = feed.watch(machine, (f) => void seen.push(f));
    return { seen, stop };
  };
  return { sent, status, feed, subs, watch };
}

describe("RemoteProjectsFeedController", () => {
  it("maps remote_outdated to outdated and other errors to refused, held until the next connection", () => {
    const t = setup();
    t.status.emit(hostStatus({ remoteProjects: true }), "status");
    t.feed.onOpen();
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
    const t = setup();
    t.status.emit(hostStatus({ remoteProjects: true }), "status");
    t.feed.onOpen();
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
