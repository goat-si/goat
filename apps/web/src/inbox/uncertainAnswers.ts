// Answers to another machine whose outcome is unknown (no reply, or the link dropped while one was awaited). The answer
// may have arrived, so sending the same one again uses the same command key and that machine takes it once. A different
// answer waits while the card that sent the first is still open, as in the composer dock (requests/useDock.tsx). Once
// the person has left that card its typed text is gone, so another answer may go: a request that did take the first one
// is closed by then, and its machine refuses the second.
import { newId } from "../host/client.ts";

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

/** Forgets the answers of a thread whose requests are no longer open: they settled one way or the other. */
export function forgetClosedAnswers(threadId: string, openRequestIds: ReadonlySet<string>): void {
  for (const [id, held] of uncertain) if (held.threadId === threadId && !openRequestIds.has(held.requestId)) uncertain.delete(id);
}

/** A card of the thread opened anew: an answer it no longer shows does not hold back another one. */
export function releaseHeldAnswers(threadId: string): void {
  for (const [id, held] of uncertain) if (held.threadId === threadId && held.holdsOthers) uncertain.set(id, { ...held, holdsOthers: false });
}

export const clearUncertainAnswers = (): void => uncertain.clear();
