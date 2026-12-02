import type { OrchestrationV2StoredEvent } from "@goat/contracts";
import * as Effect from "effect/Effect";
import * as Option from "effect/Option";
import type * as LiveOverlayFeed from "./LiveOverlayFeed.ts";
import { StreamingCheckpointRevision } from "./StreamingCheckpointCoordinator.ts";

export function makeOverlayCheckpointRegistrar(
  liveOverlayFeed: Option.Option<LiveOverlayFeed.LiveOverlayFeed["Service"]>,
) {
  return Effect.fn("EventSink.registerCheckpoint")(function* (
    events: ReadonlyArray<OrchestrationV2StoredEvent>,
  ) {
    const revision = yield* StreamingCheckpointRevision;
    if (Option.isNone(liveOverlayFeed)) {
      if (revision !== undefined) return yield* Effect.die("Checkpoint overlay feed unavailable");
      return;
    }
    const feed = liveOverlayFeed.value;
    if (revision !== undefined && revision.epoch !== feed.epoch)
      return yield* Effect.die("Checkpoint overlay epoch mismatch");
    for (const stored of events) {
      const event = stored.event;
      if (event.type === "turn-item.updated")
        yield* feed.invalidateItem(event.threadId, event.payload.id);
      if (revision?.eventId !== event.id) {
        yield* feed.replacementCommitted(event, stored.sequence);
      } else if (event.type === "turn-item.updated" && event.payload.runId !== null) {
        yield* feed.checkpointCommitted(
          {
            threadId: event.threadId,
            runId: event.payload.runId,
            payload: { kind: "turn-item", item: event.payload },
          },
          revision.revision,
          stored.sequence,
        );
      } else if (event.type === "node.updated" && event.payload.runId !== null) {
        yield* feed.checkpointCommitted(
          {
            threadId: event.threadId,
            runId: event.payload.runId,
            payload: { kind: "node", node: event.payload },
          },
          revision.revision,
          stored.sequence,
        );
      }
    }
  });
}
