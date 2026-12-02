import {
  getGoatPenSocketNativeModule,
  type GoatPenSocketNativeModule,
} from "./GoatPenSocketModule";

export type PenRelaySocketEventType = "open" | "message" | "close" | "error";

export interface PenRelaySocketEvent {
  readonly type: PenRelaySocketEventType;
  readonly data?: unknown;
  readonly code?: number;
  readonly reason?: string;
  readonly message?: string;
}

/**
 * Matches `@goat/pen-protocol/client/relay-client`'s `RelaySocketLike` contract structurally
 * while also exposing DOM-style `onopen`/`onmessage`/`onerror`/`onclose` handler properties.
 */
export interface PenRelaySocketLike {
  binaryType: string;
  readonly readyState: number;
  readonly bufferedAmount: number;
  readonly extensions: string;
  onopen: ((event: PenRelaySocketEvent) => void) | null;
  onmessage: ((event: PenRelaySocketEvent) => void) | null;
  onerror: ((event: PenRelaySocketEvent) => void) | null;
  onclose: ((event: PenRelaySocketEvent) => void) | null;
  send(data: Uint8Array | string): void;
  close(code?: number, reason?: string): void;
  addEventListener(
    type: PenRelaySocketEventType,
    listener: (event: PenRelaySocketEvent) => void,
  ): void;
  removeEventListener(
    type: PenRelaySocketEventType,
    listener: (event: PenRelaySocketEvent) => void,
  ): void;
}

export type PenRelaySocketFactory = (url: string) => PenRelaySocketLike;

const CONNECTING = 0;
const OPEN = 1;
const CLOSING = 2;
const CLOSED = 3;

interface NativeRegistry {
  readonly sockets: Map<number, NativePenRelaySocket>;
  nextId: number;
}

const registries = new WeakMap<GoatPenSocketNativeModule, NativeRegistry>();

function registryFor(native: GoatPenSocketNativeModule): NativeRegistry {
  const existing = registries.get(native);
  if (existing !== undefined) return existing;

  const registry: NativeRegistry = { sockets: new Map(), nextId: 1 };
  registries.set(native, registry);

  native.addListener("open", (payload) => {
    registry.sockets.get(payload.id)?.handleOpen(payload.extensions ?? "");
  });
  native.addListener("message", (payload) => {
    registry.sockets.get(payload.id)?.handleMessage(payload.data, payload.binary === true);
  });
  native.addListener("messages", (payload) => {
    const socket = registry.sockets.get(payload.id);
    if (socket === undefined || !Array.isArray(payload.frames)) return;
    for (const frame of payload.frames) {
      if (socket.readyState !== OPEN) break;
      socket.handleMessage(frame.data, frame.binary === true);
    }
  });
  native.addListener("close", (payload) => {
    registry.sockets.get(payload.id)?.handleClose(payload.code ?? 1006, payload.reason ?? "");
  });
  native.addListener("error", (payload) => {
    registry.sockets.get(payload.id)?.handleError(payload.message ?? "WebSocket error");
  });

  return registry;
}

function base64ToBytes(base64: string): Uint8Array {
  const binary = atob(base64);
  const bytes = new Uint8Array(binary.length);
  for (let i = 0; i < binary.length; i += 1) {
    bytes[i] = binary.charCodeAt(i);
  }
  return bytes;
}

function normalizeBinaryPayload(data: Uint8Array): Uint8Array {
  if (data.byteOffset === 0 && data.byteLength === data.buffer.byteLength) {
    return data;
  }
  return data.slice();
}

class NativePenRelaySocket implements PenRelaySocketLike {
  binaryType = "arraybuffer";
  onopen: ((event: PenRelaySocketEvent) => void) | null = null;
  onmessage: ((event: PenRelaySocketEvent) => void) | null = null;
  onerror: ((event: PenRelaySocketEvent) => void) | null = null;
  onclose: ((event: PenRelaySocketEvent) => void) | null = null;

  private state = CONNECTING;
  private negotiatedExtensions = "";
  private readonly id: number;
  private readonly listeners = new Map<
    PenRelaySocketEventType,
    Set<(event: PenRelaySocketEvent) => void>
  >();

  constructor(
    private readonly native: GoatPenSocketNativeModule,
    private readonly registry: NativeRegistry,
    url: string,
  ) {
    this.id = registry.nextId++;
    registry.sockets.set(this.id, this);
    try {
      native.connect(this.id, url);
    } catch (error) {
      this.state = CLOSED;
      registry.sockets.delete(this.id);
      throw error;
    }
  }

  get readyState(): number {
    return this.state;
  }

  get extensions(): string {
    return this.negotiatedExtensions;
  }

  get bufferedAmount(): number {
    if (this.state === CLOSED) return 0;
    return this.native.bufferedAmount(this.id);
  }

  addEventListener(
    type: PenRelaySocketEventType,
    listener: (event: PenRelaySocketEvent) => void,
  ): void {
    let entries = this.listeners.get(type);
    if (entries === undefined) {
      entries = new Set();
      this.listeners.set(type, entries);
    }
    entries.add(listener);
  }

  removeEventListener(
    type: PenRelaySocketEventType,
    listener: (event: PenRelaySocketEvent) => void,
  ): void {
    this.listeners.get(type)?.delete(listener);
  }

  send(data: Uint8Array | string): void {
    if (this.state === CONNECTING) {
      throw new Error("INVALID_STATE_ERR");
    }
    if (this.state >= CLOSING) {
      throw new Error("WebSocket is not open");
    }
    if (typeof data === "string") {
      this.native.sendText(this.id, data);
    } else {
      this.native.sendBinary(this.id, normalizeBinaryPayload(data));
    }
  }

  close(code?: number, reason = ""): void {
    if (this.state >= CLOSING) return;
    this.state = CLOSING;
    this.native.close(this.id, code ?? null, reason);
  }

  handleOpen(extensions: string): void {
    if (this.state !== CONNECTING) return;
    this.state = OPEN;
    this.negotiatedExtensions = extensions;
    this.dispatch("open", { type: "open" });
  }

  handleMessage(data: Uint8Array | string | undefined, binary: boolean): void {
    if (this.state !== OPEN) return;
    let payload: Uint8Array | string;
    if (binary) {
      if (data instanceof Uint8Array) {
        payload = data;
      } else if (typeof data === "string") {
        payload = base64ToBytes(data);
      } else {
        payload = new Uint8Array(0);
      }
    } else {
      payload = typeof data === "string" ? data : "";
    }
    this.dispatch("message", { type: "message", data: payload });
  }

  handleError(message: string): void {
    if (this.state === CLOSED) return;
    this.dispatch("error", { type: "error", message });
  }

  handleClose(code: number, reason: string): void {
    if (this.state === CLOSED) return;
    this.state = CLOSED;
    this.registry.sockets.delete(this.id);
    const event: PenRelaySocketEvent = { type: "close", code, reason };
    this.dispatch("close", event);
    this.listeners.clear();
    this.onopen = null;
    this.onmessage = null;
    this.onerror = null;
    this.onclose = null;
  }

  private dispatch(type: PenRelaySocketEventType, event: PenRelaySocketEvent): void {
    const handler =
      type === "open"
        ? this.onopen
        : type === "message"
          ? this.onmessage
          : type === "error"
            ? this.onerror
            : this.onclose;
    handler?.(event);
    const entries = this.listeners.get(type);
    if (entries === undefined || entries.size === 0) return;
    if (entries.size === 1) {
      for (const listener of entries) {
        listener(event);
      }
      return;
    }
    for (const listener of Array.from(entries)) {
      listener(event);
    }
  }
}

export function createNativePenRelaySocketFactory(
  nativeOverride?: GoatPenSocketNativeModule | null,
): PenRelaySocketFactory {
  const native = nativeOverride !== undefined ? nativeOverride : getGoatPenSocketNativeModule();
  if (native === null) {
    throw new Error("GoatPenSocket native module is not available in this build");
  }
  const registry = registryFor(native);
  return (url: string) => new NativePenRelaySocket(native, registry, url);
}
