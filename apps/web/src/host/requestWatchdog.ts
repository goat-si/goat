// Unanswered-request watchdog for WebSocketTransport.
// Arms a single silence deadline when any outbound request or subscribe frame expects a response,
// cancels on any inbound host frame, close, or suspend, and triggers a clean socket recycle on timeout.
import { PING_INTERVAL_SECS } from "@goat2/contracts-rs";
import type { ClientFrame } from "./wire.ts";

/**
 * Default silence timeout while at least one outbound request/subscribe is unanswered.
 * Matches the host ping interval plus 3s resume grace (same bound as transport.ts wake probe)
 * so slow healthy commands (native fork, MCP, VCS) never recycle a live socket before a host ping.
 */
export const DEFAULT_UNANSWERED_REQUEST_TIMEOUT_MS = PING_INTERVAL_SECS * 1000 + 3_000;

/**
 * True for outbound client frames that expect a host reply (requests with reqId,
 * subscribe_* streams, and resync_item). Fire-and-forget frames (pong, unsubscribe,
 * terminal_input, terminal_resize) return false.
 */
export function frameExpectsResponse(frame: ClientFrame): boolean {
  if ("reqId" in frame && typeof frame.reqId === "string" && frame.reqId.length > 0) {
    return true;
  }
  return frame.type.startsWith("subscribe_") || frame.type === "resync_item";
}

export class UnansweredRequestWatchdog {
  private timer: ReturnType<typeof setTimeout> | null = null;
  private readonly timeoutMs: number;
  private readonly onTimeout: () => void;

  constructor(options: { readonly timeoutMs?: number; readonly onTimeout: () => void }) {
    this.timeoutMs = options.timeoutMs ?? DEFAULT_UNANSWERED_REQUEST_TIMEOUT_MS;
    this.onTimeout = options.onTimeout;
  }

  get isArmed(): boolean {
    return this.timer !== null;
  }

  /** Arms the silence deadline if `frame` expects a response and no deadline is already running. */
  onOutboundFrame(frame: ClientFrame): void {
    if (this.timeoutMs <= 0 || this.timer !== null) return;
    if (!frameExpectsResponse(frame)) return;
    this.timer = setTimeout(() => {
      this.timer = null;
      this.onTimeout();
    }, this.timeoutMs);
  }

  /** Any inbound host frame proves socket liveness and clears the unanswered-request deadline. */
  onInboundFrame(): void {
    this.clear();
  }

  clear(): void {
    if (this.timer !== null) {
      clearTimeout(this.timer);
      this.timer = null;
    }
  }
}
