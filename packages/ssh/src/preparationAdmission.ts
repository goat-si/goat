import * as Clock from "effect/Clock";
import * as Context from "effect/Context";
import * as Deferred from "effect/Deferred";
import * as Effect from "effect/Effect";

import { SshLaunchError } from "./errors.ts";

export class SshPreparationOverloadError extends SshLaunchError {
  constructor() {
    super({ message: "SSH preparation queue is full", stdout: "" });
  }
}

export const SshPreparationPriority = Context.Reference<"foreground" | "background">(
  "@goat/ssh/SshPreparationPriority",
  { defaultValue: () => "foreground" },
);

export interface SshPreparationStats {
  readonly inFlight: number;
  readonly queuedForeground: number;
  readonly queuedBackground: number;
}

export const SshPreparationWaitObserver = Context.Reference<
  ((waitMs: number, stats: SshPreparationStats) => void) | undefined
>("@goat/ssh/SshPreparationWaitObserver", { defaultValue: () => undefined });

const maxQueued = 1024;
type Lease = { readonly owner: object; active: boolean };
const CurrentLease = Context.Reference<Lease | undefined>("@goat/ssh/PreparationLease", {
  defaultValue: () => undefined,
});
type Waiter = { readonly ready: Deferred.Deferred<void>; granted: boolean };

export function makeSshPreparationAdmission(concurrency = 4) {
  if (!Number.isInteger(concurrency) || concurrency < 1 || concurrency > 16) {
    throw new RangeError("SSH preparation concurrency must be an integer from 1 to 16");
  }
  const owner = {};
  const foreground: Waiter[] = [];
  const background: Waiter[] = [];
  let inFlight = 0;
  let foregroundGrants = 0;
  const stats = () => ({
    inFlight,
    queuedForeground: foreground.length,
    queuedBackground: background.length,
  });
  const release = () =>
    Effect.sync(() => {
      inFlight--;
      const chooseBackground =
        background.length > 0 && (foreground.length === 0 || foregroundGrants >= 4);
      const next = chooseBackground ? background.shift() : foreground.shift();
      if (!next) {
        foregroundGrants = 0;
        return;
      }
      foregroundGrants = chooseBackground ? 0 : background.length > 0 ? foregroundGrants + 1 : 0;
      next.granted = true;
      inFlight++;
      return next;
    }).pipe(
      // Break synchronous wakeup chains when many waiters complete immediately.
      Effect.flatMap((next) =>
        next
          ? Effect.yieldNow.pipe(
              Effect.andThen(Deferred.succeed(next.ready, undefined)),
              Effect.asVoid,
            )
          : Effect.void,
      ),
    );
  const admit = Effect.fn("SshPreparationAdmission.admit")(function* <A, E, R>(
    hostKey: string,
    effect: Effect.Effect<A, E, R>,
  ) {
    const current = yield* CurrentLease;
    if (current?.owner === owner && current.active) return yield* effect;
    const priority = yield* SshPreparationPriority;
    const observer = yield* SshPreparationWaitObserver;
    return yield* Effect.uninterruptibleMask((restore) =>
      Effect.acquireUseRelease(
        Effect.gen(function* () {
          if (inFlight < concurrency) {
            inFlight++;
            return { owner, active: true, waited: undefined };
          }
          if (foreground.length + background.length >= maxQueued) {
            return yield* new SshPreparationOverloadError();
          }
          const waiter: Waiter = { ready: Deferred.makeUnsafe<void>(), granted: false };
          const queue = priority === "background" ? background : foreground;
          queue.push(waiter);
          const started = yield* Clock.currentTimeMillis;
          yield* restore(Deferred.await(waiter.ready)).pipe(
            Effect.onInterrupt(() =>
              Effect.gen(function* () {
                if (waiter.granted) yield* release();
                else {
                  const index = queue.indexOf(waiter);
                  if (index >= 0) queue.splice(index, 1);
                  if (background.length === 0) foregroundGrants = 0;
                }
              }),
            ),
          );
          const waitMs = (yield* Clock.currentTimeMillis) - started;
          const waitStats = stats();
          if (waitMs > 0)
            yield* Effect.logInfo("SSH preparation admission waited", {
              hostKey,
              priority,
              waitMs,
              ...waitStats,
            });
          return { owner, active: true, waited: { waitMs, stats: waitStats } };
        }),
        (lease) =>
          restore(
            Effect.sync(() => {
              if (lease.waited) observer?.(lease.waited.waitMs, lease.waited.stats);
            }).pipe(Effect.andThen(effect), Effect.provideService(CurrentLease, lease)),
          ),
        (lease) =>
          Effect.sync(() => {
            lease.active = false;
          }).pipe(Effect.andThen(release())),
      ),
    );
  });
  return { admit, stats };
}

const configuredConcurrency = () => {
  const value = process.env.GOAT_SSH_PREPARATION_CONCURRENCY;
  if (value === undefined || !/^(?:[1-9]|1[0-6])$/.test(value)) return 4;
  return Number(value);
};
const defaultAdmission = makeSshPreparationAdmission(configuredConcurrency());
export const SshPreparationAdmission = Context.Reference("@goat/ssh/SshPreparationAdmission", {
  defaultValue: () => defaultAdmission,
});
