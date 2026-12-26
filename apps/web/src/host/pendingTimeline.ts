// Shared projection of host outbox + starting inputs into V1ThreadTimeline's `pending` list.
import type { ChatAttachment, ChatAttachmentInput, QuotedMessage } from "@goat2/contracts-rs";
import type { StartingInput, SteeringInput } from "./deriveThread.ts";
import type { OutboxEntry, OutboxStatus } from "./outbox.ts";
import type { ConnectionState } from "./transport.ts";

export interface PendingOutboxActionMeta {
  readonly status: OutboxStatus;
  readonly error: string | null;
  readonly connected: boolean;
  readonly onRetry?: (() => void) | undefined;
  /** Absent when the composer beside the timeline cannot take the message back as it was. */
  readonly onCopyToComposer?: (() => void) | undefined;
  readonly onDiscard: () => void;
}

export interface PendingTimelineInput {
  readonly id: string;
  readonly isClientRequestId?: boolean | undefined;
  readonly text: string;
  readonly createdAt: string;
  readonly attachments?: ReadonlyArray<ChatAttachment | ChatAttachmentInput> | undefined;
  readonly quotedMessage?: QuotedMessage | undefined;
  readonly outbox?: PendingOutboxActionMeta | undefined;
  /** A steer into the running turn: drawn with v1's small inline Steer marker (UserMessageIntentMarker). */
  readonly inputIntent?: "steer" | undefined;
}

/** Sources the timeline draws as a person's message bubble once delivered (projectThread.ts showInput): a child's or
 * the system's input becomes a quiet notice there, so it gets no pending bubble. */
const bubbleSource = (s: StartingInput) => s.source.kind === "user" || s.source.kind === "slack";

export function buildPendingTimelineMessages(params: {
  readonly starting: ReadonlyArray<StartingInput>;
  /** Steers on their way into the running turn (host/steerHandoff.ts), shown where the delivered message will be. */
  readonly steering?: ReadonlyArray<SteeringInput> | undefined;
  /** A turn runs: an outbox message sent as a steer shows the Steer marker from the start, as v1's optimistic one did. */
  readonly running?: boolean | undefined;
  readonly outbox: ReadonlyArray<OutboxEntry>;
  readonly fenced: boolean;
  readonly connection: ConnectionState;
  readonly onRetry: (clientRequestId: string) => void;
  readonly onCopyToComposer: (entry: OutboxEntry) => void;
  readonly onDiscard: (clientRequestId: string) => void;
  readonly canCopy?: ((entry: OutboxEntry) => boolean) | undefined;
}): PendingTimelineInput[] {
  const startingItems = params.fenced ? [] : params.starting;
  const steeringItems = params.fenced ? [] : (params.steering ?? []);
  const shownIds = new Set([...startingItems, ...steeringItems].map((s) => s.clientRequestId));
  const steerOutbox = params.running === true && !params.fenced;
  return [
    ...startingItems.map((s) => ({
      id: s.clientRequestId,
      ...(s.hasClientRequestId ? { isClientRequestId: true } : {}),
      text: s.text,
      createdAt: s.at,
      ...(s.attachments ? { attachments: s.attachments } : {}),
      ...(s.quotedMessage ? { quotedMessage: s.quotedMessage } : {}),
    })),
    ...steeringItems.filter(bubbleSource).map((s) => ({
      id: s.clientRequestId,
      ...(s.hasClientRequestId ? { isClientRequestId: true } : {}),
      text: s.text,
      createdAt: s.at,
      ...(s.attachments ? { attachments: s.attachments } : {}),
      ...(s.quotedMessage ? { quotedMessage: s.quotedMessage } : {}),
      inputIntent: "steer" as const,
    })),
    ...params.outbox
      .filter((o) => !shownIds.has(o.clientRequestId))
      .map((o) => ({
        id: o.clientRequestId,
        isClientRequestId: true,
        text: o.text,
        createdAt: o.createdAt,
        ...(o.attachments ? { attachments: o.attachments } : {}),
        ...(o.quotedMessage ? { quotedMessage: o.quotedMessage } : {}),
        ...(steerOutbox && o.mode === "steer" ? { inputIntent: "steer" as const } : {}),
        outbox: {
          status: o.status,
          error: o.error,
          connected: params.connection === "open",
          ...(o.retryable === false ? {} : { onRetry: () => params.onRetry(o.clientRequestId) }),
          ...(params.canCopy?.(o) === false ? {} : { onCopyToComposer: () => params.onCopyToComposer(o) }),
          onDiscard: () => params.onDiscard(o.clientRequestId),
        },
      })),
  ];
}

export function hasActiveOutboxEntries(
  connection: ConnectionState,
  outbox: ReadonlyArray<OutboxEntry>,
): boolean {
  return (
    connection === "open" &&
    outbox.some((o) => o.status === "queued" || o.status === "sending" || o.status === "confirmed")
  );
}
