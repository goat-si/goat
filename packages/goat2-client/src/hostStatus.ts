// The host's live status (subscribe_host_status -> host_status): pressure, disk and run admission, for the UI that
// shows them (P5-U2: disk usage, disk warnings, "This Mac is busy", "Waiting for a build slot"). One subscription,
// owned by its watchers: sent while at least one watches and the connection is open, renewed on reconnect, dropped
// with the last watcher. The latest frame is replayed to a new watcher; null while unknown or refused.
import type { ClientFrame, HostFrame } from "@goat2/contracts-rs";

export type HostStatus = Extract<HostFrame, { type: "host_status" }>;
export type HostStatusEvent = "status" | "error" | "reset";

export class HostStatusFeed {
  private watchers = new Set<(status: HostStatus | null, event: HostStatusEvent) => void>();
  private subId: string | null = null;
  private open = false;
  private latest: HostStatus | null = null;
  private lastEvent: HostStatusEvent = "reset";
  private readonly send: (frame: ClientFrame) => void;
  private readonly nextId: () => string;
  constructor(send: (frame: ClientFrame) => void, nextId: () => string) { this.send = send; this.nextId = nextId; }
  watch(cb: (status: HostStatus | null, event: HostStatusEvent) => void): () => void {
    this.watchers.add(cb);
    cb(this.latest, this.lastEvent);
    if (this.watchers.size === 1 && this.open) this.subscribe();
    return () => {
      this.watchers.delete(cb);
      if (this.watchers.size === 0) {
        if (this.subId && this.open) this.send({ type: "unsubscribe", subId: this.subId });
        this.subId = null;
        this.latest = null;
        this.lastEvent = "reset";
      }
    };
  }
  onOpen() { this.open = true; this.publish(null, "reset"); if (this.watchers.size) this.subscribe(); }
  onClosed() { this.open = false; this.subId = null; this.publish(null, "reset"); }
  /** True when the frame belonged to this feed's subscription. */
  onFrame(frame: HostFrame): boolean {
    if (!this.subId) return false;
    // Older hosts before subscribe_host_status reply with an unscoped bad_frame naming the frame type.
    if (
      frame.type === "error" &&
      frame.subId === undefined &&
      frame.reqId === undefined &&
      (frame.code === "bad_frame" || frame.code === "unknown_frame") &&
      typeof frame.message === "string" &&
      /(?:^|[^a-z0-9_])subscribe_host_status(?:$|[^a-z0-9_])/i.test(frame.message)
    ) {
      this.subId = null;
      this.publish(null, "error");
      return true;
    }
    if (!("subId" in frame) || frame.subId !== this.subId) return false;
    if (frame.type === "host_status") this.publish(frame, "status");
    else if (frame.type === "error") { this.subId = null; this.publish(null, "error"); }
    return true;
  }
  private subscribe() { this.subId = this.nextId(); this.send({ type: "subscribe_host_status", subId: this.subId }); }
  private publish(status: HostStatus | null, event: HostStatusEvent) {
    this.latest = status;
    this.lastEvent = event;
    for (const cb of this.watchers) cb(status, event);
  }
}
