import { useAtomValue } from "@effect/atom-react";
import type { MessageId } from "@goat/contracts";
import { AsyncResult, Atom } from "effect/reactivity";

import { appAtomRegistry } from "./atom-registry";
import { threadOutboxManager } from "./thread-outbox";
import type { QueuedThreadMessage } from "./thread-outbox-model";
import { removeThreadOutboxMessage } from "./thread-outbox-removal";
import { retryQueuedMessage } from "./threadOutboxRetryRequests";
import { setQueuedMessageWaitReason } from "./threadOutboxWaitReasons";
import {
  environmentThreadDetails,
  environmentThreadShells,
  environmentThreads,
} from "./threads";

/** Bounded wait for a host refresh over Pen relays or mobile cellular networks. */
export const DEFAULT_CHECK_SETTLE_TIMEOUT_MS = 8_000;
/** Tolerance for clock skew between mobile device and host when matching host-assigned InputIds. */
const HOST_CLOCK_SKEW_TOLERANCE_MS = 30_000;

export interface CheckUncertainQueuedMessageOptions {
  readonly timeoutMs?: number;
  readonly signal?: AbortSignal;
}

/**
 * Queued messages whose start-turn command ended with `Goat2ResultUnknownError`.
 * They NEVER auto-resend (preserving at-most-once safety) until the user chooses
 * Check, Resend, or Discard.
 */
export const uncertainQueuedMessageIdsAtom = Atom.make<
  Readonly<Partial<Record<MessageId, boolean>>>
>({}).pipe(Atom.keepAlive, Atom.withLabel("mobile:thread-outbox:uncertain"));

export const checkingUncertainMessageIdsAtom = Atom.make<
  Readonly<Partial<Record<MessageId, boolean>>>
>({}).pipe(Atom.keepAlive, Atom.withLabel("mobile:thread-outbox:uncertain-checking"));

export function markQueuedMessageDeliveryUncertain(messageId: MessageId): void {
  const current = appAtomRegistry.get(uncertainQueuedMessageIdsAtom);
  if (current[messageId] === true) return;
  appAtomRegistry.set(uncertainQueuedMessageIdsAtom, { ...current, [messageId]: true });
}

export function clearQueuedMessageDeliveryUncertain(messageId: MessageId): void {
  const current = appAtomRegistry.get(uncertainQueuedMessageIdsAtom);
  if (current[messageId] !== true) return;
  const { [messageId]: _removed, ...remaining } = current;
  appAtomRegistry.set(uncertainQueuedMessageIdsAtom, remaining);
}

export function clearAllUncertainQueuedMessages(): void {
  appAtomRegistry.set(uncertainQueuedMessageIdsAtom, {});
  appAtomRegistry.set(checkingUncertainMessageIdsAtom, {});
}

export function pruneUncertainQueuedMessages(activeMessageIds: ReadonlySet<MessageId>): void {
  const current = appAtomRegistry.get(uncertainQueuedMessageIdsAtom);
  const keys = Object.keys(current) as Array<MessageId>;
  if (keys.every((id) => activeMessageIds.has(id))) return;
  const next: Partial<Record<MessageId, boolean>> = {};
  for (const id of keys) {
    if (activeMessageIds.has(id) && current[id] === true) next[id] = true;
  }
  appAtomRegistry.set(uncertainQueuedMessageIdsAtom, next);
}

export function useQueuedMessageDeliveryUncertain(messageId: MessageId | undefined): boolean {
  const uncertain = useAtomValue(uncertainQueuedMessageIdsAtom);
  return messageId !== undefined && uncertain[messageId] === true;
}

export function useQueuedMessageDeliveryChecking(messageId: MessageId | undefined): boolean {
  const checking = useAtomValue(checkingUncertainMessageIdsAtom);
  return messageId !== undefined && checking[messageId] === true;
}

function setChecking(messageId: MessageId, checking: boolean): void {
  const current = appAtomRegistry.get(checkingUncertainMessageIdsAtom);
  if ((current[messageId] === true) === checking) return;
  const { [messageId]: _previous, ...others } = current;
  appAtomRegistry.set(
    checkingUncertainMessageIdsAtom,
    checking ? { ...others, [messageId]: true } : others,
  );
}

function findQueuedMessage(messageId: MessageId): QueuedThreadMessage | null {
  const queues = appAtomRegistry.get(threadOutboxManager.queuedMessagesByThreadKeyAtom);
  for (const messages of Object.values(queues)) {
    const found = messages.find((entry) => entry.messageId === messageId);
    if (found !== undefined) return found;
  }
  return null;
}

function toTimestampMs(value: unknown): number | null {
  if (typeof value === "string") {
    const parsed = Date.parse(value);
    return Number.isNaN(parsed) ? null : parsed;
  }
  if (typeof value === "number") {
    return Number.isFinite(value) ? value : null;
  }
  if (value instanceof Date) {
    const time = value.getTime();
    return Number.isNaN(time) ? null : time;
  }
  if (
    typeof value === "object" &&
    value !== null &&
    "epochMillis" in value &&
    typeof value.epochMillis === "number" &&
    Number.isFinite(value.epochMillis)
  ) {
    return value.epochMillis;
  }
  return null;
}

function attachmentSignatures(
  attachments: ReadonlyArray<{ readonly name?: unknown; readonly mimeType?: unknown }>,
): Array<string> {
  return attachments
    .map((attachment) => {
      const name = typeof attachment.name === "string" ? attachment.name.trim() : "";
      const mimeType = typeof attachment.mimeType === "string" ? attachment.mimeType.trim() : "";
      return `${name}\u0000${mimeType}`;
    })
    .sort();
}

function isHostMessageMatchingQueuedMessage(
  entry: {
    readonly id: string;
    readonly role?: unknown;
    readonly text?: unknown;
    readonly attachments?: ReadonlyArray<{ readonly name?: unknown; readonly mimeType?: unknown }>;
    readonly createdAt?: unknown;
  },
  message: QueuedThreadMessage,
): boolean {
  // Exact ID match (GOAT 1 or hosts echoing the client messageId).
  if (entry.id === message.messageId) {
    return true;
  }
  // GOAT 2 assigns a host InputId to projected user messages instead of echoing the mobile messageId.
  if (entry.role !== "user") {
    return false;
  }
  if (typeof entry.text !== "string") {
    return false;
  }
  const entryText = entry.text.trim();
  const queuedText = message.text.trim();
  const textMatches =
    entryText === queuedText ||
    (message.context !== undefined && queuedText.length > 0 && entryText.includes(queuedText));
  if (!textMatches) {
    return false;
  }
  const entryAttachments = Array.isArray(entry.attachments) ? entry.attachments : [];
  if (entryAttachments.length !== message.attachments.length) {
    return false;
  }
  if (message.attachments.length > 0) {
    const expected = attachmentSignatures(message.attachments);
    const actual = attachmentSignatures(entryAttachments);
    if (!expected.every((signature, index) => signature === actual[index])) {
      return false;
    }
  }
  const queuedMs = toTimestampMs(message.createdAt);
  const entryMs = toTimestampMs(entry.createdAt);
  if (queuedMs === null || entryMs === null) {
    return false;
  }
  return entryMs >= queuedMs - HOST_CLOCK_SKEW_TOLERANCE_MS;
}

function isMessageConfirmedOnHost(message: QueuedThreadMessage): boolean {
  const detail = appAtomRegistry.get(
    environmentThreadDetails.threadAtom({
      environmentId: message.environmentId,
      threadId: message.threadId,
    }),
  );
  if (
    detail?.projection.messages.some((entry) =>
      isHostMessageMatchingQueuedMessage(entry, message),
    )
  ) {
    return true;
  }
  if (message.creation !== undefined) {
    const shells = appAtomRegistry.get(environmentThreadShells.threadShellsAtom);
    if (
      shells.some(
        (shell) => shell.environmentId === message.environmentId && shell.id === message.threadId,
      )
    ) {
      return true;
    }
  }
  return false;
}

function waitForHostConfirmation(
  message: QueuedThreadMessage,
  refresh: () => void,
  options?: CheckUncertainQueuedMessageOptions,
): Promise<boolean> {
  if (isMessageConfirmedOnHost(message)) return Promise.resolve(true);
  if (options?.signal?.aborted) return Promise.resolve(false);
  const timeoutMs = Math.max(0, options?.timeoutMs ?? DEFAULT_CHECK_SETTLE_TIMEOUT_MS);
  const detailAtom = environmentThreadDetails.threadAtom({
    environmentId: message.environmentId,
    threadId: message.threadId,
  });
  const stateAtom = environmentThreads.stateAtom(message.environmentId, message.threadId);
  return new Promise<boolean>((resolve) => {
    let settled = false;
    let sawRefreshWaiting = false;
    const unsubscribes: Array<() => void> = [];
    const onAbort = () => finish(false);
    const finish = (confirmed: boolean) => {
      if (settled) return;
      settled = true;
      clearTimeout(timer);
      options?.signal?.removeEventListener("abort", onAbort);
      for (const unsubscribe of unsubscribes) {
        unsubscribe();
      }
      resolve(confirmed);
    };
    const checkNow = () => {
      if (isMessageConfirmedOnHost(message)) {
        finish(true);
      }
    };
    unsubscribes.push(appAtomRegistry.subscribe(detailAtom, checkNow));
    if (message.creation !== undefined) {
      unsubscribes.push(
        appAtomRegistry.subscribe(environmentThreadShells.threadShellsAtom, checkNow),
      );
    }
    unsubscribes.push(
      appAtomRegistry.subscribe(stateAtom, () => {
        if (isMessageConfirmedOnHost(message)) {
          finish(true);
          return;
        }
        const stateResult: unknown = appAtomRegistry.get(stateAtom);
        if (!AsyncResult.isAsyncResult(stateResult)) return;
        if (AsyncResult.isWaiting(stateResult)) {
          sawRefreshWaiting = true;
          return;
        }
        if (sawRefreshWaiting) {
          if (AsyncResult.isFailure(stateResult) || message.creation === undefined) {
            finish(isMessageConfirmedOnHost(message));
          }
        }
      }),
    );
    options?.signal?.addEventListener("abort", onAbort, { once: true });
    const timer = setTimeout(() => finish(isMessageConfirmedOnHost(message)), timeoutMs);
    refresh();
  });
}

/** Refreshes thread state from the host to check if an uncertain send was applied. */
export async function checkUncertainQueuedMessage(
  messageId: MessageId,
  options?: CheckUncertainQueuedMessageOptions,
): Promise<"confirmed" | "still-uncertain" | "missing"> {
  const message = findQueuedMessage(messageId);
  if (message === null) {
    clearQueuedMessageDeliveryUncertain(messageId);
    return "missing";
  }
  setChecking(messageId, true);
  try {
    if (isMessageConfirmedOnHost(message)) {
      clearQueuedMessageDeliveryUncertain(messageId);
      setQueuedMessageWaitReason(messageId, null);
      await removeThreadOutboxMessage(message);
      return "confirmed";
    }
    const confirmed = await waitForHostConfirmation(
      message,
      () => {
        appAtomRegistry.refresh(
          environmentThreads.stateAtom(message.environmentId, message.threadId),
        );
      },
      options,
    );
    if (confirmed) {
      clearQueuedMessageDeliveryUncertain(messageId);
      setQueuedMessageWaitReason(messageId, null);
      await removeThreadOutboxMessage(message);
      return "confirmed";
    }
    return "still-uncertain";
  } finally {
    setChecking(messageId, false);
  }
}

/** Explicit user-triggered retry for an uncertain message (reuses its outbox commandId). */
export function resendUncertainQueuedMessage(messageId: MessageId): void {
  clearQueuedMessageDeliveryUncertain(messageId);
  setQueuedMessageWaitReason(messageId, null);
  retryQueuedMessage(messageId);
}

/** Discards an uncertain outbox entry at the user's request. */
export async function discardUncertainQueuedMessage(messageId: MessageId): Promise<boolean> {
  const message = findQueuedMessage(messageId);
  clearQueuedMessageDeliveryUncertain(messageId);
  setQueuedMessageWaitReason(messageId, null);
  if (message === null) return false;
  return removeThreadOutboxMessage(message);
}
