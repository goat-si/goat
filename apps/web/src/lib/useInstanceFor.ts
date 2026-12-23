// One object per key, kept in React state: for objects with state or a subscription of their own (a store that
// useSyncExternalStore reads, a search port an effect keys on), which a re-render must not rebuild. React documents
// useMemo as a cache it may drop, and React Compiler leaves such an object uncached when it reaches calls past later
// hooks, so neither keeps it. Values derived from props need none of this: React Compiler caches them.
import { useState } from "react";

function sameKey(a: ReadonlyArray<unknown>, b: ReadonlyArray<unknown>): boolean {
  return a.length === b.length && a.every((part, index) => Object.is(part, b[index]));
}

/**
 * The object create(key) built for this key, built again when a part of the key changes (each part compared with
 * Object.is). create gets the key, so it reads nothing else: every input of the object is a part of the key. A new key
 * replaces the held object during render, as React's "adjust state when a prop changes" does: React drops that render
 * and renders again with the new object before any child or effect sees it. Only one object is held at a time.
 */
export function useInstanceFor<const K extends ReadonlyArray<unknown>, T>(key: K, create: (key: K) => T): T {
  const [held, setHeld] = useState(() => ({ key, instance: create(key) }));
  if (sameKey(held.key, key)) return held.instance;
  const next = { key, instance: create(key) };
  setHeld(next);
  return next.instance;
}
