import { terminalUtf8ByteLength } from "@goat2/client-runtime/state/terminal";

export const TERMINAL_WAKE_POLL_INTERVAL_MS = 2_000;
export const TERMINAL_WAKE_JUMP_THRESHOLD_MS = 10_000;

export interface TerminalWakeEvent {
  readonly gapMs: number;
  readonly reason: "clock-jump" | "foreground";
}

export interface TerminalWakeDetector {
  /** Evaluates a 2-second poll tick and returns a wake event if the wall-clock jumped > threshold. */
  readonly tick: (nowMs: number) => TerminalWakeEvent | null;
  /** Marks that the mobile app entered background or inactive state. */
  readonly markBackground: (nowMs: number) => void;
  /** Evaluates returning to active foreground; fires immediately after background or a sleep gap. */
  readonly onForeground: (nowMs: number) => TerminalWakeEvent | null;
  /** Resets the baseline timestamp. */
  readonly reset: (nowMs: number) => void;
}

export function createTerminalWakeDetector(options: {
  readonly initialNowMs: number;
  readonly jumpThresholdMs?: number;
}): TerminalWakeDetector {
  const jumpThresholdMs = options.jumpThresholdMs ?? TERMINAL_WAKE_JUMP_THRESHOLD_MS;
  let lastSeenMs = options.initialNowMs;
  let backgrounded = false;

  return {
    tick(nowMs) {
      const gapMs = nowMs - lastSeenMs;
      lastSeenMs = nowMs;
      if (gapMs > jumpThresholdMs) {
        backgrounded = false;
        return { gapMs, reason: "clock-jump" };
      }
      return null;
    },
    markBackground(nowMs) {
      backgrounded = true;
      lastSeenMs = nowMs;
    },
    onForeground(nowMs) {
      const gapMs = Math.max(0, nowMs - lastSeenMs);
      const wasBackgrounded = backgrounded;
      backgrounded = false;
      lastSeenMs = nowMs;
      if (wasBackgrounded || gapMs > jumpThresholdMs) {
        return { gapMs, reason: "foreground" };
      }
      return null;
    },
    reset(nowMs) {
      backgrounded = false;
      lastSeenMs = nowMs;
    },
  };
}

export const DEFAULT_MAX_PENDING_TERMINAL_INPUT_ENTRIES = 64;
export const DEFAULT_MAX_PENDING_TERMINAL_INPUT_BYTES = 16_384;

export interface TerminalPendingInputSnapshot {
  readonly holding: boolean;
  readonly flushing: boolean;
  readonly pendingCount: number;
  readonly pendingBytes: number;
  readonly droppedCount: number;
}

export interface TerminalPendingInputQueue {
  /** Hold subsequent keystrokes during brief link verification/re-attach. Never re-enqueues in-flight writes. */
  readonly hold: () => void;
  /** Queue a keystroke while holding; returns false if empty or over the bounded FIFO capacity. */
  readonly enqueue: (data: string) => boolean;
  /** Drain queued keystrokes strictly in FIFO order. Halts without retrying an ambiguous failed write. */
  readonly flush: (
    write: (data: string) => Promise<boolean>,
  ) => Promise<{ readonly flushedCount: number; readonly haltedOnAmbiguousFailure: boolean }>;
  /** Release hold without flushing (e.g. verification passed with empty queue) or discard everything. */
  readonly release: () => void;
  /** Discard all queued keystrokes and exit holding mode (on terminal exit, close, or switch). */
  readonly clear: () => void;
  readonly getSnapshot: () => TerminalPendingInputSnapshot;
}

export function createTerminalPendingInputQueue(options?: {
  readonly maxEntries?: number;
  readonly maxBytes?: number;
  readonly onChange?: (snapshot: TerminalPendingInputSnapshot) => void;
}): TerminalPendingInputQueue {
  const maxEntries = options?.maxEntries ?? DEFAULT_MAX_PENDING_TERMINAL_INPUT_ENTRIES;
  const maxBytes = options?.maxBytes ?? DEFAULT_MAX_PENDING_TERMINAL_INPUT_BYTES;
  const entries: Array<{ readonly data: string; readonly bytes: number }> = [];
  let holding = false;
  let flushing = false;
  let inFlight = false;
  let pendingBytes = 0;
  let droppedCount = 0;
  let holdGeneration = 0;
  let activeDrainPromise: Promise<{
    readonly flushedCount: number;
    readonly haltedOnAmbiguousFailure: boolean;
  }> | null = null;
  let queuedFlushWriter: ((data: string) => Promise<boolean>) | null = null;

  const snapshot = (): TerminalPendingInputSnapshot => ({
    holding,
    flushing: flushing || inFlight,
    pendingCount: entries.length,
    pendingBytes,
    droppedCount,
  });

  const notify = () => {
    options?.onChange?.(snapshot());
  };

  return {
    hold() {
      holdGeneration += 1;
      queuedFlushWriter = null;
      if (holding && !flushing) return;
      holding = true;
      // Preserve `inFlight` so an already outstanding write can never be overlapped by a second flush().
      flushing = false;
      notify();
    },

    enqueue(data) {
      if (data.length === 0) return false;
      const bytes = terminalUtf8ByteLength(data);
      if (entries.length >= maxEntries || pendingBytes + bytes > maxBytes) {
        droppedCount += 1;
        notify();
        return false;
      }
      entries.push({ data, bytes });
      pendingBytes += bytes;
      notify();
      return true;
    },

    async flush(write) {
      if (inFlight && activeDrainPromise !== null) {
        // Strict single-flight: wait for the outstanding write to settle before starting any subsequent write.
        holding = false;
        queuedFlushWriter = write;
        notify();
        const prior = await activeDrainPromise;
        if (prior.haltedOnAmbiguousFailure || holding || queuedFlushWriter !== write) {
          return { flushedCount: 0, haltedOnAmbiguousFailure: prior.haltedOnAmbiguousFailure };
        }
        queuedFlushWriter = null;
      }
      const runGeneration = ++holdGeneration;
      holding = false;
      if (entries.length === 0) {
        notify();
        return { flushedCount: 0, haltedOnAmbiguousFailure: false };
      }
      flushing = true;
      inFlight = true;
      notify();

      let drain: Promise<{
        readonly flushedCount: number;
        readonly haltedOnAmbiguousFailure: boolean;
      }> | null = null;
      drain = (async () => {
        let flushedCount = 0;
        let haltedOnAmbiguousFailure = false;
        try {
          while (entries.length > 0 && runGeneration === holdGeneration) {
            // Dequeue BEFORE sending: if the link breaks mid-write, delivery to the PTY is ambiguous
            // so this entry must never be re-sent automatically.
            const next = entries.shift();
            if (next === undefined) break;
            pendingBytes = Math.max(0, pendingBytes - next.bytes);
            notify();
            let ok = false;
            try {
              ok = await write(next.data);
            } catch {
              ok = false;
            }
            if (!ok) {
              haltedOnAmbiguousFailure = true;
              holding = true;
              flushing = false;
              queuedFlushWriter = null;
              notify();
              return { flushedCount, haltedOnAmbiguousFailure };
            }
            flushedCount += 1;
          }
          if (runGeneration === holdGeneration) {
            flushing = false;
            notify();
          }
          return { flushedCount, haltedOnAmbiguousFailure };
        } finally {
          inFlight = false;
          if (activeDrainPromise === drain) {
            activeDrainPromise = null;
          }
          if (flushing && runGeneration === holdGeneration) {
            flushing = false;
          }
          notify();
        }
      })();

      activeDrainPromise = drain;
      return drain;
    },

    release() {
      if (!holding && !flushing && queuedFlushWriter === null) return;
      holdGeneration += 1;
      queuedFlushWriter = null;
      holding = false;
      flushing = false;
      notify();
    },

    clear() {
      holdGeneration += 1;
      queuedFlushWriter = null;
      entries.length = 0;
      pendingBytes = 0;
      droppedCount = 0;
      holding = false;
      flushing = false;
      notify();
    },

    getSnapshot: snapshot,
  };
}
