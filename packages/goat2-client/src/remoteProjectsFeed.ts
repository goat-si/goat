// Another machine's projects, scripts included (subscribe_projects with machine; #4631 relays it over Pen 2 as
// PeerRpcBody::UiProjects, peer capability ui_remote_panels.projects/1), for the project scripts of a thread on that
// machine. One subscription per machine however many views watch it, sent only while host_status.remoteProjects says
// the connected host routes it (an older host refuses the unknown machine as bad_frame; the feed says to update it),
// renewed once a new connection's host_status says so again. The host ends a feed with one error frame: an older owner
// (remote_outdated), another refusal, or an owner unreachable for three reads in a row; that answer stays until the next
// connection or until the machine's last watcher leaves.
import type { ClientFrame, HostFrame, MachineRef, Project } from "@goat2/contracts-rs";
import type { HostStatusSource } from "./fleetUsageFeed.ts";

/** pending: no answer yet; live: the owner's list; host_outdated: the connected host does not route the feed;
 * outdated: the owner is older (remote_outdated); refused: the host ended the feed with another reason. */
export type MachineProjectsState = "pending" | "live" | "host_outdated" | "outdated" | "refused";

/** One machine's projects feed: the projects feed shape (Web's ProjectsFeed) with the state of the relay. */
export interface MachineProjectsFeed {
  readonly state: MachineProjectsState;
  readonly projects: ReadonlyArray<Project>;
  /** Why the list is not available (the host's refusal or the update hint); null while pending or live. */
  readonly unavailable: string | null;
}

const PENDING: MachineProjectsFeed = { state: "pending", projects: [], unavailable: null };

const label = (machine: MachineRef) => machine.name.trim() || machine.nodeId;

/** What the person reads when the connected host cannot read another machine's projects. */
export const hostOutdatedMessage = (machine: MachineRef) =>
  `Update GOAT 2 on the connected host to show the project scripts of ${label(machine)}.`;

interface MachineEntry {
  readonly machine: MachineRef;
  readonly watchers: Set<(feed: MachineProjectsFeed) => void>;
  subId: string | null;
  /** The host ended this machine's feed on the current connection. */
  ended: boolean;
  feed: MachineProjectsFeed;
}

export class RemoteProjectsFeedController {
  private readonly entries = new Map<string, MachineEntry>();
  /** host_status.remoteProjects of the current connection; null until its status arrives. */
  private supported: boolean | null = null;
  private open = false;
  private stopStatus: (() => void) | null = null;
  private readonly send: (frame: ClientFrame) => void;
  private readonly nextSubId: (prefix: string) => string;
  private readonly statusFeed: HostStatusSource;

  constructor(send: (frame: ClientFrame) => void, nextSubId: (prefix: string) => string, statusFeed: HostStatusSource) {
    this.send = send;
    this.nextSubId = nextSubId;
    this.statusFeed = statusFeed;
  }

  /** The machine's projects; the latest feed is given to a new watcher at once. */
  watch(machine: MachineRef, cb: (feed: MachineProjectsFeed) => void): () => void {
    let entry = this.entries.get(machine.nodeId);
    if (!entry) {
      entry = { machine, watchers: new Set(), subId: null, ended: false, feed: PENDING };
      this.entries.set(machine.nodeId, entry);
    }
    const watched = entry;
    watched.watchers.add(cb);
    if (this.stopStatus === null) {
      // The status feed gives its latest frame at once, which may subscribe right away.
      this.stopStatus = this.statusFeed.watch((status, event) => {
        if (status !== null) this.onSupported(status.remoteProjects === true);
        else if (event === "error") this.onSupported(false);
        else this.supported = null;
      });
    } else {
      this.sync(watched);
    }
    cb(watched.feed);
    return () => {
      watched.watchers.delete(cb);
      if (watched.watchers.size > 0) return;
      this.unsubscribe(watched);
      if (this.entries.get(machine.nodeId) === watched) this.entries.delete(machine.nodeId);
      if (this.entries.size > 0) return;
      this.stopStatus?.();
      this.stopStatus = null;
      this.supported = null;
    };
  }

  onOpen() {
    this.open = true;
    // Asked again once the new connection's host_status says the host still routes it.
    for (const entry of this.entries.values()) {
      entry.subId = null;
      entry.ended = false;
    }
  }

  onClosed() {
    this.open = false;
    for (const entry of this.entries.values()) entry.subId = null;
  }

  /** True when the frame belonged to one of these subscriptions. */
  onFrame(frame: HostFrame): boolean {
    if (frame.type !== "projects" && frame.type !== "error") return false;
    if (frame.subId === undefined) return false;
    const entry = this.entryBySubId(frame.subId);
    if (!entry) return false;
    if (frame.type === "projects") {
      this.publish(entry, { state: "live", projects: frame.projects, unavailable: null });
      return true;
    }
    entry.subId = null;
    entry.ended = true;
    this.publish(entry, {
      state: frame.code === "remote_outdated" ? "outdated" : "refused",
      projects: [],
      unavailable: frame.message || frame.code,
    });
    return true;
  }

  private entryBySubId(subId: string): MachineEntry | null {
    for (const entry of this.entries.values()) if (entry.subId === subId) return entry;
    return null;
  }

  private onSupported(supported: boolean) {
    this.supported = supported;
    for (const entry of this.entries.values()) this.sync(entry);
  }

  private sync(entry: MachineEntry) {
    if (this.supported === false) {
      this.unsubscribe(entry);
      const unavailable = hostOutdatedMessage(entry.machine);
      if (entry.feed.state !== "host_outdated" || entry.feed.unavailable !== unavailable) {
        this.publish(entry, { state: "host_outdated", projects: [], unavailable });
      }
      return;
    }
    if (this.supported !== true || !this.open || entry.ended || entry.subId !== null) return;
    entry.subId = this.nextSubId("machine-projects");
    this.send({ type: "subscribe_projects", subId: entry.subId, machine: entry.machine });
  }

  private unsubscribe(entry: MachineEntry) {
    if (entry.subId !== null && this.open) this.send({ type: "unsubscribe", subId: entry.subId });
    entry.subId = null;
  }

  private publish(entry: MachineEntry, feed: MachineProjectsFeed) {
    entry.feed = feed;
    for (const cb of [...entry.watchers]) cb(feed);
  }
}

