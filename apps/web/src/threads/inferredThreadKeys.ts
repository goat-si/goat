// Machine-scoped thread keys this app guessed rather than was given (review round 2 P1 of the remote pending redirect).
// A thread id opened from a thread on machine A, with no card naming it, opens as A:<id> because a thread on A starts
// its children there (host/threadIdentity.ts resolveThreadOpenKey). Only such a guess may move to the machine
// locate_thread names (RemoteThreadPending); a key a person or a link named (a scoped link, a sidebar row) stays on its
// machine, since the host may answer from a cached lookup that never asked that machine (locate_thread.rs Cache).

const MAX_KEYS = 64;
const inferred = new Set<string>();

/** Records a key opened on a guess; the oldest is forgotten past MAX_KEYS. */
export function markInferredThreadKey(key: string): void {
  inferred.delete(key);
  inferred.add(key);
  if (inferred.size <= MAX_KEYS) return;
  const oldest = inferred.values().next().value;
  if (oldest !== undefined) inferred.delete(oldest);
}

/** Forgets a key: opened again without a guess, or its pending view closed. */
export function forgetInferredThreadKey(key: string): void {
  inferred.delete(key);
}

export function isInferredThreadKey(key: string | null | undefined): boolean {
  return key != null && inferred.has(key);
}
