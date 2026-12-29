// Transport to the host: JSON frames over WebSocket (docs/structure/30_wire.md), or the in-page fake host.
// Wake policy adapts v1 supervisor.ts:380-400,760-790,1195 and connectedLease.ts:45-70 @ 502ef3875c5.
// After a wake or a stalled event loop the transport asks the host (client_ping) and gives it 1 to 3 s. A host without
// client-ping/1 is only watched: a host frame within one ping interval plus 3s proves liveness.
import { PING_INTERVAL_SECS } from "@goat2/contracts-rs";
import {
  CLIENT_PING_CAP,
  ControlFrameBuffer,
  SmoothedRtt,
  TERMINAL_SEQ_CAP,
  TERMINAL_WS_BINARY_CAP,
  createReconnectBackoff,
  createSilenceWatchdog,
  decodeTerminalBinaryFrame,
  isTerminalBinaryFrame,
  parseInboundWireMessage,
  wakeProbeTimeoutMs,
  type BackoffPolicy,
} from "@goat2/client";
import type { ClientWsZstdCodec, ClientWsZstdGrantedMode } from "@goat2/client/client-ws-zstd";
import type { DesktopWakeup } from "./desktopWakeups.ts";
import type { ClientFrame, HostFrame } from "./wire.ts";
import { recordSendTrace } from "./sendTrace.ts";
import { recordTransportTrace } from "./transportTrace.ts";

let sharedZstdCodecPromise: Promise<ClientWsZstdCodec | null> | null = null;
function loadSharedClientWsZstdCodec(): Promise<ClientWsZstdCodec | null> {
  if (sharedZstdCodecPromise === null) {
    sharedZstdCodecPromise = import("@goat2/client/client-ws-zstd")
      .then((mod) => mod.createClientWsZstdCodec())
      .catch(() => null);
  }
  return sharedZstdCodecPromise;
}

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
  /** Optional: reset backoff and reconnect immediately (H-41). */
  reconnectNow?(): void;
  /** Optional: the smoothed round trip to the host (ms), or null before the first sample. */
  getSmoothedRttMs?(): number | null;
  close(): void;
}

/** Without an address, why the transport waits: the host is on its way, or it is down. */
export type EndpointWait = "pending" | "down";
/** An endpoint handed over in place (the desktop preload's goat2Host.onHostEndpointChanged, P4-A). */
export interface TransportEndpoint {
  readonly wsUrl: string | null;
  readonly token: string | null;
  readonly status?: "pending" | "ready" | "down";
}

/** Reconnect ladder: 500 ms doubling to 8 s, no jitter (one local host per page), back to 500 ms on every open. */
const WEB_RECONNECT_POLICY: BackoffPolicy = { baseMs: 500, maxMs: 8_000 };
/** How often the page checks that its own event loop kept running, and how late a tick may be. */
const HEARTBEAT_MS = 5_000;
const HEARTBEAT_LATE_MS = 2_000;
/** Close code of a socket that did not answer the wake probe. */
const WAKE_PROBE_CLOSE_CODE = 4008;
/** Without client-ping/1: after a wake, an open socket must show a frame within one ping interval plus the v1 resume budget of 3 s. */
const WAKE_PROBE_MS = PING_INTERVAL_SECS * 1000 + 3_000;

/**
 * True when `url` targets a loopback address (`127.0.0.0/8`, `localhost`, `*.localhost`, or `::1`).
 * Loopback sockets have effectively infinite bandwidth, so skipping `client_ws.zstd/1` avoids host CPU
 * compression and synchronous main-thread pure-TS decompression while preserving compression on remote links.
 */
export function isLoopbackWsUrl(url: string | null): boolean {
  if (!url) return false;
  let hostname: string;
  try {
    hostname = new URL(url).hostname.toLowerCase();
  } catch {
    return false;
  }
  if (
    hostname === "localhost" ||
    hostname.endsWith(".localhost") ||
    hostname === "[::1]" ||
    hostname === "::1" ||
    hostname === "[0:0:0:0:0:0:0:1]"
  ) {
    return true;
  }
  const parts = hostname.split(".");
  if (parts.length === 4 && parts[0] === "127") {
    return parts.every((part) => /^\d{1,3}$/.test(part) && Number(part) <= 255);
  }
  return false;
}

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

/**
 * Real host: `{wsUrl, token}` from preload `window.goat2Host` or `?host=&token=`. Reconnects with backoff.
 * In the desktop app the page loads before the local host is ready (P4-A): the transport starts without an address
 * (closed, connecting nowhere) and `setEndpoint` binds it in place when the host comes up or starts again with a new
 * token, so the page is never reloaded for the host.
 */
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
  private activeProbe: ReturnType<typeof setTimeout> | null = null;
  private probeStartedAt = 0;
  private pingGranted = false;
  private readonly rtt = new SmoothedRtt();
  private heartbeat: ReturnType<typeof setInterval> | null = null;
  private readonly controls = new ControlFrameBuffer({
    now: () => performance.now(),
    onDropped: (reason, count) => recordTransportTrace(reason === "overflow" ? "control_frames_overflow" : "control_frames_expired", count),
  });
  private suspended = false;
  private connectGen = 0;
  private ticketAbort: AbortController | null = null;
  private url: string | null;
  private token: string;
  private stopEndpointUpdates: (() => void) | null = null;
  private zstdCodec: ClientWsZstdCodec | null = null;
  private zstdLoadSettled = false;
  private zstdMode: ClientWsZstdGrantedMode = "off";
  private zstdDisabled = false;
  private terminalBinaryGranted = false;
  private terminalBinaryDisabled = false;
  private transportOfferedForWs: WebSocket | null = null;
  private zstdOfferedForWs: WebSocket | null = null;
  private terminalBinaryOfferedForWs: WebSocket | null = null;
  private readonly loadZstdCodec: () => Promise<ClientWsZstdCodec | null>;
  private readonly mayBeOutdated: ((url: string, token: string) => boolean) | undefined;

  constructor(
    url: string | null,
    token: string | null,
    options?: {
      /** Without an address: whether the host is on its way ("connecting") or not coming by itself ("closed"). */
      readonly waiting?: EndpointWait;
      readonly subscribeEndpoint?: (listener: (endpoint: TransportEndpoint) => void) => () => void;
      /** Test/override hook for loading the lazy `client_ws.zstd/1` codec (defaults to dynamic import). */
      readonly loadZstdCodec?: () => Promise<ClientWsZstdCodec | null>;
      /** A refusal of this token may only mean that it is out of date (hostRefusal.ts): it is then a failed attempt. */
      readonly mayBeOutdated?: (url: string, token: string) => boolean;
    },
  ) {
    this.url = url;
    this.token = token ?? "";
    this.loadZstdCodec = options?.loadZstdCodec ?? loadSharedClientWsZstdCodec;
    this.mayBeOutdated = options?.mayBeOutdated;
    if (url === null) this.state = options?.waiting === "down" ? "closed" : "connecting";
    else this.open();
    if (options?.subscribeEndpoint) {
      this.stopEndpointUpdates = options.subscribeEndpoint((endpoint) =>
        this.setEndpoint(endpoint.wsUrl, endpoint.token, endpoint.status === "down" ? "down" : "pending"),
      );
    }
  }

  /**
   * Points the transport at a new endpoint without a page reload. The same endpoint changes nothing; a new one drops
   * the current socket (and any ticket in flight) and connects at once; null drops it and waits for the next one,
   * "connecting" while the host is on its way (waiting "pending") and "closed" when it is down.
   */
  setEndpoint(url: string | null, token: string | null, waiting: EndpointWait = "pending") {
    const nextToken = token ?? "";
    if (this.closed) return;
    if (url === this.url && nextToken === this.token) {
      if (url === null) this.setWaitingState(waiting);
      return;
    }
    // A live or opening connection to the old endpoint ends as a disconnect: listeners see "closed" first, so the
    // client runs its disconnect cleanup (outbox, pending commands, watches) before it binds to the new host.
    const hadConnection = this.ws !== null || this.ticketAbort !== null || this.state === "open";
    this.url = url;
    this.token = nextToken;
    this.connectGen++;
    this.cancelPendingTicket();
    if (this.timer) { clearTimeout(this.timer); this.timer = null; }
    this.dropSocket();
    // Another host: what was meant for the old one, and its distance, mean nothing there.
    this.controls.clear();
    this.rtt.reset();
    if (hadConnection && this.state !== "closed") this.setState("closed");
    this.backoff.reset();
    if (url === null) {
      this.setWaitingState(waiting);
      return;
    }
    if (this.suspended) {
      this.setState("closed");
      return;
    }
    this.open();
  }

  private setWaitingState(waiting: EndpointWait) {
    const next: ConnectionState = waiting === "down" ? "closed" : "connecting";
    if (this.state !== next) this.setState(next);
  }

  private cancelPendingTicket() {
    if (this.ticketAbort) {
      this.ticketAbort.abort();
      this.ticketAbort = null;
    }
  }

  private scheduleReconnect() {
    if (this.closed || this.suspended || this.url === null) return;
    if (this.timer) clearTimeout(this.timer);
    this.timer = setTimeout(() => this.open(), this.backoff.nextDelayMs());
  }

  private open() {
    if (this.url === null) return;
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
      if ((response.status === 401 || response.status === 403) && this.url !== null && this.mayBeOutdated?.(this.url, this.token) !== true) {
        const reason: AccessRefusal = response.status === 401 ? "authentication" : "permission";
        this.controls.clear();
        for (const cb of this.refusalCbs) cb(reason);
      }
      // The answer can have retired this transport (the window went on with another client).
      if (this.closed) return;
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
    if (this.closed || this.suspended || gen !== this.connectGen || this.url === null) return;
    const u = new URL(this.url);
    u.searchParams.delete("token");
    u.searchParams.delete("ticket");
    if (auth.ticket !== undefined) {
      u.searchParams.set("ticket", auth.ticket);
    } else if (auth.token !== undefined) {
      u.searchParams.set("token", auth.token);
    }
    const ws = new WebSocket(u.toString());
    ws.binaryType = "arraybuffer";
    this.ws = ws;
    this.zstdMode = "off";
    this.terminalBinaryGranted = false;
    this.transportOfferedForWs = null;
    this.zstdOfferedForWs = null;
    this.terminalBinaryOfferedForWs = null;
    if (!this.zstdDisabled && !this.zstdLoadSettled && !isLoopbackWsUrl(this.url)) {
      void this.warmZstdCodec(ws);
    }
    ws.onopen = () => {
      if (this.ws !== ws) return;
      this.backoff.reset();
      // Host latches on the first valid `transport_negotiate` frame; send one combined
      // offer as soon as the lazy zstd codec load has settled (or immediately if settled).
      this.maybeOfferTransportCapabilities(ws);
      this.startHeartbeat(ws);
      this.setState("open");
      // The listeners subscribed again just now; only what they did not send goes out after them.
      this.flushControls(ws);
    };
    ws.onmessage = (ev) => {
      if (this.ws !== ws) return;
      if (this.activeProbe !== null) recordTransportTrace("wake_probe_answered", performance.now() - this.probeStartedAt);
      this.stopProbe();
      const isBinary = typeof ev.data !== "string";
      if (isBinary) {
        const rawBytes =
          ev.data instanceof Uint8Array
            ? ev.data
            : ev.data instanceof ArrayBuffer
              ? new Uint8Array(ev.data)
              : ArrayBuffer.isView(ev.data)
                ? new Uint8Array(ev.data.buffer, ev.data.byteOffset, ev.data.byteLength)
                : null;
        if (rawBytes !== null && isTerminalBinaryFrame(rawBytes)) {
          if (!this.terminalBinaryGranted) {
            this.terminalBinaryDisabled = true;
            ws.close(4007, "terminal_ws_binary_unnegotiated");
            return;
          }
          const decoded = decodeTerminalBinaryFrame(rawBytes);
          if (!decoded.ok) {
            this.terminalBinaryDisabled = true;
            this.terminalBinaryGranted = false;
            ws.close(4007, "terminal_ws_binary_decode_error");
            return;
          }
          const frame = decoded.frame as unknown as HostFrame;
          for (const cb of this.frameCbs) cb(frame);
          return;
        }
      }
      const parsed = parseInboundWireMessage(ev.data, (bytes) => {
        if (this.zstdCodec === null || this.zstdMode === "off") return null;
        const decoded = this.zstdCodec.decodeBinary(bytes, this.zstdMode);
        return decoded.ok ? decoded.text : null;
      });
      if (!parsed.ok) {
        if (isBinary) {
          // Never silently drop a binary frame (could hang a pending command or gap offsets):
          // fail open to identity UTF-8 JSON for this session and close with a browser-valid
          // application close code (4007) so normal reconnect resumes all cursors cleanly.
          this.zstdDisabled = true;
          this.zstdMode = "off";
          ws.close(4007, "client_ws_zstd_decode_error");
        }
        return;
      }
      if (parsed.frame.type === "transport_negotiated") {
        if (this.zstdCodec !== null && this.zstdOfferedForWs === ws) {
          const negotiated = this.zstdCodec.parseNegotiated(parsed.frame);
          this.zstdMode = negotiated.mode;
        } else {
          this.zstdMode = "off";
        }
        const granted = (parsed.frame as { granted?: unknown }).granted;
        this.terminalBinaryGranted =
          this.terminalBinaryOfferedForWs === ws &&
          Array.isArray(granted) &&
          granted.includes(TERMINAL_WS_BINARY_CAP);
        this.pingGranted = Array.isArray(granted) && granted.includes(CLIENT_PING_CAP);
        this.sendPing(ws);
        return;
      }
      const frame = parsed.frame as unknown as HostFrame;
      if (frame.type === "client_pong") {
        this.rtt.answered(frame.id, performance.now());
        return;
      }
      // One sample for each host ping keeps the estimate current without a timer of its own.
      if (frame.type === "ping") this.sendPing(ws);
      for (const cb of this.frameCbs) cb(frame);
    };
    ws.onclose = () => {
      if (this.ws !== ws) return;
      this.ws = null;
      this.dropSocket();
      this.zstdMode = "off";
      this.terminalBinaryGranted = false;
      this.transportOfferedForWs = null;
      this.zstdOfferedForWs = null;
      this.terminalBinaryOfferedForWs = null;
      this.setState("closed");
      this.scheduleReconnect();
    };
  }

  private async warmZstdCodec(ws: WebSocket) {
    let codec: ClientWsZstdCodec | null = null;
    try {
      codec = await this.loadZstdCodec();
    } catch {
      codec = null;
    }
    this.zstdLoadSettled = true;
    if (codec === null) {
      this.zstdDisabled = true;
    } else {
      this.zstdCodec = codec;
    }
    if (this.closed || this.ws !== ws || ws.readyState !== WebSocket.OPEN) return;
    this.maybeOfferTransportCapabilities(ws);
  }

  private maybeOfferTransportCapabilities(ws: WebSocket) {
    if (this.transportOfferedForWs === ws) return;
    if (this.ws !== ws || ws.readyState !== WebSocket.OPEN) return;
    const loopback = isLoopbackWsUrl(this.url);
    if (!loopback && !this.zstdDisabled && !this.zstdLoadSettled) return;

    const offer: string[] = [];
    let offeredZstd = false;
    let offeredTerminalBinary = false;
    if (!loopback && !this.zstdDisabled && this.zstdCodec !== null) {
      const zstdOffer = JSON.parse(this.zstdCodec.offerFrame()) as { offer?: unknown };
      if (Array.isArray(zstdOffer.offer)) {
        for (const token of zstdOffer.offer) {
          if (typeof token === "string") offer.push(token);
        }
        offeredZstd = offer.length > 0;
      }
    }
    if (!this.terminalBinaryDisabled) {
      offer.push(TERMINAL_WS_BINARY_CAP);
      offeredTerminalBinary = true;
    }
    offer.push(CLIENT_PING_CAP, TERMINAL_SEQ_CAP);

    this.transportOfferedForWs = ws;
    this.zstdOfferedForWs = offeredZstd ? ws : null;
    this.terminalBinaryOfferedForWs = offeredTerminalBinary ? ws : null;
    try {
      ws.send(JSON.stringify({ type: "transport_negotiate", offer }));
    } catch {
      this.transportOfferedForWs = null;
      this.zstdOfferedForWs = null;
      this.terminalBinaryOfferedForWs = null;
    }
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
      this.dropSocket();
      this.open();
      return;
    }
    this.startProbe(ws);
  }

  getSmoothedRttMs(): number | null {
    return this.rtt.ms;
  }

  /** Resets backoff and immediately reconnects when disconnected or waiting on a timer (H-41). */
  reconnectNow() {
    if (this.closed || this.url === null) return;
    this.suspended = false;
    this.backoff.reset();
    if (this.timer) {
      clearTimeout(this.timer);
      this.timer = null;
    }
    if (this.ws?.readyState === WebSocket.OPEN) return;
    this.connectGen++;
    this.cancelPendingTicket();
    this.dropSocket();
    this.open();
  }

  /** Lets go of the current socket, whatever its state, with everything that belongs to it. */
  private dropSocket(code?: number, reason?: string) {
    this.stopProbe();
    this.stopHeartbeat();
    this.pingGranted = false;
    this.rtt.connectionLost();
    this.controls.connectionLost();
    const ws = this.ws;
    this.ws = null;
    if (code === undefined) ws?.close();
    else ws?.close(code, reason);
  }

  private flushControls(ws: WebSocket) {
    if (this.ws !== ws || ws.readyState !== WebSocket.OPEN) return;
    const frames = this.controls.take();
    for (const frame of frames) ws.send(JSON.stringify(frame));
    if (frames.length > 0) recordTransportTrace("control_frames_flushed", frames.length);
  }

  private sendPing(ws: WebSocket) {
    if (!this.pingGranted || this.ws !== ws || ws.readyState !== WebSocket.OPEN) return;
    ws.send(JSON.stringify({ type: "client_ping", id: this.rtt.sent(performance.now()), clientTsMs: Date.now() } satisfies ClientFrame));
  }

  /** Is this socket still alive? Any frame from the host answers. A probe that already runs keeps its deadline. */
  private startProbe(ws: WebSocket) {
    if (this.activeProbe !== null && this.probedWs === ws) return;
    this.probedWs = ws;
    if (!this.pingGranted) {
      this.probe.start();
      return;
    }
    this.probe.stop();
    this.probeStartedAt = performance.now();
    this.sendPing(ws);
    this.activeProbe = setTimeout(() => {
      // After a stall the answer may already wait behind this timer: let it in first.
      this.activeProbe = setTimeout(() => this.onProbeSilent(), 0);
    }, wakeProbeTimeoutMs(this.rtt.ms));
  }

  private stopProbe() {
    this.probe.stop();
    if (this.activeProbe !== null) {
      clearTimeout(this.activeProbe);
      this.activeProbe = null;
    }
    this.probedWs = null;
  }

  private onProbeSilent() {
    const ws = this.probedWs;
    const active = this.activeProbe !== null;
    this.stopProbe();
    if (!ws || this.ws !== ws || this.closed) return;
    if (active) {
      recordTransportTrace("wake_probe_timeout", performance.now() - this.probeStartedAt);
      this.dropSocket(WAKE_PROBE_CLOSE_CODE, "wake_probe_timeout");
      this.backoff.reset();
    } else {
      this.dropSocket();
    }
    this.setState("closed");
    this.open();
  }

  /** A tick that comes late means the page was frozen (a throttled tab, App Nap, a sleep nobody announced). */
  private startHeartbeat(ws: WebSocket) {
    this.stopHeartbeat();
    let monotonic = performance.now();
    let wall = Date.now();
    this.heartbeat = setInterval(() => {
      // Some systems stop the monotonic clock during sleep, so the wall clock counts too.
      const elapsed = Math.max(performance.now() - monotonic, Date.now() - wall);
      monotonic = performance.now();
      wall = Date.now();
      if (elapsed > HEARTBEAT_MS + HEARTBEAT_LATE_MS && !this.suspended && this.ws === ws && ws.readyState === WebSocket.OPEN) this.startProbe(ws);
    }, HEARTBEAT_MS);
  }

  private stopHeartbeat() {
    if (this.heartbeat === null) return;
    clearInterval(this.heartbeat);
    this.heartbeat = null;
  }

  private setState(s: ConnectionState) {
    this.state = s;
    for (const cb of this.stateCbs) cb(s);
  }

  send(frame: ClientFrame) {
    this.trySend(frame);
  }
  /** Writes the frame when the socket is open, or keeps a terminal or watch control for the next open. False when
   * neither happened: typing and messages are never kept here. */
  trySend(frame: ClientFrame): boolean {
    if (frame.type === "send_input") recordSendTrace({ clientRequestId: frame.clientRequestId, stage: "websocket_send", readyState: this.ws?.readyState ?? null, bufferedAmount: this.ws?.bufferedAmount ?? null });
    if (this.ws?.readyState !== WebSocket.OPEN) return !this.closed && this.url !== null && this.controls.offer(frame);
    this.ws.send(JSON.stringify(frame));
    this.controls.noteSent(frame);
    return true;
  }
  onFrame(cb: (f: HostFrame) => void) { this.frameCbs.add(cb); return () => { this.frameCbs.delete(cb); }; }
  onState(cb: (s: ConnectionState) => void) { this.stateCbs.add(cb); return () => { this.stateCbs.delete(cb); }; }
  onRefusal(cb: (reason: AccessRefusal) => void) { this.refusalCbs.add(cb); return () => { this.refusalCbs.delete(cb); }; }
  close() {
    this.closed = true;
    this.stopEndpointUpdates?.();
    this.stopEndpointUpdates = null;
    this.connectGen++;
    this.cancelPendingTicket();
    if (this.timer) { clearTimeout(this.timer); this.timer = null; }
    this.dropSocket();
    this.controls.clear();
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
