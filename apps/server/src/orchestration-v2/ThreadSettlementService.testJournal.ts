import type { OrchestrationV2DomainEvent } from "@goat/contracts";
import * as Effect from "effect/Effect";
import * as Layer from "effect/Layer";
import type * as PubSub from "effect/PubSub";
import * as Stream from "effect/Stream";
import * as EventSink from "./EventSink.ts";

export const makeSettlementTestJournal = (events: PubSub.PubSub<OrchestrationV2DomainEvent>) => {
  const journal: OrchestrationV2DomainEvent[] = [];
  return {
    commit: (event: OrchestrationV2DomainEvent) =>
      Effect.sync(() => {
        journal.push(event);
      }),
    layer: Layer.mock(EventSink.EventSinkV2)({
      latestSequence: () => Effect.sync(() => journal.length),
      stream: (input) =>
        Stream.fromIterable(
          journal.slice(input?.afterSequence ?? 0).map((event, index) => ({
            sequence: (input?.afterSequence ?? 0) + index + 1,
            event,
            commandId: null,
          })),
        ).pipe(
          Stream.concat(
            Stream.fromPubSub(events).pipe(
              Stream.map((event) => ({ sequence: journal.length + 1, event, commandId: null })),
            ),
          ),
        ),
    }),
  };
};
