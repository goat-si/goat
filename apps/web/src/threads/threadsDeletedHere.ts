// The threads the person deleted in this window, by store key. Thread mode goes on to a new thread for those, and says
// that the thread was deleted when it went away without them (another device, another window, an agent).
const deletedHere = new Set<string>();

/** Runs the deletion of one thread. It counts from before the host answers: the card can go before the answer comes. */
export async function deletingHere<R extends { readonly ok: boolean }>(key: string, run: () => Promise<R>): Promise<R> {
  deletedHere.add(key);
  let deleted = false;
  try {
    const result = await run();
    deleted = result.ok;
    return result;
  } finally {
    if (!deleted) deletedHere.delete(key);
  }
}

export const wasDeletedHere = (key: string): boolean => deletedHere.has(key);

/** The thread is there again (Undo), so a later deletion is a new one. */
export function forgetDeletedHere(key: string): void {
  deletedHere.delete(key);
}
