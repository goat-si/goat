import type { MessageId } from "@goat2/contracts";
import { useAtomValue } from "@effect/atom-react";
import type { AtomCommandResult } from "@goat2/client-runtime/state/runtime";
import * as Cause from "effect/Cause";
import { AsyncResult, Atom } from "effect/reactivity";

import { appAtomRegistry } from "./atom-registry";
import { shouldRetryThreadOutboxDelivery } from "./thread-outbox-model";

/**
 * Why a queued message is still waiting, when the server answered with a reason (a mode change
 * refused while a turn runs). Its row shows it until the message goes out.
 */
export type QueuedMessageWaitReason =
  | string
  | { readonly type: "plan-unavailable"; readonly machine: string };

export const queuedMessageWaitReasonsAtom = Atom.make<
  Readonly<Partial<Record<MessageId, QueuedMessageWaitReason>>>
>({}).pipe(Atom.keepAlive, Atom.withLabel("mobile:thread-outbox:wait-reasons"));

export function setQueuedMessageWaitReason(
  messageId: MessageId,
  reason: QueuedMessageWaitReason | null,
): void {
  const current = appAtomRegistry.get(queuedMessageWaitReasonsAtom);
  if ((current[messageId] ?? null) === reason) return;
  const { [messageId]: _previous, ...others } = current;
  appAtomRegistry.set(
    queuedMessageWaitReasonsAtom,
    reason === null ? others : { ...others, [messageId]: reason },
  );
}

export function useQueuedMessageWaitReason(
  messageId: MessageId | undefined,
): QueuedMessageWaitReason | undefined {
  // Selects this row's reason, so a reason set for one queued message renders that row only (and never a draft row).
  return useAtomValue(queuedMessageWaitReasonsAtom, (reasons) =>
    messageId === undefined ? undefined : reasons[messageId],
  );
}

const PLAN_REFUSAL = /plan mode is not enabled|does not support plan mode|interaction mode is not enabled/i;

export function interactionModeRefusalReason(
  result: AtomCommandResult<unknown, unknown>,
  machine: string,
  requestedMode: string,
): QueuedMessageWaitReason | null {
  const reason = settingsRefusalReason(result);
  if (reason === null || !AsyncResult.isFailure(result)) return reason;
  // Only a refused switch to Plan gets the Plan guidance; any other refusal (an archived bot,
  // a missing grant, a switch to Build) keeps the host's own reason.
  if (requestedMode !== "plan") return reason;
  const error = Cause.squash(result.cause);
  const details = typeof error === "object" && error !== null
    ? error as { detail?: unknown; code?: unknown; reason?: unknown; cause?: { code?: unknown; reason?: unknown } }
    : {};
  const notAllowed =
    (details.code === "permission_denied" && details.reason === "not_allowed") ||
    (details.cause?.code === "permission_denied" && details.cause.reason === "not_allowed");
  // goat2-host's own Plan refusals (core/commands.rs "Plan mode is not enabled"; ServerProviderEntry.planMode reasons).
  const planSpecific = PLAN_REFUSAL.test(reason);
  if (
    reason.includes('Command "thread.interaction-mode.set" is not supported by this host') ||
    reason.startsWith("Plan mode isn't available") ||
    (notAllowed && planSpecific)
  ) {
    return { type: "plan-unavailable", machine };
  }
  return reason;
}

/** The server's reason for refusing a settings step, or null when the answer never arrived. */
export function settingsRefusalReason(result: AtomCommandResult<unknown, unknown>): string | null {
  if (!AsyncResult.isFailure(result) || Cause.hasInterruptsOnly(result.cause)) return null;
  const error = Cause.squash(result.cause);
  if (shouldRetryThreadOutboxDelivery(error)) return null;
  return error instanceof Error && error.message.length > 0 ? error.message : null;
}
