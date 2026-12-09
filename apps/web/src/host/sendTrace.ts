// Bounded, payload-free send diagnostics: @goat2/client's send trace log with SHA-256 request digests and the page's
// clocks. The snapshot is read when diagnostics are copied.
import { sha256 } from "@noble/hashes/sha2.js";
import { createSendTraceLog, type SendTraceEvent, type SendTraceInput } from "@goat2/client";

export type { SendTraceEvent } from "@goat2/client";

export function sendTraceDigest(id: string): string {
  return Array.from(sha256(new TextEncoder().encode(id)), (byte) => byte.toString(16).padStart(2, "0")).join("");
}

const log = createSendTraceLog({ digest: sendTraceDigest, clock: { now: () => Date.now(), monotonicNow: () => performance.now() } });

export function recordCardsReset(count: number, machineNodeId: string | null): void {
  log.recordCardsReset(count, machineNodeId);
}

export function recordSendTrace(event: SendTraceInput): void {
  log.record(event);
}

export function readSendTrace(): readonly SendTraceEvent[] {
  return log.read();
}
