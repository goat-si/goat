// Compact fleet summary feed (`subscribe_fleet_summary` -> `fleet_summary`, then incremental `fleet_delta`).
// Shell summary consumers (sidebar counts, live heads, rail account menu, mux online state, local node id/name)
// share one subscription instead of full `subscribe_fleet` snapshots. Falls back to `subscribe_fleet` cleanly when
// talking to an older host that refuses `subscribe_fleet_summary` with `bad_frame` / `unknown_frame`.
import type { ClientFrame, FleetSnapshot, HostFrame } from "@goat2/contracts-rs";
import type { FleetFeed } from "./clientSharedTypes.ts";
import { applyFleetSummaryFrame, createFleetSummaryState, type FleetSummaryState } from "./fleet.ts";
import { orderFleetMachines, type MachineCounterStore } from "./fleetCounters.ts";

const ACCESS_DENIED_CODES: ReadonlySet<string> = new Set([
  "permission_denied",
  "unauthenticated",
  "access_denied",
  "forbidden",
]);

export class FleetSummaryFeedController {
  private readonly watchers = new Set<(feed: FleetFeed) => void>();
  private subId: string | null = null;
  private open = false;
  private last: FleetFeed | null = null;
  private state: FleetSummaryState = createFleetSummaryState();
  private lastSeq = 0;
  /** True on a connection whose host refused `subscribe_fleet_summary` (`bad_frame` / `unknown_frame`). */
  private fallbackToFull = false;
  private readonly send: (frame: ClientFrame) => void;
  private readonly nextSubId: (prefix: string) => string;
  private readonly counters: MachineCounterStore;
  private readonly now: () => number;

  constructor(
    send: (frame: ClientFrame) => void,
    nextSubId: (prefix: string) => string,
    counters: MachineCounterStore,
    now: () => number = () => Date.now(),
  ) {
    this.send = send;
    this.nextSubId = nextSubId;
    this.counters = counters;
    this.now = now;
  }

  watch(cb: (feed: FleetFeed) => void): () => void {
    this.watchers.add(cb);
    if (this.watchers.size === 1 && this.subId === null && this.open) {
      this.subscribe();
    }
    if (this.last !== null) cb(this.last);
    return () => {
      this.watchers.delete(cb);
      if (this.watchers.size > 0) return;
      this.unsubscribe();
    };
  }

  onOpen(): void {
    this.open = true;
    this.subId = null;
    this.fallbackToFull = false;
    this.lastSeq = 0;
    this.state = createFleetSummaryState();
    if (this.watchers.size > 0) this.subscribe();
  }

  onClosed(): void {
    this.open = false;
    this.subId = null;
    this.lastSeq = 0;
  }

  /** P1-01.5: purges any pre-refusal fleet summary data so revoked/refused devices never retain or replay it. */
  onRefusal(reason: string): void {
    this.subId = null;
    this.lastSeq = 0;
    this.fallbackToFull = false;
    this.state = createFleetSummaryState();
    this.publish({ snapshot: null, unavailable: reason });
  }

  /** True when the frame belonged to this feed's subscription. */
  onFrame(frame: HostFrame): boolean {
    if (this.subId === null) return false;

    // Older hosts before `subscribe_fleet_summary` reply with an unscoped bad_frame/unknown_frame naming it.
    if (
      frame.type === "error" &&
      frame.subId === undefined &&
      frame.reqId === undefined &&
      (frame.code === "bad_frame" || frame.code === "unknown_frame") &&
      typeof frame.message === "string" &&
      /(?:^|[^a-z0-9_])subscribe_fleet_summary(?:$|[^a-z0-9_])/i.test(frame.message) &&
      !this.fallbackToFull
    ) {
      this.fallbackToFull = true;
      this.subId = null;
      if (this.open && this.watchers.size > 0) this.subscribe();
      return true;
    }

    if (!("subId" in frame) || frame.subId !== this.subId) return false;

    if (frame.type === "error") {
      if (!this.fallbackToFull && (frame.code === "bad_frame" || frame.code === "unknown_frame")) {
        this.fallbackToFull = true;
        this.subId = null;
        if (this.open && this.watchers.size > 0) this.subscribe();
        return true;
      }
      this.subId = null;
      if (ACCESS_DENIED_CODES.has(frame.code)) {
        this.lastSeq = 0;
        this.state = createFleetSummaryState();
        this.publish({ snapshot: null, unavailable: frame.message || frame.code });
      } else {
        this.publish({ snapshot: this.last?.snapshot ?? null, unavailable: frame.message || frame.code });
      }
      return true;
    }

    if (frame.type === "fleet_summary" || frame.type === "fleet_delta") {
      if (frame.type === "fleet_delta") {
        if (this.lastSeq === 0 || frame.seq !== this.lastSeq + 1) {
          // Sequence gap or delta before initial summary: resubscribe cleanly.
          this.unsubscribe();
          this.state = createFleetSummaryState();
          this.lastSeq = 0;
          if (this.open && this.watchers.size > 0) this.subscribe();
          return true;
        }
      }
      const transition = applyFleetSummaryFrame(this.state, frame);
      if (transition === null) return true;
      this.lastSeq = frame.seq;
      const ordered = orderFleetMachines(this.counters, transition.machines, this.now());
      const snapshot: FleetSnapshot = {
        machines: [...ordered],
        ...(transition.homeNodeId !== null ? { home: { nodeId: transition.homeNodeId, voterCount: 0 } } : {}),
      };
      this.publish({ snapshot, unavailable: null });
      return true;
    }

    if (frame.type === "fleet" && this.fallbackToFull) {
      const machines = orderFleetMachines(this.counters, frame.snapshot.machines, this.now());
      const snapshot = machines === frame.snapshot.machines ? frame.snapshot : { ...frame.snapshot, machines: [...machines] };
      this.publish({ snapshot, unavailable: null });
      return true;
    }

    return false;
  }

  private subscribe(): void {
    this.state = createFleetSummaryState();
    this.lastSeq = 0;
    if (this.fallbackToFull) {
      this.subId = this.nextSubId("fleet-summary-fallback");
      this.send({ type: "subscribe_fleet", subId: this.subId });
    } else {
      this.subId = this.nextSubId("fleet-summary");
      this.send({ type: "subscribe_fleet_summary", subId: this.subId });
    }
  }

  private unsubscribe(): void {
    if (this.subId !== null && this.open) {
      this.send({ type: "unsubscribe", subId: this.subId });
    }
    this.subId = null;
    this.lastSeq = 0;
  }

  private publish(feed: FleetFeed): void {
    this.last = feed;
    for (const cb of [...this.watchers]) {
      if (this.watchers.has(cb)) cb(feed);
    }
  }
}
