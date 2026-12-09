// Transport to the host: JSON frames over WebSocket (docs/structure/30_wire.md), or the in-page fake host.
// Wake policy adapts v1 supervisor.ts:380-400,760-790,1195 and connectedLease.ts:45-70 @ 502ef3875c5.
// GOAT 2 has no client probe: a host frame within one ping interval plus 3s proves liveness.
import { PING_INTERVAL_SECS } from "@goat2/contracts-rs";
import { createReconnectBackoff, createSilenceWatchdog, parseInboundFrame, type BackoffPolicy } from "@goat2/client";
import type { DesktopWakeup } from "./desktopWakeups.ts";
import type { ClientFrame, HostFrame } from "./wire.ts";
import { recordSendTrace } from "./sendTrace.ts";

export type ConnectionState = "connecting" | "open" | "closed";

/** The host refused this device (P1-01.5, GOAT 1 #3472): its token (401) or this page's access (403) at the ticket
 * endpoint. v1 blocks such a connection for "authentication" or "permission" (useKeptPerComputer.ts:133). */
export type AccessRefusal = "authentication" | "permission";

export interface Transport {
  /** HTTP base for attachment uploads when the page is not served by the host (the demo host intercepts its own upload path). */
  readonly uploadHttpBase?: string | null;
  send(frame: ClientFrame): void;
  onFrame(cb: (frame: HostFrame) => void): () => void;
  onState(cb: (state: ConnectionState) => void): () => void;
  readonly state: ConnectionState;
  /** Optional: the host refused this device. Told before the state turns closed; reconnecting goes on as before. */
  onRefusal?(cb: (reason: AccessRefusal) => void): () => void;
  close(): void;
}

/** Reconnect ladder: 500 ms doubling to 8 s, no jitter (one local host per page), back to 500 ms on every open. */
const WEB_RECONNECT_POLICY: BackoffPolicy = { baseMs: 500, maxMs: 8_000 };
/** After a wake, an open socket must show a frame within one ping interval plus the v1 resume budget of 3 s. */
const WAKE_PROBE_MS = PING_INTERVAL_SECS * 1000 + 3_000;

function deriveWsTicketUrl(wsUrl: string): string | null {
  try {
    const u = new URL(wsUrl);
    if (u.protocol === "ws:") {
      u.protocol = "http:";
    } else if (u.protocol === "wss:") {
      u.protocol = "https:";
    } else {
      return null;
    }
    u.pathname = "/auth/ws-ticket";
    u.search = "";
    u.hash = "";
    return u.toString();
  } catch {
    return null;
  }
}

/** Real host: `{wsUrl, token}` from preload `window.goat2Host` or `?host=&token=`. Reconnects with backoff. */
export class WebSocketTransport implements Transport {
  state: ConnectionState = "connecting";
  private ws: WebSocket | null = null;
  private frameCbs = new Set<(f: HostFrame) => void>();
  private stateCbs = new Set<(s: ConnectionState) => void>();
  private refusalCbs = new Set<(reason: AccessRefusal) => void>();
  private readonly backoff = createReconnectBackoff({ policy: WEB_RECONNECT_POLICY, jitter: "none", healthyResetMs: null });
  private closed = false;
  private timer: ReturnType<typeof setTimeout> | null = null;

  /** The socket the wake probe is watching; the probe ends at its first frame. */
  private probedWs: WebSocket | null = null;
  private readonly probe = createSilenceWatchdog({
    timeoutMs: WAKE_PROBE_MS,
    timers: { setTimeout: (callback, ms) => setTimeout(callback, ms), clearTimeout: (handle) => clearTimeout(handle) },
    onSilent: () => this.onProbeSilent(),
  });
  private suspended = false;
  private connectGen = 0;
  private ticketAbort: AbortController | null = null;
  private readonly url: string;
  private readonly token: string;

  constructor(url: string, token: string) {
    this.url = url;
    this.token = token;
    this.open();
  }

  private cancelPendingTicket() {
    if (this.ticketAbort) {
      this.ticketAbort.abort();
      this.ticketAbort = null;
    }
  }

  private scheduleReconnect() {
    if (this.closed || this.suspended) return;
    if (this.timer) clearTimeout(this.timer);
    this.timer = setTimeout(() => this.open(), this.backoff.nextDelayMs());
  }

  private open() {
    const gen = ++this.connectGen;
    this.cancelPendingTicket();
    if (this.timer) {
      clearTimeout(this.timer);
      this.timer = null;
    }
    this.setState("connecting");

    if (this.token.length > 0 && typeof fetch === "function") {
      const ticketUrl = deriveWsTicketUrl(this.url);
      if (ticketUrl !== null) {
        const abort = typeof AbortController === "function" ? new AbortController() : null;
        this.ticketAbort = abort;
        void this.mintAndOpen(gen, ticketUrl, abort);
        return;
      }
    }

    this.openSocket(gen, { token: this.token });
  }

  private async mintAndOpen(gen: number, ticketUrl: string, abort: AbortController | null) {
    try {
      const response = await fetch(ticketUrl, {
        method: "POST",
        headers: {
          Authorization: `Bearer ${this.token}`,
        },
        ...(abort ? { signal: abort.signal } : {}),
      });
      if (this.ticketAbort === abort) {
        this.ticketAbort = null;
      }
      if (this.closed || this.suspended || gen !== this.connectGen) return;

      if (response.ok) {
        const payload = (await response.json()) as { ticket?: unknown } | null;
        if (this.closed || this.suspended || gen !== this.connectGen) return;
        if (typeof payload?.ticket === "string" && payload.ticket.length > 0) {
          this.openSocket(gen, { ticket: payload.ticket });
          return;
        }
        this.setState("closed");
        this.scheduleReconnect();
        return;
      }

      // Clean backward-compatibility fallback ONLY when talking to an older host without `/auth/ws-ticket`.
      if (response.status === 404 || response.status === 405 || response.status === 501) {
        this.openSocket(gen, { token: this.token });
        return;
      }

      // Auth failure (401/403), capacity limit (429), or server error (5xx):
      // never silently leak the long-lived token into the WebSocket query string.
      if (response.status === 401 || response.status === 403) {
        const reason: AccessRefusal = response.status === 401 ? "authentication" : "permission";
        for (const cb of this.refusalCbs) cb(reason);
      }
      this.setState("closed");
      this.scheduleReconnect();
    } catch {
      if (this.ticketAbort === abort) {
        this.ticketAbort = null;
      }
      if (this.closed || this.suspended || gen !== this.connectGen) return;
      this.setState("closed");
      this.scheduleReconnect();
    }
  }

  private openSocket(gen: number, auth: { ticket?: string; token?: string }) {
    if (this.closed || this.suspended || gen !== this.connectGen) return;
    const u = new URL(this.url);
    u.searchParams.delete("token");
    u.searchParams.delete("ticket");
    if (auth.ticket !== undefined) {
      u.searchParams.set("ticket", auth.ticket);
    } else if (auth.token !== undefined) {
      u.searchParams.set("token", auth.token);
    }
    const ws = new WebSocket(u.toString());
    this.ws = ws;
    ws.onopen = () => {
      if (this.ws !== ws) return;
      this.backoff.reset();
      this.setState("open");
    };
    ws.onmessage = (ev) => {
      if (this.ws !== ws) return;
      this.stopProbe();
      const parsed = parseInboundFrame(ev.data);
      if (!parsed.ok) return;
      const frame = parsed.frame as unknown as HostFrame;
      for (const cb of this.frameCbs) cb(frame);
    };
    ws.onclose = () => {
      if (this.ws !== ws) return;
      this.ws = null;
      this.stopProbe();
      this.setState("closed");
      this.scheduleReconnect();
    };
  }

  wake(reason: DesktopWakeup) {
    if (this.closed) return;
    if (reason === "suspend") {
      this.suspended = true;
      this.connectGen++;
      this.cancelPendingTicket();
      if (this.timer) { clearTimeout(this.timer); this.timer = null; }
      this.stopProbe();
      return;
    }
    this.suspended = false;
    this.backoff.reset();
    if (this.timer) { clearTimeout(this.timer); this.timer = null; }
    const ws = this.ws;
    if (ws?.readyState !== WebSocket.OPEN) {
      if (ws) { this.ws = null; ws.close(); }
      this.open();
      return;
    }
    this.probedWs = ws;
    this.probe.start();
  }

  private stopProbe() {
    this.probe.stop();
    this.probedWs = null;
  }

  private onProbeSilent() {
    const ws = this.probedWs;
    this.probedWs = null;
    if (!ws || this.ws !== ws || this.closed) return;
    this.ws = null;
    ws.close();
    this.setState("closed");
    this.open();
  }

  private setState(s: ConnectionState) {
    this.state = s;
    for (const cb of this.stateCbs) cb(s);
  }

  send(frame: ClientFrame) {
    this.trySend(frame);
  }
  /** Writes the frame when the socket is open; false when it was not written (connecting, closing or closed). */
  trySend(frame: ClientFrame): boolean {
    if (frame.type === "send_input") recordSendTrace({ clientRequestId: frame.clientRequestId, stage: "websocket_send", readyState: this.ws?.readyState ?? null, bufferedAmount: this.ws?.bufferedAmount ?? null });
    if (this.ws?.readyState !== WebSocket.OPEN) return false;
    this.ws.send(JSON.stringify(frame));
    return true;
  }
  onFrame(cb: (f: HostFrame) => void) { this.frameCbs.add(cb); return () => { this.frameCbs.delete(cb); }; }
  onState(cb: (s: ConnectionState) => void) { this.stateCbs.add(cb); return () => { this.stateCbs.delete(cb); }; }
  onRefusal(cb: (reason: AccessRefusal) => void) { this.refusalCbs.add(cb); return () => { this.refusalCbs.delete(cb); }; }
  close() {
    this.closed = true;
    this.connectGen++;
    this.cancelPendingTicket();
    if (this.timer) { clearTimeout(this.timer); this.timer = null; }
    this.stopProbe();
    const ws = this.ws;
    this.ws = null;
    ws?.close();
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
