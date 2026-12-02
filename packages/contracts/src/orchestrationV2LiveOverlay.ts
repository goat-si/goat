import * as Schema from "effect/Schema";
import * as SchemaGetter from "effect/SchemaGetter";
import { NonNegativeInt, RunId, ThreadId, TrimmedNonEmptyString } from "./baseSchemas.ts";
import type { OrchestrationV2ExecutionNode, OrchestrationV2TurnItem } from "./orchestrationV2.ts";

export function makeLiveOverlaySchemas(
  item: typeof OrchestrationV2TurnItem,
  node: typeof OrchestrationV2ExecutionNode,
) {
  const revision = Schema.Struct({ epoch: TrimmedNonEmptyString, revision: NonNegativeInt });
  const overlay = Schema.Struct({
    kind: Schema.Literal("live-overlay"),
    threadId: ThreadId,
    runId: RunId,
    epoch: TrimmedNonEmptyString,
    revision: NonNegativeInt,
    payload: Schema.Union([
      Schema.Struct({ kind: Schema.Literal("turn-item"), item }),
      Schema.Struct({ kind: Schema.Literal("node"), node }),
    ]),
  });
  const markers = [
    overlay,
    Schema.Struct({ kind: Schema.Literal("live-overlay-sync"), epoch: TrimmedNonEmptyString }),
    Schema.Struct({ kind: Schema.Literal("live-overlay-reset") }),
  ] as const;
  return { revision, overlay, markers };
}

export function makeUnknownThreadStreamEvent(
  knownDomainEventTypes: ReadonlySet<string>,
  isUnknownTurnItem: (payload: unknown) => boolean,
) {
  // Skip unknown event or turn-item types while advancing the resume cursor.
  return Schema.Struct({
    kind: Schema.Literal("event"),
    sequence: NonNegativeInt,
    event: Schema.Struct({
      type: Schema.String,
      payload: Schema.optional(Schema.Unknown),
    }).check(
      Schema.makeFilter(
        (event) =>
          !knownDomainEventTypes.has(event.type) ||
          (event.type === "turn-item.updated" && isUnknownTurnItem(event.payload)) ||
          "A known event type must decode in full.",
      ),
    ),
  }).pipe(
    Schema.decodeTo(
      Schema.Struct({
        kind: Schema.Literal("unknown-event"),
        sequence: NonNegativeInt,
        eventType: Schema.String,
      }),
      {
        decode: SchemaGetter.transform((item) => ({
          kind: "unknown-event" as const,
          sequence: item.sequence,
          eventType: item.event.type,
        })),
        encode: SchemaGetter.forbidden(() => "Servers never send unknown thread events."),
      },
    ),
  );
}
