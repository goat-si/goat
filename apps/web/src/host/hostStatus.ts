// The host's live status (subscribe_host_status -> host_status): pressure, disk and run admission, for the UI that
// shows them (P5-U2: disk usage, disk warnings, "This Mac is busy", "Waiting for a build slot"). One subscription,
// owned by its watchers: sent while at least one watches and the connection is open, renewed on reconnect, dropped
// with the last watcher. The latest frame is replayed to a new watcher; null while unknown or refused.
import type { ClientFrame, HostFrame } from "./wire.ts";

export type HostStatus = Extract<HostFrame, { type: "host_status" }>;

export class HostStatusFeed {
  private watchers = new Set<(status: HostStatus | null) => void>();
  private subId: string | null = null;
  private open = false;
  private latest: HostStatus | null = null;
  private readonly send: (frame: ClientFrame) => void;
  private readonly nextId: () => string;
  constructor(send: (frame: ClientFrame) => void, nextId: () => string) { this.send = send; this.nextId = nextId; }
  watch(cb: (status: HostStatus | null) => void): () => void {
    this.watchers.add(cb);
    cb(this.latest);
    if (this.watchers.size === 1 && this.open) this.subscribe();
    return () => {
      this.watchers.delete(cb);
      if (this.watchers.size === 0) {
        if (this.subId && this.open) this.send({ type: "unsubscribe", subId: this.subId });
        this.subId = null;
        this.latest = null;
      }
    };
  }
  onOpen() { this.open = true; this.publish(null); if (this.watchers.size) this.subscribe(); }
  onClosed() { this.open = false; this.subId = null; this.publish(null); }
  /** True when the frame belonged to this feed's subscription. */
  onFrame(frame: HostFrame): boolean {
    if (!this.subId || !("subId" in frame) || frame.subId !== this.subId) return false;
    if (frame.type === "host_status") this.publish(frame);
    else if (frame.type === "error") { this.subId = null; this.publish(null); }
    return true;
  }
  private subscribe() { this.subId = this.nextId(); this.send({ type: "subscribe_host_status", subId: this.subId }); }
  private publish(status: HostStatus | null) {
    this.latest = status;
    for (const cb of this.watchers) cb(status);
  }
}
