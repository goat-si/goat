import {
  EventId,
  OrchestrationV2DomainEvent,
  OrchestrationV2GetThreadProjectionError,
  type OrchestrationV2ConversationMessage,
  type OrchestrationV2SubscribeThreadInput,
  type OrchestrationV2ThreadProjection,
  type OrchestrationV2ThreadStreamItem,
  type OrchestrationV2TurnItem,
} from "@goat/contracts";
import { isKnownTurnItem, type LogLine } from "@goat2/contracts-rs";
import * as DateTime from "effect/DateTime";
import * as Effect from "effect/Effect";
import * as Schema from "effect/Schema";
import * as Stream from "effect/Stream";
import {
  applyItemStarted,
  applyTextAppend,
  applyThreadCaughtUp,
  applyThreadEvent,
  applyThreadPage,
  applyThreadReset,
  applyThreadUsage,
  emptyThreadState,
  encodeScopedTurnItemId,
  projectGoat2Thread,
  type Goat2ThreadState,
} from "./threadProjection.ts";
import {
  Goat2ReadError,
  Goat2SubscriptionError,
  Goat2WireClosedError,
  Goat2WireError,
  type makeGoat2Wire,
} from "./wire.ts";

export type Goat2Wire = Effect.Success<ReturnType<typeof makeGoat2Wire>>;

export interface ReadGoat2ThreadPageResult {
  readonly state: Goat2ThreadState;
  readonly projection: OrchestrationV2ThreadProjection;
  readonly hasMore: boolean;
  readonly lines: ReadonlyArray<LogLine>;
}

const MIN_PAGE_LIMIT = 1;
const MAX_PAGE_LIMIT = 256;
const DEFAULT_PAGE_LIMIT = 100;

const clampPageLimit = (limit: number | undefined): number => {
  const value = limit === undefined || !Number.isFinite(limit) ? DEFAULT_PAGE_LIMIT : Math.floor(limit);
  return Math.max(MIN_PAGE_LIMIT, Math.min(MAX_PAGE_LIMIT, value));
};

const findProjectedItem = (
  items: ReadonlyArray<OrchestrationV2TurnItem>,
  rawItemId: string,
  runId?: string | null,
): OrchestrationV2TurnItem | undefined => {
  for (let i = items.length - 1; i >= 0; i--) {
    const candidate = items[i];
    if (candidate === undefined) continue;
    if (runId !== undefined && candidate.runId !== runId) continue;
    if (
      candidate.id === rawItemId ||
      (candidate.runId !== null && candidate.id === encodeScopedTurnItemId(candidate.runId, rawItemId))
    ) {
      return candidate;
    }
  }
  if (runId !== undefined) return findProjectedItem(items, rawItemId, undefined);
  return undefined;
};

const findProjectedMessage = (
  messages: ReadonlyArray<OrchestrationV2ConversationMessage>,
  item: OrchestrationV2TurnItem,
): OrchestrationV2ConversationMessage | undefined => {
  if (item.type !== "assistant_message" && item.type !== "user_message") return undefined;
  for (let i = messages.length - 1; i >= 0; i--) {
    const msg = messages[i];
    if (msg !== undefined && (msg.id === item.messageId || String(msg.id) === String(item.id))) return msg;
  }
  return undefined;
};

const makeTurnItemEvent = (
  seq: number,
  projection: OrchestrationV2ThreadProjection,
  item: OrchestrationV2TurnItem,
): OrchestrationV2DomainEvent =>
  Schema.decodeUnknownSync(OrchestrationV2DomainEvent)({
    id: EventId.make(`goat2-evt-${seq}`),
    threadId: projection.thread.id,
    ...(item.runId !== null ? { runId: item.runId } : {}),
    occurredAt: item.updatedAt,
    type: "turn-item.updated",
    payload: item,
  });

const makeMessageEvent = (
  seq: number,
  projection: OrchestrationV2ThreadProjection,
  message: OrchestrationV2ConversationMessage,
): OrchestrationV2DomainEvent =>
  Schema.decodeUnknownSync(OrchestrationV2DomainEvent)({
    id: EventId.make(`goat2-evt-${seq}`),
    threadId: projection.thread.id,
    ...(message.runId !== null ? { runId: message.runId } : {}),
    occurredAt: message.updatedAt,
    type: "message.updated",
    payload: message,
  });

const makeDeletedEvent = (
  seq: number,
  projection: OrchestrationV2ThreadProjection,
): OrchestrationV2DomainEvent => {
  const deletedAt = DateTime.nowUnsafe();
  return Schema.decodeUnknownSync(OrchestrationV2DomainEvent)({
    id: EventId.make(`goat2-evt-${seq}`),
    threadId: projection.thread.id,
    occurredAt: deletedAt,
    type: "thread.deleted",
    payload: { ...projection.thread, deletedAt, updatedAt: deletedAt },
  });
};

/** Reads one older page of log lines for a thread and merges it into `state`. */
export function readGoat2ThreadPage(
  wire: Goat2Wire,
  state: Goat2ThreadState,
  options: { readonly before?: number; readonly limit?: number } = {},
): Effect.Effect<ReadGoat2ThreadPageResult, Goat2WireError | Goat2WireClosedError | Goat2ReadError> {
  const firstSeq = state.lines[0]?.seq;
  const rawBefore = options.before ?? firstSeq ?? 1;
  const before = Number.isFinite(rawBefore) && rawBefore >= 1 ? Math.floor(rawBefore) : 1;
  const limit = clampPageLimit(options.limit);
  return wire.read({ type: "read_page", threadId: state.threadId, before, limit }).pipe(
    Effect.flatMap((frame) => {
      if (frame.type !== "page") {
        return Effect.fail(new Goat2WireError({ message: `Expected page frame, received ${frame.type}` }));
      }
      const nextState = applyThreadPage(state, frame);
      return Effect.succeed({
        state: nextState,
        projection: projectGoat2Thread(nextState),
        hasMore: frame.hasMore,
        lines: frame.lines,
      });
    }),
  );
}

/**
 * v1 `subscribeThread` over GOAT 2 `subscribe_thread`.
 *
 * Buffers replay frames until `thread_caught_up`, backfills older lines on checkpoint replays unless
 * `acceptBoundedSnapshot` is set, emits one authoritative snapshot + `synchronized`, and then streams
 * live updates using a stream-local monotonic sequence counter.
 */
export function subscribeGoat2Thread(
  wire: Goat2Wire,
  input: OrchestrationV2SubscribeThreadInput,
): Stream.Stream<OrchestrationV2ThreadStreamItem, unknown> {
  return Stream.unwrap(
    Effect.map(wire.hello, () => {
      let state = emptyThreadState(input.threadId);
      let live = false;
      let sequence = 0;
      const next = () => ++sequence;

      const emitSnapshot = (): OrchestrationV2ThreadStreamItem => ({
        kind: "snapshot",
        snapshotSequence: next(),
        projection: projectGoat2Thread(state),
      });

      const emitItemEvents = (
        projection: OrchestrationV2ThreadProjection,
        item: OrchestrationV2TurnItem,
      ): Array<OrchestrationV2ThreadStreamItem> => {
        const out: Array<OrchestrationV2ThreadStreamItem> = [];
        const itemSeq = next();
        out.push({ kind: "event", sequence: itemSeq, event: makeTurnItemEvent(itemSeq, projection, item) });
        if (item.type === "assistant_message") {
          const msg = findProjectedMessage(projection.messages, item);
          if (msg !== undefined) {
            const msgSeq = next();
            out.push({ kind: "event", sequence: msgSeq, event: makeMessageEvent(msgSeq, projection, msg) });
          }
        }
        return out;
      };

      return wire.subscribe({ type: "subscribe_thread", threadId: input.threadId, after: null }).pipe(
        Stream.mapError((error) =>
          error instanceof Goat2SubscriptionError
            ? new OrchestrationV2GetThreadProjectionError({
                threadId: input.threadId,
                message: error.message,
                cause: error,
              })
            : error,
        ),
        Stream.flatMap((frame): Stream.Stream<OrchestrationV2ThreadStreamItem, unknown> => {
          if ("machine" in frame && frame.machine !== undefined) return Stream.empty;
          if ("threadId" in frame && frame.threadId !== input.threadId) return Stream.empty;

          switch (frame.type) {
            case "thread_reset": {
              if (frame.reason === "thread_missing") {
                if (live) {
                  const seq = next();
                  const event = makeDeletedEvent(seq, projectGoat2Thread(state));
                  return Stream.make({ kind: "event", sequence: seq, event });
                }
                return Stream.fail(
                  new OrchestrationV2GetThreadProjectionError({
                    threadId: input.threadId,
                    message: "Thread not found",
                  }),
                );
              }
              state = applyThreadReset(state, frame);
              live = false;
              return Stream.empty;
            }

            case "thread_caught_up": {
              state = applyThreadCaughtUp(state, frame);
              if (live) return Stream.empty;
              return Stream.unwrap(
                Effect.gen(function* () {
                  const firstLine = state.lines[0];
                  if (firstLine !== undefined && firstLine.seq > 1 && input.acceptBoundedSnapshot !== true) {
                    yield* wire.read({
                      type: "read_page",
                      threadId: input.threadId,
                      before: firstLine.seq,
                      limit: DEFAULT_PAGE_LIMIT,
                    }).pipe(
                      Effect.tap((page) =>
                        page.type === "page"
                          ? Effect.sync(() => { state = applyThreadPage(state, page); })
                          : Effect.void,
                      ),
                      Effect.catchIf(
                        (error) => error instanceof Goat2ReadError,
                        () => Effect.void,
                      ),
                    );
                  }
                  live = true;
                  return Stream.fromIterable<OrchestrationV2ThreadStreamItem>([
                    emitSnapshot(),
                    { kind: "synchronized" },
                  ]);
                }),
              );
            }

            case "item_started": {
              const prev = state;
              state = applyItemStarted(state, frame);
              if (!live || state === prev) return Stream.empty;
              const projection = projectGoat2Thread(state);
              const item = findProjectedItem(projection.turnItems, frame.item.id, frame.item.runId);
              return item === undefined ? Stream.empty : Stream.fromIterable(emitItemEvents(projection, item));
            }

            case "text_append": {
              const res = applyTextAppend(state, frame);
              state = res.state;
              if (res.needsResync) {
                return Stream.unwrap(
                  wire.send({ type: "resync_item", subId: frame.subId, itemId: frame.itemId }).pipe(
                    Effect.catch(() => Effect.void),
                    Effect.as(Stream.empty),
                  ),
                );
              }
              if (!live || !res.changed) return Stream.empty;
              const projection = projectGoat2Thread(state);
              const item = findProjectedItem(projection.turnItems, frame.itemId);
              return item === undefined ? Stream.empty : Stream.fromIterable(emitItemEvents(projection, item));
            }

            case "thread_event": {
              const prev = state;
              state = applyThreadEvent(state, frame);
              if (!live || state === prev) return Stream.empty;
              const line = frame.line;
              if (line.type === "item.completed") {
                if (
                  !isKnownTurnItem(line.item) ||
                  line.item.type === "screen_cell" ||
                  line.item.type === "workspace_preparation"
                ) {
                  return Stream.empty;
                }
                if (
                  line.item.type === "user_message" ||
                  line.item.type === "approval_request" ||
                  line.item.type === "user_input_request"
                ) {
                  return Stream.make(emitSnapshot());
                }
                const projection = projectGoat2Thread(state);
                const item = findProjectedItem(projection.turnItems, line.item.id, line.runId);
                return item === undefined ? Stream.empty : Stream.fromIterable(emitItemEvents(projection, item));
              }
              return Stream.make(emitSnapshot());
            }

            case "thread_usage": {
              state = applyThreadUsage(state, frame);
              if (!live) return Stream.empty;
              return Stream.make(emitSnapshot());
            }

            default:
              return Stream.empty;
          }
        }),
        Stream.takeUntil((item) => item.kind === "event" && item.event.type === "thread.deleted"),
      );
    }),
  );
}
