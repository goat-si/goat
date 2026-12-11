import * as Effect from "effect/Effect";
import * as Option from "effect/Option";
import * as Queue from "effect/Queue";

let intervalMs = 10_000;
let flushGeneration = 0;
const flushListeners = new Set<() => void>();

/** Steady-state gap between cache writes (default 10 s; mobile sets 30 s and flushes on background). */
export function setCachePersistenceIntervalMs(ms: number): void {
  if (!Number.isFinite(ms) || ms <= 0) throw new RangeError("Invalid cache persistence interval");
  intervalMs = ms;
}

/** Ends the current wait of every running cache persistence loop, so a pending value is written now. */
export function requestCachePersistenceFlush(): void {
  flushGeneration++;
  for (const listener of flushListeners) listener();
}

const waitForFlush = (generation: number) =>
  Effect.callback<void>((resume) => {
    if (generation !== flushGeneration) {
      resume(Effect.void);
      return;
    }
    const listener = () => resume(Effect.void);
    flushListeners.add(listener);
    return Effect.sync(() => {
      flushListeners.delete(listener);
    });
  });

const wait = (ms: number, generation: number) =>
  Effect.race(Effect.sleep(ms), waitForFlush(generation));

// Do not debounce upstream: its consumer can retain an older snapshot during a save.
export const runCachePersistence = Effect.fn("runCachePersistence")(function* <A, E, R>(
  queue: Queue.Queue<A>,
  persist: (value: A) => Effect.Effect<void, E, R>,
  options?: { everyMs?: number },
) {
  let generation = flushGeneration;
  let next = yield* Queue.take(queue);
  yield* wait(500, generation);
  next = Option.getOrElse(yield* Queue.poll(queue), () => next);
  while (true) {
    generation = flushGeneration;
    yield* persist(next);
    yield* wait(options?.everyMs ?? intervalMs, generation);
    next = yield* Queue.take(queue);
  }
});
