// Transport to the host: JSON frames over WebSocket (docs/structure/30_wire.md), or the in-page fake host.
// Wake policy adapts v1 supervisor.ts:380-400,760-790,1195 and connectedLease.ts:45-70 @ 502ef3875c5.
// GOAT 2 has no client probe: a host frame within one ping interval plus 3s proves liveness.
import { PING_INTERVAL_SECS } from "@goat2/contracts-rs";
import type { DesktopWakeup } from "./desktopWakeups.ts";
import {
  DEFAULT_UNANSWERED_REQUEST_TIMEOUT_MS,
  UnansweredRequestWatchdog,
} from "./requestWatchdog.ts";
import type { ClientFrame, HostFrame } from "./wire.ts";

export { DEFAULT_UNANSWERED_REQUEST_TIMEOUT_MS, frameExpectsResponse } from "./requestWatchdog.ts";

export type ConnectionState = "connecting" | "open" | "closed";

export interface WebSocketTransportOptions {
  /** Silence timeout (ms) after sending a request/subscribe frame before recycling a hung socket. */
  readonly unansweredRequestTimeoutMs?: number;
}

export interface Transport {
  /** HTTP base for attachment uploads when the page is not served by the host (the demo host intercepts its own upload path). */
  readonly uploadHttpBase?: string | null;
  send(frame: ClientFrame): void;
  onFrame(cb: (frame: HostFrame) => void): () => void;
  onState(cb: (state: ConnectionState) => void): () => void;
  readonly state: ConnectionState;
  close(): void;
}

/** Real host: `{wsUrl, token}` from preload `window.goat2Host` or `?host=&token=`. Reconnects with backoff. */
export class WebSocketTransport implements Transport {
  state: ConnectionState = "connecting";
  private ws: WebSocket | null = null;
  private frameCbs = new Set<(f: HostFrame) => void>();
  private stateCbs = new Set<(s: ConnectionState) => void>();
  private backoff = 500;
  private closed = false;
  private timer: ReturnType<typeof setTimeout> | null = null;

  private probe: ReturnType<typeof setTimeout> | null = null;
  private readonly watchdog: UnansweredRequestWatchdog;
  private suspended = false;
  private readonly url: string;
  private readonly token: string;

  constructor(url: string, token: string, options?: WebSocketTransportOptions) {
    this.url = url;
    this.token = token;
    this.watchdog = new UnansweredRequestWatchdog({
      timeoutMs: options?.unansweredRequestTimeoutMs ?? DEFAULT_UNANSWERED_REQUEST_TIMEOUT_MS,
      onTimeout: () => this.recycleSilentSocket(),
    });
    this.open();
  }

  private recycleSilentSocket() {
    const ws = this.ws;
    if (!ws || this.closed || this.suspended) return;
    this.ws = null;
    if (this.probe) { clearTimeout(this.probe); this.probe = null; }
    this.watchdog.clear();
    ws.close();
    this.setState("closed");
    this.open();
  }

  private open() {
    this.watchdog.clear();
    const u = new URL(this.url);
    u.searchParams.set("token", this.token);
    const ws = new WebSocket(u.toString());
    this.ws = ws;
    this.setState("connecting");
    ws.onopen = () => { this.backoff = 500; this.setState("open"); };
    ws.onmessage = (ev) => {
      if (this.probe) { clearTimeout(this.probe); this.probe = null; }
      this.watchdog.onInboundFrame();
      let frame: HostFrame;
      try { frame = JSON.parse(String(ev.data)) as HostFrame; } catch { return; }
      for (const cb of this.frameCbs) cb(frame);
    };
    ws.onclose = () => {
      if (this.ws !== ws) return;
      this.ws = null;
      if (this.probe) { clearTimeout(this.probe); this.probe = null; }
      this.watchdog.clear();
      this.setState("closed");
      if (this.closed || this.suspended) return;
      this.timer = setTimeout(() => this.open(), this.backoff);
      this.backoff = Math.min(this.backoff * 2, 8000);
    };
  }

  wake(reason: DesktopWakeup) {
    if (this.closed) return;
    if (reason === "suspend") {
      this.suspended = true;
      if (this.timer) { clearTimeout(this.timer); this.timer = null; }
      if (this.probe) { clearTimeout(this.probe); this.probe = null; }
      this.watchdog.clear();
      return;
    }
    this.suspended = false;
    this.backoff = 500;
    if (this.timer) { clearTimeout(this.timer); this.timer = null; }
    const ws = this.ws;
    if (ws?.readyState !== WebSocket.OPEN) {
      this.watchdog.clear();
      if (ws) { this.ws = null; ws.close(); }
      this.open();
      return;
    }
    if (this.probe) clearTimeout(this.probe);
    // The extra 3s is the v1 resume budget.
    this.probe = setTimeout(() => {
      this.probe = null;
      if (this.ws !== ws || this.closed) return;
      this.recycleSilentSocket();
    }, PING_INTERVAL_SECS * 1000 + 3_000);
  }

  private setState(s: ConnectionState) {
    this.state = s;
    for (const cb of this.stateCbs) cb(s);
  }

  send(frame: ClientFrame) {
    if (this.ws?.readyState === WebSocket.OPEN) {
      this.ws.send(JSON.stringify(frame));
      this.watchdog.onOutboundFrame(frame);
    }
  }
  onFrame(cb: (f: HostFrame) => void) { this.frameCbs.add(cb); return () => { this.frameCbs.delete(cb); }; }
  onState(cb: (s: ConnectionState) => void) { this.stateCbs.add(cb); return () => { this.stateCbs.delete(cb); }; }
  close() {
    this.closed = true;
    if (this.timer) clearTimeout(this.timer);
    if (this.probe) clearTimeout(this.probe);
    this.watchdog.clear();
    this.ws?.close();
  }
}

/** No host configured: always closed, sends nothing. */
export class OfflineTransport implements Transport {
  readonly state: ConnectionState = "closed";
  send() { /* nowhere to send */ }
  onFrame() { return () => {}; }
  onState() { return () => {}; }
  close() { /* nothing open */ }
}
