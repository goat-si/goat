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

export type SshPreparationLane = "upload" | "host-download" | "session";

export interface SshPreparationAdmissionOptions {
  readonly hostDownloadConcurrency?: number;
  readonly sessionConcurrency?: number;
}

const maxQueued = 1024;
type Lease = { readonly owner: object; active: boolean };
const CurrentLeases = Context.Reference<ReadonlyArray<Lease>>("@goat/ssh/PreparationLease", {
  defaultValue: () => [],
});
type Waiter = { readonly ready: Deferred.Deferred<void>; granted: boolean };

function makeLane(lane: SshPreparationLane, concurrency: number) {
  const owner = {};
  const foreground: Waiter[] = [];
  const background: Waiter[] = [];
  let inFlight = 0;
  let foregroundGrants = 0;
  const stats = (): SshPreparationStats => ({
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
    const leases = yield* CurrentLeases;
    if (leases.some((lease) => lease.owner === owner && lease.active)) return yield* effect;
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
              lane,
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
            }).pipe(
              Effect.andThen(effect),
              Effect.provideService(CurrentLeases, [...leases, lease]),
            ),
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

export function makeSshPreparationAdmission(
  concurrency = 4,
  options?: SshPreparationAdmissionOptions,
) {
  if (!Number.isInteger(concurrency) || concurrency < 1 || concurrency > 16) {
    throw new RangeError("SSH preparation concurrency must be an integer from 1 to 16");
  }
  const hostDownloadConcurrency = options?.hostDownloadConcurrency ?? 20;
  if (
    !Number.isInteger(hostDownloadConcurrency) ||
    hostDownloadConcurrency < 1 ||
    hostDownloadConcurrency > 64
  ) {
    throw new RangeError("SSH host-download concurrency must be an integer from 1 to 64");
  }
  const sessionConcurrency = options?.sessionConcurrency ?? 32;
  if (!Number.isInteger(sessionConcurrency) || sessionConcurrency < 1 || sessionConcurrency > 64) {
    throw new RangeError("SSH session concurrency must be an integer from 1 to 64");
  }
  const lanes = {
    upload: makeLane("upload", concurrency),
    "host-download": makeLane("host-download", hostDownloadConcurrency),
    session: makeLane("session", sessionConcurrency),
  } as const;
  const admit = <A, E, R>(
    hostKey: string,
    effect: Effect.Effect<A, E, R>,
    lane: SshPreparationLane = "upload",
  ) => lanes[lane].admit(hostKey, effect);
  const stats = (lane: SshPreparationLane = "upload"): SshPreparationStats => lanes[lane].stats();
  return { admit, stats };
}

const configuredInt = (envName: string, min: number, max: number, fallback: number) => {
  const value = process.env[envName];
  if (value === undefined || !/^\d+$/u.test(value)) return fallback;
  const parsed = Number(value);
  return Number.isInteger(parsed) && parsed >= min && parsed <= max ? parsed : fallback;
};

const defaultAdmission = makeSshPreparationAdmission(
  configuredInt("GOAT_SSH_PREPARATION_CONCURRENCY", 1, 16, 4),
  {
    hostDownloadConcurrency: configuredInt("GOAT_SSH_HOST_DOWNLOAD_CONCURRENCY", 1, 64, 20),
    sessionConcurrency: configuredInt("GOAT_SSH_SESSION_CONCURRENCY", 1, 64, 32),
  },
);
export const SshPreparationAdmission = Context.Reference("@goat/ssh/SshPreparationAdmission", {
  defaultValue: () => defaultAdmission,
});
