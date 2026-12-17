import { captureThreadPoolOwner } from "./mobilePoolReadings";
import { appAtomRegistry } from "./atom-registry";
import { createThreadOutboxManager } from "./thread-outbox-manager";
import type { QueuedThreadMessage } from "./thread-outbox-model";
import { expoThreadOutboxStorage, flushThreadOutboxWrites } from "./thread-outbox-storage";

export * from "./thread-outbox-model";

export const threadOutboxManager = createThreadOutboxManager({
  registry: appAtomRegistry,
  storage: expoThreadOutboxStorage,
});

/** Drain queued mutations too; optimistic publication precedes the durable file write. */
export async function flushThreadOutbox(): Promise<void> {
  await threadOutboxManager.flush(flushThreadOutboxWrites);
}

export function enqueueThreadOutboxMessage(message: QueuedThreadMessage): Promise<void> {
  // The hydrating shell enters here synchronously without a card. The composer and MCP
  // already captured before awaiting. An explicit undefined is a standalone reading.
  if (message.creation) return threadOutboxManager.enqueue({ ...message, botSession: false });
  return threadOutboxManager.enqueue({
    ...message,
    ...(message.botSession === undefined ? { classificationUnknown: true } : {}),
    poolOwnerAtEnqueue: "poolOwnerAtEnqueue" in message
      ? message.poolOwnerAtEnqueue
      : captureThreadPoolOwner(message.environmentId),
  });
}

export function confirmThreadOutboxMessageQueued(message: QueuedThreadMessage): Promise<boolean> {
  return threadOutboxManager.confirmQueued(message);
}

/** Returns false if removed or if expectedRevision differs from threadOutboxRevision; otherwise rewrites the message. */
export function updateThreadOutboxMessage(
  message: QueuedThreadMessage,
  expectedRevision?: number,
): Promise<boolean> {
  return threadOutboxManager.update(message, expectedRevision);
}

export function modifyThreadOutboxMessage(
  messageId: QueuedThreadMessage["messageId"],
  change: (message: QueuedThreadMessage) => QueuedThreadMessage | null,
): Promise<boolean> {
  return threadOutboxManager.modify(messageId, change);
}

export function rekeyThreadOutboxMessages(input: {
  readonly environmentId: QueuedThreadMessage["environmentId"];
  readonly fromThreadId: QueuedThreadMessage["threadId"];
  readonly toThreadId: QueuedThreadMessage["threadId"];
  readonly excludeMessageId?: QueuedThreadMessage["messageId"];
}): Promise<number> {
  return threadOutboxManager.rekeyThread(input);
}

export function threadOutboxRevision(messageId: QueuedThreadMessage["messageId"]): number {
  return threadOutboxManager.revisionOf(messageId);
}

// Removal needs draft-state ownership to release files; keep that dependency outside this module.
