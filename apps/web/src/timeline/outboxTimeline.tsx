// GOAT 2 seam (Finding 30a): immediate pending/failed outbox user bubbles and inline status rows.
import { MessageId, type OrchestrationMessageContext } from "@goat2/contracts";
import type { ChatAttachment, ChatAttachmentInput, QuotedMessage } from "@goat2/contracts-rs";
import { shownQuote } from "../quote/quotedMessage.ts";
import type { MessagesTimelineRow } from "../components/chat/MessagesTimeline.logic.ts";
import type { ChatMessage } from "../types.ts";
import type { OutboxStatus } from "../host/outbox.ts";
import { webT, type WebLocale } from "../i18n/index.ts";
import { upgradeLegacyContextMessage } from "../lib/composerContext/composerContextLegacy.ts";
import { extractCapabilityContextForDisplay } from "../composer/composerCapabilityContext.ts";

import { USER_REQUEST_MESSAGE_ID_PREFIX, userMessageIdForRequest } from "../host/botNotifyDedup.ts";

export const OUTBOX_STATUS_PREFIX = "outbox-status:";
export { USER_REQUEST_MESSAGE_ID_PREFIX, userMessageIdForRequest };

export interface PendingOutboxMeta {
  readonly status: OutboxStatus;
  readonly error: string | null;
  readonly connected: boolean;
  readonly onRetry?: (() => void) | undefined;
  readonly onCopyToComposer?: (() => void) | undefined;
  readonly onDiscard?: (() => void) | undefined;
}

export interface PendingTimelineMessage {
  readonly id: string;
  readonly isClientRequestId?: boolean | undefined;
  readonly text: string;
  readonly createdAt: string;
  readonly attachments?: ReadonlyArray<ChatAttachment | ChatAttachmentInput> | undefined;
  readonly quotedMessage?: QuotedMessage | undefined;
  readonly outbox?: PendingOutboxMeta | undefined;
  /** A steer into the running turn: v1's optimistic steer carried inputIntent "steer" (useComposerSend.ts:1236-1238). */
  readonly inputIntent?: "steer" | undefined;
}

export function resolvePendingMessageId(
  entry: Pick<PendingTimelineMessage, "id" | "isClientRequestId" | "outbox">,
): string {
  return entry.outbox !== undefined || entry.isClientRequestId === true
    ? userMessageIdForRequest(entry.id)
    : entry.id;
}

export function toTimelineAttachments(
  attachments: ReadonlyArray<ChatAttachment | ChatAttachmentInput> | undefined,
): ChatMessage["attachments"] {
  if (!attachments || attachments.length === 0) return undefined;
  const result: Array<{
    readonly type: "image" | "file";
    readonly id: string;
    readonly name: string;
    readonly mimeType: string;
    readonly sizeBytes: number;
  }> = [];
  for (const attachment of attachments) {
    if (attachment.type === "image") {
      result.push({
        type: "image",
        id: attachment.id,
        name: attachment.name,
        mimeType: attachment.mimeType,
        sizeBytes: attachment.sizeBytes,
      });
    } else if (attachment.type === "file") {
      result.push({
        type: "file",
        id: attachment.id,
        name: attachment.name,
        mimeType: attachment.mimeType,
        sizeBytes: attachment.sizeBytes,
      });
    }
  }
  return result.length > 0 ? result : undefined;
}

export function buildUserMessageDisplay(
  rawText: string,
): { readonly text: string; readonly context?: OrchestrationMessageContext | undefined } {
  const extracted = extractCapabilityContextForDisplay(rawText);
  const afterCapability = extracted ? extracted.text : rawText;
  const upgradedLegacy = upgradeLegacyContextMessage(afterCapability);
  const text = upgradedLegacy.records.length > 0 ? upgradedLegacy.text : afterCapability;
  const records: Array<OrchestrationMessageContext["records"][number]> = [];
  if (extracted) {
    for (const record of extracted.records) records.push(record);
  }
  if (upgradedLegacy.records.length > 0) {
    for (const record of upgradedLegacy.records) records.push(record);
  }
  if (records.length === 0) return { text: rawText };
  return { text, context: { version: 1 as const, records } };
}

export function buildOptimisticUserMessages(
  pending: ReadonlyArray<PendingTimelineMessage> | undefined,
): ReadonlyArray<ChatMessage> {
  if (!pending || pending.length === 0) return [];
  return pending.map((entry) => {
    const attachments = toTimelineAttachments(entry.attachments);
    const shown = shownQuote(entry.text, entry.quotedMessage, attachments !== undefined);
    const display = buildUserMessageDisplay(shown.text);
    return {
      id: MessageId.make(resolvePendingMessageId(entry)),
      role: "user" as const,
      text: display.text,
      ...(display.context ? { context: display.context } : {}),
      ...(shown.quotedMessage ? { quotedMessage: shown.quotedMessage } : {}),
      ...(attachments ? { attachments } : {}),
      runId: null,
      streaming: false,
      createdAt: entry.createdAt,
      updatedAt: entry.createdAt,
      ...(entry.inputIntent ? { inputIntent: entry.inputIntent } : {}),
    };
  });
}

export function insertOutboxStatusRows(
  rows: MessagesTimelineRow[],
  outboxById: ReadonlyMap<string, PendingOutboxMeta>,
): MessagesTimelineRow[] {
  if (outboxById.size === 0) return rows;
  const next: MessagesTimelineRow[] = [];
  for (const row of rows) {
    next.push(row);
    if (row.kind === "message" && row.message.role === "user" && outboxById.has(row.message.id)) {
      const attachmentId = `${OUTBOX_STATUS_PREFIX}${row.message.id}`;
      next.push({
        kind: "html-render",
        id: attachmentId,
        createdAt: row.createdAt,
        htmlRender: {
          attachmentId,
          title: "",
          height: 24,
        },
      });
    }
  }
  return next;
}

export function OutboxBubbleStatus({
  id,
  meta,
  locale,
}: {
  readonly id: string;
  readonly meta: PendingOutboxMeta;
  readonly locale?: WebLocale | undefined;
}) {
  const isFailed = meta.status === "failed";
  const isUnconfirmed = meta.status === "unconfirmed";
  const isPending = !isFailed && !isUnconfirmed;

  const statusText = isFailed
    ? meta.error
      ? `${webT("outbox.failedPrefix", undefined, locale)} · ${meta.error}`
      : webT("outbox.failedPrefix", undefined, locale)
    : isUnconfirmed
      ? webT("outbox.unconfirmed", undefined, locale)
      : meta.connected
        ? webT("outbox.sending", undefined, locale)
        : webT("outbox.waitingForHost", undefined, locale);

  return (
    <div
      role={isFailed ? "alert" : "status"}
      data-outbox={meta.status}
      data-outbox-id={id}
      className={
        isFailed
          ? "flex min-w-0 items-center justify-end gap-2 pe-1 text-xs leading-4 text-destructive"
          : "flex min-w-0 items-center justify-end gap-2 pe-1 text-xs leading-4 text-muted-foreground"
      }
    >
      <span className="min-w-0 truncate">{statusText}</span>
      {!isPending ? (
        <>
          {meta.onRetry ? (
            <button
              type="button"
              className="shrink-0 cursor-pointer whitespace-nowrap underline hover:text-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring"
              onClick={meta.onRetry}
            >
              {webT("outbox.retry", undefined, locale)}
            </button>
          ) : null}
          {meta.onCopyToComposer ? (
            <button
              type="button"
              className="shrink-0 cursor-pointer whitespace-nowrap underline hover:text-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring"
              onClick={meta.onCopyToComposer}
            >
              {webT("outbox.copyToComposer", undefined, locale)}
            </button>
          ) : null}
          {meta.onDiscard ? (
            <button
              type="button"
              className="shrink-0 cursor-pointer whitespace-nowrap underline hover:text-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring"
              onClick={meta.onDiscard}
            >
              {webT("outbox.delete", undefined, locale)}
            </button>
          ) : null}
        </>
      ) : null}
    </div>
  );
}
