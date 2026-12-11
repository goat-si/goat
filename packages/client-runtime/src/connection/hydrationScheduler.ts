import type { EnvironmentId } from "@goat2/contracts";
import * as Effect from "effect/Effect";

import { getViewedEnvironment, subscribeViewedEnvironment } from "./viewedEnvironment.ts";

/**
 * Per-machine hydration (cache decode, first shell load) runs the viewed machine at once and the
 * rest one at a time, so a phone paired with many machines never decodes all caches in one frame.
 */
export type HydrationLane = "viewed" | "live" | "sleeping";

export interface HydrationSchedulerOptions {
  readonly viewedId: () => EnvironmentId | null;
  /** Lets the host draw a frame before the next non-viewed task starts. */
  readonly yieldToHost: () => Promise<void>;
  /** A task holding the slot longer frees it for the next waiter; its own work continues. */
  readonly holdLimitMs?: number;
  readonly setTimeout?: (callback: () => void, ms: number) => unknown;
  readonly clearTimeout?: (handle: unknown) => void;
}

export interface HydrationSchedulerSnapshot {
  readonly running: ReadonlyArray<EnvironmentId>;
  readonly queued: ReadonlyArray<EnvironmentId>;
}

export interface HydrationScheduler {
  /** Resolves with an idempotent release once the task may start. */
  acquire(id: EnvironmentId, lane: HydrationLane, signal?: AbortSignal): Promise<() => void>;
  /** Starts queued work for this machine at once (it became the viewed one). */
  promote(id: EnvironmentId): void;
  inspect(): HydrationSchedulerSnapshot;
}

export const HYDRATION_HOLD_LIMIT_MS = 2_000;
// The task in the slot plus one held past the hold limit.
const MAX_NON_VIEWED_OVERLAP = 2;

interface Waiter {
  readonly id: EnvironmentId;
  readonly resolve: (release: () => void) => void;
  readonly signal: AbortSignal | undefined;
  onAbort: (() => void) | undefined;
}

interface RunningTask {
  readonly id: EnvironmentId;
  readonly nonViewed: boolean;
  inSlot: boolean;
  timer: unknown;
}

function abortError(): Error {
  const error = new Error("Hydration wait was aborted.");
  error.name = "AbortError";
  return error;
}

export function createHydrationScheduler(options: HydrationSchedulerOptions): HydrationScheduler {
  const holdLimitMs = options.holdLimitMs ?? HYDRATION_HOLD_LIMIT_MS;
  const setTimer = options.setTimeout ?? ((callback, ms) => globalThis.setTimeout(callback, ms));
  const clearTimer =
    options.clearTimeout ??
    ((handle) => globalThis.clearTimeout(handle as ReturnType<typeof globalThis.setTimeout>));
  const queues: Record<"live" | "sleeping", Array<Waiter>> = { live: [], sleeping: [] };
  const running: Array<RunningTask> = [];
  let starting = false;

  const slotFree = () => {
    if (starting) return false;
    let overlapping = 0;
    for (const task of running) {
      if (!task.nonViewed) continue;
      if (task.inSlot) return false;
      overlapping += 1;
    }
    return overlapping < MAX_NON_VIEWED_OVERLAP;
  };

  const detach = (waiter: Waiter) => {
    if (waiter.signal !== undefined && waiter.onAbort !== undefined) {
      waiter.signal.removeEventListener("abort", waiter.onAbort);
    }
    waiter.onAbort = undefined;
  };

  const admit = (id: EnvironmentId, nonViewed: boolean): (() => void) => {
    const task: RunningTask = { id, nonViewed, inSlot: nonViewed, timer: undefined };
    running.push(task);
    if (nonViewed) {
      task.timer = setTimer(() => {
        task.timer = undefined;
        task.inSlot = false;
        pump();
      }, holdLimitMs);
    }
    let released = false;
    return () => {
      if (released) return;
      released = true;
      const index = running.indexOf(task);
      if (index !== -1) running.splice(index, 1);
      if (task.timer !== undefined) clearTimer(task.timer);
      task.timer = undefined;
      if (nonViewed) pump();
    };
  };

  const pump = (): void => {
    if (!slotFree() || (queues.live.length === 0 && queues.sleeping.length === 0)) return;
    starting = true;
    const startNext = () => {
      starting = false;
      // Picked after the yield, so work queued or promoted meanwhile is ranked first.
      const waiter = queues.live.shift() ?? queues.sleeping.shift();
      if (waiter !== undefined) {
        detach(waiter);
        waiter.resolve(admit(waiter.id, true));
      }
      pump();
    };
    options.yieldToHost().then(startNext, startNext);
  };

  return {
    acquire(id, lane, signal) {
      if (signal?.aborted) return Promise.reject(abortError());
      if (lane === "viewed" || id === options.viewedId()) {
        return Promise.resolve(admit(id, false));
      }
      return new Promise<() => void>((resolve, reject) => {
        const queue = queues[lane];
        const waiter: Waiter = { id, resolve, signal, onAbort: undefined };
        if (signal !== undefined) {
          waiter.onAbort = () => {
            const index = queue.indexOf(waiter);
            if (index === -1) return;
            queue.splice(index, 1);
            detach(waiter);
            reject(abortError());
          };
          signal.addEventListener("abort", waiter.onAbort, { once: true });
        }
        queue.push(waiter);
        pump();
      });
    },
    promote(id) {
      for (const queue of [queues.live, queues.sleeping]) {
        for (let index = 0; index < queue.length; ) {
          const waiter = queue[index]!;
          if (waiter.id !== id) {
            index += 1;
            continue;
          }
          queue.splice(index, 1);
          detach(waiter);
          waiter.resolve(admit(id, false));
        }
      }
    },
    inspect() {
      return {
        running: running.map((task) => task.id),
        queued: [...queues.live, ...queues.sleeping].map((waiter) => waiter.id),
      };
    },
  };
}

export const sharedHydrationScheduler: HydrationScheduler = createHydrationScheduler({
  viewedId: getViewedEnvironment,
  yieldToHost: () => new Promise<void>((resolve) => globalThis.setTimeout(resolve, 0)),
});

subscribeViewedEnvironment((id) => {
  if (id !== null) sharedHydrationScheduler.promote(id);
});

// Off by default: only a client that tracks the viewed machine (mobile) turns it on, so desktop
// and web keep loading every shell at once and resuming every shell at once.
let hydrationSchedulingEnabled = false;

export function setHydrationSchedulingEnabled(enabled: boolean): void {
  hydrationSchedulingEnabled = enabled;
}

export function isHydrationSchedulingEnabled(): boolean {
  return hydrationSchedulingEnabled;
}

/**
 * Runs the effect inside a hydration slot. Interruption while queued drops the waiter; the slot
 * is released when the effect ends in any way. Without an explicit scheduler the shared one is
 * used only while scheduling is enabled; otherwise the effect runs at once.
 */
export const withHydrationSlot =
  (id: EnvironmentId, lane: HydrationLane, explicitScheduler?: HydrationScheduler) =>
  <A, E, R>(effect: Effect.Effect<A, E, R>): Effect.Effect<A, E, R> =>
    Effect.suspend(() => {
      const scheduler =
        explicitScheduler ?? (hydrationSchedulingEnabled ? sharedHydrationScheduler : undefined);
      if (scheduler === undefined) return effect;
      return Effect.uninterruptibleMask((restore) =>
        restore(
          Effect.callback<() => void>((resume) => {
            const controller = new AbortController();
            let cancelled = false;
            scheduler.acquire(id, lane, controller.signal).then(
              (release) => {
                if (cancelled) release();
                else resume(Effect.succeed(release));
              },
              () => {},
            );
            return Effect.sync(() => {
              cancelled = true;
              controller.abort();
            });
          }),
        ).pipe(
          Effect.flatMap((release) => restore(effect).pipe(Effect.ensuring(Effect.sync(release)))),
        ),
      );
    });

export const FOREGROUND_RESUME_STAGGER_MS = 150;

/**
 * Delay before a live shell resubscribes after a long background: the viewed machine at once,
 * the others one stagger step apart in mount order. When the viewed machine has no live shell,
 * the first in line goes at once.
 */
export function foregroundResumeDelayMs(
  id: EnvironmentId,
  viewedId: EnvironmentId | null,
  liveOrder: ReadonlyArray<EnvironmentId>,
  staggerMs: number = FOREGROUND_RESUME_STAGGER_MS,
): number {
  if (id === viewedId) return 0;
  const others = liveOrder.filter((candidate) => candidate !== viewedId);
  const position = others.indexOf(id);
  const index = position === -1 ? others.length : position;
  const viewedGoesFirst = viewedId !== null && liveOrder.includes(viewedId);
  return (index + (viewedGoesFirst ? 1 : 0)) * staggerMs;
}
