import type { OrchestrationV2StoredEvent, ThreadId } from "@goat/contracts";
import * as Effect from "effect/Effect";
import * as PubSub from "effect/PubSub";

export const makeThreadLivePubSub = () => {
  const threads = new Map<
    ThreadId,
    { pubsub: PubSub.PubSub<OrchestrationV2StoredEvent>; subscribers: number }
  >();
  return {
    publish: Effect.fnUntraced(function* (events: ReadonlyArray<OrchestrationV2StoredEvent>) {
      const batches = new Map<ThreadId, OrchestrationV2StoredEvent[]>();
      for (const event of events) {
        const threadId = event.event.threadId;
        if (!threads.has(threadId)) continue;
        const batch = batches.get(threadId) ?? [];
        batch.push(event);
        batches.set(threadId, batch);
      }
      for (const [threadId, batch] of batches) {
        const target = threads.get(threadId);
        if (target !== undefined) yield* PubSub.publishAll(target.pubsub, batch);
      }
    }),
    acquire: Effect.fnUntraced(function* (threadId: ThreadId) {
      const created = yield* PubSub.bounded<OrchestrationV2StoredEvent>(256);
      const entry = yield* Effect.acquireRelease(
        Effect.sync(() => {
          const current = threads.get(threadId) ?? { pubsub: created, subscribers: 0 };
          current.subscribers++;
          threads.set(threadId, current);
          return current;
        }),
        (current) =>
          Effect.sync(() => {
            if (--current.subscribers === 0) threads.delete(threadId);
          }),
      );
      return entry.pubsub;
    }),
  };
};
