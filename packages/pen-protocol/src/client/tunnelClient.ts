// Browser-safe /v2/tunnel/<nodeId> multiplexer over a single WebSocket authenticated with a
// single-use POST /v2/ws-ticket carried via Sec-WebSocket-Protocol: pen-v2, pen-ticket.<opaque>.
// Zero Node.js dependencies — runs identically in browser Web Workers, browsers, and Node tests.
import {
  closePayload,
  decodeFrame,
  encodeFrame,
  FrameType,
  Limits as WireLimits,
  readClose,
} from "../wire.ts";
import type { KeyPair } from "./crypto.ts";
import { PenError, reportListenerError } from "./errors.ts";
import {
  GOAT2_NOISE_PROTO,
  type Kind,
  type SessionKeys,
  startInitiator,
} from "./noise.ts";
import { SecureSession } from "./race.ts";
import type { RelayLink, RelaySocketLike } from "./relayClient.ts";
import type { Clock, Random, Timer } from "./runtime.ts";

export const PEN_TUNNEL_SUBPROTOCOL = "pen-v2";
export const PEN_TICKET_SUBPROTOCOL_PREFIX = "pen-ticket.";

export const TUNNEL_LIMITS = Object.freeze({
  message: 1024 * 1024,
  /** Largest Noise record payload that fits inside one tunnel FrameData (1 MiB - 5B mux header). */
  maxFramePayload: 1024 * 1024 - WireLimits.FRAME_HEADER,
  ackEvery: 64 * 1024,
  /** POST /v2/ws-ticket, its body included. */
  ticketMs: 15_000,
  dialMs: 15_000,
  pingMs: 30_000,
  /** Closes 4408 after this long with no pong or valid inbound tunnel frame (2 * pingMs). */
  silenceMs: 60_000,
  handshakeMs: 10_000,
  /** Messages held per logical stream before a receiver attaches. */
  heldMessages: 64,
  heldBytes: 1024 * 1024,
  sendWait: 1024 * 1024,
  sendMax: 4 * 1024 * 1024,
  stallMs: 30_000,
  recheckMs: 25,
  maxStreams: 512,
} as const);

export interface TunnelSocketLike extends RelaySocketLike {
  /** Negotiated subprotocol echoed by the relay (MUST be "pen-v2" or empty; NEVER "pen-ticket.*"). */
  readonly protocol?: string | undefined;
}

export type TunnelSocketFactory = (
  url: string,
  protocols: ReadonlyArray<string>,
) => TunnelSocketLike;

export type TunnelFetchLike = (input: string, init?: RequestInit) => Promise<Response>;

export interface WsTicketRequestOptions {
  readonly relay: string;
  readonly nodeId: string;
  readonly entitlementToken: string;
  readonly fetch: TunnelFetchLike;
  readonly signal?: AbortSignal | undefined;
}

export interface WsTicketResponse {
  readonly ticket: string;
  readonly expiresAtMs: number;
  readonly tunnelPath: string;
}

export interface TunnelDialOptions {
  readonly relay: string;
  readonly nodeId: string;
  readonly ticket: string;
  readonly factory: TunnelSocketFactory;
  readonly clock: Clock;
  /** Optional `?channel=control` query parameter for control-plane streams (never carries secrets). */
  readonly control?: boolean | undefined;
  /** Optional abort signal cancelling an in-flight WebSocket dial. */
  readonly signal?: AbortSignal | undefined;
  /** Optional dial timeout in milliseconds (defaults to TUNNEL_LIMITS.dialMs = 15_000). */
  readonly dialTimeoutMs?: number | undefined;
}

export interface ConnectTunnelWithTicketOptions {
  readonly relay: string;
  readonly nodeId: string;
  readonly entitlementToken: string;
  readonly fetch: TunnelFetchLike;
  readonly factory: TunnelSocketFactory;
  readonly clock: Clock;
  readonly control?: boolean | undefined;
  readonly signal?: AbortSignal | undefined;
  readonly dialTimeoutMs?: number | undefined;
}

export interface TunnelSessionOptions {
  readonly kind: Kind;
  readonly serverNoisePub: Uint8Array;
  readonly localStatic: KeyPair;
  readonly payload: Readonly<Record<string, unknown>>;
  readonly psk?: Uint8Array | undefined;
  /** Noise prologue protocol prefix (defaults to "goat2-pen"). */
  readonly proto?: string | undefined;
  readonly random: Random;
}

export interface OpenedTunnelSession {
  readonly session: SecureSession;
  readonly handshakeHash: Uint8Array;
  readonly sid: number;
}

export interface PenTunnelClient {
  readonly relay: string;
  readonly nodeId: string;
  readonly protocol: string;
  readonly closed: Promise<number>;
  readonly pong: Promise<void>;
  readonly activeStreams: number;
  ping(): void;
  /** Opens a new logical stream on this tunnel by sending FrameOpen and returning a RelayLink. */
  openLink(): RelayLink;
  /** Runs a Noise_IK / IKpsk2 E2EE handshake over a new logical stream on this tunnel. */
  openSession(options: TunnelSessionOptions): Promise<OpenedTunnelSession>;
  close(code?: number): void;
}

const SECURE_RELAY_ORIGIN = /^(?:wss|https):\/\/([a-z0-9.-]+)$/;
const LOOPBACK_RELAY_ORIGIN =
  /^(?:ws|http):\/\/((?:127\.0\.0\.1|localhost|\[::1\])(?::[0-9]{1,5})?)$/;
const NODE_ID_RE = /^[a-z2-7]{26}$/;
const TICKET_TOKEN_RE = /^[A-Za-z0-9_-]{16,256}$/;

export function normalizeTunnelRelayOrigin(relay: string): {
  readonly wsOrigin: string;
  readonly httpOrigin: string;
} {
  const trimmed = relay.trim().replace(/\/+$/, "");
  const secure = SECURE_RELAY_ORIGIN.exec(trimmed);
  if (secure !== null && secure[1] !== undefined) {
    return { wsOrigin: "wss://" + secure[1], httpOrigin: "https://" + secure[1] };
  }
  const loopback = LOOPBACK_RELAY_ORIGIN.exec(trimmed);
  if (loopback !== null && loopback[1] !== undefined) {
    return { wsOrigin: "ws://" + loopback[1], httpOrigin: "http://" + loopback[1] };
  }
  throw new PenError("relay-url", "a relay is a wss/https origin (ws/http only on loopback)");
}

function assertNodeId(nodeId: string): void {
  if (!NODE_ID_RE.test(nodeId)) {
    throw new PenError("node-id", "a node id is 26 base32 characters");
  }
}

function toBytes(data: unknown): Uint8Array | null {
  if (data instanceof ArrayBuffer) return new Uint8Array(data);
  if (ArrayBuffer.isView(data)) {
    return new Uint8Array(data.buffer, data.byteOffset, data.byteLength);
  }
  return null;
}

/**
 * Exchanges a signed Ed25519 entitlement JWT for a single-use, 30s, node-bound opaque ticket
 * via `POST /v2/ws-ticket`. Never places tokens in URL query strings.
 */
export async function requestWsTicket(options: WsTicketRequestOptions): Promise<WsTicketResponse> {
  const { httpOrigin } = normalizeTunnelRelayOrigin(options.relay);
  assertNodeId(options.nodeId);
  const token = options.entitlementToken.trim();
  if (token.length === 0) {
    throw new PenError("entitlement-required", "an entitlement bearer token is required");
  }
  const response = await options.fetch(httpOrigin + "/v2/ws-ticket", {
    method: "POST",
    headers: {
      Authorization: "Bearer " + token,
      "Content-Type": "application/json",
    },
    body: JSON.stringify({ nodeId: options.nodeId }),
    cache: "no-store",
    ...(options.signal === undefined ? {} : { signal: options.signal }),
  });
  if (!response.ok) {
    throw new PenError(
      "ws-ticket-failed",
      `ws-ticket request failed with HTTP ${response.status}`,
      { closeCode: response.status === 401 || response.status === 403 ? 4403 : undefined },
    );
  }
  let parsed: unknown;
  try {
    parsed = await response.json();
  } catch (cause) {
    throw new PenError("ws-ticket-invalid", "ws-ticket response was not valid JSON", { cause });
  }
  if (typeof parsed !== "object" || parsed === null) {
    throw new PenError("ws-ticket-invalid", "ws-ticket response was not an object");
  }
  const record = parsed as Record<string, unknown>;
  const ticket = typeof record["ticket"] === "string" ? record["ticket"] : "";
  const expiresAtMs = typeof record["expiresAtMs"] === "number" ? record["expiresAtMs"] : NaN;
  const tunnelPath = typeof record["tunnelPath"] === "string" ? record["tunnelPath"] : "";
  const expectedPath = "/v2/tunnel/" + options.nodeId;
  if (!TICKET_TOKEN_RE.test(ticket)) {
    throw new PenError("ws-ticket-invalid", "ws-ticket response carried an invalid ticket");
  }
  if (!Number.isFinite(expiresAtMs) || expiresAtMs <= 0) {
    throw new PenError("ws-ticket-invalid", "ws-ticket response carried an invalid expiresAtMs");
  }
  if (tunnelPath !== expectedPath) {
    throw new PenError("ws-ticket-invalid", "ws-ticket tunnelPath did not match nodeId");
  }
  return { ticket, expiresAtMs, tunnelPath };
}

/**
 * Dials `/v2/tunnel/<nodeId>` using a single-use ticket carried in
 * `Sec-WebSocket-Protocol: pen-v2, pen-ticket.<opaque>` (never in URL query strings).
 */
export function dialTunnel(options: TunnelDialOptions): Promise<PenTunnelClient> {
  const { wsOrigin } = normalizeTunnelRelayOrigin(options.relay);
  assertNodeId(options.nodeId);
  const ticket = options.ticket.trim();
  if (!TICKET_TOKEN_RE.test(ticket)) {
    return Promise.reject(new PenError("ws-ticket-invalid", "invalid ws ticket format"));
  }
  if (options.signal?.aborted === true) {
    return Promise.reject(new PenError("dial-abandoned", "the tunnel dial was abandoned"));
  }
  const dialTimeoutMs = options.dialTimeoutMs ?? TUNNEL_LIMITS.dialMs;
  if (!Number.isFinite(dialTimeoutMs) || dialTimeoutMs <= 0) {
    return Promise.reject(
      new PenError("dial-timeout", "dialTimeoutMs must be a positive finite number"),
    );
  }
  const url =
    wsOrigin +
    "/v2/tunnel/" +
    options.nodeId +
    (options.control === true ? "?channel=control" : "");
  const protocols: ReadonlyArray<string> = [
    PEN_TUNNEL_SUBPROTOCOL,
    PEN_TICKET_SUBPROTOCOL_PREFIX + ticket,
  ];
  const socket = options.factory(url, protocols);
  socket.binaryType = "arraybuffer";
  const client = new TunnelMux(
    wsOrigin,
    options.nodeId,
    socket,
    options.clock,
    dialTimeoutMs,
    options.signal,
  );
  return client.opened;
}

/**
 * Full browser handshake: `POST /v2/ws-ticket` -> `/v2/tunnel/<nodeId>` WebSocket with
 * `Sec-WebSocket-Protocol: pen-v2, pen-ticket.<opaque>`. A late ticket rejects without aborting `options.signal`.
 */
export async function connectTunnelWithTicket(options: ConnectTunnelWithTicketOptions): Promise<PenTunnelClient> {
  const { clock, signal } = options;
  if (signal?.aborted) throw new PenError("dial-abandoned", "the tunnel dial was abandoned");
  const request = new AbortController();
  const abandon = (): void => request.abort();
  signal?.addEventListener("abort", abandon, { once: true });
  let timer: Timer | undefined;
  const late = new Promise<never>((_resolve, reject) => {
    timer = clock.setTimer(TUNNEL_LIMITS.ticketMs, () => {
      reject(new PenError("dial-timeout", "the relay did not answer the ws-ticket request in time", { closeCode: 4408 }));
      request.abort();
    });
  });
  const minted = await Promise.race([requestWsTicket({ ...options, signal: request.signal }), late]).finally(() => {
    timer?.cancel();
    signal?.removeEventListener("abort", abandon);
  });
  return dialTunnel({ ...options, ticket: minted.ticket });
}

class TunnelMux implements PenTunnelClient {
  readonly opened: Promise<PenTunnelClient>;
  readonly pong: Promise<void>;
  readonly closed: Promise<number>;
  readonly relay: string;
  readonly nodeId: string;
  readonly #socket: TunnelSocketLike;
  readonly #clock: Clock;
  #protocol = "";
  #resolveOpened!: (client: PenTunnelClient) => void;
  #rejectOpened!: (error: unknown) => void;
  #resolvePong!: () => void;
  #resolveClosed!: (code: number) => void;
  #state: "connecting" | "open" | "closed" = "connecting";
  #closeCode = 1006;
  #received = 0;
  #acked = 0;
  #nextSid = 0;
  #streams = new Map<number, TunnelStreamLink>();
  #dialTimer: Timer | undefined;
  #dialSignal: AbortSignal | undefined;
  #onDialAbort: (() => void) | undefined;
  #pingTimer: Timer | undefined;
  #watchdogTimer: Timer | undefined;
  #lastHeard = 0;
  #recheckTimer: Timer | undefined;
  #stallSince: number | undefined;
  #writers: Array<{ resolve: () => void; reject: (error: unknown) => void }> = [];
  #queued: Array<() => void> = [];
  #depth = 0;

  constructor(
    relay: string,
    nodeId: string,
    socket: TunnelSocketLike,
    clock: Clock,
    dialTimeoutMs: number = TUNNEL_LIMITS.dialMs,
    signal?: AbortSignal,
  ) {
    this.relay = relay;
    this.nodeId = nodeId;
    this.#socket = socket;
    this.#clock = clock;
    this.opened = new Promise((resolve, reject) => {
      this.#resolveOpened = resolve;
      this.#rejectOpened = reject;
    });
    this.pong = new Promise((resolve) => {
      this.#resolvePong = resolve;
    });
    this.closed = new Promise((resolve) => {
      this.#resolveClosed = resolve;
    });
    this.opened.catch(() => undefined);

    socket.addEventListener("open", () => this.#event(() => this.#onOpen()));
    socket.addEventListener("message", (event) => this.#event(() => this.#onMessage(event.data)));
    socket.addEventListener("close", (event) =>
      this.#event(() => this.#finish(typeof event.code === "number" ? event.code : 1006, false)),
    );
    socket.addEventListener("error", () =>
      this.#event(() => {
        if (this.#state === "closed") return;
        this.#finish(1006, false, () => this.#closeSocket(undefined));
      }),
    );

    if (signal?.aborted === true) {
      this.close(1000);
      return;
    }

    this.#dialTimer = this.#clock.setTimer(dialTimeoutMs, () => {
      this.#event(() => {
        if (this.#state !== "connecting") return;
        this.#finish(
          4408,
          true,
          () => this.#closeSocket(undefined),
          new PenError("dial-timeout", `the relay tunnel did not open within ${dialTimeoutMs} ms`, {
            closeCode: 4408,
          }),
        );
      });
    });

    if (signal !== undefined) {
      const onAbort = (): void => {
        this.#event(() => {
          if (this.#state !== "connecting") return;
          this.close(1000);
        });
      };
      this.#dialSignal = signal;
      this.#onDialAbort = onAbort;
      signal.addEventListener("abort", onAbort, { once: true });
    }
  }

  get protocol(): string {
    return this.#protocol;
  }

  get activeStreams(): number {
    return this.#streams.size;
  }

  #event(handle: () => void): void {
    if (this.#depth === 0) {
      this.#step(handle);
      return;
    }
    this.#queued.push(handle);
  }

  #step(run: () => void): void {
    this.#depth += 1;
    try {
      run();
    } finally {
      this.#depth -= 1;
      if (this.#depth === 0) {
        for (let next = this.#queued.shift(); next !== undefined; next = this.#queued.shift()) {
          this.#depth += 1;
          try {
            next();
          } catch (error) {
            reportListenerError(error);
          } finally {
            this.#depth -= 1;
          }
        }
      }
    }
  }

  #clearDialGuards(): void {
    this.#dialTimer?.cancel();
    this.#dialTimer = undefined;
    if (this.#dialSignal !== undefined && this.#onDialAbort !== undefined) {
      this.#dialSignal.removeEventListener("abort", this.#onDialAbort);
    }
    this.#dialSignal = undefined;
    this.#onDialAbort = undefined;
  }

  #onOpen(): void {
    if (this.#state !== "connecting") return;
    this.#clearDialGuards();
    this.#state = "open";
    if (typeof this.#socket.extensions === "string" && this.#socket.extensions !== "") {
      this.#rejectOpened(
        new PenError("relay-extension", "the relay tunnel negotiated an extension", {
          closeCode: 4402,
        }),
      );
      this.close(4402);
      return;
    }
    const negotiated = typeof this.#socket.protocol === "string" ? this.#socket.protocol : "";
    if (
      negotiated.includes(PEN_TICKET_SUBPROTOCOL_PREFIX) ||
      (negotiated !== "" && negotiated !== PEN_TUNNEL_SUBPROTOCOL)
    ) {
      this.#rejectOpened(
        new PenError("relay-subprotocol", "the relay echoed an invalid or secret subprotocol", {
          closeCode: 4402,
        }),
      );
      this.close(4402);
      return;
    }
    this.#protocol = negotiated;
    this.#lastHeard = this.#clock.now();
    this.#schedulePing();
    this.#scheduleWatchdog();
    this.#resolveOpened(this);
  }

  #schedulePing(): void {
    this.#pingTimer = this.#clock.setTimer(TUNNEL_LIMITS.pingMs, () => {
      this.#pingTimer = undefined;
      if (this.#state !== "open") return;
      this.#sendControl("ping");
      if (this.#state === "open") this.#schedulePing();
    });
  }

  #scheduleWatchdog(): void {
    const now = this.#clock.now();
    if (now < this.#lastHeard) this.#lastHeard = now;
    const remaining = TUNNEL_LIMITS.silenceMs - (now - this.#lastHeard);
    if (remaining <= 0) {
      this.close(4408);
      return;
    }
    this.#watchdogTimer = this.#clock.setTimer(remaining, () => {
      this.#watchdogTimer = undefined;
      if (this.#state !== "open") return;
      this.#scheduleWatchdog();
    });
  }

  #onMessage(data: unknown): void {
    if (this.#state !== "open") return;
    if (typeof data === "string") {
      if (data === "pong") {
        this.#lastHeard = this.#clock.now();
        this.#resolvePong();
      } else {
        this.close(1003);
      }
      return;
    }
    const bytes = toBytes(data);
    if (bytes === null) {
      this.close(1003);
      return;
    }
    if (bytes.length > TUNNEL_LIMITS.message) {
      this.close(1009);
      return;
    }
    this.#received += bytes.length;
    if (this.#received - this.#acked >= TUNNEL_LIMITS.ackEvery) {
      this.#acked = this.#received;
      this.#sendControl("a:" + this.#received);
      if (this.#state !== "open") return;
    }
    const frame = decodeFrame(bytes);
    if (frame === null || (frame.type !== FrameType.Data && frame.type !== FrameType.Close)) {
      this.close(4402);
      return;
    }
    if (frame.type === FrameType.Close) {
      const code = readClose(frame.payload);
      if (code === null) {
        this.close(4402);
        return;
      }
      this.#lastHeard = this.#clock.now();
      const stream = this.#streams.get(frame.sid);
      if (stream === undefined) return;
      this.#streams.delete(frame.sid);
      stream.finishFromPeer(code);
      return;
    }
    this.#lastHeard = this.#clock.now();
    const stream = this.#streams.get(frame.sid);
    if (stream === undefined) return;
    stream.deliver(frame.payload.slice());
  }

  ping(): void {
    this.#sendText("ping");
  }

  #allocateSid(): number {
    if (this.#streams.size >= TUNNEL_LIMITS.maxStreams) {
      throw new PenError("tunnel-streams-exhausted", "maximum concurrent tunnel streams reached", {
        closeCode: 4429,
      });
    }
    for (let tries = 0; tries < TUNNEL_LIMITS.maxStreams + 2; tries += 1) {
      this.#nextSid = (this.#nextSid + 1) >>> 0;
      if (this.#nextSid === 0) this.#nextSid = 1;
      if (!this.#streams.has(this.#nextSid)) return this.#nextSid;
    }
    throw new PenError("tunnel-streams-exhausted", "no free tunnel stream id", {
      closeCode: 4429,
    });
  }

  openLink(): RelayLink {
    if (this.#state !== "open") throw this.#closedError();
    const sid = this.#allocateSid();
    const stream = new TunnelStreamLink(this, sid);
    this.#streams.set(sid, stream);
    try {
      this.sendBinary(encodeFrame(FrameType.Open, sid));
    } catch (error) {
      this.#streams.delete(sid);
      stream.finishFromPeer(this.#closeCode);
      throw error;
    }
    return stream;
  }

  async openSession(options: TunnelSessionOptions): Promise<OpenedTunnelSession> {
    if (this.#state !== "open") throw this.#closedError();
    const initiator = startInitiator({
      kind: options.kind,
      nodeId: this.nodeId,
      remoteStatic: options.serverNoisePub,
      localStatic: options.localStatic,
      payload: options.payload,
      ...(options.psk === undefined ? {} : { psk: options.psk }),
      proto: options.proto ?? GOAT2_NOISE_PROTO,
      random: options.random,
    });
    const link = this.openLink() as TunnelStreamLink;
    let timer: Timer | undefined;
    try {
      link.send(initiator.message1);
      const timeout = new Promise<never>((_resolve, reject) => {
        timer = this.#clock.setTimer(TUNNEL_LIMITS.handshakeMs, () => {
          reject(new PenError("handshake-timeout", "no message 2 within 10 s", { closeCode: 4408 }));
          link.close(4408);
        });
      });
      const message2 = await Promise.race([link.receive(), timeout]);
      let keys: SessionKeys;
      try {
        keys = initiator.readMessage2(message2);
      } catch (error) {
        link.close(4400);
        throw error;
      }
      // Send empty key-confirmation record (message 0) before returning SecureSession.
      link.send(keys.send.seal(new Uint8Array(0)));
      return {
        session: new SecureSession(link, keys),
        handshakeHash: keys.handshakeHash,
        sid: link.sid,
      };
    } catch (error) {
      link.close(error instanceof PenError && error.closeCode !== undefined ? error.closeCode : 4400);
      throw error;
    } finally {
      timer?.cancel();
    }
  }

  sendBinary(frame: Uint8Array): void {
    if (this.#state !== "open") throw this.#closedError();
    if (frame.length > TUNNEL_LIMITS.message) {
      throw new PenError("message-too-large", "a tunnel frame is at most 1 MiB");
    }
    try {
      this.#step(() => this.#socket.send(frame));
    } catch (error) {
      this.#abort();
      throw error;
    }
    this.#checkBuffered();
  }

  sendStreamClose(sid: number, code: number): void {
    this.#streams.delete(sid);
    if (this.#state !== "open") return;
    const wireCode = code >= 1000 && code <= 4999 ? code : 1000;
    try {
      this.sendBinary(encodeFrame(FrameType.Close, sid, closePayload(wireCode)));
    } catch {
      // Tunnel failure already closes remaining streams.
    }
  }

  #sendText(text: string): void {
    if (this.#state !== "open") return;
    try {
      this.#step(() => this.#socket.send(text));
    } catch (error) {
      this.#abort();
      throw error;
    }
    this.#checkBuffered();
  }

  #sendControl(text: string): void {
    try {
      this.#sendText(text);
    } catch {
      // Closed by #abort.
    }
  }

  writable(): Promise<void> {
    if (this.#state === "closed") return Promise.reject(this.#closedError());
    if (this.#buffered() < TUNNEL_LIMITS.sendWait) return Promise.resolve();
    return new Promise((resolve, reject) => {
      this.#writers.push({ resolve, reject });
      this.#checkBuffered();
    });
  }

  #buffered(): number {
    const value = this.#socket.bufferedAmount;
    if (typeof value !== "number" || !Number.isFinite(value) || value < 0) {
      this.close(4408);
      throw new PenError("relay-buffer", "the relay socket does not report its buffered bytes", {
        closeCode: 4408,
      });
    }
    return value;
  }

  #checkBuffered(): void {
    if (this.#state !== "open") return;
    const buffered = this.#buffered();
    if (buffered > TUNNEL_LIMITS.sendMax) {
      this.close(4408);
      return;
    }
    if (buffered < TUNNEL_LIMITS.sendWait) {
      this.#stallSince = undefined;
      for (const writer of this.#writers.splice(0)) writer.resolve();
      return;
    }
    this.#stallSince ??= this.#clock.now();
    if (this.#clock.now() - this.#stallSince >= TUNNEL_LIMITS.stallMs) {
      this.close(4408);
      return;
    }
    if (this.#recheckTimer === undefined) {
      this.#recheckTimer = this.#clock.setTimer(TUNNEL_LIMITS.recheckMs, () => {
        this.#recheckTimer = undefined;
        try {
          this.#checkBuffered();
        } catch {
          // Handled inside #buffered.
        }
      });
    }
  }

  close(code = 1000): void {
    if (this.#state === "closed") return;
    const socketCode = this.#state === "connecting" ? undefined : code;
    this.#finish(code, true, () => this.#closeSocket(socketCode));
  }

  #abort(): void {
    if (this.#state === "closed") return;
    this.#finish(1006, true, () => this.#closeSocket(undefined));
  }

  #closeSocket(code: number | undefined): void {
    this.#step(() => {
      try {
        if (code === undefined) this.#socket.close();
        else this.#socket.close(code);
      } catch {
        // Ignore close errors from already-broken sockets.
      }
    });
  }

  #closedError(): PenError {
    return new PenError("relay-closed", "the relay tunnel closed " + this.#closeCode, {
      closeCode: this.#closeCode,
    });
  }

  #finish(code: number, local: boolean, closeSocket?: () => void, openError?: PenError): void {
    if (this.#state === "closed") return;
    const wasConnecting = this.#state === "connecting";
    this.#state = "closed";
    this.#closeCode = code;
    this.#clearDialGuards();
    this.#pingTimer?.cancel();
    this.#pingTimer = undefined;
    this.#watchdogTimer?.cancel();
    this.#watchdogTimer = undefined;
    this.#recheckTimer?.cancel();
    this.#recheckTimer = undefined;
    const error = this.#closedError();
    if (wasConnecting) {
      this.#rejectOpened(
        openError ?? (local ? new PenError("dial-abandoned", "the tunnel dial was abandoned") : error),
      );
    }
    for (const writer of this.#writers.splice(0)) writer.reject(error);
    const active = Array.from(this.#streams.values());
    this.#streams.clear();
    this.#resolveClosed(code);
    closeSocket?.();
    for (const stream of active) {
      stream.finishFromPeer(code);
    }
  }
}

class TunnelStreamLink implements RelayLink {
  readonly relay: string;
  readonly sid: number;
  readonly pong: Promise<void>;
  readonly closed: Promise<number>;
  readonly #mux: TunnelMux;
  #resolveClosed!: (code: number) => void;
  #closed = false;
  #closeCode = 1006;
  #closeRequests = 0;
  #attached = false;
  #draining = false;
  #closeDeferred = false;
  #toldClose: ((code: number) => void) | undefined;
  #held: Array<Uint8Array> = [];
  #heldBytes = 0;
  #receivers: Array<{ resolve: (message: Uint8Array) => void; reject: (error: unknown) => void }> =
    [];
  #receiver: ((message: Uint8Array) => void) | undefined;
  #onClose: ((code: number) => void) | undefined;

  constructor(mux: TunnelMux, sid: number) {
    this.#mux = mux;
    this.relay = mux.relay;
    this.sid = sid;
    this.pong = mux.pong;
    this.closed = new Promise((resolve) => {
      this.#resolveClosed = resolve;
    });
  }

  deliver(message: Uint8Array): void {
    if (this.#closed) return;
    if (this.#receiver !== undefined) {
      this.#invokeReceiver(this.#receiver, message);
      return;
    }
    const waiter = this.#receivers.shift();
    if (waiter !== undefined) {
      waiter.resolve(message);
      return;
    }
    if (
      this.#held.length >= TUNNEL_LIMITS.heldMessages ||
      this.#heldBytes + message.length > TUNNEL_LIMITS.heldBytes
    ) {
      this.close(4408);
      return;
    }
    this.#held.push(message);
    this.#heldBytes += message.length;
  }

  #invokeReceiver(receiver: (message: Uint8Array) => void, message: Uint8Array): void {
    try {
      receiver(message);
    } catch (error) {
      this.close(1011);
      reportListenerError(error);
    }
  }

  receive(): Promise<Uint8Array> {
    const held = this.#held.shift();
    if (held !== undefined) {
      this.#heldBytes -= held.length;
      return Promise.resolve(held);
    }
    if (this.#closed) return Promise.reject(this.#closedError());
    return new Promise((resolve, reject) => this.#receivers.push({ resolve, reject }));
  }

  attach(receiver: (message: Uint8Array) => void, onClose?: (code: number) => void): void {
    if (this.#attached) throw new PenError("relay-attached", "a relay link takes one receiver");
    this.#attached = true;
    this.#onClose = onClose;
    const closedBefore = this.#closed;
    const requests = this.#closeRequests;
    this.#draining = true;
    try {
      while (this.#closeRequests === requests) {
        const message = this.#held.shift();
        if (message === undefined) break;
        this.#heldBytes -= message.length;
        this.#invokeReceiver(receiver, message);
      }
    } finally {
      this.#draining = false;
    }
    this.#held = [];
    this.#heldBytes = 0;
    this.#receiver = receiver;
    if (closedBefore || this.#closeDeferred) {
      this.#closeDeferred = false;
      this.#notifyClose();
    }
  }

  send(message: Uint8Array): void {
    if (this.#closed) throw this.#closedError();
    if (message.length > TUNNEL_LIMITS.maxFramePayload) {
      throw new PenError("message-too-large", "a tunnel stream message is too large");
    }
    this.#mux.sendBinary(encodeFrame(FrameType.Data, this.sid, message));
  }

  ping(): void {
    this.#mux.ping();
  }

  writable(): Promise<void> {
    if (this.#closed) return Promise.reject(this.#closedError());
    return this.#mux.writable();
  }

  close(code: number): void {
    this.#closeRequests += 1;
    if (this.#closed) return;
    this.#finish(code);
    this.#mux.sendStreamClose(this.sid, code);
  }

  finishFromPeer(code: number): void {
    this.#finish(code);
  }

  #finish(code: number): void {
    if (this.#closed) return;
    this.#closed = true;
    this.#closeCode = code;
    const error = this.#closedError();
    for (const waiter of this.#receivers.splice(0)) waiter.reject(error);
    this.#resolveClosed(code);
    if (this.#draining) this.#closeDeferred = true;
    else this.#notifyClose();
  }

  #notifyClose(): void {
    const observer = this.#onClose;
    if (observer === undefined || observer === this.#toldClose) return;
    this.#toldClose = observer;
    try {
      observer(this.#closeCode);
    } catch (error) {
      reportListenerError(error);
    }
  }

  #closedError(): PenError {
    return new PenError("relay-closed", "the tunnel stream closed " + this.#closeCode, {
      closeCode: this.#closeCode,
    });
  }
}
