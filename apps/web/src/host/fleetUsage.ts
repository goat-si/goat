// Every machine's provider limits (lane goat2_p6_fleet_usage): subscribe_fleet_usage, sent only while host_status
// says the host serves it (fleetUsage), so an older host never sees it and the views keep showing this machine alone.
// One subscription however many views watch; the whole list arrives once, then deltas (applyFleetUsageFrame); a gap
// in seq subscribes again. The last machines stay while disconnected and are replaced on the next whole list.
import type { FleetMachineUsage, HostFrame } from "@goat2/contracts-rs";
import { applyFleetUsageFrame, emptyFleetUsage, type FleetUsageState } from "@goat2/usage-model";
import type { HostStatus, HostStatusEvent } from "./hostStatus.ts";
import type { ClientFrame } from "./wire.ts";

type HostStatusSource = {
  watch(cb: (status: HostStatus | null, event: HostStatusEvent) => void): () => void;
};

export interface FleetUsageFeed {
  /** unknown: host_status has not answered; unsupported: the host does not serve the feed (older host). */
  readonly state: "unknown" | "unsupported" | "loading" | "live" | "unavailable";
  /** Machines with readings, sorted by node id (kept while disconnected); null before the first list. */
  readonly machines: ReadonlyArray<FleetMachineUsage> | null;
  readonly message: string | null;
}

const UNKNOWN: FleetUsageFeed = { state: "unknown", machines: null, message: null };

export class FleetUsageFeedController {
  private feed: FleetUsageFeed = UNKNOWN;
  private usage: FleetUsageState = emptyFleetUsage();
  private readonly watchers = new Set<(feed: FleetUsageFeed) => void>();
  private subId: string | null = null;
  private served: boolean | null = null;
  private open = false;
  private stopStatus: (() => void) | null = null;
  private readonly send: (frame: ClientFrame) => void;
  private readonly nextSubId: () => string;
  private readonly status: HostStatusSource;

  constructor(send: (frame: ClientFrame) => void, nextSubId: () => string, status: HostStatusSource) {
    this.send = send;
    this.nextSubId = nextSubId;
    this.status = status;
  }

  watch(cb: (feed: FleetUsageFeed) => void): () => void {
    const first = this.watchers.size === 0;
    this.watchers.add(cb);
    if (first) {
      // The status feed replays what it knows at once; the view is already registered so a known "served" subscribes.
      this.stopStatus = this.status.watch((status, event) => {
        if (status !== null) this.onServed(status.fleetUsage === true);
        else if (event === "error") this.onServed(false);
      });
    }
    cb(this.feed);
    // Served already known (an earlier view watched, the replay changed nothing): subscribe for this view.
    if (this.served === true && this.open && this.subId === null) this.subscribe();
    return () => {
      this.watchers.delete(cb);
      if (this.watchers.size > 0) return;
      this.stopStatus?.();
      this.stopStatus = null;
      if (this.open && this.subId !== null) this.send({ type: "unsubscribe", subId: this.subId });
      this.subId = null;
    };
  }

  onOpen() {
    this.open = true;
    this.subId = null;
    // The new connection's host_status decides (it may be another or an older host): subscribe once it says so.
  }

  onClosed() {
    this.open = false;
    this.subId = null;
    this.served = null;
  }

  /** True when the frame was this feed's. */
  onFrame(frame: HostFrame): boolean {
    if (!("subId" in frame) || frame.subId === undefined || frame.subId !== this.subId) return false;
    if (frame.type === "error") {
      this.subId = null;
      this.publish({ state: "unavailable", machines: this.feed.machines, message: frame.message || frame.code });
      return true;
    }
    if (frame.type !== "fleet_usage" && frame.type !== "fleet_usage_delta") return true;
    const step = applyFleetUsageFrame(this.usage, frame);
    if (step.resync) {
      this.subscribe();
      return true;
    }
    this.usage = step.state;
    this.publish({ state: "live", machines: step.state.machines, message: null });
    return true;
  }

  private onServed(served: boolean) {
    if (this.served === served) return;
    this.served = served;
    if (!served) {
      if (this.open && this.subId !== null) this.send({ type: "unsubscribe", subId: this.subId });
      this.subId = null;
      this.publish({ state: "unsupported", machines: null, message: null });
      return;
    }
    if (this.open && this.watchers.size > 0) this.subscribe();
  }

  private subscribe() {
    if (this.subId !== null && this.open) this.send({ type: "unsubscribe", subId: this.subId });
    this.subId = this.nextSubId();
    this.usage = emptyFleetUsage();
    if (this.feed.state !== "live") this.publish({ state: "loading", machines: this.feed.machines, message: null });
    this.send({ type: "subscribe_fleet_usage", subId: this.subId });
  }

  private publish(feed: FleetUsageFeed) {
    this.feed = feed;
    for (const cb of this.watchers) cb(feed);
  }
}

