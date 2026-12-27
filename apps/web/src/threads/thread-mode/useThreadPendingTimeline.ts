// The open thread's inputs on their way into its log: steers handed to the running turn, unlogged outbox messages and
// the pending bubbles they give the timeline. V1ThreadTimeline's body is memoized (stableTimelineProps.ts) and
// `pending` is one of its props, so a new array repaints every row. Computed inline in ThreadColumn the filtered outbox
// reached plain calls after later hooks, so React Compiler cached neither it nor `pending`, and every keystroke and
// agents publish repainted the timeline (subagentsScale.browser.test.tsx). In this hook the compiler caches both on
// their inputs.
import type { QuotedMessage } from "@goat2/contracts-rs";
import type { ThreadCard } from "../../host/wire.ts";
import type { HostClient } from "../../host/client.ts";
import type { OutboxEntry } from "../../host/outbox.ts";
import type { ConnectionState } from "../../host/transport.ts";
import type { DerivedThread } from "../../host/deriveThread.ts";
import { buildPendingTimelineMessages, hasActiveOutboxEntries } from "../../host/pendingTimeline.ts";
import { outboxBotTarget } from "../../composer/botTargetRecord.ts";
import { NO_QUEUED, NO_STEERING, useSteerHandoff } from "../../host/steerHandoff.ts";

const NO_OUTBOX: ReadonlyArray<OutboxEntry> = [];

export function useThreadPendingTimeline({ card, viewId, thread, caughtUp, hostOutbox, running, fenced, connection, client, copyOutboxToComposer }: {
  readonly card: ThreadCard | null;
  /** The thread on screen (its key); a new one forgets the steers seen. */
  readonly viewId: string | null;
  readonly thread: Pick<DerivedThread, "queued" | "steering" | "starting" | "acceptedClientRequestIds">;
  /** The loaded log has caught up with the host. */
  readonly caughtUp: boolean;
  /** Every unlogged message of this host (the snapshot's outbox). */
  readonly hostOutbox: ReadonlyArray<OutboxEntry>;
  readonly running: boolean;
  readonly fenced: boolean;
  readonly connection: ConnectionState;
  readonly client: Pick<HostClient, "resend" | "discard">;
  readonly copyOutboxToComposer: (text: string, quote?: QuotedMessage) => void;
}) {
  // Messages the host admitted to start the next run and steers on their way into the running turn render as v1's
  // optimistic user message (a steer with its inline Steer marker); only inputs the host keeps waiting go to the Queued
  // banner (v1 queued_turn, composerTurnPlan.ts:47-50).
  const handoff = useSteerHandoff({
    threadKey: viewId,
    queued: card && !fenced ? thread.queued : NO_QUEUED,
    steering: card && !fenced ? thread.steering : NO_STEERING,
    caughtUp,
  });
  const outbox = card
    ? hostOutbox.filter(
        (o) =>
          o.target.threadId === card.id &&
          (!o.target.machine || !card.machine || o.target.machine.nodeId === card.machine.nodeId) &&
          !thread.acceptedClientRequestIds.has(o.clientRequestId) &&
          // A bot chat message to another bot: written into that bot's chat only, so it is done here once the host took it.
          !(o.status === "confirmed" && outboxBotTarget(o) !== null),
      )
    : NO_OUTBOX;
  const hasActiveOutbox = hasActiveOutboxEntries(connection, outbox.filter((o) => outboxBotTarget(o) === null));
  const pending = buildPendingTimelineMessages({
    starting: thread.starting,
    steering: handoff.steering,
    running,
    outbox,
    fenced,
    connection,
    onRetry: (id) => client.resend(id),
    onCopyToComposer: (o) => copyOutboxToComposer(o.text, o.quotedMessage),
    onDiscard: (id) => client.discard(id),
    // This composer cannot address another bot: the text alone would go to the thread's own.
    canCopy: (o) => outboxBotTarget(o) === null,
  });
  return { handoff, outbox, hasActiveOutbox, pending };
}
