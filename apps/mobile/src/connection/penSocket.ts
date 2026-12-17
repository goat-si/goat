import { createReconnectBackoff, type ReconnectBackoffController } from "@goat2/client";
import type * as PenModule from "@goat/mobile-pen-native";
import type * as Socket from "effect/socket/Socket";
import {
  PEN_OVER_CAP_BACKOFF_MS,
  isPenOverCapClose,
  isPenOverCapError,
  type MobileSocketGovernor,
  type MobileSocketLease,
  type MobileSocketRole,
  type MobileSocketRouteKind,
} from "./mobile-socket-governor";
import { dialPenRelays, loadPenRelays, rustDialRelays } from "./penRelays";
import { loadPenShell } from "./penShell";
import { loadPenNative } from "../native/lazyNativeModules";
import { penFailureOf, penPaths } from "./penPaths";
import { resolveRustPenAdapter } from "./penTransportBridge";
import { resolvePenHttpMediaNative, rustPenHttpUsed } from "./penHttpMediaBackend";
import {
  freezePenTransportFallbackToGo,
  markPenTransportRustActivated,
  penTransportLaunch,
} from "./penTransportSwitch";
import { CLOSE_UNSUPPORTED_DATA, decodeSchemaBinary, looksLikeSchemaBinary } from "./schemaBinaryCodec";
import type { attachMobileClientCore, resolveClientCoreNative, SocketClientCoreSession } from "./client-core";
import {
  clientWsZstdNative,
  localOffer,
  readGrant,
  schemaBinaryNative,
  type ClientWsZstdMode,
  type SchemaBinaryNative,
} from "./transportNegotiation";

/** "activity": frames native code kept from "message" (the Rust client core's heartbeat for this socket). */
type EventType = "open" | "message" | "close" | "error" | "activity";
type Listener = (event: Socket.WebSocketEvent) => void;
type Subscription = { remove(): void };

/** The key is loaded at dial time and never becomes part of the saved target. */
export interface PenSocketOptions {
  nodeId: string;
  noisePub: string;
  relays: string[];
  /** The machine's direct addresses from its pairing QR (v1.7); a relay-less machine has only these. */
  direct?: readonly string[];
  loadNoiseKey: () => Promise<string>;
  governor?: MobileSocketGovernor;
  backoff?: ReconnectBackoffController;
  now?: () => number;
  role?: MobileSocketRole;
  routeKind?: MobileSocketRouteKind;
  purpose?: PenModule.SocketPurpose;
  /** Dialed beside a resumed socket for the same machine (resume race); see the governor. */
  racing?: boolean;
  /**
   * The upgrade probe's dial: the machine's relay winner is forgotten first, so its direct candidates get their head
   * start again (a relay that won the last dial would otherwise win this one by default).
   */
  preferDirect?: boolean;
  /** Whether the app is in the foreground; an upgrade dial (preferDirect) fails at once when it is not. */
  isForeground?: () => boolean;
  /**
   * Called when the machine answers that it no longer lists this phone (removed or replaced there): the definite
   * refusal, never a plain 4401. Machine sockets only; a pairing socket's refusal is the machine store's.
   */
  onNotListed?: () => void;
  /** The machine's environment id, used when routing subscriptions to the Rust client core. */
  environmentId?: string;
  /** Attach the linked Rust core to machine sockets. A missing hook or null session keeps JS routing. */
  attachClientCore?: typeof attachMobileClientCore;
  /** Optional module lookup only. Attaching still needs the live socket ID. */
  resolveClientCore?: typeof resolveClientCoreNative;
  /**
   * Advertise `client_ws.zstd/1` (`dict:09b78446ef28d6cc`) during transport negotiation when true.
   * Falls back cleanly to uncompressed JSON when the host or build does not grant it.
   */
  clientWsZstd?: boolean;
}

let nextRequest = 0;
const requestPrefix = `${Date.now().toString(36)}-${Math.random().toString(36).slice(2)}`;
const GOVERNOR_TOUCH_THROTTLE_MS = 1_000;
export const MAX_UNGOVERNED_PEN_SOCKET_NODES = 256;
const ungovernedNodeBackoffs = new Map<string, ReconnectBackoffController>();
const ungovernedOverCapUntilByNode = new Map<string, number>();

function setBoundedMapEntry<V>(map: Map<string, V>, key: string, value: V, limit: number): void {
  if (map.has(key)) {
    map.delete(key);
  } else if (map.size >= limit) {
    const oldest = map.keys().next();
    if (!oldest.done) {
      map.delete(oldest.value);
    }
  }
  map.set(key, value);
}

function recordUngovernedOverCap(nodeId: string, nowMs: number): number {
  const until = nowMs + PEN_OVER_CAP_BACKOFF_MS;
  const existing = ungovernedOverCapUntilByNode.get(nodeId) ?? 0;
  const nextUntil = Math.max(existing, until);
  if (!ungovernedOverCapUntilByNode.has(nodeId) && ungovernedOverCapUntilByNode.size >= MAX_UNGOVERNED_PEN_SOCKET_NODES) {
    for (const [key, exp] of ungovernedOverCapUntilByNode) {
      if (exp <= nowMs) ungovernedOverCapUntilByNode.delete(key);
    }
  }
  setBoundedMapEntry(ungovernedOverCapUntilByNode, nodeId, nextUntil, MAX_UNGOVERNED_PEN_SOCKET_NODES);
  return nextUntil;
}

function getUngovernedOverCapUntilMs(nodeId: string, nowMs: number): number | null {
  const until = ungovernedOverCapUntilByNode.get(nodeId);
  if (until === undefined) return null;
  if (until <= nowMs) {
    ungovernedOverCapUntilByNode.delete(nodeId);
    return null;
  }
  return until;
}

function getUngovernedBackoff(nodeId: string): ReconnectBackoffController {
  let controller = ungovernedNodeBackoffs.get(nodeId);
  if (controller === undefined) {
    controller = createReconnectBackoff();
  }
  setBoundedMapEntry(ungovernedNodeBackoffs, nodeId, controller, MAX_UNGOVERNED_PEN_SOCKET_NODES);
  return controller;
}

/** Evicts module-level ungoverned backoff and over-cap tracking for an unpaired or removed node. */
export function forgetPenSocketNodeState(nodeId: string): void {
  ungovernedNodeBackoffs.delete(nodeId);
  ungovernedOverCapUntilByNode.delete(nodeId);
}

/** Diagnostic count of tracked ungoverned PenSocket node entries (bounded by MAX_UNGOVERNED_PEN_SOCKET_NODES). */
export function getUngovernedPenSocketNodeCount(): {
  readonly backoffs: number;
  readonly overCap: number;
} {
  return {
    backoffs: ungovernedNodeBackoffs.size,
    overCap: ungovernedOverCapUntilByNode.size,
  };
}

export function getPenSocketBackoff(
  nodeId: string,
  governor?: MobileSocketGovernor,
): ReconnectBackoffController {
  return governor !== undefined ? governor.getBackoff(nodeId) : getUngovernedBackoff(nodeId);
}

export function getPenSocketReconnectDelayMs(
  nodeId: string,
  governor?: MobileSocketGovernor,
): number {
  if (governor !== undefined) {
    return governor.getReconnectDelayMs(nodeId);
  }
  const jitterDelay = getUngovernedBackoff(nodeId).nextDelayMs();
  const nowMs = Date.now();
  const until = getUngovernedOverCapUntilMs(nodeId, nowMs);
  return until !== null ? Math.max(jitterDelay, until - nowMs) : jitterDelay;
}

/** How long a dial waits for another backend's idle HTTP sessions to give their phone slots back (natively bounded too). */
const FREE_HTTP_SLOTS_WAIT_MS = 1_500;

function boundedNative(call: () => Promise<unknown>): Promise<void> {
  let timer: ReturnType<typeof setTimeout> | undefined;
  const bound = new Promise<void>((resolve) => {
    timer = setTimeout(resolve, FREE_HTTP_SLOTS_WAIT_MS);
  });
  let work: Promise<unknown>;
  try {
    work = call().catch(() => undefined);
  } catch {
    work = Promise.resolve();
  }
  return Promise.race([work.then(() => undefined), bound]).finally(() => clearTimeout(timer));
}

/**
 * A Go socket or pairing dial needs a phone slot of its own (contract "Phone slots", 4 per key): this key's idle
 * sessions at the node in a running Rust HTTP service give theirs back first (mobile Pen L2-E). No Rust service is
 * started for it.
 */
async function freeRustHttpSlots(noiseKey: string, nodeId: string): Promise<void> {
  if (!rustPenHttpUsed()) return;
  await boundedNative(async () => {
    const native = await resolvePenHttpMediaNative();
    if (native === null || !native.started() || typeof native.closeIdleForNode !== "function") return;
    await native.closeIdleForNode(JSON.stringify({ noiseKey, nodeId }));
  });
}

/** The same for a Rust socket and the Go HTTP pool; the caller checked this process made Go dials. */
function freeGoHttpSlots(noiseKey: string, nodeId: string): Promise<void> {
  return boundedNative(async () => {
    const Pen = await loadPenNative();
    await Pen.closeIdleTunnelSessionsForNode(noiseKey, nodeId);
  });
}

/** Each machine's open machine sockets (Part 8 TS-4: a person's "Try direct connection" redials them). */
const liveMachineSockets = new Map<string, Set<PenSocket>>();

/**
 * startTurn returns only a sequence. Watch the paired machine for its exact
 * input.accepted while this command is in flight. No listener between turns.
 */
export function observePenInput(
  nodeId: string,
  threadId: string,
  commandId: string,
  onAccepted: (inputId: string) => void,
) {
  const sockets = [...(liveMachineSockets.get(nodeId) ?? [])];
  const receive: Listener = event => {
    if (!("data" in event) || typeof event.data !== "string" || !event.data.includes(commandId)) return;
    let frame;
    try { frame = JSON.parse(event.data); } catch { return; }
    if (frame?.threadId !== threadId || frame.machine != null) return;
    const lines = frame.type === "thread_event" ? [frame.line] :
      frame.type === "thread_event_batch" || frame.type === "page" ? frame.lines : null;
    if (!Array.isArray(lines)) return;
    for (const line of lines) {
      if (line?.type === "input.accepted" && line.clientRequestId === commandId &&
          typeof line.inputId === "string" && line.inputId.length > 0) {
        onAccepted(line.inputId);
        return;
      }
    }
  };
  for (const socket of sockets) socket.addEventListener("message", receive);
  return () => {
    for (const socket of sockets) socket.removeEventListener("message", receive);
  };
}

/** Close code of a socket ended so its machine redials over the direct path: retryable, never a refusal. */
export const PEN_REDIAL_CLOSE_CODE = 4000;

/** How long an upgrade dial waits for the relay winner to be forgotten (a native call on a shared queue) before dialing. */
export const FORGET_NODE_RELAY_WINNER_WAIT_MS = 1_500;

/**
 * Ends one machine's open machine sockets so the supervisor dials it again at once (its backoff is reset first). The
 * person asked for it ("Try direct connection"); the caller forgot the node's relay win first, so the new dial gives the
 * direct candidates their head start and still races the relays. Pairing sockets and other machines are left alone.
 * Returns how many sockets it ended.
 */
export function redialPenMachine(nodeId: string, governor?: MobileSocketGovernor): number {
  const sockets = [...(liveMachineSockets.get(nodeId) ?? [])].filter((socket) => socket.readyState === 1);
  if (sockets.length === 0) return 0;
  resetPenSocketBackoffOnNetworkChange(nodeId, governor);
  for (const socket of sockets) socket.close(PEN_REDIAL_CLOSE_CODE, "trying the direct path");
  return sockets.length;
}

export function resetPenSocketBackoffOnNetworkChange(
  nodeId?: string,
  governor?: MobileSocketGovernor,
): void {
  if (governor !== undefined) {
    if (nodeId !== undefined) {
      governor.getBackoff(nodeId).resetOnNetworkChange();
    } else {
      governor.onNetworkPathChanged();
    }
    return;
  }
  if (nodeId !== undefined) {
    ungovernedNodeBackoffs.get(nodeId)?.resetOnNetworkChange();
    return;
  }
  for (const controller of ungovernedNodeBackoffs.values()) {
    controller.resetOnNetworkChange();
  }
}

/** Forgets one node's relay winner, waiting at most ms; a failure or an older native build dials anyway. */
function forgetRelayWinnerWithin(Pen: typeof PenModule, nodeId: string, ms: number): Promise<void> {
  return new Promise((resolve) => {
    const timer = setTimeout(resolve, ms);
    const done = () => {
      clearTimeout(timer);
      resolve();
    };
    try {
      Pen.forgetNodeRelayWinner(nodeId).then(done, done);
    } catch {
      done();
    }
  });
}

export class PenSocket implements Socket.WebSocketLike {
  readyState = 0;
  /** The native error that failed this socket (e.g. a CodedError with code ERR_PEN_REFUSED for a 4401 at dial). */
  failure: unknown;
  isOverCap = false;
  private readonly requestId = `${requestPrefix}-${++nextRequest}`;
  private readonly listeners = new Map<EventType, Set<{ listener: Listener; once: boolean }>>();
  private readonly backoff: ReconnectBackoffController;
  private backoffDisconnected = false;
  private lastReconnectDelayMs: number | null = null;
  private socketId: string | undefined;
  private subscriptions: Subscription[] = [];
  private opening = false;
  private native: typeof PenModule | undefined;
  private governorLease: MobileSocketLease | undefined;
  private lastGovernorTouchMs = 0;
  /** Set while this machine socket counts in penPaths (Part 8 TS-4: the machine's path and diagnosis). */
  private pathRecorded = false;
  /** The open session's path as native reports it; null while unknown. */
  private pathRead: Promise<"direct" | "relay" | null> | undefined;
  /** The transport offer waiting for the host's answer (Part 9 P9-1 + Part 14/16 client_ws.zstd/1). */
  private negotiation: { readonly offer: readonly string[]; readonly reqId: string } | undefined;
  /** Set once the host granted the codec with the credit window; until then binary frames are refused. */
  private binary: SchemaBinaryNative | undefined;
  /** Negotiated `client_ws.zstd/1` mode (`"off"` until granted by the host). */
  private zstdMode: ClientWsZstdMode = "off";
  private clientCoreSession: SocketClientCoreSession | null = null;
  /** Monotonic/wall timestamp when this machine socket entered OPEN (used to keep backoff reset accurate across races). */
  private openedAtMs: number | null = null;

  constructor(private readonly options: PenSocketOptions) {
    this.backoff = options.backoff ?? getPenSocketBackoff(options.nodeId, options.governor);
    if (options.governor !== undefined) {
      this.governorLease = options.governor.acquireSocket({
        socketId: this.requestId,
        nodeId: options.nodeId,
        ...(options.role !== undefined ? { role: options.role } : {}),
        routeKind: options.routeKind ?? "relay",
        ...(options.racing === true ? { racing: true } : {}),
        close: () => {
          this.close(1000, "governor-evicted");
        },
      });
    }
    void this.open();
  }

  /** Returns the reconnect delay for this node, including any 60s OverCap backoff floor. */
  getReconnectDelayMs(): number {
    if (this.lastReconnectDelayMs !== null) {
      return this.lastReconnectDelayMs;
    }
    const delay = this.computeReconnectDelayMs();
    this.lastReconnectDelayMs = delay;
    return delay;
  }

  /**
   * Returns the remaining OverCap reconnect backoff delay without advancing backoff state,
   * or `null` when no OverCap backoff window is active.
   */
  peekReconnectDelayMs(): number | null {
    const nowMs = this.options.now?.() ?? Date.now();
    if (this.options.governor !== undefined) {
      const governorUntil = this.options.governor.getOverCapUntilMs(this.options.nodeId);
      if (governorUntil === null) {
        return null;
      }
      const remaining = governorUntil - nowMs;
      if (remaining > 0) {
        return remaining;
      }
      // Governor confirmed an active OverCap window under its own clock, which can differ
      // from Date.now() when a custom governor clock is injected without `options.now`.
      return this.lastReconnectDelayMs !== null && this.lastReconnectDelayMs >= PEN_OVER_CAP_BACKOFF_MS
        ? this.lastReconnectDelayMs
        : PEN_OVER_CAP_BACKOFF_MS;
    }
    const ungovernedUntil = getUngovernedOverCapUntilMs(this.options.nodeId, nowMs);
    if (ungovernedUntil === null) {
      return null;
    }
    const remaining = ungovernedUntil - nowMs;
    return remaining > 0 ? remaining : null;
  }

  private recordOverCap(): void {
    this.isOverCap = true;
    if (this.options.governor !== undefined) {
      this.options.governor.recordOverCap(this.options.nodeId, PEN_OVER_CAP_BACKOFF_MS);
    } else {
      recordUngovernedOverCap(this.options.nodeId, this.options.now?.() ?? Date.now());
    }
  }

  private computeReconnectDelayMs(): number {
    if (this.options.governor !== undefined && this.options.backoff === undefined) {
      return this.options.governor.getReconnectDelayMs(this.options.nodeId);
    }
    const jitterDelay = this.backoff.nextDelayMs();
    const nowMs = this.options.now?.() ?? Date.now();
    const governorUntil = this.options.governor?.getOverCapUntilMs(this.options.nodeId) ?? null;
    const ungovernedUntil =
      this.options.governor === undefined
        ? getUngovernedOverCapUntilMs(this.options.nodeId, nowMs)
        : null;
    const until = Math.max(governorUntil ?? 0, ungovernedUntil ?? 0);
    return until > nowMs ? Math.max(jitterDelay, until - nowMs) : jitterDelay;
  }

  /** Resets this node's reconnect backoff immediately on an OS network path change. */
  resetOnNetworkChange(): void {
    this.backoff.resetOnNetworkChange();
    this.lastReconnectDelayMs = null;
  }

  /** Current reconnect backoff attempt count for this node. */
  getBackoffAttempt(): number {
    return this.backoff.getAttempt();
  }

  /** The open session's path ("direct" or "relay"); null before it opened, after close, or when native cannot tell. */
  penPath(): Promise<"direct" | "relay" | null> {
    if (this.readyState !== 1 || this.pathRead === undefined) return Promise.resolve(null);
    return this.pathRead.then((path) => (this.readyState === 1 ? path : null));
  }

  addEventListener(type: EventType, listener: Listener, options?: { readonly once?: boolean }): void {
    if (this.readyState === 3) return;
    let entries = this.listeners.get(type);
    if (!entries) this.listeners.set(type, entries = new Set());
    for (const entry of entries) {
      if (entry.listener === listener) return;
    }
    entries.add({ listener, once: options?.once === true });
  }

  removeEventListener(type: EventType, listener: Listener): void {
    const entries = this.listeners.get(type);
    if (!entries) return;
    for (const entry of entries) if (entry.listener === listener) entries.delete(entry);
    if (entries.size === 0) this.listeners.delete(type);
  }

  send(data: string | Uint8Array<ArrayBuffer>): void {
    // As a browser WebSocket: sending while CONNECTING throws; after close() started the data is dropped silently.
    if (this.readyState >= 2) return;
    if (this.readyState !== 1 || this.socketId === undefined || this.native === undefined) {
      throw new Error("INVALID_STATE_ERR");
    }
    if (typeof data !== "string" && looksLikeSchemaBinary(data)) {
      this.sendSchemaBinary(this.socketId, data);
      return;
    }
    const text = typeof data === "string" ? data : new TextDecoder("utf-8", { fatal: true }).decode(data);
    this.clientCoreSession?.beforeSend(text);
    this.touchGovernorLease();
    void this.native.sendText(this.socketId, text).catch((error: unknown) => {
      // Suppress send rejections caused by a concurrent app-initiated close().
      if (this.readyState < 2) this.fail(error);
    });
  }

  /** Whether the host granted SchemaBinary on this socket. */
  schemaBinaryGranted(): boolean {
    return this.binary !== undefined;
  }

  /** Negotiated `client_ws.zstd/1` mode on this socket (`"off"`, `"raw"`, or `"dict"`). */
  clientWsZstdMode(): ClientWsZstdMode {
    return this.zstdMode;
  }

  /** Whether the Rust client core is currently attached to this socket. */
  clientCoreAttached(): boolean {
    return this.clientCoreSession?.isActive() === true;
  }

  /**
   * A SchemaBinary frame: refused with 1003 without a grant, as the host and the native bridge refuse
   * one; with a grant its checked JSON text goes out as a binary frame.
   */
  private sendSchemaBinary(socketId: string, data: Uint8Array): void {
    if (this.binary === undefined) {
      this.close(CLOSE_UNSUPPORTED_DATA, "binary frames need transport negotiation");
      return;
    }
    const decoded = decodeSchemaBinary(data);
    if (!decoded.ok || decoded.frame.text === undefined) {
      this.close(decoded.ok ? 1002 : decoded.closeCode, decoded.ok ? "acknowledgements are sent natively" : decoded.reason);
      return;
    }
    this.clientCoreSession?.beforeSend(decoded.frame.text);
    this.touchGovernorLease();
    void this.binary.sendSchemaBinary(socketId, decoded.frame.text).catch((error: unknown) => {
      if (this.readyState < 2) this.fail(error);
    });
  }

  /**
   * Offers SchemaBinary and/or `client_ws.zstd/1` only when the native bridge exposes the
   * corresponding decoder/offer hook; a bridge without binary zstd support stays on plain JSON.
   */
  private startNegotiation(Pen: typeof PenModule, socketId: string): void {
    // Stage 4 Rust Pen must supply its own raw ingress. Never borrow GoatPenRs's direct
    // WebSocket codec here: Go RecvText rejects Z1 before our reader sees any bytes.
    const zstdBridge = this.options.clientWsZstd === true ? clientWsZstdNative(Pen) : undefined;
    const sbBridge = schemaBinaryNative(Pen);
    const offer = localOffer(Pen, { clientWsZstd: zstdBridge !== undefined });
    if (offer.length === 0) return;
    const reqId = `transport-${this.requestId}`;
    this.negotiation = { offer, reqId };
    if (zstdBridge !== undefined) {
      void zstdBridge.offerClientWsZstd(socketId, reqId, offer).catch(() => {
        // The offer never left: the socket stays on uncompressed JSON.
        this.negotiation = undefined;
      });
      return;
    }
    if (sbBridge !== undefined) {
      void sbBridge.offerSchemaBinary(socketId, reqId).catch(() => {
        // The offer never left: the socket stays on text.
        this.negotiation = undefined;
      });
    }
  }

  /** True when the message was the answer to this socket's offer (it is not passed on). */
  private takeGrant(text: string): boolean {
    const negotiation = this.negotiation;
    if (negotiation === undefined) return false;
    const grant = readGrant(text, negotiation.offer, negotiation.reqId);
    if (grant.kind === "not-a-grant") return false;
    this.negotiation = undefined;
    if (grant.kind === "granted") {
      if (grant.binary) this.binary = schemaBinaryNative(this.native);
      this.zstdMode = grant.zstd;
    }
    return true;
  }

  close(code = 1000, reason = ""): void {
    if (this.readyState >= 2) return;
    if (this.readyState === 0) {
      this.readyState = 2;
      if (this.opening && this.native !== undefined) {
        void this.native.cancelOpen(this.requestId).then(
          () => this.finish(1000, ""),
          (error: unknown) => this.fail(error),
        );
      } else this.finish(1000, "");
      return;
    }
    this.readyState = 2;
    if (this.native !== undefined && this.socketId !== undefined) {
      void this.native.closeSocket(this.socketId, code, reason).catch((error: unknown) => this.fail(error));
    } else {
      this.finish(code, reason);
    }
  }

  private async open(): Promise<void> {
    try {
      if (this.options.preferDirect === true && this.options.isForeground?.() === false) {
        // The upgrade probe is optional work: in the background it would only wake the radio. The lease backs off and a
        // return to the foreground schedules it again.
        throw new Error("upgrade dial skipped: the app is in the background");
      }
      const noiseKey = await this.options.loadNoiseKey();
      if (this.readyState !== 0) return;
      let useRust = false;
      let Pen: typeof PenModule | undefined;
      let rustAdapter: Awaited<ReturnType<typeof resolveRustPenAdapter>> = null;
      if (
        this.options.purpose !== "pairing" &&
        penTransportLaunch().effectiveBackend === "rust"
      ) {
        rustAdapter = await resolveRustPenAdapter();
        if (this.readyState !== 0) return;
        if (rustAdapter !== null) {
          Pen = rustAdapter as unknown as typeof PenModule;
          useRust = true;
        } else {
          freezePenTransportFallbackToGo();
          if (penTransportLaunch().effectiveBackend === "rust") {
            throw new Error("Rust Pen is unavailable after activation");
          }
        }
      }
      const direct = [...(this.options.direct ?? [])];
      // A Rust dial takes everything from Rust and the Go-free native shell; only a Go dial loads the Go module.
      let compiled: readonly string[];
      let candidates = direct;
      if (useRust && rustAdapter !== null) {
        compiled = await rustDialRelays(rustAdapter);
        // OS discovery is a live hint. Only Rust decides whether an empty route list
        // has an authenticated, identity-bound cache entry from an earlier session.
        const shell = await loadPenShell().catch(() => null);
        const lan = shell === null ? [] : shell.lanCandidates(this.options.nodeId);
        if (this.readyState !== 0) return;
        candidates = [...lan, ...direct];
        // The Rust socket frees this key's idle Rust HTTP sessions natively; Go's, only where this process made Go dials.
        if (shell?.goTransportUsed() === true) {
          await freeGoHttpSlots(noiseKey, this.options.nodeId);
          if (this.readyState !== 0) return;
        }
      } else {
        compiled = await loadPenRelays();
        Pen = await loadPenNative();
        if (this.readyState !== 0) return;
        // Go frees its own idle HTTP sessions before this dial; the Rust HTTP service's, when one runs, go here.
        await freeRustHttpSlots(noiseKey, this.options.nodeId);
        if (this.readyState !== 0) return;
      }
      if (Pen === undefined) throw new Error("no Pen transport for this dial");
      if (this.options.preferDirect === true) {
        await forgetRelayWinnerWithin(Pen, this.options.nodeId, FORGET_NODE_RELAY_WINNER_WAIT_MS);
        if (this.readyState !== 0) return;
      }
      let relays = dialPenRelays(compiled, this.options.relays, candidates, useRust);
      if (this.options.preferDirect === true && this.options.isForeground?.() === false) {
        throw new Error("upgrade dial skipped: the app is in the background");
      }
      if (useRust && !markPenTransportRustActivated(this.options.isForeground?.() ?? true)) {
        if (penTransportLaunch().effectiveBackend === "rust") {
          throw new Error("Rust Pen activation could not be recorded");
        }
        useRust = false;
        Pen = await loadPenNative();
        if (this.readyState !== 0) return;
        relays = dialPenRelays(compiled, this.options.relays, direct);
      }
      const dialDirect = useRust ? candidates : direct;
      const resolveCore =
        this.options.attachClientCore && this.options.purpose !== "pairing" &&
        !this.options.racing && !this.options.preferDirect && this.options.isForeground?.() === true
          ? this.options.resolveClientCore
          : undefined;
      this.native = Pen;
      this.opening = true;
      const dial = Pen.openSocket({
        nodeId: this.options.nodeId,
        noisePub: this.options.noisePub,
        relays,
        ...(dialDirect.length > 0 ? { direct: dialDirect } : {}),
        noiseKey,
        service: "goat2",
        path: "/ws",
        timeoutMs: 120000,
        requestId: this.requestId,
        ...(this.options.purpose !== undefined ? { purpose: this.options.purpose } : {}),
        // A racing socket may take the one slot past the native machine socket cap (goat-pen openSocket racer).
        ...(this.options.racing === true ? { racer: true } : {}),
      });
      // The native dial is in flight. Resolve the optional module once, without opening an engine
      // or waiting on it if the dial fails. As in attachMobileClientCore, lookup failure keeps JS routing.
      const core = resolveCore ? Promise.resolve().then(resolveCore).catch(() => null) : undefined;
      const socketId = await dial;
      this.opening = false;
      if (this.readyState !== 0) {
        await Pen.closeSocket(socketId, 1000, "");
        return;
      }
      this.socketId = socketId;
      if (this.options.purpose !== "pairing" && this.options.attachClientCore !== undefined) {
        const session = await this.options
          .attachClientCore(
            socketId,
            this.options.environmentId ?? this.options.nodeId,
            core && {
              resolveNative: async () => {
                const module = await core;
                return this.readyState === 0 ? module : null;
              },
            },
          )
          .catch(() => null);
        if (this.readyState !== 0) {
          session?.detach();
          await Pen.closeSocket(socketId, 1000, "");
          return;
        }
        this.clientCoreSession = session;
      }
      this.readyState = 1;
      const openedNow = this.options.now?.() ?? Date.now();
      this.openedAtMs = openedNow;
      const hadOtherLiveSocket =
        this.options.purpose !== "pairing" && (liveMachineSockets.get(this.options.nodeId)?.size ?? 0) > 0;
      this.recordOpenedPath(Pen, socketId);
      if (!(hadOtherLiveSocket && (this.options.preferDirect === true || this.options.racing === true))) {
        this.backoff.onConnected(openedNow);
      }
      this.touchGovernorLease(true);
      this.dispatch("open", { type: "open" });
      // Native queues early messages and close until listeners attach. Register message first.
      // As a browser WebSocket, only an OPEN socket delivers messages: after close() (a race loser, an evicted slot or
      // an open listener that closed it) the frames native still flushes before its close event are dropped.
      const message = Pen.onSocketMessage(socketId, (event) => {
        if (this.readyState !== 1) return;
        this.touchGovernorLease();
        if (this.takeGrant(event.text)) return;
        this.dispatch("message", { type: "message", data: event.text });
      });
      this.subscriptions.push(message);
      // Frames the Rust client core keeps never arrive as "message" (PRD Part 12 P12-9): this socket's own heartbeat
      // keeps its governor lease and the wire's silence watchdog counting it as alive. Another socket's never does.
      const activity = Pen.onTransportActivity(socketId, (event) => {
        if (event.socketId !== this.socketId || this.readyState !== 1) return;
        this.touchGovernorLease();
        this.dispatch("activity", { type: "activity" });
      });
      this.subscriptions.push(activity);
      if (this.readyState === 1) this.startNegotiation(Pen, socketId);
      const close = Pen.onSocketClose(socketId, (event) => this.finish(event.code, event.reason, event.clean, event.error));
      if (this.readyState === 3) close.remove(); else this.subscriptions.push(close);
    } catch (error) {
      this.opening = false;
      if (this.readyState !== 3) this.fail(error);
    }
  }

  private recordOpenedPath(Pen: typeof PenModule, socketId: string): void {
    if (this.options.purpose === "pairing") return;
    this.pathRecorded = true;
    const live = liveMachineSockets.get(this.options.nodeId) ?? new Set<PenSocket>();
    live.add(this);
    liveMachineSockets.set(this.options.nodeId, live);
    penPaths.opened(this.options.nodeId, this.requestId, "");
    // Reading the path is advisory: whatever it does, it never touches the socket.
    let pending: Promise<PenModule.SocketPathKind>;
    try {
      pending = Pen.socketPath(socketId);
    } catch {
      this.pathRead = Promise.resolve(null);
      return;
    }
    this.pathRead = pending.then(
      (path) => (path === "direct" || path === "relay" ? path : null),
      () => null,
    );
    void pending.then(
      (path) => {
        if (this.readyState === 1 && this.pathRecorded) penPaths.opened(this.options.nodeId, this.requestId, path);
      },
      () => undefined,
    );
  }

  private recordClosedPath(code: number): void {
    if (this.options.purpose === "pairing") return;
    const live = liveMachineSockets.get(this.options.nodeId);
    if (live?.delete(this) === true && live.size === 0) liveMachineSockets.delete(this.options.nodeId);
    const failure = penFailureOf(this.failure, code);
    if (failure === "not-listed") {
      try {
        this.options.onNotListed?.();
      } catch {
        // the owner's hook never changes how this socket closes
      }
    }
    if (this.pathRecorded) {
      this.pathRecorded = false;
      penPaths.closed(this.options.nodeId, this.requestId, failure);
    } else if (this.failure !== undefined) {
      penPaths.failed(this.options.nodeId, failure);
    }
  }

  private touchGovernorLease(force = false): void {
    const lease = this.governorLease;
    if (lease === undefined) return;
    const now = this.options.now?.() ?? Date.now();
    if (!force && now - this.lastGovernorTouchMs < GOVERNOR_TOUCH_THROTTLE_MS) return;
    this.lastGovernorTouchMs = now;
    lease.touch();
  }

  private earliestSurvivingLiveOpenedAtMs(): number | null {
    if (this.options.purpose === "pairing") return null;
    const live = liveMachineSockets.get(this.options.nodeId);
    if (live === undefined || live.size === 0) return null;
    let earliest: number | null = null;
    for (const other of live) {
      if (other === this || other.openedAtMs === null) continue;
      if (earliest === null || other.openedAtMs < earliest) {
        earliest = other.openedAtMs;
      }
    }
    return earliest;
  }

  private fail(error: unknown): void {
    if (this.readyState === 3) return;
    this.failure ??= error;
    if (isPenOverCapError(error)) {
      this.recordOverCap();
    }
    const survivingOpenedAt = this.earliestSurvivingLiveOpenedAtMs();
    if (
      (this.options.preferDirect === true && this.socketId === undefined) ||
      (this.options.racing === true && this.socketId === undefined && survivingOpenedAt !== null)
    ) {
      // An upgrade or racing dial that never opened beside a live session leaves the node's backoff alone.
      this.backoffDisconnected = true;
    }
    if (!this.backoffDisconnected) {
      this.backoffDisconnected = true;
      this.backoff.onDisconnected(this.options.now?.());
      this.lastReconnectDelayMs = this.computeReconnectDelayMs();
      if (survivingOpenedAt !== null) {
        // The prior primary failed while a winning racing/upgrade socket is already open: restore its healthy-uptime start.
        this.backoff.onConnected(survivingOpenedAt);
      }
    }
    this.dispatch("error", Object.assign(new Error(String(error)), { type: "error" }));
    this.finish(1006, "", false);
  }

  private finish(code: number, reason: string, clean = true, error?: string): void {
    if (this.readyState === 3) return;
    const overCap = isPenOverCapClose(code, reason) || isPenOverCapError(this.failure);
    if (overCap) {
      this.recordOverCap();
    }
    this.readyState = 3;
    this.clientCoreSession?.detach();
    this.clientCoreSession = null;
    this.zstdMode = "off";
    this.recordClosedPath(code);
    const earliestSurvivingOpenedAtMs = this.earliestSurvivingLiveOpenedAtMs();
    const skipBackoffForLosingExtra =
      earliestSurvivingOpenedAtMs !== null &&
      (this.options.preferDirect === true ||
        (this.options.racing === true && clean && code === 1000 && this.failure === undefined && !overCap));
    if (skipBackoffForLosingExtra) {
      this.backoffDisconnected = true;
    }
    if (!this.backoffDisconnected) {
      this.backoffDisconnected = true;
      this.backoff.onDisconnected(this.options.now?.());
      if (!clean || code !== 1000 || this.failure !== undefined || overCap) {
        this.lastReconnectDelayMs = this.computeReconnectDelayMs();
      }
      if (earliestSurvivingOpenedAtMs !== null) {
        // The prior primary closed while a winning racing/upgrade socket is already open: restore its healthy-uptime start.
        this.backoff.onConnected(earliestSurvivingOpenedAtMs);
      }
    }
    this.governorLease?.release();
    this.governorLease = undefined;
    for (const subscription of this.subscriptions.splice(0)) subscription.remove();
    this.dispatch("close", { type: "close", code, reason, wasClean: clean, ...(error ? { error } : {}) } as Socket.WebSocketEvent);
    this.listeners.clear();
  }

  private dispatch(type: EventType, event: Socket.WebSocketEvent): void {
    const entries = this.listeners.get(type);
    if (!entries || entries.size === 0) return;
    for (const entry of [...entries]) {
      if (!entries.has(entry)) continue;
      if (entry.once) entries.delete(entry);
      try {
        entry.listener(event);
      } catch (error) {
        console.error(`PenSocket ${type} listener failed`, error);
      }
    }
  }
}
