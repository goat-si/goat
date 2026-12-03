import { requireOptionalNativeModule } from "expo";

export type GoatPenSocketEventName = "open" | "message" | "messages" | "close" | "error";

export interface GoatPenSocketOpenPayload {
  readonly id: number;
  readonly extensions?: string;
}

export interface GoatPenSocketFrame {
  readonly data?: Uint8Array | string;
  readonly binary?: boolean;
}

export interface GoatPenSocketMessagePayload extends GoatPenSocketFrame {
  readonly id: number;
}

export interface GoatPenSocketMessagesPayload {
  readonly id: number;
  readonly frames?: ReadonlyArray<GoatPenSocketFrame>;
}

export interface GoatPenSocketClosePayload {
  readonly id: number;
  readonly code?: number;
  readonly reason?: string;
}

export interface GoatPenSocketErrorPayload {
  readonly id: number;
  readonly message?: string;
}

export interface GoatPenSocketEventMap {
  readonly open: GoatPenSocketOpenPayload;
  readonly message: GoatPenSocketMessagePayload;
  readonly messages: GoatPenSocketMessagesPayload;
  readonly close: GoatPenSocketClosePayload;
  readonly error: GoatPenSocketErrorPayload;
}

export interface GoatPenSocketNativeModule {
  connect(id: number, url: string): void;
  sendBinary(id: number, bytes: Uint8Array): void;
  sendText(id: number, text: string): void;
  bufferedAmount(id: number): number;
  close(id: number, code: number | null, reason: string): void;
  addListener<K extends GoatPenSocketEventName>(
    eventName: K,
    listener: (payload: GoatPenSocketEventMap[K]) => void,
  ): { remove(): void };
}

function isValidNativeModule(value: unknown): value is GoatPenSocketNativeModule {
  if (value === null || typeof value !== "object") {
    return false;
  }
  const candidate = value as Partial<GoatPenSocketNativeModule>;
  return (
    typeof candidate.connect === "function" &&
    typeof candidate.sendBinary === "function" &&
    typeof candidate.sendText === "function" &&
    typeof candidate.bufferedAmount === "function" &&
    typeof candidate.close === "function" &&
    typeof candidate.addListener === "function"
  );
}

export function getGoatPenSocketNativeModule(): GoatPenSocketNativeModule | null {
  if (typeof requireOptionalNativeModule !== "function") {
    return null;
  }
  const mod = requireOptionalNativeModule<GoatPenSocketNativeModule>("GoatPenSocket");
  return isValidNativeModule(mod) ? mod : null;
}

export function isNativePenRelaySocketAvailable(): boolean {
  return getGoatPenSocketNativeModule() !== null;
}
