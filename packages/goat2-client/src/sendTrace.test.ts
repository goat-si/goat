import { describe, expect, it } from "vitest";
import { SEND_TRACE_CAPACITY, createSendTraceLog, sanitizeSendTraceEvent, type SendTraceClock } from "./sendTrace.ts";

const digest = (id: string) => `d:${id}`;
const hex = (n: number) => n.toString(16).padStart(64, "0");

function fakeClock(): SendTraceClock & { tick: () => void } {
  let t = 0;
  return { now: () => 1_000 + t, monotonicNow: () => t, tick: () => { t += 1; } };
}

describe("sanitizeSendTraceEvent", () => {
  const clock: SendTraceClock = { now: () => 5, monotonicNow: () => 7 };

  it("keeps only the digest, stage, clocks and the stage's own bounded fields", () => {
    expect(Object.keys(sanitizeSendTraceEvent({ clientRequestId: "r1", stage: "outbox_before_persist", text: "private" } as never, digest, clock)!))
      .toEqual(["requestDigest", "stage", "at", "monotonicMs"]);
    expect(sanitizeSendTraceEvent({ clientRequestId: "r1", stage: "target_fence", targetResolved: true }, digest, clock))
      .toEqual({ requestDigest: "d:r1", stage: "target_fence", at: 5, monotonicMs: 7, targetResolved: true, targetFenced: false });
    expect(sanitizeSendTraceEvent({
      clientRequestId: "r1",
      stage: "flush_gate",
      connectionOpen: true,
      machinesReplayingCount: -1,
      machinesReplayingDigests: [hex(1), "not-a-digest", ...Array.from({ length: 120 }, (_, i) => hex(i + 2))],
    }, digest, clock)).toMatchObject({ connectionOpen: true, cardsCaughtUp: false, machinesReplayingCount: 0 });
    // The first 100 entries are kept, then the non-digests among them dropped: hex(1), then hex(2) to hex(99).
    expect(sanitizeSendTraceEvent({
      clientRequestId: "r1",
      stage: "flush_gate",
      machinesReplayingDigests: [hex(1), "not-a-digest", ...Array.from({ length: 120 }, (_, i) => hex(i + 2))],
    }, digest, clock)?.machinesReplayingDigests).toEqual(Array.from({ length: 99 }, (_, i) => hex(i + 1)));
    const flush = sanitizeSendTraceEvent({ clientRequestId: "r1", stage: "flush_gate", machinesReplayingCount: 3, machinesReplayingDigests: [hex(1), "x"] }, digest, clock);
    expect(flush?.machinesReplayingCount).toBe(3);
    expect(flush?.machinesReplayingDigests).toEqual([hex(1)]);
    expect(sanitizeSendTraceEvent({ clientRequestId: "r1", stage: "websocket_send", readyState: 9, bufferedAmount: Number.NaN }, digest, clock))
      .toMatchObject({ readyState: null, bufferedAmount: null });
    expect(sanitizeSendTraceEvent({ clientRequestId: "r1", stage: "websocket_send", readyState: 1, bufferedAmount: 12 }, digest, clock))
      .toMatchObject({ readyState: 1, bufferedAmount: 12 });
  });

  it("drops empty or over-long ids and stages a caller may not record", () => {
    expect(sanitizeSendTraceEvent({ clientRequestId: "", stage: "outbox_after_persist" }, digest, clock)).toBeNull();
    expect(sanitizeSendTraceEvent({ clientRequestId: "x".repeat(257), stage: "outbox_after_persist" }, digest, clock)).toBeNull();
    expect(sanitizeSendTraceEvent({ clientRequestId: "x".repeat(256), stage: "outbox_after_persist" }, digest, clock)).not.toBeNull();
    for (const stage of ["transport_held", "transport_duplicate_dropped", "cards_reset"] as const) {
      expect(sanitizeSendTraceEvent({ clientRequestId: "r1", stage }, digest, clock)).toBeNull();
    }
  });
});

describe("createSendTraceLog", () => {
  it("keeps the newest events up to its capacity, oldest first", () => {
    const clock = fakeClock();
    const log = createSendTraceLog({ digest, clock, capacity: 3 });
    for (const id of ["a", "b", "c", "d"]) {
      log.record({ clientRequestId: id, stage: "outbox_before_persist" });
      clock.tick();
    }
    expect(log.read().map((event) => [event.requestDigest, event.monotonicMs])).toEqual([["d:b", 1], ["d:c", 2], ["d:d", 3]]);
    expect(SEND_TRACE_CAPACITY).toBe(200);
  });

  it("refuses a capacity that would not bound the ring", () => {
    const clock = fakeClock();
    for (const capacity of [0, -1, 1.5, Number.NaN, Number.POSITIVE_INFINITY]) {
      expect(() => createSendTraceLog({ digest, clock, capacity })).toThrow(RangeError);
    }
  });

  it("records card resets with a hashed machine and hands out copies", () => {
    const log = createSendTraceLog({ digest, clock: { now: () => 9, monotonicNow: () => 4 } });
    log.recordCardsReset(12, "node-1");
    log.recordCardsReset(0, null);
    log.record({ clientRequestId: "r1", stage: "flush_gate", machinesReplayingDigests: [hex(1)] });
    const [reset, local, flush] = log.read();
    expect(reset).toEqual({ stage: "cards_reset", at: 9, monotonicMs: 4, resetCount: 12, machineDigest: "d:node-1" });
    expect(local?.machineDigest).toBeNull();
    (flush?.machinesReplayingDigests as string[]).push("mutated");
    expect(log.read()[2]?.machinesReplayingDigests).toEqual([hex(1)]);
  });
});
