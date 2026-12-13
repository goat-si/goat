// Thread keys a link opened (#5910): a goat2:// deep link or a /threads/<id> address whose card this app did not hold
// when it arrived. Thread mode reads an id with no card as a new-thread draft once the cards caught up, so a link to a
// thread that does not exist showed the new-thread composer as if the person had started one. A key recorded here
// shows ThreadNotFound instead (thread-mode/threadNotFound.tsx), which asks the host where the thread is.

const MAX_KEYS = 64;
const linked = new Set<string>();

/** Records a key a link opened before its card arrived; the oldest is forgotten past MAX_KEYS. */
export function markLinkedThreadKey(key: string): void {
  linked.delete(key);
  linked.add(key);
  if (linked.size <= MAX_KEYS) return;
  const oldest = linked.values().next().value;
  if (oldest !== undefined) linked.delete(oldest);
}

export function forgetLinkedThreadKey(key: string | null | undefined): void {
  if (key != null) linked.delete(key);
}

export function isLinkedThreadKey(key: string | null | undefined): boolean {
  return key != null && linked.has(key);
}
