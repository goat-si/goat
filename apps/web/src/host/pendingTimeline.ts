// Shared projection of host outbox + starting inputs into V1ThreadTimeline's `pending` list.
import type { ChatAttachment, ChatAttachmentInput } from "@goat2/contracts-rs";
import type { StartingInput } from "./deriveThread.ts";
import type { OutboxEntry, OutboxStatus } from "./outbox.ts";
import type { ConnectionState } from "./transport.ts";

export interface PendingOutboxActionMeta {
  readonly status: OutboxStatus;
  readonly error: string | null;
  readonly connected: boolean;
  readonly onRetry: () => void;
  readonly onCopyToComposer: () => void;
  readonly onDiscard: () => void;
}

export interface PendingTimelineInput {
  readonly id: string;
  readonly isClientRequestId?: boolean | undefined;
  readonly text: string;
  readonly createdAt: string;
  readonly attachments?: ReadonlyArray<ChatAttachment | ChatAttachmentInput> | undefined;
  readonly outbox?: PendingOutboxActionMeta | undefined;
}

export function buildPendingTimelineMessages(params: {
  readonly starting: ReadonlyArray<StartingInput>;
  readonly outbox: ReadonlyArray<OutboxEntry>;
  readonly fenced: boolean;
  readonly connection: ConnectionState;
  readonly onRetry: (clientRequestId: string) => void;
  readonly onCopyToComposer: (entry: OutboxEntry) => void;
  readonly onDiscard: (clientRequestId: string) => void;
}): PendingTimelineInput[] {
  const startingItems = params.fenced ? [] : params.starting;
  const startingIds = new Set(startingItems.map((s) => s.clientRequestId));
  return [
    ...startingItems.map((s) => ({
      id: s.clientRequestId,
      ...(s.hasClientRequestId ? { isClientRequestId: true } : {}),
      text: s.text,
      createdAt: s.at,
      ...(s.attachments ? { attachments: s.attachments } : {}),
    })),
    ...params.outbox
      .filter((o) => !startingIds.has(o.clientRequestId))
      .map((o) => ({
        id: o.clientRequestId,
        isClientRequestId: true,
        text: o.text,
        createdAt: o.createdAt,
        ...(o.attachments ? { attachments: o.attachments } : {}),
        outbox: {
          status: o.status,
          error: o.error,
          connected: params.connection === "open",
          onRetry: () => params.onRetry(o.clientRequestId),
          onCopyToComposer: () => params.onCopyToComposer(o),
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
