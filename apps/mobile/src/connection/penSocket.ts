import type * as PenModule from "@goat/mobile-pen-native";
import type * as Socket from "effect/socket/Socket";
import {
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
  role?: MobileSocketRole;
  routeKind?: MobileSocketRouteKind;
  purpose?: PenModule.SocketPurpose;
}

let nextRequest = 0;
const requestPrefix = `${Date.now().toString(36)}-${Math.random().toString(36).slice(2)}`;

export class PenSocket implements Socket.WebSocketLike {
  readyState = 0;
  /** The native error that failed this socket (e.g. a CodedError with code ERR_PEN_REFUSED for a 4401 at dial). */
  failure: unknown;
  private readonly requestId = `${requestPrefix}-${++nextRequest}`;
  private readonly listeners = new Map<EventType, Set<{ listener: Listener; once: boolean }>>();
  private socketId: string | undefined;
  private subscriptions: Subscription[] = [];
  private opening = false;
  private native: typeof PenModule | undefined;
  private governorLease: MobileSocketLease | undefined;

  constructor(private readonly options: PenSocketOptions) {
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
    this.dispatch("error", Object.assign(new Error(String(error)), { type: "error" }));
    this.finish(1006, "", false);
  }

  private finish(code: number, reason: string, clean = true, error?: string): void {
    if (this.readyState === 3) return;
    this.readyState = 3;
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
