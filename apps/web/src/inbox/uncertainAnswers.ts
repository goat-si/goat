// A lost reply may hide a successful answer. Retry with the same key and block different answers until the user
// leaves the card, after which the remote host rejects any second answer to a closed request.
import { newId } from "@goat2/client";

interface UncertainAnswer {
  readonly threadId: string;
  readonly requestId: string;
  readonly fingerprint: string;
  readonly key: string;
  readonly holdsOthers: boolean;
}

const uncertain = new Map<string, UncertainAnswer>();
const idOf = (threadId: string, requestId: string) => threadId + "\0" + requestId;

/** The command key this answer goes out under, or null while a different answer to the request is still uncertain. */
export function answerCommandKey(threadId: string, requestId: string, fingerprint: string): string | null {
  const held = uncertain.get(idOf(threadId, requestId));
  if (held?.fingerprint === fingerprint) return held.key;
  return held?.holdsOthers === true ? null : newId();
}

/** Records how an answer ended: only an unknown outcome is kept. */
export function settleAnswer(threadId: string, requestId: string, fingerprint: string, key: string, outcomeUnknown: boolean): void {
  if (outcomeUnknown) uncertain.set(idOf(threadId, requestId), { threadId, requestId, fingerprint, key, holdsOthers: true });
  else uncertain.delete(idOf(threadId, requestId));
}

export function forgetClosedAnswers(threadId: string, openRequestIds: ReadonlySet<string>): void {
  for (const [id, held] of uncertain) if (held.threadId === threadId && !openRequestIds.has(held.requestId)) uncertain.delete(id);
}

/** A card of the thread opened anew: an answer it no longer shows does not hold back another one. */
export function releaseHeldAnswers(threadId: string): void {
  for (const [id, held] of uncertain) if (held.threadId === threadId && held.holdsOthers) uncertain.set(id, { ...held, holdsOthers: false });
}

export const clearUncertainAnswers = (): void => uncertain.clear();
