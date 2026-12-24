// A read that starts when a component begins to show its answer, and runs once however often that component renders. The first watcher
// of a key starts it. When the last one has gone the answer is forgotten, so showing it again reads again.
import { useSyncExternalStore } from "react";

export type CloudRead<T> = { readonly done: false } | { readonly done: true; readonly value: T | null; readonly error: unknown };
interface Entry { state: CloudRead<unknown>; watchers: number; readonly listeners: Set<() => void> }

const PENDING = { done: false } as const;
const owners = new WeakMap<object, Map<string, Entry>>();

function begin(read: () => Promise<unknown>): Entry {
  const entry: Entry = { state: PENDING, watchers: 0, listeners: new Set() };
  const settle = (value: unknown, error: unknown) => {
    entry.state = { done: true, value, error };
    for (const notify of [...entry.listeners]) notify();
  };
  void read().then((value) => settle(value, null), (error: unknown) => settle(null, error));
  return entry;
}

export function watchCloudRead(owner: object, key: string, read: () => Promise<unknown>, listener: () => void): () => void {
  const entries = owners.get(owner) ?? new Map<string, Entry>();
  owners.set(owner, entries);
  const entry = entries.get(key) ?? begin(read);
  entries.set(key, entry);
  entry.watchers += 1;
  entry.listeners.add(listener);
  return () => {
    entry.watchers -= 1;
    entry.listeners.delete(listener);
    // React may leave and come back within one commit. Only a watcher that stays away forgets the answer.
    queueMicrotask(() => { if (entry.watchers === 0 && entries.get(key) === entry) entries.delete(key); });
  };
}

export const peekCloudRead = (owner: object, key: string): CloudRead<unknown> => owners.get(owner)?.get(key)?.state ?? PENDING;

/** owner null: there is nothing to read now. */
export function useCloudRead<T>(owner: object | null, key: string, read: () => Promise<T>): CloudRead<T> {
  return useSyncExternalStore(
    (listener) => (owner ? watchCloudRead(owner, key, read, listener) : () => {}),
    () => (owner ? peekCloudRead(owner, key) : PENDING) as CloudRead<T>,
    () => PENDING,
  );
}
