// The bot chat's inputs on their way into its log, as useThreadPendingTimeline does for a thread: steers handed to the
// running turn, unlogged outbox messages and the pending bubbles they give the timeline. V1ThreadTimeline's body is
// memoized and `pending` is one of its props. Computed inline in BotChat both values reached calls past later hooks, so
// React Compiler cached neither; in this hook it caches both on their inputs.
import { botDeliveredResultAt } from "../bot-home/BotLiveStatusFooter.tsx";
import { isBotChatDraft } from "../bot-home/botChatRows.ts";
import { useStableCallback } from "../lib/useLatest.ts";
import type { HostClient } from "../host/client.ts";
import type { DerivedThread } from "../host/deriveThread.ts";
import type { ThreadView } from "../host/store.ts";
import type { OutboxEntry } from "../host/outbox.ts";
import { buildPendingTimelineMessages, hasActiveOutboxEntries } from "../host/pendingTimeline.ts";
import { outboxBotTarget } from "../composer/botTargetRecord.ts";
import { NO_QUEUED, NO_STEERING, useSteerHandoff } from "../host/steerHandoff.ts";
import type { ConnectionState } from "../host/transport.ts";

export function useBotPendingTimeline({ chatKey, hasThread, thread, view, botOutbox, running, fenced, connection, client, onRetry, copyOutboxToComposer }: {
  /** The bot thread's view key; a new one forgets the steers seen. */
  readonly chatKey: string | null;
  readonly hasThread: boolean;
  readonly thread: Pick<DerivedThread, "queued" | "steering" | "starting" | "acceptedClientRequestIds">;
  readonly view: Pick<ThreadView, "caughtUp" | "lines" | "botResultSeed"> | null | undefined;
  /** This bot's unlogged messages (the snapshot's outbox). */
  readonly botOutbox: ReadonlyArray<OutboxEntry>;
  readonly running: boolean;
  readonly fenced: boolean;
  readonly connection: ConnectionState;
  readonly client: Pick<HostClient, "discard">;
  /** Sends a failed message again, or asks for a model first; only called on a click. */
  readonly onRetry: (clientRequestId: string) => void;
  /** One identity for the chat's lifetime (useStableCallback). */
  readonly copyOutboxToComposer: (entry: OutboxEntry) => void;
}) {
  const retry = useStableCallback(onRetry);
  // The live run already sent its result: the footer stops saying Thinking under the answer (a scan of every line).
  // Before the handoff hook, so its cache block, keyed on the lines, stays apart from pending's.
  const deliveredResultAt = botDeliveredResultAt(view?.lines, view?.botResultSeed);
  // A steer on its way into the running turn shows in the timeline with its Steer marker, not in the queue banner
  // (host/steerHandoff.ts).
  const { queued, steering } = useSteerHandoff({
    threadKey: chatKey,
    queued: hasThread && !fenced ? thread.queued : NO_QUEUED,
    steering: hasThread && !fenced ? thread.steering : NO_STEERING,
    caughtUp: view?.caughtUp === true,
  });
  // Before outbox: a held steer gives queued a new array on every render, which must not reach pending's cache block.
  const queuedDrafts = queued.filter(isBotChatDraft);
  // A message to another bot is written into that bot's chat only, so its row leaves this one once the host took it.
  const outbox = botOutbox.filter((e) => !thread.acceptedClientRequestIds.has(e.clientRequestId) &&
    !(e.status === "confirmed" && outboxBotTarget(e) !== null));
  const pending = buildPendingTimelineMessages({
    starting: thread.starting.filter(isBotChatDraft),
    steering: steering.filter(isBotChatDraft),
    running,
    outbox,
    fenced,
    connection,
    onRetry: retry,
    onCopyToComposer: copyOutboxToComposer,
    onDiscard: (id) => client.discard(id),
  });
  const hasActiveOutbox = hasActiveOutboxEntries(connection, outbox.filter((e) => outboxBotTarget(e) === null));
  return { queued: queuedDrafts, outbox, hasActiveOutbox, pending, deliveredResultAt };
}
