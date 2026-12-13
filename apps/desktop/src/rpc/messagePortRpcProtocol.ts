// Versioned point-to-point MessagePort RPC wire protocol between Electron main and trusted top-level app windows.
// Pure TypeScript with zero Electron runtime imports so protocol validation runs identically in Node tests and preload.

export const RPC_PROTOCOL_VERSION = 1 as const;
export const MAX_RPC_METHOD_LEN = 128;
export const MAX_RPC_TOPIC_LEN = 128;
export const MAX_IN_FLIGHT_RPC_REQUESTS = 128;
export const DEFAULT_RPC_TIMEOUT_MS = 10_000;

export interface RpcRequestMessage {
  readonly v: typeof RPC_PROTOCOL_VERSION;
  readonly kind: "req";
  readonly id: number;
  readonly method: string;
  readonly params?: unknown;
}

export interface RpcErrorPayload {
  readonly code: string;
  readonly message: string;
}

export type RpcResponseMessage =
  | {
      readonly v: typeof RPC_PROTOCOL_VERSION;
      readonly kind: "res";
      readonly id: number;
      readonly ok: true;
      readonly value: unknown;
    }
  | {
      readonly v: typeof RPC_PROTOCOL_VERSION;
      readonly kind: "res";
      readonly id: number;
      readonly ok: false;
      readonly error: RpcErrorPayload;
    };

export interface RpcEventMessage {
  readonly v: typeof RPC_PROTOCOL_VERSION;
  readonly kind: "event";
  readonly topic: string;
  readonly payload: unknown;
}

export type DesktopMemoryWatchdogSeverity = "normal" | "warning" | "critical";

export interface DesktopMemoryWatchdogEvent {
  readonly severity: DesktopMemoryWatchdogSeverity;
  readonly reason: string;
  readonly ts: number;
  readonly rssBytes: number;
  readonly heapUsedBytes: number;
  readonly availableMemoryBytes: number | null;
  readonly reclaimed: boolean;
}

export interface DesktopRpcBridge {
  call<T = unknown>(method: string, params?: unknown): Promise<T>;
  subscribe(topic: string, listener: (payload: unknown) => void): () => void;
  isConnected(): boolean;
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

export function isValidRpcId(value: unknown): value is number {
  return typeof value === "number" && Number.isSafeInteger(value) && value > 0;
}

export function isValidRpcName(value: unknown, maxLen: number): value is string {
  return typeof value === "string" && value.length > 0 && value.length <= maxLen;
}

export function isRpcRequestMessage(value: unknown): value is RpcRequestMessage {
  if (!isRecord(value)) return false;
  return (
    value.v === RPC_PROTOCOL_VERSION &&
    value.kind === "req" &&
    isValidRpcId(value.id) &&
    isValidRpcName(value.method, MAX_RPC_METHOD_LEN)
  );
}

export function isRpcResponseMessage(value: unknown): value is RpcResponseMessage {
  if (!isRecord(value)) return false;
  if (value.v !== RPC_PROTOCOL_VERSION || value.kind !== "res" || !isValidRpcId(value.id)) {
    return false;
  }
  if (value.ok === true) return "value" in value;
  if (value.ok === false) {
    return (
      isRecord(value.error) &&
      typeof value.error.code === "string" &&
      typeof value.error.message === "string"
    );
  }
  return false;
}

export function isRpcEventMessage(value: unknown): value is RpcEventMessage {
  if (!isRecord(value)) return false;
  return (
    value.v === RPC_PROTOCOL_VERSION &&
    value.kind === "event" &&
    isValidRpcName(value.topic, MAX_RPC_TOPIC_LEN)
  );
}
