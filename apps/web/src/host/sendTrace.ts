// Bounded, payload-free send diagnostics. The snapshot is read when diagnostics are copied.
import { sha256 } from "@noble/hashes/sha2.js";

export type SendTraceEvent = {
  readonly requestDigest?: string;
  readonly stage: "outbox_before_persist" | "outbox_after_persist" | "flush_gate" | "target_gate" | "target_fence" | "websocket_send" | "transport_held" | "transport_duplicate_dropped" | "cards_reset";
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

const CAPACITY = 200;
const events: SendTraceEvent[] = [];
export function sendTraceDigest(id: string): string {
  return Array.from(sha256(new TextEncoder().encode(id)), (byte) => byte.toString(16).padStart(2, "0")).join("");
}

function append(event: SendTraceEvent): void {
  events.push(event);
  if (events.length > CAPACITY) events.shift();
}

export function recordCardsReset(count: number, machineNodeId: string | null): void {
  append({ stage: "cards_reset", at: Date.now(), monotonicMs: performance.now(), resetCount: count, machineDigest: machineNodeId === null ? null : sendTraceDigest(machineNodeId) });
}

export function recordSendTrace(event: Omit<SendTraceEvent, "at" | "monotonicMs" | "requestDigest"> & { readonly clientRequestId: string }): void {
  if (event.clientRequestId.length === 0 || event.clientRequestId.length > 256) return;
  const base = { requestDigest: sendTraceDigest(event.clientRequestId), stage: event.stage, at: Date.now(), monotonicMs: performance.now() };
  let safe: SendTraceEvent;
  switch (event.stage) {
    case "outbox_before_persist":
    case "outbox_after_persist": safe = base; break;
    case "flush_gate": safe = { ...base, connectionOpen: event.connectionOpen === true, cardsCaughtUp: event.cardsCaughtUp === true, machinesReplayingCount: typeof event.machinesReplayingCount === "number" && Number.isSafeInteger(event.machinesReplayingCount) && event.machinesReplayingCount >= 0 ? event.machinesReplayingCount : 0, machinesReplayingDigests: (event.machinesReplayingDigests ?? []).slice(0, 100).filter((id) => /^[a-f0-9]{64}$/.test(id)) }; break;
    case "target_gate": safe = { ...base, targetResolved: event.targetResolved === true }; break;
    case "target_fence": safe = { ...base, targetResolved: event.targetResolved === true, targetFenced: event.targetFenced === true }; break;
    case "websocket_send": safe = { ...base, readyState: typeof event.readyState === "number" && event.readyState >= 0 && event.readyState <= 3 ? event.readyState : null, bufferedAmount: typeof event.bufferedAmount === "number" && Number.isFinite(event.bufferedAmount) && event.bufferedAmount >= 0 ? event.bufferedAmount : null }; break;
    default: return;
  }
  append(safe);
}

export function readSendTrace(): readonly SendTraceEvent[] {
  return events.map((event) => ({ ...event, ...(event.machinesReplayingDigests ? { machinesReplayingDigests: [...event.machinesReplayingDigests] } : {}) }));
}
