// M6-LIVE Noise_IK E2EE HostClient Transport over `@goat/pen-protocol` (`TunnelClient` + `PenWebSocket`).
// Bridges authenticated hosted-web sessions (`hostedAuth.ts`) directly into `HostClient` (`HostProvider.tsx`):
// POST /v2/ws-ticket -> /v2/tunnel/<nodeId> -> Noise_IK (with signed same-account `login.Assertion` for `goat2`)
// -> PenStream -> HTTP/1.1 WebSocket upgrade `GET /ws` -> JSON `ClientFrame` / `HostFrame`.
import { fromBase64Url } from "@goat/pen-protocol/client/bytes";
import { KEY_LENGTH } from "@goat/pen-protocol/client/crypto";
import { PenError } from "@goat/pen-protocol/client/errors";
import { GOAT2_NOISE_PROTO, Kind } from "@goat/pen-protocol/client/noise";
import { makePenWebSocketConstructor, type PenWebSocketLike } from "@goat/pen-protocol/client/pen-websocket";
import { makePenFetch, type PenFetch } from "@goat/pen-protocol/client/pen-fetch";
import type { Clock, Random } from "@goat/pen-protocol/client/runtime";
import { openStream, type PenStream } from "@goat/pen-protocol/client/stream";
import {
  connectTunnelWithTicket,
  type PenTunnelClient,
  type TunnelFetchLike,
  type TunnelSocketFactory,
  type TunnelSocketLike,
} from "@goat/pen-protocol/client/tunnel-client";
import type { AccessRefusal, ConnectionState, Transport } from "../host/transport.ts";
import type { ClientFrame, HostFrame } from "../host/wire.ts";
import {
  getHostedAuthSnapshot,
  subscribeHostedAuth,
  type HostedAuthHost,
  type HostedAuthSession,
} from "./hostedAuth.ts";
import { registerHostedLiveHandlers, syncHostedLiveWorkspace } from "./hostedRuntime.ts";

const PEN_SERVICE_HTTP_ORIGIN = "http://goat2.pen";
const PEN_SERVICE_WS_URL = "ws://goat2.pen/ws";
const INITIAL_BACKOFF_MS = 1_000;
const MAX_BACKOFF_MS = 15_000;

export interface HostedPenTransportOptions {
  readonly fetch?: TunnelFetchLike;
  readonly factory?: TunnelSocketFactory;
  readonly clock?: Clock;
  readonly random?: Random;
  /** Optional noise protocol override (defaults to `GOAT2_NOISE_PROTO = "goat2-pen"`). */
  readonly noiseProto?: string;
}

const DEFAULT_CLOCK: Clock = {
  now: () => Date.now(),
  setTimer(ms, fn) {
    const id = setTimeout(fn, ms);
    return { cancel: () => clearTimeout(id) };
  },
};

function defaultRandom(length: number): Uint8Array {
  const bytes = new Uint8Array(length);
  globalThis.crypto.getRandomValues(bytes);
  return bytes;
}

function defaultSocketFactory(url: string, protocols: ReadonlyArray<string>): TunnelSocketLike {
  return new WebSocket(url, [...protocols]) as unknown as TunnelSocketLike;
}

function defaultFetch(input: string, init?: RequestInit): Promise<Response> {
  return globalThis.fetch(input, init);
}

/**
 * Builds the exact Noise_IK message 1 payload JSON for same-account browser admission on service `goat2`.
 * Strictly keeps `assertion` to `{ body, sig }` (no outer `kid`, matching Go `login.Assertion` strictjson).
 */
export function buildHostedNoiseSessionPayload(session: HostedAuthSession): Readonly<Record<string, unknown>> {
  return {
    v: 1,
    stream: "service",
    name: "goat2",
    assertion: {
      body: session.assertion.body,
      sig: session.assertion.sig,
    },
  };
}

export class HostedPenTransport implements Transport {
  state: ConnectionState = "closed";
  private readonly fetchFn: TunnelFetchLike;
  private readonly socketFactory: TunnelSocketFactory;
  private readonly clock: Clock;
  private readonly random: Random;
  private readonly noiseProto: string;
  private readonly frameCbs = new Set<(frame: HostFrame) => void>();
  private readonly stateCbs = new Set<(state: ConnectionState) => void>();
  private readonly refusalCbs = new Set<(reason: AccessRefusal) => void>();
  private readonly unsubscribeAuth: () => void;

  private activeSession: HostedAuthSession | null = null;
  private activeNodeId: string | null = null;
  private dialGen = 0;
  private abortController: AbortController | null = null;
  private tunnel: PenTunnelClient | null = null;
  private stream: PenStream | null = null;
  private penWs: PenWebSocketLike | null = null;
  /** HTTP over new streams of the open Noise session (ART-UX: artifact renders and their storage bridge). */
  private http: PenFetch | null = null;
  private reconnectTimer: ReturnType<typeof setTimeout> | null = null;
  private backoffMs = INITIAL_BACKOFF_MS;
  private closed = false;

  constructor(options: HostedPenTransportOptions = {}) {
    this.fetchFn = options.fetch ?? defaultFetch;
    this.socketFactory = options.factory ?? defaultSocketFactory;
    this.clock = options.clock ?? DEFAULT_CLOCK;
    this.random = options.random ?? defaultRandom;
    this.noiseProto = options.noiseProto ?? GOAT2_NOISE_PROTO;

    registerHostedLiveHandlers({
      onRetry: () => this.forceReconnect(),
    });
    this.unsubscribeAuth = subscribeHostedAuth(() => this.syncWithAuthStore());
    this.syncWithAuthStore();
  }

  private setState(next: ConnectionState): void {
    if (this.state === next) return;
    this.state = next;
    for (const cb of this.stateCbs) cb(next);
  }

  private emitRefusal(reason: AccessRefusal): void {
    for (const cb of this.refusalCbs) cb(reason);
  }

  private syncWithAuthStore(): void {
    if (this.closed) return;
    const snap = getHostedAuthSnapshot();
    if (snap.status !== "authenticated" || !snap.session || !snap.activeNodeId) {
      this.activeSession = null;
      this.activeNodeId = null;
      this.teardownActiveDial();
      this.setState("closed");
      return;
    }
    const targetHost =
      snap.session.hosts.find((h) => h.nodeId === snap.activeNodeId) ?? snap.session.hosts[0] ?? null;
    if (!targetHost) {
      this.activeSession = null;
      this.activeNodeId = null;
      this.teardownActiveDial();
      this.setState("closed");
      return;
    }
    if (this.activeSession === snap.session && this.activeNodeId === targetHost.nodeId) {
      return;
    }
    this.activeSession = snap.session;
    this.activeNodeId = targetHost.nodeId;
    this.backoffMs = INITIAL_BACKOFF_MS;
    void this.dialHost(snap.session, targetHost);
  }

  public forceReconnect(): void {
    if (this.closed) return;
    const snap = getHostedAuthSnapshot();
    if (snap.status !== "authenticated" || !snap.session) return;
    const targetHost =
      snap.session.hosts.find((h) => h.nodeId === (snap.activeNodeId ?? this.activeNodeId)) ??
      snap.session.hosts[0] ??
      null;
    if (!targetHost) return;
    this.activeSession = snap.session;
    this.activeNodeId = targetHost.nodeId;
    this.backoffMs = INITIAL_BACKOFF_MS;
    void this.dialHost(snap.session, targetHost);
  }

  private teardownActiveDial(): void {
    this.dialGen += 1;
    this.http = null;
    if (this.reconnectTimer !== null) {
      clearTimeout(this.reconnectTimer);
      this.reconnectTimer = null;
    }
    if (this.abortController !== null) {
      this.abortController.abort();
      this.abortController = null;
    }
    const ws = this.penWs;
    this.penWs = null;
    if (ws) {
      try {
        ws.close(1000, "reconnecting");
      } catch {
        // Ignore close errors on already-closed sockets.
      }
    }
    const stream = this.stream;
    this.stream = null;
    if (stream) {
      try {
        stream.close(1000);
      } catch {
        // Ignore close errors.
      }
    }
    const tunnel = this.tunnel;
    this.tunnel = null;
    if (tunnel) {
      try {
        tunnel.close(1000);
      } catch {
        // Ignore close errors.
      }
    }
  }

  private scheduleReconnect(session: HostedAuthSession, host: HostedAuthHost): void {
    if (this.closed) return;
    if (this.activeSession !== session || this.activeNodeId !== host.nodeId) return;
    if (this.reconnectTimer !== null) clearTimeout(this.reconnectTimer);
    const delay = this.backoffMs;
    this.backoffMs = Math.min(delay * 2, MAX_BACKOFF_MS);
    syncHostedLiveWorkspace({ path: "reconnecting" });
    this.reconnectTimer = setTimeout(() => {
      this.reconnectTimer = null;
      if (this.closed || this.activeSession !== session || this.activeNodeId !== host.nodeId) return;
      void this.dialHost(session, host);
    }, delay);
  }

  private async dialHost(session: HostedAuthSession, host: HostedAuthHost): Promise<void> {
    if (this.closed) return;
    this.teardownActiveDial();
    const gen = this.dialGen;
    const controller = new AbortController();
    this.abortController = controller;
    this.setState("connecting");
    syncHostedLiveWorkspace({ path: "reconnecting", activeNodeId: host.nodeId });

    const serverNoisePub = fromBase64Url(host.noisePub);
    if (!serverNoisePub || serverNoisePub.length !== KEY_LENGTH) {
      this.emitRefusal("authentication");
      this.setState("closed");
      return;
    }

    try {
      const tunnel = await connectTunnelWithTicket({
        relay: session.relayUrl,
        nodeId: host.nodeId,
        entitlementToken: session.entitlement,
        fetch: this.fetchFn,
        factory: this.socketFactory,
        clock: this.clock,
        signal: controller.signal,
      });
      if (this.closed || gen !== this.dialGen) {
        tunnel.close(1000);
        return;
      }
      this.tunnel = tunnel;

      const opened = await tunnel.openSession({
        kind: Kind.Session,
        serverNoisePub,
        localStatic: session.localNoise,
        payload: buildHostedNoiseSessionPayload(session),
        proto: this.noiseProto,
        random: this.random,
      });
      if (this.closed || gen !== this.dialGen) {
        opened.session.close(1000);
        tunnel.close(1000);
        return;
      }

      const stream = openStream(opened.session);
      this.stream = stream;
      this.http = makePenFetch({
        origin: PEN_SERVICE_HTTP_ORIGIN,
        openStream: async () => openStream(opened.session),
        clock: this.clock,
      });

      const createPenWs = makePenWebSocketConstructor({
        origin: PEN_SERVICE_HTTP_ORIGIN,
        openStream: async () => stream,
        clock: this.clock,
        random: this.random,
      });
      const penWs = createPenWs(PEN_SERVICE_WS_URL);
      this.penWs = penWs;

      penWs.addEventListener("open", () => {
        if (this.closed || gen !== this.dialGen || this.penWs !== penWs) return;
        this.backoffMs = INITIAL_BACKOFF_MS;
        syncHostedLiveWorkspace({ gate: "ready", path: "relay_e2ee", activeNodeId: host.nodeId });
        this.setState("open");
      });

      penWs.addEventListener("message", (event) => {
        if (this.closed || gen !== this.dialGen || this.penWs !== penWs) return;
        if (typeof event.data !== "string") return;
        let frame: HostFrame;
        try {
          frame = JSON.parse(event.data) as HostFrame;
        } catch {
          return;
        }
        for (const cb of this.frameCbs) cb(frame);
      });

      penWs.addEventListener("close", (event) => {
        if (gen !== this.dialGen || this.penWs !== penWs) return;
        this.penWs = null;
        const code = typeof event.code === "number" ? event.code : 1006;
        if (code === 4401) {
          this.emitRefusal("authentication");
          syncHostedLiveWorkspace({ gate: "session_revoked", path: "offline" });
          this.setState("closed");
          return;
        }
        if (code === 4403) {
          this.emitRefusal("permission");
          syncHostedLiveWorkspace({ gate: "session_revoked", path: "offline" });
          this.setState("closed");
          return;
        }
        this.setState("closed");
        this.scheduleReconnect(session, host);
      });
    } catch (err) {
      if (this.closed || gen !== this.dialGen || controller.signal.aborted) return;
      const closeCode = err instanceof PenError ? err.closeCode : undefined;
      if (closeCode === 4401) {
        this.emitRefusal("authentication");
        syncHostedLiveWorkspace({ gate: "session_revoked", path: "offline" });
        this.setState("closed");
        return;
      }
      if (closeCode === 4403) {
        this.emitRefusal("permission");
        syncHostedLiveWorkspace({ gate: "session_revoked", path: "offline" });
        this.setState("closed");
        return;
      }
      this.setState("closed");
      this.scheduleReconnect(session, host);
    }
  }

  /** ART-UX: an HTTP fetch to this host over the open E2EE session (the Pen service origin http://goat2.pen), or null
   * while no session is open. Artifact renders, attachment uploads and their storage calls use it: the hosted page
   * cannot reach the host's loopback HTTP directly, and nothing it sends leaves the tunnel. */
  public httpFetch(): PenFetch | null {
    return this.state === "open" ? this.http : null;
  }

  /** Enables composer attachment uploads over the active E2EE Pen HTTP tunnel (`http://goat2.pen`). */
  public get uploadHttpBase(): string | null {
    return this.state === "open" && this.http !== null ? PEN_SERVICE_HTTP_ORIGIN : null;
  }

  public send(frame: ClientFrame): void {
    if (!this.penWs || this.state !== "open") return;
    this.penWs.send(JSON.stringify(frame));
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
    this.unsubscribeAuth();
    this.teardownActiveDial();
    this.setState("closed");
  }
}
