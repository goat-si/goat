// Browser-side E2EE Pen Relay Transport for M6 Hosted Workspace (#363, #353 §6.9).
// Acquires a single-use 30s node-bound ticket via POST /v2/ws-ticket (Bearer entitlement, no query secrets)
// and upgrades WebSocket with Sec-WebSocket-Protocol ["pen-v2", "pen-ticket.<opaque>"].
// Supports AbortController-interruptible wake reconnect (Antigravity uDc pattern).
import type { AccessRefusal, ConnectionState, Transport } from "../host/transport.ts";
import type { ClientFrame, HostFrame } from "../host/wire.ts";

export interface WsTicketResponse {
  readonly ticket: string;
  readonly expiresAtMs: number;
  readonly tunnelPath: string;
}

export const RELAY_WS_TICKET_RE = /^[A-Za-z0-9_-]{16,256}$/;

export interface PenBrowserTransportConfig {
  readonly relayHttpBase: string;
  readonly nodeId: string;
  readonly getEntitlementJwt: () => Promise<string | null> | string | null;
  /** Required E2EE frame codec (wraps Noise_IK encryption via @goat/pen-protocol tunnelClient). */
  readonly encodeFrame: (frame: ClientFrame) => string | Uint8Array;
  readonly decodeFrame: (payload: string | ArrayBuffer) => HostFrame | null;
  readonly fetchImpl?: (input: RequestInfo | URL, init?: RequestInit) => Promise<Response>;
  readonly webSocketFactory?: (url: string, protocols: ReadonlyArray<string>) => WebSocket;
}

function isLoopbackHostname(hostname: string): boolean {
  const lower = hostname.toLowerCase();
  return lower === "127.0.0.1" || lower === "localhost" || lower === "::1" || lower === "[::1]";
}

export function validateRelayHttpBase(raw: string): URL {
  let base: URL;
  try {
    base = new URL(raw);
  } catch {
    throw new Error("relay_insecure_scheme");
  }
  if (base.username || base.password) {
    throw new Error("relay_insecure_scheme");
  }
  if (base.protocol === "http:") {
    if (!isLoopbackHostname(base.hostname)) {
      throw new Error("relay_insecure_scheme");
    }
  } else if (base.protocol !== "https:") {
    throw new Error("relay_insecure_scheme");
  }
  return base;
}

export function buildRelayTunnelWsUrl(relayHttpBase: string, tunnelPath: string): string {
  const base = validateRelayHttpBase(relayHttpBase);
  base.protocol = base.protocol === "http:" ? "ws:" : "wss:";
  base.pathname = tunnelPath.startsWith("/") ? tunnelPath : `/${tunnelPath}`;
  base.search = "";
  base.hash = "";
  return base.toString();
}

export function buildRelayWsSubprotocols(ticket: string): readonly [string, string] {
  if (!RELAY_WS_TICKET_RE.test(ticket)) {
    throw new Error("ws_ticket_malformed");
  }
  return ["pen-v2", `pen-ticket.${ticket}`];
}

export async function requestRelayWsTicket(opts: {
  readonly relayHttpBase: string;
  readonly nodeId: string;
  readonly entitlementJwt: string;
  readonly signal?: AbortSignal;
  readonly fetchImpl?: (input: RequestInfo | URL, init?: RequestInit) => Promise<Response>;
}): Promise<WsTicketResponse> {
  const base = validateRelayHttpBase(opts.relayHttpBase);
  const fetchFn = opts.fetchImpl ?? globalThis.fetch;
  const endpoint = new URL("/v2/ws-ticket", base).toString();
  const res = await fetchFn(endpoint, {
    method: "POST",
    cache: "no-store",
    signal: opts.signal ?? null,
    headers: {
      Authorization: `Bearer ${opts.entitlementJwt}`,
      "Content-Type": "application/json",
    },
    body: JSON.stringify({ nodeId: opts.nodeId }),
  });
  if (res.status === 401) throw new Error("ws_ticket_unauthorized");
  if (res.status === 403) throw new Error("ws_ticket_forbidden");
  if (!res.ok) throw new Error(`ws_ticket_failed_${res.status}`);
  const body = (await res.json()) as Partial<WsTicketResponse>;
  const expectedTunnelPath = `/v2/tunnel/${opts.nodeId}`;
  if (
    typeof body.ticket !== "string" ||
    !RELAY_WS_TICKET_RE.test(body.ticket) ||
    body.tunnelPath !== expectedTunnelPath
  ) {
    throw new Error("ws_ticket_malformed");
  }
  return {
    ticket: body.ticket,
    expiresAtMs: typeof body.expiresAtMs === "number" ? body.expiresAtMs : Date.now() + 30_000,
    tunnelPath: body.tunnelPath,
  };
}

export class PenBrowserTransport implements Transport {
  state: ConnectionState = "connecting";
  private readonly cfg: PenBrowserTransportConfig;
  private readonly frameCbs = new Set<(frame: HostFrame) => void>();
  private readonly stateCbs = new Set<(state: ConnectionState) => void>();
  private readonly refusalCbs = new Set<(reason: AccessRefusal) => void>();
  private ws: WebSocket | null = null;
  private abortController: AbortController | null = null;
  private reconnectTimer: ReturnType<typeof setTimeout> | null = null;
  private backoffMs = 500;
  private closed = false;

  constructor(cfg: PenBrowserTransportConfig) {
    if (typeof cfg.encodeFrame !== "function" || typeof cfg.decodeFrame !== "function") {
      throw new Error("pen_e2ee_codec_required");
    }
    this.cfg = cfg;
    void this.connect();
  }

  private setState(next: ConnectionState): void {
    if (this.state === next) return;
    this.state = next;
    for (const cb of this.stateCbs) cb(next);
  }

  private emitRefusal(reason: AccessRefusal): void {
    for (const cb of this.refusalCbs) cb(reason);
  }

  /** Interrupts any in-flight sleep/backoff and reconnects immediately (wake-from-sleep handler). */
  public forceReconnect(): void {
    if (this.closed) return;
    this.backoffMs = 500;
    this.teardownSocket();
    void this.connect();
  }

  private teardownSocket(): void {
    if (this.reconnectTimer !== null) {
      clearTimeout(this.reconnectTimer);
      this.reconnectTimer = null;
    }
    if (this.abortController !== null) {
      this.abortController.abort();
      this.abortController = null;
    }
    if (this.ws !== null) {
      try {
        this.ws.close();
      } catch {
        // Ignore close errors on already-closed sockets.
      }
      this.ws = null;
    }
  }

  private scheduleReconnect(): void {
    if (this.closed) return;
    if (this.reconnectTimer !== null) clearTimeout(this.reconnectTimer);
    const delay = this.backoffMs;
    this.backoffMs = Math.min(delay * 2, 15_000);
    this.reconnectTimer = setTimeout(() => {
      this.reconnectTimer = null;
      void this.connect();
    }, delay);
  }

  private async connect(): Promise<void> {
    if (this.closed) return;
    this.teardownSocket();
    this.setState("connecting");
    const controller = new AbortController();
    this.abortController = controller;

    try {
      const jwt = await this.cfg.getEntitlementJwt();
      if (this.closed || controller.signal.aborted) return;
      if (!jwt) {
        this.emitRefusal("authentication");
        this.setState("closed");
        return;
      }

      const ticketRes = await requestRelayWsTicket({
        relayHttpBase: this.cfg.relayHttpBase,
        nodeId: this.cfg.nodeId,
        entitlementJwt: jwt,
        signal: controller.signal,
        ...(this.cfg.fetchImpl ? { fetchImpl: this.cfg.fetchImpl } : {}),
      });
      if (this.closed || controller.signal.aborted) return;

      const wsUrl = buildRelayTunnelWsUrl(this.cfg.relayHttpBase, ticketRes.tunnelPath);
      const protocols = buildRelayWsSubprotocols(ticketRes.ticket);
      const factory =
        this.cfg.webSocketFactory ?? ((url: string, protos: ReadonlyArray<string>) => new WebSocket(url, [...protos]));
      const ws = factory(wsUrl, protocols);
      this.ws = ws;

      ws.addEventListener("open", () => {
        if (this.ws !== ws || this.closed) return;
        const negotiated = typeof ws.protocol === "string" ? ws.protocol : "";
        if (negotiated.includes("pen-ticket.") || (negotiated !== "" && negotiated !== "pen-v2")) {
          this.ws = null;
          try {
            ws.close(4402, "unexpected websocket subprotocol");
          } catch {
            // Ignore close error on malformed upgrade.
          }
          this.emitRefusal("authentication");
          this.setState("closed");
          return;
        }
        const extensions = typeof ws.extensions === "string" ? ws.extensions.trim() : "";
        if (extensions !== "") {
          this.ws = null;
          try {
            ws.close(4402, "unexpected websocket extensions");
          } catch {
            // Ignore close error on malformed upgrade.
          }
          this.emitRefusal("authentication");
          this.setState("closed");
          return;
        }
        this.backoffMs = 500;
        this.setState("open");
      });

      ws.addEventListener("message", (event) => {
        if (this.ws !== ws || this.closed) return;
        const frame = this.cfg.decodeFrame(event.data as string | ArrayBuffer);
        if (frame) {
          for (const cb of this.frameCbs) cb(frame);
        }
      });

      ws.addEventListener("close", (event) => {
        if (this.ws !== ws) return;
        this.ws = null;
        if (event.code === 4401) this.emitRefusal("authentication");
        if (event.code === 4403) this.emitRefusal("permission");
        this.setState("closed");
        if (!this.closed && event.code !== 4401 && event.code !== 4403) {
          this.scheduleReconnect();
        }
      });
    } catch (err) {
      if (this.closed || controller.signal.aborted) return;
      const msg = err instanceof Error ? err.message : "";
      if (msg === "ws_ticket_unauthorized" || msg === "relay_insecure_scheme") {
        this.emitRefusal("authentication");
        this.setState("closed");
        return;
      }
      if (msg === "ws_ticket_forbidden") {
        this.emitRefusal("permission");
        this.setState("closed");
        return;
      }
      this.setState("closed");
      this.scheduleReconnect();
    }
  }

  public send(frame: ClientFrame): void {
    if (!this.ws || this.state !== "open") return;
    const payload = this.cfg.encodeFrame(frame);
    this.ws.send(payload);
  }

  public onFrame(cb: (frame: HostFrame) => void): () => void {
    this.frameCbs.add(cb);
    return () => this.frameCbs.delete(cb);
  }

  public onState(cb: (state: ConnectionState) => void): () => void {
    this.stateCbs.add(cb);
    return () => this.stateCbs.delete(cb);
  }

  public onRefusal(cb: (reason: AccessRefusal) => void): () => void {
    this.refusalCbs.add(cb);
    return () => this.refusalCbs.delete(cb);
  }

  public close(): void {
    this.closed = true;
    this.teardownSocket();
    this.setState("closed");
  }
}
