import { useAtomValue } from "@effect/atom-react";
import { hasGoat2ConfirmedClientRequestId } from "@goat2/client/thread-confirmation";
import type { MessageId } from "@goat2/contracts";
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

function isMessageConfirmedOnHost(message: QueuedThreadMessage): boolean {
  const detail = appAtomRegistry.get(
    environmentThreadDetails.threadAtom({
      environmentId: message.environmentId,
      threadId: message.threadId,
    }),
  );
  // 1. Exact ID match (GOAT 1 or hosts echoing the client messageId).
  if (detail?.projection.messages.some((entry) => entry.id === message.messageId)) {
    return true;
  }
  // 2. Exact GOAT 2 `input.accepted` clientRequestId (= mobile outbox commandId) match.
  // Never fall back to fuzzy text/timestamp heuristics: a false positive deletes an unsent
  // message, whereas returning "still-uncertain" is safe because Resend reuses `commandId`.
  if (
    hasGoat2ConfirmedClientRequestId({
      environmentId: message.environmentId,
      threadId: message.threadId,
      projection: detail?.projection,
      clientRequestId: message.commandId,
    })
  ) {
    return true;
  }
  // 3. Queued thread creation: confirm once the newly created thread shell appears on the host.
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

// Removal is serialized with other outbox writes. Keep the send parked through that wait,
// including a failed write or a replacement of the queued payload while Check was in flight.
async function removeUncertain(message: QueuedThreadMessage): Promise<boolean> {
  const id = message.messageId;
  const removed = await removeThreadOutboxMessage(
    message,
    undefined,
    () =>
      findQueuedMessage(id) === message &&
      appAtomRegistry.get(uncertainQueuedMessageIdsAtom)[id] === true,
  );
  const current = findQueuedMessage(id);
  if (removed && (current === null || current === message)) {
    clearQueuedMessageDeliveryUncertain(id);
    setQueuedMessageWaitReason(id, null);
  }
  return removed;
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
    const confirmed = await waitForHostConfirmation(
      message,
      () => {
        appAtomRegistry.refresh(
          environmentThreads.stateAtom(message.environmentId, message.threadId),
        );
      },
      options,
    );
    return confirmed && (await removeUncertain(message)) ? "confirmed" : "still-uncertain";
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
  if (message !== null) return removeUncertain(message);
  clearQueuedMessageDeliveryUncertain(messageId);
  setQueuedMessageWaitReason(messageId, null);
  return false;
}
