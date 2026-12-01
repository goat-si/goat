import type { DesktopSshEnvironmentTarget } from "@goat/contracts";
import * as Deferred from "effect/Deferred";
import * as Effect from "effect/Effect";

import { supersededPreparation } from "./ensureFlight.ts";
import type { SshEnsureSupersededError } from "./errors.ts";
import { existingOnly } from "./existingOnly.ts";
import { PEN_EXACT_ALIAS } from "./penRoute.ts";
import type { SshPreparationLane } from "./preparationAdmission.ts";
import type { RemoteGoatRunnerOptions } from "./remoteRuntime.ts";

export type CanonicalHostKeyResolver = (
  target: DesktopSshEnvironmentTarget,
) => Effect.Effect<string | undefined>;

export const preparationAdmissionLane = (
  runner: RemoteGoatRunnerOptions | undefined,
  requestOptions?: { readonly installation?: "existing-only" },
): SshPreparationLane =>
  runner?.hostDownload === true || existingOnly(runner) || existingOnly(requestOptions)
    ? "host-download"
    : "upload";

export const resolveCanonicalHostKey = Effect.fn("ssh/canonicalPreparation.resolveKey")(function* (
  resolvedTarget: DesktopSshEnvironmentTarget,
  resolver?: CanonicalHostKeyResolver,
) {
  if (resolver !== undefined) {
    const external = yield* resolver(resolvedTarget).pipe(Effect.orElseSucceed(() => undefined));
    if (external !== undefined && external.trim() !== "") return external.trim();
  }
  const alias = resolvedTarget.alias.trim();
  const exact = PEN_EXACT_ALIAS.exec(alias);
  if (exact !== null) return `pen-node:${exact[1]}`;
  const hostname = resolvedTarget.hostname.trim().toLowerCase();
  if (hostname !== "" && hostname !== alias.toLowerCase()) {
    return `endpoint:${hostname}\0${(resolvedTarget.username ?? "").trim()}\0${resolvedTarget.port ?? 22}`;
  }
  return undefined;
});

/**
 * Single-flight gate for runtime preparations across distinct aliases that target the same
 * physical machine. Waiters hold neither an admission permit nor a target lock while waiting.
 */
export function makeCanonicalPreparations(isClosed: () => boolean) {
  const active = new Map<string, Deferred.Deferred<void>>();
  const run = <A, E, R>(
    canonicalPrepKey: string | undefined,
    isCurrent: () => boolean,
    effect: Effect.Effect<A, E, R>,
  ): Effect.Effect<A, E | SshEnsureSupersededError, R> => {
    if (canonicalPrepKey === undefined) return effect;
    return Effect.uninterruptibleMask((restore) =>
      Effect.suspend(() => {
        if (isClosed() || !isCurrent()) return Effect.fail(supersededPreparation());
        const existing = active.get(canonicalPrepKey);
        if (existing !== undefined) {
          return restore(Deferred.await(existing)).pipe(
            Effect.andThen(run(canonicalPrepKey, isCurrent, effect)),
          );
        }
        const done = Deferred.makeUnsafe<void>();
        active.set(canonicalPrepKey, done);
        return restore(effect).pipe(
          Effect.ensuring(
            Effect.sync(() => {
              if (active.get(canonicalPrepKey) === done) active.delete(canonicalPrepKey);
            }).pipe(Effect.andThen(Deferred.succeed(done, undefined))),
          ),
        );
      }),
    );
  };
  return { run };
}
