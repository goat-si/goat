import type {
  OrchestrationV2DomainEvent,
  OrchestrationV2TurnItem,
  ProviderSessionId,
} from "@goat/contracts";
import * as Deferred from "effect/Deferred";
import * as Effect from "effect/Effect";
import * as Option from "effect/Option";
import * as Schema from "effect/Schema";
import * as SqlError from "effect/sql/SqlError";
import { OrchestrationV2DomainEvent as DomainEvent } from "@goat/contracts";
import * as EventSink from "./EventSink.ts";
import * as ProjectionStore from "./ProjectionStore.ts";
import * as LiveOverlayFeed from "./LiveOverlayFeed.ts";
import * as StreamingCheckpointCoordinator from "./StreamingCheckpointCoordinator.ts";
import {
  ProviderEventNormalizeError,
  ProviderEventPublishError,
  type ProviderEventIngestorV2Shape,
} from "./ProviderEventIngestor.ts";

type Input = Parameters<ProviderEventIngestorV2Shape["ingestNormalized"]>[0];
type Owner = Deferred.Deferred<void, ProviderEventPublishError> | undefined;
const encodeDomainEvent = Schema.encodeEffect(Schema.fromJsonString(DomainEvent));
const retryLockTimeout = <A, R>(write: Effect.Effect<A, EventSink.EventSinkV2Error, R>) =>
  Effect.retry(write, {
    while: (error) =>
      SqlError.isSqlError(error.cause) && error.cause.reason._tag === "LockTimeoutError",
    times: 2,
  });

export const make = Effect.fn("StreamingCheckpointIngestion.make")(function* () {
  const eventSink = yield* EventSink.EventSinkV2;
  const projections = yield* ProjectionStore.ProjectionStoreV2;
  const overlayFeed = yield* Effect.serviceOption(LiveOverlayFeed.LiveOverlayFeed);
  type Checkpoint = {
    readonly event: Extract<OrchestrationV2DomainEvent, { type: "turn-item.updated" }>;
    readonly providerSessionId: ProviderSessionId;
    readonly expected: OrchestrationV2TurnItem;
    readonly reservation: LiveOverlayFeed.LiveOverlayItemReservation;
    readonly epoch: string;
    readonly revision: number;
  };
  const checkpoints = yield* StreamingCheckpointCoordinator.makeStreamingCheckpointCoordinator(
    (checkpoint: Checkpoint) =>
      eventSink
        .writeIfTurnItemUnchanged({ expected: checkpoint.expected, events: [checkpoint.event] })
        .pipe(
          Effect.provideService(StreamingCheckpointCoordinator.StreamingCheckpointRevision, {
            eventId: checkpoint.event.id,
            epoch: checkpoint.epoch,
            revision: checkpoint.revision,
          }),
          retryLockTimeout,
          Effect.mapError(
            (cause) =>
              new ProviderEventPublishError({
                providerSessionId: checkpoint.providerSessionId,
                eventCount: 1,
                cause,
              }),
          ),
          Effect.flatMap((result) =>
            result.committed
              ? Effect.void
              : Effect.fail(
                  new ProviderEventPublishError({
                    providerSessionId: checkpoint.providerSessionId,
                    eventCount: 1,
                    cause: new Error("The checkpoint item changed before it could be committed."),
                  }),
                ),
          ),
          Effect.tapError(() =>
            Effect.gen(function* () {
              const item = checkpoint.event.payload;
              if (Option.isNone(overlayFeed) || item.runId === null) return;
              const feed = overlayFeed.value;
              const runId = item.runId;
              yield* feed.publicationLane.withPermit(
                Effect.gen(function* () {
                  yield* feed.release(
                    { threadId: item.threadId, runId, payload: { kind: "turn-item", item } },
                    checkpoint.revision,
                  );
                  yield* feed.resetSubscribers(item.threadId);
                }),
              );
            }),
          ),
          Effect.ensuring(
            Option.isSome(overlayFeed)
              ? overlayFeed.value.publicationLane.withPermit(
                  overlayFeed.value.releaseItemReservation(checkpoint.reservation),
                )
              : Effect.void,
          ),
          Effect.asVoid,
        ),
  );

  // Classification runs for each provider event under its ingestion span.
  const before = Effect.fnUntraced(function* (input: Input) {
    const checkpointOwner = yield* StreamingCheckpointCoordinator.StreamingCheckpointOwner;
    const candidate =
      input.event.type === "turn_item.updated" &&
      input.event.turnItem.runId !== null &&
      input.event.turnItem.runId === input.runId &&
      (input.event.turnItem.type === "assistant_message" ||
        input.event.turnItem.type === "reasoning" ||
        input.event.turnItem.type === "proposed_plan") &&
      input.event.turnItem.streaming &&
      input.commandId === undefined &&
      input.writeIfRunCurrent === undefined &&
      input.writeIfProviderThreadOwner === undefined;
    if (checkpointOwner !== undefined && !candidate && input.event.type !== "node.updated")
      yield* checkpoints.flushOwner(checkpointOwner);
    return { checkpointOwner, candidate };
  });
  const after = Effect.fnUntraced(function* (
    input: Input,
    events: ReadonlyArray<OrchestrationV2DomainEvent>,
    checkpointOwner: Owner,
    candidate: boolean,
  ) {
    if (
      checkpointOwner !== undefined &&
      candidate &&
      events.length === 1 &&
      events[0]?.type === "turn-item.updated"
    ) {
      const event = events[0];
      const item = event.payload;
      const key = `${event.threadId.length}:${event.threadId}:${item.runId?.length ?? 0}:${item.runId ?? ""}:${item.id}`;
      const eventBytes = Buffer.byteLength(
        yield* encodeDomainEvent(event).pipe(
          Effect.mapError(
            (cause) =>
              new ProviderEventPublishError({
                providerSessionId: input.providerSessionId,
                eventCount: 1,
                cause,
              }),
          ),
        ),
        "utf8",
      );
      const bytes = eventBytes * 2;
      const admitted = yield* checkpoints
        .admit({ key, bytes, failed: checkpointOwner }, (pending) =>
          Effect.gen(function* () {
            if (Option.isNone(overlayFeed) || item.runId === null)
              return yield* new ProviderEventPublishError({
                providerSessionId: input.providerSessionId,
                eventCount: 1,
              });
            const feed = overlayFeed.value;
            const reservation =
              pending?.reservation ??
              (yield* feed.publicationLane.withPermit(
                feed.reserveItem(event.threadId, item.runId, item.id),
              ));
            if (reservation === undefined) return undefined;
            let retained = pending !== undefined;
            return yield* Effect.gen(function* () {
              const previous =
                pending?.event.payload ??
                (yield* projections
                  .getTurnItem({
                    threadId: event.threadId,
                    itemId: item.id,
                  })
                  .pipe(
                    Effect.mapError(
                      (cause) =>
                        new ProviderEventNormalizeError({
                          providerSessionId: input.providerSessionId,
                          threadId: input.threadId,
                          providerEvent: input.event,
                          cause,
                        }),
                    ),
                  ));
              if (
                previous != null &&
                StreamingCheckpointCoordinator.isCoalescibleItemUpdate(previous, item) &&
                item.runId !== null
              ) {
                const expected = pending?.expected ?? previous;
                const expectedBytes = Buffer.byteLength(
                  yield* encodeDomainEvent({ ...event, payload: expected }).pipe(
                    Effect.mapError(
                      (cause) =>
                        new ProviderEventPublishError({
                          providerSessionId: input.providerSessionId,
                          eventCount: 1,
                          cause,
                        }),
                    ),
                  ),
                  "utf8",
                );
                if (expectedBytes > eventBytes) return undefined;
                const overlay = yield* feed.publicationLane
                  .withPermit(
                    feed.publishReserved(
                      {
                        threadId: event.threadId,
                        runId: item.runId,
                        payload: { kind: "turn-item", item },
                      },
                      reservation,
                    ),
                  )
                  .pipe(
                    Effect.asSome,
                    Effect.catchTags({
                      LiveOverlayCapacityError: () => Effect.succeedNone,
                      LiveOverlayInvalidatedError: (cause) =>
                        Effect.fail(
                          new ProviderEventPublishError({
                            providerSessionId: input.providerSessionId,
                            eventCount: 1,
                            cause,
                          }),
                        ),
                    }),
                  );
                if (Option.isSome(overlay)) {
                  retained = true;
                  return {
                    event,
                    expected,
                    reservation,
                    providerSessionId: input.providerSessionId,
                    epoch: overlay.value.epoch,
                    revision: overlay.value.revision,
                  };
                }
              }
              return undefined;
            }).pipe(
              Effect.ensuring(
                Effect.suspend(() =>
                  retained
                    ? Effect.void
                    : feed.publicationLane.withPermit(feed.releaseItemReservation(reservation)),
                ),
              ),
            );
          }),
        )
        .pipe(
          Effect.catch((cause) =>
            checkpoints.flushOwner(checkpointOwner).pipe(Effect.andThen(Effect.fail(cause))),
          ),
        );
      if (admitted) return true;
      yield* checkpoints.flushOwner(checkpointOwner);
    } else if (checkpointOwner !== undefined && input.event.type === "node.updated") {
      yield* checkpoints.flushOwner(checkpointOwner);
    }
    return false;
  });
  return { before, after, flushOwner: checkpoints.flushOwner };
});
