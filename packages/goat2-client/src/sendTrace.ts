// Bounded, payload-free send diagnostics (Part 3, from the web host's sendTrace.ts): a ring of the last sends' stages
// with every caller-controlled id hashed and every field the stage does not name dropped. The platform supplies the
// digest (Web: SHA-256 hex) and the clocks; the snapshot is read when diagnostics are copied.

import { exhaustiveDefault } from "./exhaustive.ts";

export type SendTraceStage =
  | "outbox_before_persist"
  | "outbox_after_persist"
  | "flush_gate"
  | "target_gate"
  | "target_fence"
  | "websocket_send"
  | "transport_held"
  | "transport_duplicate_dropped"
  | "cards_reset";

export type SendTraceEvent = {
  readonly requestDigest?: string;
  readonly stage: SendTraceStage;
  readonly at: number;
  readonly monotonicMs: number;
  readonly connectionOpen?: boolean;
  readonly cardsCaughtUp?: boolean;
  readonly targetResolved?: boolean;
  readonly targetFenced?: boolean;
  readonly machinesReplayingCount?: number;
  readonly machinesReplayingDigests?: readonly string[];
  readonly resetCount?: number;
  readonly machineDigest?: string | null;
  readonly readyState?: number | null;
  readonly bufferedAmount?: number | null;
};

/** What a caller records: the raw request id (hashed before it is kept) and the stage's own fields. */
export type SendTraceInput = Omit<SendTraceEvent, "at" | "monotonicMs" | "requestDigest"> & { readonly clientRequestId: string };

export interface SendTraceClock {
  /** Wall clock in epoch milliseconds. */
  readonly now: () => number;
  /** Monotonic clock in milliseconds. */
  readonly monotonicNow: () => number;
}

export const SEND_TRACE_CAPACITY = 200;

const DIGEST_PATTERN = /^[a-f0-9]{64}$/;

/**
 * The event kept for one recorded send, or null when it is dropped: an empty or over-long request id, or a stage the
 * caller may not record (cards_reset has its own entry point; transport_held and transport_duplicate_dropped are kept
 * out of the ring).
 */
export function sanitizeSendTraceEvent(event: SendTraceInput, digest: (id: string) => string, clock: SendTraceClock): SendTraceEvent | null {
  if (event.clientRequestId.length === 0 || event.clientRequestId.length > 256) return null;
  const base = { requestDigest: digest(event.clientRequestId), stage: event.stage, at: clock.now(), monotonicMs: clock.monotonicNow() };
  // parity:exhaustive SendTraceStage
  switch (event.stage) {
    case "outbox_before_persist":
    case "outbox_after_persist":
      return base;
    case "flush_gate":
      return {
        ...base,
        connectionOpen: event.connectionOpen === true,
        cardsCaughtUp: event.cardsCaughtUp === true,
        machinesReplayingCount:
          typeof event.machinesReplayingCount === "number" && Number.isSafeInteger(event.machinesReplayingCount) && event.machinesReplayingCount >= 0
            ? event.machinesReplayingCount
            : 0,
        machinesReplayingDigests: (event.machinesReplayingDigests ?? []).slice(0, 100).filter((id) => DIGEST_PATTERN.test(id)),
      };
    case "target_gate":
      return { ...base, targetResolved: event.targetResolved === true };
    case "target_fence":
      return { ...base, targetResolved: event.targetResolved === true, targetFenced: event.targetFenced === true };
    case "websocket_send":
      return {
        ...base,
        readyState: typeof event.readyState === "number" && event.readyState >= 0 && event.readyState <= 3 ? event.readyState : null,
        bufferedAmount:
          typeof event.bufferedAmount === "number" && Number.isFinite(event.bufferedAmount) && event.bufferedAmount >= 0 ? event.bufferedAmount : null,
      };
    case "transport_held":
    case "transport_duplicate_dropped":
    case "cards_reset":
      return null;
    default:
      return exhaustiveDefault(event.stage, null);
  }
}

export interface SendTraceLog {
  readonly record: (event: SendTraceInput) => void;
  readonly recordCardsReset: (count: number, machineNodeId: string | null) => void;
  /** A copy of the ring, oldest first. */
  readonly read: () => readonly SendTraceEvent[];
}

export interface SendTraceLogOptions {
  readonly digest: (id: string) => string;
  readonly clock: SendTraceClock;
  /** Events kept, a positive integer; the oldest is dropped past it (default SEND_TRACE_CAPACITY). */
  readonly capacity?: number;
}

export function createSendTraceLog({ digest, clock, capacity = SEND_TRACE_CAPACITY }: SendTraceLogOptions): SendTraceLog {
  if (!Number.isSafeInteger(capacity) || capacity < 1) throw new RangeError(`send trace capacity must be a positive integer, got ${capacity}`);
  const events: SendTraceEvent[] = [];
  const append = (event: SendTraceEvent): void => {
    events.push(event);
    if (events.length > capacity) events.shift();
  };
  return {
    record: (event) => {
      const safe = sanitizeSendTraceEvent(event, digest, clock);
      if (safe) append(safe);
    },
    recordCardsReset: (count, machineNodeId) => {
      append({
        stage: "cards_reset",
        at: clock.now(),
        monotonicMs: clock.monotonicNow(),
        resetCount: count,
        machineDigest: machineNodeId === null ? null : digest(machineNodeId),
      });
    },
    read: () =>
      events.map((event) => ({ ...event, ...(event.machinesReplayingDigests ? { machinesReplayingDigests: [...event.machinesReplayingDigests] } : {}) })),
  };
}
