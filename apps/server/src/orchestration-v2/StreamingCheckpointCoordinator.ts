import type { EventId, OrchestrationV2TurnItem } from "@goat/contracts";
import * as NodeUtil from "node:util";
import * as Context from "effect/Context";
import * as Deferred from "effect/Deferred";
import * as Effect from "effect/Effect";
import * as Cause from "effect/Cause";
import * as Exit from "effect/Exit";
import * as Queue from "effect/Queue";
import * as Semaphore from "effect/Semaphore";
import type { ProviderEventPublishError } from "./ProviderEventIngestor.ts";

export const StreamingCheckpointRevision = Context.Reference<
  { readonly eventId: EventId; readonly epoch: string; readonly revision: number } | undefined
>("goat/orchestration-v2/StreamingCheckpointRevision", { defaultValue: () => undefined });

export const StreamingCheckpointOwner = Context.Reference<
  Deferred.Deferred<void, ProviderEventPublishError> | undefined
>("goat/orchestration-v2/StreamingCheckpointOwner", { defaultValue: () => undefined });

const MAX_PENDING_ENTITIES = 1024;
const MAX_PENDING_BYTES = 16 * 1024 * 1024;

export const makeStreamingCheckpointCoordinator = Effect.fn("StreamingCheckpointCoordinator.make")(
  function* <A, E>(write: (value: A) => Effect.Effect<void, E>) {
    type Entry = {
      readonly key: string;
      readonly value: A;
      readonly bytes: number;
      readonly failed: Deferred.Deferred<void, E>;
    };
    const pending = new Map<string, Entry>();
    const lock = yield* Semaphore.make(1);
    const wake = yield* Queue.sliding<void>(1);
    let bytes = 0;
    let closed = false;
    const flushLocked = Effect.fn("StreamingCheckpointCoordinator.flushLocked")(function* (
      owner?: Deferred.Deferred<void, E>,
      admittingOwner?: Deferred.Deferred<void, E>,
    ) {
      for (const entry of pending.values()) {
        if (owner !== undefined && entry.failed !== owner) continue;
        pending.delete(entry.key);
        bytes -= entry.bytes;
        yield* write(entry.value).pipe(
          Effect.tapCause((cause) => Deferred.failCause(entry.failed, cause)),
          Effect.catch((error) =>
            admittingOwner !== undefined && entry.failed !== admittingOwner
              ? Effect.void
              : Effect.fail(error),
          ),
        );
      }
    });
    const flush = lock.withPermit(flushLocked());
    const drainLocked = Effect.fn("StreamingCheckpointCoordinator.drainLocked")(function* (
      owner?: Deferred.Deferred<void, E>,
    ) {
      let firstFailure: Cause.Cause<E> | undefined;
      while ([...pending.values()].some((entry) => owner === undefined || entry.failed === owner)) {
        const exit = yield* Effect.exit(flushLocked(owner));
        if (Exit.isFailure(exit)) firstFailure ??= exit.cause;
      }
      if (firstFailure !== undefined) return yield* Effect.failCause(firstFailure);
    });
    const flushOwner = (owner: Deferred.Deferred<void, E>) => lock.withPermit(drainLocked(owner));
    const close = Effect.sync(() => {
      closed = true;
    }).pipe(Effect.andThen(lock.withPermit(drainLocked())));
    yield* Effect.addFinalizer(() => close.pipe(Effect.ignoreCause({ log: true })));
    yield* Effect.forever(
      Queue.take(wake).pipe(
        Effect.andThen(Effect.sleep("2 seconds")),
        Effect.andThen(flush),
        Effect.tapError(() => Queue.offer(wake, undefined)),
        Effect.ignore,
      ),
    ).pipe(Effect.forkScoped);

    const admit = Effect.fn("StreamingCheckpointCoordinator.admit")(function* <E2, R>(
      entry: Omit<Entry, "value">,
      prepare: (previous: A | undefined) => Effect.Effect<A | undefined, E2, R>,
    ) {
      return yield* lock.withPermit(
        Effect.gen(function* () {
          if (closed || entry.bytes > MAX_PENDING_BYTES) return false;
          let old = pending.get(entry.key);
          if (old !== undefined && old.failed !== entry.failed)
            yield* flushLocked(undefined, entry.failed);
          old = pending.get(entry.key);
          const nextCount = pending.size + (old === undefined ? 1 : 0);
          const nextBytes = bytes - (old?.bytes ?? 0) + entry.bytes;
          if (nextCount > MAX_PENDING_ENTITIES || nextBytes > MAX_PENDING_BYTES)
            yield* flushLocked(undefined, entry.failed);
          const current = pending.get(entry.key);
          return yield* Effect.uninterruptible(
            Effect.gen(function* () {
              const value = yield* prepare(current?.value);
              if (value === undefined) return false;
              if (current !== undefined) bytes -= current.bytes;
              pending.delete(entry.key);
              pending.set(entry.key, { ...entry, value });
              bytes += entry.bytes;
              yield* Queue.offer(wake, undefined);
              return true;
            }),
          );
        }),
      );
    });
    const offer = (entry: Entry) => admit(entry, () => Effect.succeed(entry.value));
    return { admit, offer, flush, flushOwner, close };
  },
);

export function isCoalescibleItemUpdate(
  previous: OrchestrationV2TurnItem | null | undefined,
  next: OrchestrationV2TurnItem,
): boolean {
  if (
    previous == null ||
    previous.type !== next.type ||
    (next.type !== "assistant_message" &&
      next.type !== "reasoning" &&
      next.type !== "proposed_plan") ||
    !next.streaming ||
    !("streaming" in previous) ||
    !previous.streaming
  )
    return false;

  const contentField = next.type === "proposed_plan" ? "markdown" : "text";
  const stableFields = (item: OrchestrationV2TurnItem) =>
    Object.fromEntries(
      Object.entries(item).filter(([key]) => key !== contentField && key !== "updatedAt"),
    );
  return NodeUtil.isDeepStrictEqual(stableFields(previous), stableFields(next));
}
