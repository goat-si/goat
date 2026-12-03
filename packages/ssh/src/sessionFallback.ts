import type { DesktopSshEnvironmentTarget, DesktopSshRuntimePendingResult } from "@goat/contracts";
import * as Clock from "effect/Clock";
import * as Effect from "effect/Effect";

import { SshPairingError } from "./errors.ts";
import {
  sshTargetLogFields,
  type PreparedRemoteRuntime,
  type RemoteGoatRunnerOptions,
} from "./remoteRuntime.ts";

export interface ServingTunnelLike {
  readonly localPort: number;
  readonly remoteServerKind: "app" | "external" | "managed" | null;
  readonly selectedRuntime: PreparedRemoteRuntime;
  attachmentInvalidated?: boolean;
  uncertainDrain?: boolean;
}

export function healthyServingEntry<T extends ServingTunnelLike>(
  tunnels: ReadonlyMap<string, T>,
  key: string,
): T | undefined {
  const entry = tunnels.get(key);
  return entry !== undefined &&
    entry.attachmentInvalidated !== true &&
    entry.uncertainDrain !== true
    ? entry
    : undefined;
}

/**
 * Issues a credential against the target's current attachment. When that is the GOAT app server
 * and it refuses, lazily acquires `targetLock` (when called lock-free), moves the target to the
 * managed server on the same local port, and retries once there.
 */
export function makeAppServerSessionFallback<T extends ServingTunnelLike, CE, CR, PE, PR>(deps: {
  readonly tunnels: Map<string, T>;
  readonly generations: ReadonlyMap<string, number>;
  readonly forgotten: ReadonlySet<string>;
  readonly appServerRefusals: Map<string, number>;
  readonly refusalWindowMs: number;
  readonly isClosed: () => boolean;
  readonly withTargetLock: <A, E, R>(
    key: string,
    effect: Effect.Effect<A, E, R>,
  ) => Effect.Effect<A, E, R>;
  readonly closeTunnelEntry: (entry: T) => Effect.Effect<void>;
  readonly createTunnelEntry: (input: {
    readonly key: string;
    readonly resolvedTarget: DesktopSshEnvironmentTarget;
    readonly keyOnly: boolean;
    readonly runner?: RemoteGoatRunnerOptions;
    readonly previousLocalPort: number;
    readonly expectedGeneration: number;
  }) => Effect.Effect<T | DesktopSshRuntimePendingResult, CE, CR>;
  readonly publishResult: (
    key: string,
    target: DesktopSshEnvironmentTarget,
    result: T | DesktopSshRuntimePendingResult,
    runner?: RemoteGoatRunnerOptions,
  ) => Effect.Effect<void, PE, PR>;
}) {
  return <A, E, R>(
    key: string,
    resolvedTarget: DesktopSshEnvironmentTarget,
    runner: RemoteGoatRunnerOptions | undefined,
    options: {
      readonly reconnect: boolean;
      readonly preserveApp?: boolean;
      readonly keyOnly: boolean;
      readonly lockOnFallback?: boolean;
    },
    issue: (selection: PreparedRemoteRuntime | undefined) => Effect.Effect<A, E, R>,
  ): Effect.Effect<A, E | CE | PE, R | CR | PR> => {
    const entry = deps.tunnels.get(key);
    if (entry?.remoteServerKind !== "app") return issue(entry?.selectedRuntime);
    const generation = deps.generations.get(key) ?? 0;
    const current = () =>
      !deps.isClosed() &&
      !deps.forgotten.has(key) &&
      (deps.generations.get(key) ?? 0) === generation;
    return issue(entry.selectedRuntime).pipe(
      Effect.catchIf(
        (error): error is E & SshPairingError =>
          error instanceof SshPairingError && error.reason !== "pen-member-unsupported",
        (error) => {
          const recover = Effect.gen(function* () {
            yield* Effect.logWarning("ssh.appServer.credential.fallback", {
              ...sshTargetLogFields(resolvedTarget),
              cause: error.message,
              reconnect: options.reconnect,
            });
            if (options.preserveApp) return yield* error;
            deps.appServerRefusals.set(
              key,
              (yield* Clock.currentTimeMillis) + deps.refusalWindowMs,
            );
            entry.attachmentInvalidated = true;
            if (!options.reconnect || !current()) return yield* error;
            const active = deps.tunnels.get(key);
            if (active !== entry) {
              if (active !== undefined && active.remoteServerKind !== "app")
                return yield* issue(active.selectedRuntime);
              return yield* error;
            }
            yield* Effect.gen(function* () {
              deps.tunnels.delete(key);
              yield* deps.closeTunnelEntry(entry);
            }).pipe(Effect.uninterruptible);
            const next = yield* deps.createTunnelEntry({
              key,
              resolvedTarget,
              keyOnly: options.keyOnly,
              ...(runner === undefined ? {} : { runner }),
              previousLocalPort: entry.localPort,
              expectedGeneration: generation,
            });
            if (!current()) return yield* error;
            yield* deps.publishResult(key, resolvedTarget, next, runner);
            if ("type" in next) return yield* error;
            return yield* issue(next.selectedRuntime);
          });
          return options.lockOnFallback === true && !options.preserveApp
            ? deps.withTargetLock(key, recover)
            : recover;
        },
      ),
    );
  };
}
