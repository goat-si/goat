/**
 * Atom.family with a size cap: the same atom for the same key while it is among the `capacity` most recently used
 * keys. Atom.family keeps every key for the life of the app on Hermes (it has no FinalizationRegistry), so a family
 * keyed by message content grows for the whole session. An evicted key gets a fresh atom on its next use; its old
 * node stays in the registry only while something still subscribes to it.
 */
export function boundedAtomFamily<Key, Value extends object>(
  capacity: number,
  create: (key: Key) => Value,
): ((key: Key) => Value) & { readonly size: () => number } {
  const entries = new Map<Key, Value>();
  const family = (key: Key): Value => {
    const existing = entries.get(key);
    if (existing !== undefined) {
      entries.delete(key);
      entries.set(key, existing);
      return existing;
    }
    const created = create(key);
    entries.set(key, created);
    for (const oldestKey of entries.keys()) {
      if (entries.size <= capacity) break;
      entries.delete(oldestKey);
    }
    return created;
  };
  return Object.assign(family, { size: () => entries.size });
}
