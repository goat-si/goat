// Preload-side point-to-point MessagePort RPC client (PRD Part 5):
// - Zero static Electron import so it bundles cleanly into preload.cjs and unit tests in Node.
// - Lazily initiates the pull handshake on first call() or subscribe() and re-acquires after port close.
// - Never exposes the raw MessagePort object to the renderer; returns a frozen { call, subscribe, isConnected } bridge.
import {
  DEFAULT_RPC_TIMEOUT_MS,
  isRpcEventMessage,
  isRpcResponseMessage,
  isValidRpcName,
  MAX_IN_FLIGHT_RPC_REQUESTS,
  MAX_RPC_METHOD_LEN,
  MAX_RPC_TOPIC_LEN,
  RPC_PROTOCOL_VERSION,
  type DesktopRpcBridge,
  type RpcRequestMessage,
} from "./messagePortRpcProtocol.ts";

export interface PreloadMessagePortLike<M extends { readonly data: unknown } = { readonly data: unknown }> {
  start(): void;
  close(): void;
  postMessage(message: unknown): void;
  onmessage: ((event: M) => void) | null;
  onclose?: (() => void) | null;
}

export interface PreloadIpcRendererLike<M extends { readonly data: unknown } = { readonly data: unknown }> {
  send(channel: string, ...args: unknown[]): void;
  on(channel: string, listener: (event: { readonly ports?: readonly PreloadMessagePortLike<M>[] }, payload?: unknown) => void): unknown;
  removeListener?(channel: string, listener: (event: { readonly ports?: readonly PreloadMessagePortLike<M>[] }, payload?: unknown) => void): unknown;
}

export interface PreloadMessagePortRpcOptions<M extends { readonly data: unknown } = { readonly data: unknown }> {
  readonly ipcRenderer: PreloadIpcRendererLike<M>;
  readonly channel: string;
  readonly timeoutMs?: number;
  readonly maxInFlight?: number;
}

interface PendingCall {
  readonly id: number;
  readonly frame: RpcRequestMessage;
  sent: boolean;
  readonly timer: ReturnType<typeof setTimeout> | null;
  readonly resolve: (value: unknown) => void;
  readonly reject: (error: Error) => void;
}

export function createPreloadMessagePortRpc<M extends { readonly data: unknown } = { readonly data: unknown }>(
  options: PreloadMessagePortRpcOptions<M>,
): DesktopRpcBridge {
  const timeoutMs = Math.max(100, options.timeoutMs ?? DEFAULT_RPC_TIMEOUT_MS);
  const maxInFlight = Math.max(1, options.maxInFlight ?? MAX_IN_FLIGHT_RPC_REQUESTS);
  const pending = new Map<number, PendingCall>();
  const subscribers = new Map<string, Set<(payload: unknown) => void>>();
  let port: PreloadMessagePortLike<M> | null = null;
  let requestingPort = false;
  let nextId = 0;

  const scheduleTimeout = (cb: () => void, ms: number): ReturnType<typeof setTimeout> | null => {
    if (typeof setTimeout !== "function") return null;
    return setTimeout(cb, ms);
  };

  const cancelTimeout = (timer: ReturnType<typeof setTimeout> | null): void => {
    if (timer !== null && typeof clearTimeout === "function") clearTimeout(timer);
  };

  const rejectSentCalls = (reason: string): void => {
    for (const [id, entry] of [...pending.entries()]) {
      if (!entry.sent) continue;
      pending.delete(id);
      cancelTimeout(entry.timer);
      entry.reject(new Error(reason));
    }
  };

  const detachPort = (reason: string): void => {
    const active = port;
    port = null;
    if (active) {
      active.onmessage = null;
      if ("onclose" in active) active.onclose = null;
      try {
        active.close();
      } catch {
        // Already closed.
      }
    }
    rejectSentCalls(reason);
  };

  const flushQueued = (): void => {
    if (!port) return;
    for (const entry of pending.values()) {
      if (entry.sent) continue;
      entry.sent = true;
      try {
        port.postMessage(entry.frame);
      } catch (error) {
        pending.delete(entry.id);
        cancelTimeout(entry.timer);
        entry.reject(error instanceof Error ? error : new Error(String(error)));
      }
    }
  };

  const handlePortMessage = (raw: unknown): void => {
    if (isRpcResponseMessage(raw)) {
      const entry = pending.get(raw.id);
      if (!entry) return;
      pending.delete(raw.id);
      cancelTimeout(entry.timer);
      if (raw.ok) {
        entry.resolve(raw.value);
      } else {
        entry.reject(new Error(`${raw.error.code}: ${raw.error.message}`));
      }
      return;
    }
    if (isRpcEventMessage(raw)) {
      const listeners = subscribers.get(raw.topic);
      if (!listeners || listeners.size === 0) return;
      for (const listener of [...listeners]) {
        try {
          listener(raw.payload);
        } catch {
          // Subscriber failures must never break other listeners on the port.
        }
      }
    }
  };

  const requestPort = (): void => {
    if (port || requestingPort) return;
    requestingPort = true;
    try {
      options.ipcRenderer.send(options.channel);
    } catch {
      requestingPort = false;
    }
  };

  options.ipcRenderer.on(options.channel, (event) => {
    requestingPort = false;
    const incoming = event?.ports?.[0];
    if (!incoming || typeof incoming.postMessage !== "function" || typeof incoming.start !== "function") return;
    if (port && port !== incoming) {
      detachPort("rpc_port_replaced");
    }
    port = incoming;
    incoming.onmessage = (msgEvent) => handlePortMessage(msgEvent.data);
    incoming.onclose = () => {
      if (port === incoming) {
        port = null;
        requestingPort = false;
        rejectSentCalls("rpc_port_closed");
        if (subscribers.size > 0) requestPort();
      }
    };
    incoming.start();
    flushQueued();
  });

  return Object.freeze({
    call<T = unknown>(method: string, params?: unknown): Promise<T> {
      if (!isValidRpcName(method, MAX_RPC_METHOD_LEN)) {
        return Promise.reject(new Error("invalid_method: RPC method name must be a non-empty string"));
      }
      if (pending.size >= maxInFlight) {
        return Promise.reject(new Error("too_many_requests: pending RPC limit reached"));
      }
      nextId += 1;
      const id = nextId;
      const frame: RpcRequestMessage =
        params === undefined
          ? { v: RPC_PROTOCOL_VERSION, kind: "req", id, method }
          : { v: RPC_PROTOCOL_VERSION, kind: "req", id, method, params };
      return new Promise<T>((resolve, reject) => {
        const timer = scheduleTimeout(() => {
          if (!pending.delete(id)) return;
          if (!port) requestingPort = false;
          reject(new Error(`rpc_timeout: ${method} timed out after ${timeoutMs} ms`));
        }, timeoutMs);
        const entry: PendingCall = {
          id,
          frame,
          sent: false,
          timer,
          resolve: (value) => resolve(value as T),
          reject,
        };
        pending.set(id, entry);
        if (port) {
          flushQueued();
        } else {
          requestPort();
        }
      });
    },

    subscribe(topic: string, listener: (payload: unknown) => void): () => void {
      if (!isValidRpcName(topic, MAX_RPC_TOPIC_LEN) || typeof listener !== "function") {
        return () => undefined;
      }
      let set = subscribers.get(topic);
      if (!set) {
        set = new Set();
        subscribers.set(topic, set);
      }
      set.add(listener);
      if (!port) requestPort();
      let active = true;
      return () => {
        if (!active) return;
        active = false;
        const current = subscribers.get(topic);
        current?.delete(listener);
        if (current && current.size === 0) subscribers.delete(topic);
      };
    },

    isConnected(): boolean {
      return port !== null;
    },
  });
}
