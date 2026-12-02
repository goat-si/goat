import {
  OrchestrationV2GetThreadProjectionError,
  type OrchestrationV2ThreadStreamItem,
  type ThreadId,
} from "@goat/contracts";
import * as Deferred from "effect/Deferred";
import * as Effect from "effect/Effect";
import * as Option from "effect/Option";
import * as Stream from "effect/Stream";
import * as LiveOverlayFeed from "./LiveOverlayFeed.ts";

export const subscribeThreadWithOverlays = Effect.fn("ThreadOverlaySubscription.subscribe")(
  function* <
    I extends {
      readonly threadId: ThreadId;
      readonly afterSequence?: number;
      readonly requestCompletionMarker?: boolean;
    },
    E,
    R,
    E2,
    R2,
  >(
    input: I,
    durableSubscription: (
      input: I & {
        readonly requestCompletionMarker: boolean;
        readonly internalLiveOverlayMode: boolean;
      },
    ) => Effect.Effect<Stream.Stream<OrchestrationV2ThreadStreamItem, E, R>, E2, R2>,
  ) {
    const optionalFeed = yield* Effect.serviceOption(LiveOverlayFeed.LiveOverlayFeed);
    if (Option.isNone(optionalFeed)) {
      return yield* new OrchestrationV2GetThreadProjectionError({
        threadId: input.threadId,
        message: "Live overlay feed unavailable",
      });
    }
    const feed = optionalFeed.value;
    return Stream.unwrap(
      Effect.gen(function* () {
        const subscriber = yield* feed.subscribe(input.threadId);
        const ready = yield* Deferred.make<void>();
        const durable = yield* durableSubscription({
          ...input,
          requestCompletionMarker: true,
          internalLiveOverlayMode: true,
        });
        let initialThrough = input.afterSequence ?? 0;
        let synchronized = false;
        const reconciled = durable.pipe(
          Stream.mapEffect((item) =>
            Effect.gen(function* () {
              if (item.kind === "snapshot") {
                initialThrough = item.snapshotSequence;
                yield* feed.publicationLane.withPermit(subscriber.reconcile(item.snapshotSequence));
              }
              if (
                !synchronized &&
                (item.kind === "event" ||
                  item.kind === "text-append" ||
                  item.kind === "unknown-event")
              )
                initialThrough = Math.max(initialThrough, item.sequence);
              if (item.kind === "event" || item.kind === "text-append") {
                const checkpointRevision = yield* feed.publicationLane.withPermit(
                  subscriber.checkpointFor(item.sequence),
                );
                if (checkpointRevision !== undefined) return { ...item, checkpointRevision };
              }
              if (item.kind === "synchronized") {
                yield* feed.publicationLane.withPermit(subscriber.reconcile(initialThrough));
                synchronized = true;
                yield* Deferred.succeed(ready, undefined);
              }
              return item;
            }),
          ),
          Stream.filter(
            (item) => input.requestCompletionMarker === true || item.kind !== "synchronized",
          ),
        );
        const overlays = Stream.concat(
          Stream.fromEffect(Deferred.await(ready)).pipe(Stream.drain),
          Stream.fromEffectRepeat(subscriber.take),
        );
        return Stream.concat(
          Stream.make({ kind: "live-overlay-sync" as const, epoch: feed.epoch }),
          Stream.merge(reconciled, overlays).pipe(
            Stream.takeUntil((item) => item.kind === "live-overlay-reset"),
          ),
        );
      }),
    );
  },
);
