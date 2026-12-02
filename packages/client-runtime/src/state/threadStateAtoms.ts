import type { EnvironmentId as EnvironmentIdType, ThreadId as ThreadIdType } from "@goat/contracts";
import * as Effect from "effect/Effect";
import * as Stream from "effect/Stream";
import * as SubscriptionRef from "effect/SubscriptionRef";
import * as EnvironmentRegistry from "../connection/registry.ts";
import { followStreamInEnvironment } from "./runtime.ts";
import type { ThreadResumeCache } from "./threadResumeCache.ts";
import { EMPTY_ENVIRONMENT_THREAD_STATE } from "./threadState.ts";

// Following stops at removal but leaves the last value, so an open screen would keep the thread.
const environmentRemovals = (environmentId: EnvironmentIdType) =>
  Stream.unwrap(
    EnvironmentRegistry.EnvironmentRegistry.pipe(
      Effect.map((registry) =>
        SubscriptionRef.changes(registry.entries).pipe(
          Stream.map((entries) => entries.has(environmentId)),
          Stream.changes,
          Stream.dropWhile((registered) => !registered),
          Stream.filter((registered) => !registered),
        ),
      ),
    ),
  );

export interface ThreadStateOptions {
  readonly compactWindow?: boolean;
}

export function boundedSubscribeOptions(acceptBoundedSnapshot: boolean, compactWindow: boolean) {
  return acceptBoundedSnapshot
    ? {
        acceptBoundedSnapshot: true as const,
        ...(compactWindow ? { acceptCompactWindow: true as const } : {}),
        acceptDeferredWork: true as const,
        acceptCompactTurnItems: true as const,
        acceptCompactIds: true as const,
      }
    : {};
}

export function threadStateChanges(
  makeEnvironmentThreadState: typeof import("./threads.ts").makeEnvironmentThreadState,
  environmentId: EnvironmentIdType,
  threadId: ThreadIdType,
  resumeCache?: ThreadResumeCache,
  onThreadDeleted?: (environmentId: EnvironmentIdType, threadId: ThreadIdType) => void,
  options?: ThreadStateOptions,
) {
  return Stream.merge(
    followStreamInEnvironment(
      environmentId,
      Stream.unwrap(
        makeEnvironmentThreadState(threadId, resumeCache, onThreadDeleted, options).pipe(
          Effect.map(SubscriptionRef.changes),
        ),
      ),
    ),
    environmentRemovals(environmentId).pipe(Stream.as(EMPTY_ENVIRONMENT_THREAD_STATE)),
  );
}

export function notifyThreadDeleted(
  observer: ((environmentId: EnvironmentIdType, threadId: ThreadIdType) => void) | undefined,
  environmentId: EnvironmentIdType,
  threadId: ThreadIdType,
) {
  return observer === undefined
    ? Effect.void
    : Effect.sync(() => observer(environmentId, threadId)).pipe(
        Effect.catchCause((cause) =>
          Effect.logWarning("Thread deletion observer failed.", { cause }),
        ),
      );
}
