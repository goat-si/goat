import { useAtomValue } from "@effect/atom-react";
import type { MessageId } from "@goat/contracts";
import { Atom } from "effect/reactivity";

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

const CHECK_SETTLE_TIMEOUT_MS = 400;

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
  if (detail?.projection.messages.some((entry) => entry.id === message.messageId)) {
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

function waitForHostConfirmation(message: QueuedThreadMessage): Promise<boolean> {
  if (isMessageConfirmedOnHost(message)) return Promise.resolve(true);
  const detailAtom = environmentThreadDetails.threadAtom({
    environmentId: message.environmentId,
    threadId: message.threadId,
  });
  return new Promise<boolean>((resolve) => {
    let settled = false;
    const finish = (confirmed: boolean) => {
      if (settled) return;
      settled = true;
      clearTimeout(timer);
      unsubscribe();
      resolve(confirmed);
    };
    const unsubscribe = appAtomRegistry.subscribe(detailAtom, () => {
      if (isMessageConfirmedOnHost(message)) finish(true);
    });
    const timer = setTimeout(() => finish(isMessageConfirmedOnHost(message)), CHECK_SETTLE_TIMEOUT_MS);
  });
}

/** Refreshes thread state from the host to check if an uncertain send was applied. */
export async function checkUncertainQueuedMessage(
  messageId: MessageId,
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
    const waitPromise = waitForHostConfirmation(message);
    appAtomRegistry.refresh(environmentThreads.stateAtom(message.environmentId, message.threadId));
    const confirmed = await waitPromise;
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
