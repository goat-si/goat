// The silence deadline on a host socket, shared by the phone wire (packages/v1/client-runtime/src/goat2/wire.ts: drop a
// Pen socket after HOST_SILENCE_TIMEOUT_MS without a frame) and the Web transport's wake probe
// (apps/web/src/host/transport.ts: after a wake, one ping interval plus 3 s for any frame).
import type { TimerPort } from "./ports.ts";

export interface SilenceWatchdogOptions<Handle = unknown> {
  readonly timeoutMs: number;
  /** Called once when timeoutMs passed without touch() since the last start(). */
  readonly onSilent: () => void;
  readonly timers: TimerPort<Handle>;
  readonly now?: () => number;
}

export interface SilenceWatchdog {
  /** Watches from now on, forgetting earlier frames: fires unless touch() follows within timeoutMs. */
  readonly start: () => void;
  /** An inbound frame: moves the deadline to atMs + timeoutMs without touching the timer. */
  readonly touch: (atMs?: number) => void;
  /** Stops watching; the deadline never fires. */
  readonly stop: () => void;
  readonly active: () => boolean;
  /** A frame arrived within timeoutMs of atMs. */
  readonly responsive: (atMs?: number) => boolean;
}

/**
 * A coalesced deadline: touch() on every inbound frame only records the time (no clearTimeout/setTimeout per frame,
 * which matters on Hermes); when the one timer fires early because of later activity, it is rescheduled once for
 * the time left.
 */
export function createSilenceWatchdog<Handle>(options: SilenceWatchdogOptions<Handle>): SilenceWatchdog {
  const { timeoutMs, onSilent, timers } = options;
  const now = options.now ?? Date.now;
  let lastInbound = 0;
  let timer: { readonly handle: Handle } | undefined;
  const clear = () => {
    if (timer === undefined) return;
    timers.clearTimeout(timer.handle);
    timer = undefined;
  };
  const schedule = (delayMs: number) => {
    clear();
    timer = {
      handle: timers.setTimeout(() => {
        timer = undefined;
        const remaining = lastInbound === 0 ? 0 : lastInbound + timeoutMs - now();
        if (remaining > 0) {
          schedule(remaining);
          return;
        }
        onSilent();
      }, delayMs),
    };
  };
  return {
    start: () => {
      lastInbound = 0;
      schedule(timeoutMs);
    },
    touch: (atMs = now()) => {
      lastInbound = atMs;
    },
    stop: clear,
    active: () => timer !== undefined,
    responsive: (atMs = now()) => lastInbound > 0 && atMs - lastInbound < timeoutMs,
  };
}
