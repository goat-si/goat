import { describe, expect, it } from "vite-plus/test";
import {
  createTerminalPendingInputQueue,
  createTerminalWakeDetector,
  TERMINAL_WAKE_JUMP_THRESHOLD_MS,
  TERMINAL_WAKE_POLL_INTERVAL_MS,
} from "./terminalWakeRecovery";

describe("terminal wake detector", () => {
  it("detects sleep clock jumps > 10s on 2s polls and immediate foreground returns", () => {
    expect(TERMINAL_WAKE_POLL_INTERVAL_MS).toBe(2_000);
    expect(TERMINAL_WAKE_JUMP_THRESHOLD_MS).toBe(10_000);

    const detector = createTerminalWakeDetector({ initialNowMs: 1_000 });
    expect(detector.tick(3_000)).toBeNull();
    expect(detector.tick(13_000)).toBeNull(); // exactly 10_000ms is not > 10_000ms
    expect(detector.tick(23_001)).toEqual({ gapMs: 10_001, reason: "clock-jump" });
    expect(detector.tick(25_001)).toBeNull();

    detector.markBackground(26_000);
    expect(detector.onForeground(29_000)).toEqual({ gapMs: 3_000, reason: "foreground" });
    expect(detector.onForeground(30_000)).toBeNull();

    detector.markBackground(31_000);
    detector.reset(32_000);
    expect(detector.onForeground(33_000)).toBeNull();
  });
});

describe("terminal pending input queue", () => {
  it("queues keystrokes during hold and flushes strictly in FIFO order", async () => {
    const snapshots: number[] = [];
    const queue = createTerminalPendingInputQueue({
      maxEntries: 4,
      maxBytes: 64,
      onChange: (snap) => snapshots.push(snap.pendingCount),
    });

    queue.hold();
    expect(queue.getSnapshot().holding).toBe(true);
    expect(queue.enqueue("l")).toBe(true);
    expect(queue.enqueue("s")).toBe(true);
    expect(queue.enqueue("\r")).toBe(true);
    expect(queue.getSnapshot().pendingCount).toBe(3);

    const written: string[] = [];
    const result = await queue.flush(async (chunk) => {
      written.push(chunk);
      return true;
    });
    expect(result).toEqual({ flushedCount: 3, haltedOnAmbiguousFailure: false });
    expect(written).toEqual(["l", "s", "\r"]);
    expect(queue.getSnapshot()).toMatchObject({ holding: false, flushing: false, pendingCount: 0 });
    expect(snapshots.length).toBeGreaterThan(0);
  });

  it("enforces bounded entry and byte limits", () => {
    const queue = createTerminalPendingInputQueue({ maxEntries: 2, maxBytes: 5 });
    queue.hold();
    expect(queue.enqueue("abc")).toBe(true);
    expect(queue.enqueue("def")).toBe(false); // 3 + 3 > 5 bytes
    expect(queue.enqueue("de")).toBe(true); // 3 + 2 <= 5 bytes
    expect(queue.enqueue("x")).toBe(false); // entry count cap = 2
    expect(queue.getSnapshot()).toMatchObject({
      pendingCount: 2,
      pendingBytes: 5,
      droppedCount: 2,
    });
  });

  it("never re-sends an ambiguous failed write and preserves later unsent entries", async () => {
    const queue = createTerminalPendingInputQueue();
    queue.hold();
    queue.enqueue("first");
    queue.enqueue("ambiguous");
    queue.enqueue("after");

    const attempted: string[] = [];
    const firstPass = await queue.flush(async (chunk) => {
      attempted.push(chunk);
      return chunk !== "ambiguous";
    });
    expect(firstPass).toEqual({ flushedCount: 1, haltedOnAmbiguousFailure: true });
    expect(attempted).toEqual(["first", "ambiguous"]);
    expect(queue.getSnapshot()).toMatchObject({ holding: true, flushing: false, pendingCount: 1 });

    // Next verified re-attach flushes only "after", never retrying "ambiguous".
    const secondPass = await queue.flush(async (chunk) => {
      attempted.push(chunk);
      return true;
    });
    expect(secondPass).toEqual({ flushedCount: 1, haltedOnAmbiguousFailure: false });
    expect(attempted).toEqual(["first", "ambiguous", "after"]);
    expect(queue.getSnapshot()).toMatchObject({ holding: false, pendingCount: 0 });
  });

  it("enforces single-flight drain across hold() while an async write is still in flight", async () => {
    const queue = createTerminalPendingInputQueue();
    queue.hold();
    queue.enqueue("A");
    queue.enqueue("B");

    const started: string[] = [];
    let settleA!: (ok: boolean) => void;
    const firstFlush = queue.flush(
      (chunk) =>
        new Promise<boolean>((resolve) => {
          started.push(chunk);
          if (chunk === "A") {
            settleA = resolve;
          } else {
            resolve(true);
          }
        }),
    );

    expect(started).toEqual(["A"]);
    // Hold and immediately request a second flush while A is still outstanding: B must NOT start yet.
    queue.hold();
    const overlappingFlush = queue.flush(async (chunk) => {
      started.push(`overlap:${chunk}`);
      return true;
    });
    expect(started).toEqual(["A"]);

    // Failing A must halt without replaying A and without starting B during the overlap.
    settleA(false);
    expect(await firstFlush).toEqual({ flushedCount: 0, haltedOnAmbiguousFailure: true });
    expect(await overlappingFlush).toEqual({ flushedCount: 0, haltedOnAmbiguousFailure: true });
    expect(started).toEqual(["A"]);
    expect(queue.getSnapshot()).toMatchObject({ holding: true, pendingCount: 1 });

    // Verified next flush delivers only B.
    const finalFlush = await queue.flush(async (chunk) => {
      started.push(chunk);
      return true;
    });
    expect(finalFlush).toEqual({ flushedCount: 1, haltedOnAmbiguousFailure: false });
    expect(started).toEqual(["A", "B"]);
  });
});
