import { describe, expect, it } from "vitest";
import type { ClientFrame, HostFrame, MachineRef, Project } from "@goat2/contracts-rs";
import type { HostStatusSourceEvent } from "./fleetUsageFeed.ts";
import type { HostStatusFrame } from "./remoteCaps.ts";
import { RemoteProjectsFeedController, hostOutdatedMessage, type MachineProjectsFeed } from "./remoteProjectsFeed.ts";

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
const project = (id: string) => ({ id }) as unknown as Project;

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
  it("starts pending and subscribes per machine once the connected host routes remote projects", () => {
    const t = setup();
    t.feed.onOpen();
    const a = t.watch(studio);
    expect(a.seen).toEqual([{ state: "pending", projects: [], unavailable: null }]);
    t.status.emit(hostStatus({ remoteProjects: true }), "status");
    t.watch(studio);
    t.watch(mini);
    expect(t.subs()).toEqual([
      { type: "subscribe_projects", subId: "machine-projects-1", machine: studio },
      { type: "subscribe_projects", subId: "machine-projects-2", machine: mini },
    ]);
  });

  it("publishes the owner's list as live", () => {
    const t = setup();
    t.status.emit(hostStatus({ remoteProjects: true }), "status");
    t.feed.onOpen();
    const a = t.watch(studio);
    expect(t.feed.onFrame({ type: "projects", subId: "machine-projects-1", projects: [project("p")] } as unknown as HostFrame)).toBe(true);
    expect(a.seen.at(-1)).toEqual({ state: "live", projects: [project("p")], unavailable: null });
    expect(t.feed.onFrame({ type: "projects", subId: "other", projects: [] } as unknown as HostFrame)).toBe(false);
  });

  it("says to update the connected host when it does not route the feed, naming the machine", () => {
    const t = setup();
    t.feed.onOpen();
    const a = t.watch(studio);
    const b = t.watch(mini);
    t.status.emit(hostStatus({}), "status");
    expect(a.seen.at(-1)).toEqual({ state: "host_outdated", projects: [], unavailable: hostOutdatedMessage(studio) });
    expect(hostOutdatedMessage(studio)).toContain("Studio");
    expect(b.seen.at(-1)!.unavailable).toContain("node-mini");
    expect(t.subs()).toEqual([]);
  });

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
