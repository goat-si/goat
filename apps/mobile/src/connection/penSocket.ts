import {
  createReconnectBackoff,
  type ReconnectBackoffController,
} from "@goat/client-runtime/connection";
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
import { allowedPenRelays, loadPenRelays } from "./penRelays";

type EventType = "open" | "message" | "close" | "error";
type Listener = (event: Socket.WebSocketEvent) => void;
type Subscription = { remove(): void };

/** The key is loaded at dial time and never becomes part of the saved target. */
export interface PenSocketOptions {
  nodeId: string;
  noisePub: string;
  relays: string[];
  loadNoiseKey: () => Promise<string>;
  governor?: MobileSocketGovernor;
  backoff?: ReconnectBackoffController;
  now?: () => number;
  role?: MobileSocketRole;
  routeKind?: MobileSocketRouteKind;
  purpose?: PenModule.SocketPurpose;
}

let nextRequest = 0;
const requestPrefix = `${Date.now().toString(36)}-${Math.random().toString(36).slice(2)}`;
const ungovernedNodeBackoffs = new Map<string, ReconnectBackoffController>();

function getUngovernedBackoff(nodeId: string): ReconnectBackoffController {
  let controller = ungovernedNodeBackoffs.get(nodeId);
  if (controller === undefined) {
    controller = createReconnectBackoff();
    ungovernedNodeBackoffs.set(nodeId, controller);
  }
  return controller;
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
  return getPenSocketBackoff(nodeId, governor).nextDelayMs();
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

export class PenSocket implements Socket.WebSocketLike {
  readyState = 0;
  /** The native error that failed this socket (e.g. a CodedError with code ERR_PEN_REFUSED for a 4401 at dial). */
  failure: unknown;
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

  constructor(private readonly options: PenSocketOptions) {
    this.backoff = options.backoff ?? getPenSocketBackoff(options.nodeId, options.governor);
    if (options.governor !== undefined) {
      this.governorLease = options.governor.acquireSocket({
        socketId: this.requestId,
        nodeId: options.nodeId,
        ...(options.role !== undefined ? { role: options.role } : {}),
        routeKind: options.routeKind ?? "relay",
        close: () => {
          this.close(1000, "governor-evicted");
        },
      });
    }
    void this.open();
  }

  /** Returns the Full Jitter reconnect delay for this node (reusing the delay recorded on failure when available). */
  getReconnectDelayMs(): number {
    if (this.lastReconnectDelayMs !== null) {
      return this.lastReconnectDelayMs;
    }
    const delay = this.backoff.nextDelayMs();
    this.lastReconnectDelayMs = delay;
    return delay;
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

  addEventListener(type: EventType, listener: Listener, options?: { readonly once?: boolean }): void {
    let entries = this.listeners.get(type);
    if (!entries) this.listeners.set(type, entries = new Set());
    entries.add({ listener, once: options?.once === true });
  }

  removeEventListener(type: EventType, listener: Listener): void {
    for (const entry of this.listeners.get(type) ?? []) if (entry.listener === listener) this.listeners.get(type)?.delete(entry);
  }

  send(data: string | Uint8Array<ArrayBuffer>): void {
    // As a browser WebSocket: sending while CONNECTING throws; after close() started the data is dropped silently.
    if (this.readyState >= 2) return;
    if (this.readyState !== 1 || this.socketId === undefined || this.native === undefined) {
      throw new Error("INVALID_STATE_ERR");
    }
    const text = typeof data === "string" ? data : new TextDecoder("utf-8", { fatal: true }).decode(data);
    this.governorLease?.touch();
    void this.native.sendText(this.socketId, text).catch((error: unknown) => this.fail(error));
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
      const noiseKey = await this.options.loadNoiseKey();
      if (this.readyState !== 0) return;
      const Pen = await import("@goat/mobile-pen-native");
      if (this.readyState !== 0) return;
      this.native = Pen;
      const relays = allowedPenRelays(await loadPenRelays(), this.options.relays);
      if (this.readyState !== 0) return;
      this.opening = true;
      const socketId = await Pen.openSocket({
        nodeId: this.options.nodeId,
        noisePub: this.options.noisePub,
        relays,
        noiseKey,
        service: "goat2",
        path: "/ws",
        timeoutMs: 120000,
        requestId: this.requestId,
        ...(this.options.purpose !== undefined ? { purpose: this.options.purpose } : {}),
      });
      this.opening = false;
      if (this.readyState !== 0) {
        await Pen.closeSocket(socketId, 1000, "");
        return;
      }
      this.socketId = socketId;
      this.readyState = 1;
      this.backoff.onConnected(this.options.now?.());
      this.governorLease?.touch();
      this.dispatch("open", { type: "open" });
      // Native queues early messages and close until listeners attach. Register message first.
      const message = Pen.onSocketMessage(socketId, (event) => {
        this.governorLease?.touch();
        this.dispatch("message", { type: "message", data: event.text });
      });
      this.subscriptions.push(message);
      const close = Pen.onSocketClose(socketId, (event) => this.finish(event.code, event.reason, event.clean, event.error));
      if (this.readyState === 3) close.remove(); else this.subscriptions.push(close);
    } catch (error) {
      this.opening = false;
      if (this.readyState !== 3) this.fail(error);
    }
  }

  private fail(error: unknown): void {
    if (this.readyState === 3) return;
    this.failure ??= error;
    if (isPenOverCapError(error)) {
      this.options.governor?.recordOverCap(this.options.nodeId, PEN_OVER_CAP_BACKOFF_MS);
    }
    this.dispatch("error", Object.assign(new Error(String(error)), { type: "error" }));
    this.finish(1006, "", false);
  }

  private finish(code: number, reason: string, clean = true, error?: string): void {
    if (this.readyState === 3) return;
    if (isPenOverCapClose(code, reason)) {
      this.options.governor?.recordOverCap(this.options.nodeId, PEN_OVER_CAP_BACKOFF_MS);
    }
    this.readyState = 3;
    if (!this.backoffDisconnected) {
      this.backoffDisconnected = true;
      this.backoff.onDisconnected(this.options.now?.());
      if (!clean || code !== 1000 || this.failure !== undefined) {
        this.lastReconnectDelayMs = this.backoff.nextDelayMs();
      }
    }
    this.governorLease?.release();
    this.governorLease = undefined;
    for (const subscription of this.subscriptions.splice(0)) subscription.remove();
    this.dispatch("close", { type: "close", code, reason, wasClean: clean, ...(error ? { error } : {}) } as Socket.WebSocketEvent);
  }

  private dispatch(type: EventType, event: Socket.WebSocketEvent): void {
    for (const entry of this.listeners.get(type) ?? []) {
      if (entry.once) this.listeners.get(type)?.delete(entry);
      entry.listener(event);
    }
  }
}
