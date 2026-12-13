// Main-process point-to-point MessagePort RPC host (PRD Part 5):
// - Pull handshake over IPC_CHANNELS.RPC_PORT gated strictly by trustedInvoke (main windows + thread popouts only).
// - Zero raw-port exposure; closed Map allowlist (immune to prototype lookup); bounded in-flight requests.
// - Immediate port revocation on did-start-navigation (main frame, non-in-place), did-navigate, render-process-gone,
//   destroyed, replacement handshake, and will-quit dispose().
import { IPC_CHANNELS } from "../ipcChannels.ts";
import {
  isRpcRequestMessage,
  isValidRpcName,
  MAX_IN_FLIGHT_RPC_REQUESTS,
  MAX_RPC_METHOD_LEN,
  MAX_RPC_TOPIC_LEN,
  RPC_PROTOCOL_VERSION,
  type RpcEventMessage,
  type RpcResponseMessage,
} from "./messagePortRpcProtocol.ts";

export interface MainRpcPortLike {
  start(): void;
  close(): void;
  postMessage(message: unknown): void;
  on(event: "message", listener: (event: { readonly data: unknown }) => void): unknown;
  on(event: "close", listener: () => void): unknown;
  removeAllListeners?(event?: string): unknown;
}

export interface MainRpcChannelPair {
  readonly port1: MainRpcPortLike;
  readonly port2: unknown;
}

export interface MainRpcWebContentsLike {
  isDestroyed(): boolean;
  postMessage(channel: string, message: unknown, transfer?: unknown[]): void;
  on(event: string, listener: (...args: unknown[]) => void): unknown;
}

export interface MainRpcHandshakeEvent {
  readonly sender: MainRpcWebContentsLike;
  readonly senderFrame: unknown;
}

export interface MainRpcHandlerContext {
  readonly sender: MainRpcWebContentsLike;
}

export type MainRpcHandler = (params: unknown, context: MainRpcHandlerContext) => Promise<unknown> | unknown;

export interface MainMessagePortRpcOptions<E extends MainRpcHandshakeEvent = MainRpcHandshakeEvent> {
  readonly trustedInvoke: (event: E) => boolean;
  readonly createChannel: () => MainRpcChannelPair;
  readonly log: (line: string) => void;
  readonly now?: () => number;
  readonly maxInFlightPerPort?: number;
}

export interface MainMessagePortRpc<E extends MainRpcHandshakeEvent = MainRpcHandshakeEvent> {
  registerMethod(name: string, handler: MainRpcHandler): void;
  handlePortRequest(event: E): boolean;
  revoke(sender: MainRpcWebContentsLike): void;
  publish(topic: string, payload: unknown): number;
  activePortCount(): number;
  dispose(): void;
}

interface PortSession {
  readonly sender: MainRpcWebContentsLike;
  readonly port: MainRpcPortLike;
  inFlight: number;
  closed: boolean;
}

export class RpcMethodError extends Error {
  readonly code: string;
  constructor(code: string, message: string) {
    super(message);
    this.name = "RpcMethodError";
    this.code = code;
  }
}

export function createMainMessagePortRpc<E extends MainRpcHandshakeEvent = MainRpcHandshakeEvent>(
  options: MainMessagePortRpcOptions<E>,
): MainMessagePortRpc<E> {
  const now = options.now ?? (() => Date.now());
  const maxInFlight = Math.max(1, options.maxInFlightPerPort ?? MAX_IN_FLIGHT_RPC_REQUESTS);
  const handlers = new Map<string, MainRpcHandler>();
  const sessions = new Map<MainRpcWebContentsLike, PortSession>();
  const watchedSenders = new WeakSet<MainRpcWebContentsLike>();
  let disposed = false;

  const listMethods = (): string[] => [...handlers.keys()].sort();

  handlers.set("rpc.ping", () => ({
    ok: true,
    ts: now(),
    methods: listMethods(),
  }));
  handlers.set("rpc.methods", () => listMethods());

  const closeSession = (session: PortSession): void => {
    if (session.closed) return;
    session.closed = true;
    if (sessions.get(session.sender) === session) {
      sessions.delete(session.sender);
    }
    try {
      session.port.removeAllListeners?.("message");
      session.port.removeAllListeners?.("close");
    } catch {
      // Best-effort listener cleanup before close.
    }
    try {
      session.port.close();
    } catch {
      // Port already closed.
    }
  };

  const revoke = (sender: MainRpcWebContentsLike): void => {
    const existing = sessions.get(sender);
    if (existing) closeSession(existing);
  };

  const watchLifecycleOnce = (sender: MainRpcWebContentsLike): void => {
    if (watchedSenders.has(sender)) return;
    watchedSenders.add(sender);
    sender.on("did-start-navigation", (_event: unknown, _url: unknown, isInPlace: unknown, isMainFrame: unknown) => {
      if (isMainFrame === true && isInPlace !== true) {
        revoke(sender);
      }
    });
    sender.on("did-navigate", () => revoke(sender));
    sender.on("render-process-gone", () => revoke(sender));
    sender.on("destroyed", () => revoke(sender));
  };

  const postResponse = (session: PortSession, response: RpcResponseMessage): void => {
    if (session.closed || session.sender.isDestroyed()) return;
    try {
      session.port.postMessage(response);
    } catch {
      closeSession(session);
    }
  };

  const makeRpcError = (code: string, text: string): RpcResponseMessage => ({
    v: RPC_PROTOCOL_VERSION,
    kind: "res",
    id: 0,
    ok: false,
    error: { code, message: text },
  });

  const postError = (session: PortSession, id: number, code: string, text: string): void => {
    const base = makeRpcError(code, text);
    if (!base.ok) {
      postResponse(session, { v: RPC_PROTOCOL_VERSION, kind: "res", id, ok: false, error: base.error });
    }
  };

  const dispatchRequest = (session: PortSession, raw: unknown): void => {
    if (session.closed || !isRpcRequestMessage(raw)) return;
    const handler = handlers.get(raw.method);
    if (!handler) {
      postError(session, raw.id, "method_not_found", `method_not_found: ${raw.method}`);
      return;
    }
    if (session.inFlight >= maxInFlight) {
      postError(session, raw.id, "too_many_requests", "too_many_requests: in-flight RPC limit reached");
      return;
    }
    session.inFlight += 1;
    void Promise.resolve()
      .then(() => handler(raw.params, { sender: session.sender }))
      .then(
        (value) => {
          session.inFlight = Math.max(0, session.inFlight - 1);
          postResponse(session, { v: RPC_PROTOCOL_VERSION, kind: "res", id: raw.id, ok: true, value });
        },
        (error: unknown) => {
          session.inFlight = Math.max(0, session.inFlight - 1);
          const code = error instanceof RpcMethodError ? error.code : "internal_error";
          const text = error instanceof RpcMethodError ? error.message : "RPC handler failed";
          postError(session, raw.id, code, text);
        },
      );
  };

  return {
    registerMethod(name, handler) {
      if (!isValidRpcName(name, MAX_RPC_METHOD_LEN)) {
        throw new Error(`Invalid RPC method name: ${String(name)}`);
      }
      handlers.set(name, handler);
    },

    handlePortRequest(event) {
      if (disposed) return false;
      if (!options.trustedInvoke(event)) {
        options.log("rpc: refused MessagePort handshake from untrusted sender");
        return false;
      }
      const { sender } = event;
      if (sender.isDestroyed()) return false;
      revoke(sender);
      watchLifecycleOnce(sender);

      const { port1, port2 } = options.createChannel();
      const session: PortSession = { sender, port: port1, inFlight: 0, closed: false };
      sessions.set(sender, session);
      port1.on("message", (msgEvent) => dispatchRequest(session, msgEvent.data));
      port1.on("close", () => closeSession(session));
      port1.start();
      try {
        sender.postMessage(IPC_CHANNELS.RPC_PORT, { v: RPC_PROTOCOL_VERSION }, [port2]);
      } catch (error) {
        options.log("rpc: failed to post MessagePort to renderer: " + String(error));
        closeSession(session);
        return false;
      }
      return true;
    },

    revoke,

    publish(topic, payload) {
      if (disposed || !isValidRpcName(topic, MAX_RPC_TOPIC_LEN)) return 0;
      const frame: RpcEventMessage = {
        v: RPC_PROTOCOL_VERSION,
        kind: "event",
        topic,
        payload,
      };
      let delivered = 0;
      for (const session of [...sessions.values()]) {
        if (session.closed || session.sender.isDestroyed()) {
          closeSession(session);
          continue;
        }
        try {
          session.port.postMessage(frame);
          delivered += 1;
        } catch {
          closeSession(session);
        }
      }
      return delivered;
    },

    activePortCount() {
      return sessions.size;
    },

    dispose() {
      disposed = true;
      for (const session of [...sessions.values()]) {
        closeSession(session);
      }
      sessions.clear();
    },
  };
}
