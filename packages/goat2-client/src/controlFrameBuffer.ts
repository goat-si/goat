// Terminal and watch controls sent while a host socket is not open yet, or not any more, kept for its next open.
//
// Typing (terminal_input) and messages (send_input) are never kept here: a keystroke must not land in a prompt the
// person no longer sees, and messages have their own durable outbox.
//
// HostClient subscribes its live watches again on every open, some of them later (a panel of another machine waits for
// host_status). So a subscription that was meant for a connection that closed is dropped, never sent twice, and so is a
// resize for another machine: its subscription carries the grid.
import type { ClientFrame } from "@goat2/contracts-rs";
import { utf8ByteLength } from "./utf8.ts";

export const MAX_CONTROL_FRAMES = 128;
export const MAX_CONTROL_BYTES = 131_072;
export const MAX_CONTROL_AGE_MS = 30_000;

const SUBSCRIPTIONS: ReadonlySet<ClientFrame["type"]> = new Set([
  "subscribe_terminal",
  "subscribe_workspace",
  "subscribe_vcs_status",
  "subscribe_vcs_branch",
  "subscribe_pull_request",
] satisfies ClientFrame["type"][]);

interface Kept {
  readonly frame: ClientFrame;
  readonly bytes: number;
  readonly atMs: number;
}

export interface ControlFrameBufferOptions {
  /** A monotonic clock in milliseconds. */
  readonly now: () => number;
  /** Frames dropped because the buffer was full, or too old at a flush. */
  readonly onDropped?: (reason: "overflow" | "expired", count: number) => void;
}

function machineId(frame: ClientFrame): string {
  const machine = "machine" in frame ? frame.machine : null;
  if (!machine) return "";
  return typeof machine === "string" ? machine : machine.nodeId;
}

const resizeKey = (terminalId: string, machine: string): string => `terminal_resize:${machine}:${terminalId}`;

/** What the frame replaces and is replaced by; null when it is not kept. */
function keyOf(frame: ClientFrame): string | null {
  if (frame.type === "terminal_resize") return resizeKey(frame.terminalId, machineId(frame));
  if (SUBSCRIPTIONS.has(frame.type) && "subId" in frame) return `sub:${frame.subId}`;
  return null;
}

export class ControlFrameBuffer {
  private readonly kept = new Map<string, Kept>();
  private bytes = 0;
  private readonly options: ControlFrameBufferOptions;

  constructor(options: ControlFrameBufferOptions) {
    this.options = options;
  }

  get size(): number {
    return this.kept.size;
  }

  /** Takes a control frame for the next open; false for a frame that is not kept. The newest of a kind wins. */
  offer(frame: ClientFrame): boolean {
    if (frame.type === "unsubscribe") {
      // Subscriptions end with their connection, so cancelling the kept one is all there is to do.
      this.remove(`sub:${frame.subId}`);
      return true;
    }
    const key = keyOf(frame);
    if (key === null) return false;
    const bytes = utf8ByteLength(JSON.stringify(frame), MAX_CONTROL_BYTES);
    if (bytes > MAX_CONTROL_BYTES) return false;
    this.remove(key);
    this.kept.set(key, { frame, bytes, atMs: this.options.now() });
    this.bytes += bytes;
    let dropped = 0;
    for (const oldest of this.kept.keys()) {
      if (this.kept.size <= MAX_CONTROL_FRAMES && this.bytes <= MAX_CONTROL_BYTES) break;
      this.remove(oldest);
      dropped++;
    }
    if (dropped > 0) this.options.onDropped?.("overflow", dropped);
    return true;
  }

  /** A frame went out on the open socket: what it replaces is not sent after it. */
  noteSent(frame: ClientFrame): void {
    if (this.kept.size === 0) return;
    if (frame.type === "unsubscribe") {
      this.remove(`sub:${frame.subId}`);
      return;
    }
    const key = keyOf(frame);
    if (key !== null) this.remove(key);
    // A terminal subscription carries the pane's grid.
    if (frame.type === "subscribe_terminal") this.remove(resizeKey(frame.terminalId, machineId(frame)));
  }

  /** The connection these frames were sent to closed: only this host's own resizes still make sense. */
  connectionLost(): void {
    for (const [key, { frame }] of this.kept) {
      if (frame.type !== "terminal_resize" || machineId(frame) !== "") this.remove(key);
    }
  }

  /** Everything kept, in the order it was sent, without what is too old. The buffer is empty afterwards. */
  take(): readonly ClientFrame[] {
    const oldest = this.options.now() - MAX_CONTROL_AGE_MS;
    const all = [...this.kept.values()];
    this.clear();
    const fresh = all.filter((kept) => kept.atMs >= oldest).map((kept) => kept.frame);
    if (fresh.length < all.length) this.options.onDropped?.("expired", all.length - fresh.length);
    return fresh;
  }

  clear(): void {
    this.kept.clear();
    this.bytes = 0;
  }

  private remove(key: string): void {
    const kept = this.kept.get(key);
    if (kept === undefined) return;
    this.kept.delete(key);
    this.bytes -= kept.bytes;
  }
}
