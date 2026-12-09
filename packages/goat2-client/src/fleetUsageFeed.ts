// Every machine's provider limits (subscribe_fleet_usage -> fleet_usage, then fleet_usage_delta; lane
// goat2_p6_fleet_usage, P3-2). One subscription however many views watch, sent only while host_status.fleetUsage says
// the host serves it, renewed on reconnect and on a seq gap. Frames fold through the fleetUsage reducer (fleetUsage.ts),
// which keeps an offline machine's last readings with its state and lastSeenAt; the readings also stay shown while
// this host's connection is down, until the next snapshot replaces them.
import type { ClientFrame, FleetMachineUsage, HostFrame } from "@goat2/contracts-rs";
import { applyFleetUsageFrame, createFleetUsageState, fleetUsageMachines, type FleetUsageState } from "./fleetUsage.ts";
import type { HostStatusFrame } from "./remoteCaps.ts";

/** Why a host status source calls its watchers: a new host_status, the host's refusal, or a reset (connection closed). */
export type HostStatusSourceEvent = "status" | "error" | "reset";

/** The host_status feed the capability-gated feeds read (Web's HostStatusFeed); gives its latest frame to a new watcher. */
export interface HostStatusSource {
  watch(cb: (status: HostStatusFrame | null, event: HostStatusSourceEvent) => void): () => void;
}

export interface FleetUsageFeed {
  /** host_status.fleetUsage: null until the host's status arrives, false on a host without the feed. */
  readonly supported: boolean | null;
  /** A fleet_usage snapshot arrived on the current subscription and the connection is open. */
  readonly live: boolean;
  /** Machines with readings, sorted by node id; kept while disconnected or resubscribing. */
  readonly machines: ReadonlyArray<FleetMachineUsage>;
  /** The host refused subscribe_fleet_usage (its message). */
  readonly refusal: string | null;
}

const EMPTY: FleetUsageFeed = { supported: null, live: false, machines: [], refusal: null };

export class FleetUsageFeedController {
  private feed: FleetUsageFeed = EMPTY;
  private fold: FleetUsageState = createFleetUsageState();
  private readonly watchers = new Set<(feed: FleetUsageFeed) => void>();
  private subId: string | null = null;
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

  watch(cb: (feed: FleetUsageFeed) => void): () => void {
    const first = this.watchers.size === 0;
    this.watchers.add(cb);
    if (first) {
      // The status feed replays its latest frame synchronously, which may subscribe right away.
      this.stopStatus = this.statusFeed.watch((status, event) => {
        if (status !== null) this.onSupported(status.fleetUsage === true);
        else if (event === "error") this.onSupported(false);
      });
    }
    cb(this.feed);
    return () => {
      this.watchers.delete(cb);
      if (this.watchers.size > 0) return;
      this.stopStatus?.();
      this.stopStatus = null;
      this.unsubscribe();
      this.fold = createFleetUsageState();
      this.feed = EMPTY;
    };
  }

  onOpen() {
    this.open = true;
    this.subId = null;
    // Subscribed again once the new connection's host_status says the host still serves the feed; a refusal is
    // retried only on a new connection, never on each host_status frame.
    if (this.feed.refusal !== null) this.publish({ ...this.feed, refusal: null });
  }

  onClosed() {
    this.open = false;
    this.subId = null;
    if (this.feed.live) this.publish({ ...this.feed, live: false });
  }

  /** True when the frame belonged to this feed's subscription. */
  onFrame(frame: HostFrame): boolean {
    if (this.subId === null || !("subId" in frame) || frame.subId !== this.subId) return false;
    if (frame.type === "fleet_usage" || frame.type === "fleet_usage_delta") {
      const next = applyFleetUsageFrame(this.fold, frame);
      if (next === this.fold) return true;
      this.fold = next;
      if (next.needsResync) {
        // A seq gap: the readings stay as they were, no longer live, until the new subscription's snapshot.
        this.unsubscribe();
        this.subscribe();
        if (this.feed.live) this.publish({ ...this.feed, live: false });
        return true;
      }
      this.publish({ ...this.feed, live: true, machines: fleetUsageMachines(next), refusal: null });
      return true;
    }
    if (frame.type === "error") {
      this.subId = null;
      this.publish({ ...this.feed, live: false, refusal: frame.message || frame.code });
    }
    return true;
  }

  private onSupported(supported: boolean) {
    if (supported !== this.feed.supported || (!supported && this.feed.live)) {
      this.publish({ ...this.feed, supported, live: supported && this.feed.live });
    }
    if (supported && this.subId === null && this.open && this.watchers.size > 0 && this.feed.refusal === null) this.subscribe();
    else if (!supported) this.unsubscribe();
  }

  private subscribe() {
    this.subId = this.nextSubId("fleet-usage");
    this.send({ type: "subscribe_fleet_usage", subId: this.subId });
  }

  private unsubscribe() {
    if (this.subId !== null && this.open) this.send({ type: "unsubscribe", subId: this.subId });
    this.subId = null;
  }

  private publish(feed: FleetUsageFeed) {
    this.feed = feed;
    for (const cb of [...this.watchers]) cb(feed);
  }
}
