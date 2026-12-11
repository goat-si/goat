import { useAtomValue } from "@effect/atom-react";
import { CommandId, type MessageId } from "@goat2/contracts";

import { uuidv4 } from "../lib/uuid";
import { modifyThreadOutboxMessage, threadOutboxManager } from "./thread-outbox";
import {
  clearQueuedMessageConflict,
  isQueuedMessageInConflict,
  markQueuedMessageConflict,
  type QueuedThreadMessage,
  type ThreadOutboxConflictResolution,
} from "./thread-outbox-model";
import { removeThreadOutboxMessage } from "./thread-outbox-removal";
import { retryQueuedMessage } from "./threadOutboxRetryRequests";

/** Marks a queued outbox item as conflicted so delivery pauses until the user resolves it. */
export async function markOutboxMessageConflict(
  messageId: MessageId,
  reason: string,
  code?: string,
): Promise<boolean> {
  const detectedAt = new Date().toISOString();
  return modifyThreadOutboxMessage(messageId, (current) =>
    markQueuedMessageConflict(current, {
      reason: reason.trim().length > 0 ? reason.trim() : "This message may already have been sent.",
      detectedAt,
      ...(code !== undefined && code.trim().length > 0 ? { code: code.trim() } : {}),
    }),
  );
}

/**
 * Resolves a conflicted outbox item by either retrying it or discarding it.
 * Preserves the original `commandId` only for `unknown_outcome` conflicts so the host
 * can replay a previously committed result instead of duplicating the turn. Definite
 * refusal codes (`idempotency_conflict`, `conflict`, `stale_revision`, `sequence_conflict`)
 * allocate a fresh `commandId` so the retry is not replayed with the cached refusal.
 */
export async function resolveOutboxMessageConflict(
  message: QueuedThreadMessage,
  resolution: ThreadOutboxConflictResolution,
): Promise<boolean> {
  if (resolution === "discard") {
    return removeThreadOutboxMessage(message);
  }
  const updated = await modifyThreadOutboxMessage(message.messageId, (current) => {
    const conflictCode = current.conflict?.code ?? message.conflict?.code;
    const nextCommandId =
      conflictCode === "unknown_outcome" ? undefined : CommandId.make(uuidv4());
    return clearQueuedMessageConflict(current, nextCommandId);
  });
  if (updated) {
    retryQueuedMessage(message.messageId);
  }
  return updated;
}

/** Returns the conflicted outbox message for `messageId`, or null when not in conflict. */
export function useQueuedMessageConflict(messageId: MessageId | undefined): QueuedThreadMessage | null {
  const queues = useAtomValue(threadOutboxManager.queuedMessagesByThreadKeyAtom);
  if (messageId === undefined) return null;
  for (const queue of Object.values(queues)) {
    const match = queue.find((item) => item.messageId === messageId);
    if (match) {
      return isQueuedMessageInConflict(match) ? match : null;
    }
  }
  return null;
}
