import * as Clock from "effect/Clock";
import * as Deferred from "effect/Deferred";
import * as Effect from "effect/Effect";
import * as Exit from "effect/Exit";
import * as Scope from "effect/Scope";
import type { LeaseProxyDriver } from "./ComputerUseLeaseProxyOptions.ts";

export interface Running {
  readonly driver: LeaseProxyDriver;
  readonly scope: Scope.Closeable;
  readonly connectionId: string;
  readonly generation: number;
  readonly manifest?: string | undefined;
}

/** Cutoff and acquisition may overlap newer handbacks; only their own revision can publish. */
export const makeLeaseProxyLifecycle = Effect.fn("ComputerUseLeaseProxy.makeLifecycle")(function* <
  E,
>(options: {
  readonly connectionId: string;
  readonly firstGeneration?: number | undefined;
  readonly manifestStamp?: (() => string | undefined) | undefined;
  readonly startDriver: Effect.Effect<LeaseProxyDriver, E, Scope.Scope>;
  readonly active: () => boolean;
  readonly deadline: () => number;
  readonly onStarted: (current: Running) => Effect.Effect<void>;
}) {
  const scope = yield* Effect.scope;
  let current: Running | undefined;
  let cutoff = Deferred.makeUnsafe<void>();
  let revision = 0;
  let generation = options.firstGeneration ?? 0;
  return {
    get current() {
      return current;
    },
    untilCutoff: (expected: Running) =>
      expected === current ? Deferred.await(cutoff) : Effect.void,
    interrupt() {
      Deferred.doneUnsafe(cutoff, Effect.void);
      cutoff = Deferred.makeUnsafe<void>();
      const token = ++revision;
      const previous = current;
      current = undefined;
      return { token, current: previous };
    },
    start: Effect.fn("ComputerUseLeaseProxy.startDriver")(function* (expected = revision) {
      if (expected !== revision || !options.active() || current !== undefined) return;
      const token = ++revision;
      yield* Effect.uninterruptibleMask((restore) =>
        Effect.gen(function* () {
          const child = yield* Scope.fork(scope);
          if (token !== revision || !options.active()) return yield* Scope.close(child, Exit.void);
          const manifest = options.manifestStamp?.();
          const acquired = yield* options.startDriver.pipe(
            Scope.provide(child),
            restore,
            Effect.exit,
          );
          if (Exit.isFailure(acquired)) {
            yield* Scope.close(child, acquired);
            // A superseded acquisition's failure cannot end the newer lifecycle.
            if (token === revision && options.active())
              return yield* Effect.failCause(acquired.cause);
            return;
          }
          const driver = acquired.value;
          const now = yield* Clock.currentTimeMillis;
          if (
            token !== revision ||
            !options.active() ||
            current !== undefined ||
            now >= options.deadline()
          ) {
            yield* driver.kill;
            return yield* Scope.close(child, Exit.void);
          }
          const nextGeneration = generation++;
          const next = {
            driver,
            manifest,
            scope: child,
            connectionId: `${options.connectionId}:${nextGeneration}`,
            generation: nextGeneration,
          };
          current = next;
          yield* options.onStarted(next);
        }),
      );
    }),
  };
});
