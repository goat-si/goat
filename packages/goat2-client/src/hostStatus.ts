// The host's live status (subscribe_host_status -> host_status): pressure, disk and run admission, for the UI that
// shows them (P5-U2: disk usage, disk warnings, "This Mac is busy", "Waiting for a build slot"). One subscription,
// owned by its watchers: sent while at least one watches and the connection is open, renewed on reconnect, dropped
// with the last watcher. The latest frame is replayed to a new watcher; null while unknown or refused.
import type { ClientFrame, ExpectedPoolOwner, HostFrame, PoolOwner } from "@goat2/contracts-rs";
import type { OutboxTarget } from "./outbox.ts";

export type HostStatus = Extract<HostFrame, { type: "host_status" }>;
export type HostStatusEvent = "status" | "error" | "reset";

const validId = (value: unknown): value is string =>
  typeof value === "string" && /^[A-Za-z0-9][A-Za-z0-9._-]{0,255}$/.test(value);
const validCounter = (value: unknown): value is string =>
  typeof value === "string" && /^[1-9][0-9]{0,19}$/.test(value) && (value.length < 20 || value <= "18446744073709551615");
const validBot = (value: unknown): value is string =>
  typeof value === "string" && value.trim().length > 0 && value.length <= 256 && !/[\/\p{Cc}]/u.test(value);

/** The feed accepts future host fields. An unknown or malformed owner never authorizes a send. */
export function readyPoolOwner(status: HostStatus): PoolOwner | "waiting" | null {
  if (!("poolOwner" in status)) return null;
  const owner = status.poolOwner;
  if (!owner || owner.v !== 1 || owner.phase !== "ready" || !validId(owner.clusterId) || !validId(owner.nodeId)
    || !validCounter(owner.generation) || !validCounter(owner.rosterRevision)
    || !owner.roster || typeof owner.roster !== "object" || Array.isArray(owner.roster)) return "waiting";
  const rows = Object.entries(owner.roster);
  const physical = new Set<string>();
  if (!rows.length || rows.length > 1024) return "waiting";
  for (const [key, bot] of rows) {
    const slash = key.indexOf("/");
    if (slash < 1 || !validId(key.slice(0, slash)) || !validBot(key.slice(slash + 1)) || !validBot(bot) || physical.has(bot)) return "waiting";
    physical.add(bot);
  }
  if ("poolMain" in status && (!status.poolMain || status.poolMain.nodeId !== owner.nodeId
    || !physical.has(status.poolMain.botId))) return "waiting";
  return owner;
}

export class HostStatusFeed {
  private watchers = new Set<(status: HostStatus | null, event: HostStatusEvent) => void>();
  private subId: string | null = null;
  private open = false;
  private latest: HostStatus | null = null;
  private lastEvent: HostStatusEvent = "reset";
  private readonly send: (frame: ClientFrame) => void;
  private readonly nextId: () => string;
  constructor(send: (frame: ClientFrame) => void, nextId: () => string) { this.send = send; this.nextId = nextId; }
  /** Pin the owner shown when a destructive action is opened, including the roster revision. */
  remoteBotOwner(nodeId: string, botId: string): ExpectedPoolOwner | null {
    const owner = this.latest && readyPoolOwner(this.latest);
    if (this.lastEvent !== "status" || !owner || owner === "waiting" || this.latest?.poolMain?.nodeId !== nodeId
      || owner.nodeId !== nodeId || !Object.values(owner.roster).includes(botId)) return null;
    const { clusterId, generation, rosterRevision } = owner;
    return { clusterId, nodeId, generation, rosterRevision };
  }
  /** A reconnect clears the live view. Never replay a held send against another incarnation. */
  checkPoolTarget({ expectedPoolOwner: expected, machine, botId }: OutboxTarget): "defer" | string | null {
    if (!expected && (!botId || !this.latest || !("poolOwner" in this.latest))) return null;
    const owner = this.latest && readyPoolOwner(this.latest);
    if (this.lastEvent === "reset") return "defer";
    const main = this.latest?.poolMain;
    if (!expected || !owner || owner === "waiting" || expected.nodeId !== owner.nodeId || expected.clusterId !== owner.clusterId
      || expected.generation !== owner.generation || expected.rosterRevision !== owner.rosterRevision
      || machine?.nodeId !== main?.nodeId
      || (botId && !Object.values(owner.roster).includes(botId))) {
      return "The Hub or its bot list changed. Reopen the chat before sending.";
    }
    return null;
  }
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
