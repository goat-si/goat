import { useSyncExternalStore } from "react";
import type { HotShellKvStore } from "./hot-shell-store";

export const DISPLAY_TTL = 7 * 24 * 60 * 60 * 1000;
type Dependencies = {
  invalidate?: (id?: string) => void;
  kv: HotShellKvStore;
  now: () => number;
  scopes: (id: string, live: boolean) => Promise<readonly string[]>;
  seal: (value: string) => Promise<string>;
  open: (value: string) => Promise<string>;
};
const INDEX = "display:v1";
const keyOf = (id: string, kind: string) => INDEX + JSON.stringify([id, kind]);

/** The index contains identifiers only. Never use an index value as an arbitrary storage key. */
export function createDisplayStore({ kv, now, scopes, seal, open, invalidate }: Dependencies) {
  const generations = new Map<string, number>();
  const revocationKey = (id?: string) => INDEX + ":epoch:" + JSON.stringify(id ?? null);
  const fence = (id: string) =>
    [kv.getStringSync(revocationKey()), kv.getStringSync(revocationKey(id))].join(":");
  const pending = new Map<string, object>();
  let global = 0;
  const generation = (id: string) => global + ":" + (generations.get(id) ?? 0);
  function index(): [string, string][] {
    const entries: unknown = JSON.parse(kv.getStringSync(INDEX) ?? "[]");
    if (!Array.isArray(entries)) throw new Error("Invalid display cache index");
    return entries.filter(
      (pair) =>
        Array.isArray(pair) && pair.length === 2 && pair.every((part) => typeof part === "string"),
    );
  }
  function remove(id: string, item: string) {
    const key = keyOf(id, item);
    pending.delete(key);
    kv.deleteKeySync(key);
    kv.setStringSync(
      INDEX,
      JSON.stringify(index().filter(([machine, kind]) => machine !== id || kind !== item)),
    );
  }
  function clear(id?: string, kind?: string) {
    if (id === undefined) global++;
    else generations.set(id, (generations.get(id) ?? 0) + 1);
    const key = revocationKey(id);
    kv.setStringSync(key, String(Number(kv.getStringSync(key) ?? "0") + 1));
    const remaining = index().filter(([machine, item]) => {
      if ((id !== undefined && id !== machine) || (kind !== undefined && kind !== item))
        return true;
      kv.deleteKeySync(keyOf(machine, item));
      return false;
    });
    kv.setStringSync(INDEX, JSON.stringify(remaining));
  }
  async function read(id: string, kind: string) {
    const epoch = generation(id);
    const key = keyOf(id, kind);
    const raw = kv.getStringSync(key);
    if (raw === null) return null;
    const value = await unpack(id, key, raw);
    if (epoch !== generation(id) || kv.getStringSync(key) !== raw) return null;
    return value;
  }
  async function write(id: string, kind: string, value: string) {
    const epoch = generation(id);
    const key = keyOf(id, kind);
    const request = {};
    pending.set(key, request);
    const current = () => epoch === generation(id) && pending.get(key) === request;
    try {
      const sealed = await pack(id, key, value);
      if (!sealed || !current()) return;
      const entries = index();
      if (!entries.some(([machine, item]) => machine === id && item === kind))
        kv.setStringSync(INDEX, JSON.stringify([...entries, [id, kind]]));
      kv.setStringSync(key, sealed);
    } finally {
      if (pending.get(key) === request) pending.delete(key);
    }
  }
  // Larger query payloads live in the cache database. A durable epoch also rejects racing saves.
  async function pack(id: string, key: string, value: string) {
    const epoch = generation(id);
    const [owner] = await scopes(id, true);
    if (!owner || generation(id) !== epoch) return null;
    const raw = await seal(JSON.stringify({ id, key, owner, at: now(), fence: fence(id), value }));
    return generation(id) === epoch ? raw : null;
  }
  async function unpack(id: string, key: string, raw: string): Promise<string | null> {
    const epoch = generation(id);
    const [payload, owners] = await Promise.all([open(raw), scopes(id, false)]);
    const item = JSON.parse(payload);
    return generation(id) === epoch &&
      item.id === id &&
      item.key === key &&
      owners.includes(item.owner) &&
      item.fence === fence(id) &&
      Number.isSafeInteger(item.at) &&
      item.at <= now() &&
      now() - item.at < DISPLAY_TTL &&
      typeof item.value === "string"
      ? item.value
      : null;
  }
  return {
    read,
    write,
    clear,
    remove,
    generation,
    scopes,
    pack,
    unpack,
    invalidate,
    resetReaders: () => {
      global++;
    },
  };
}

export let displayStore: ReturnType<typeof createDisplayStore> | undefined;
const listeners = new Set<() => void>();
const subscribe = (listener: () => void) => {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
};
export function installDisplayStore(deps: Dependencies) {
  displayStore = createDisplayStore(deps);
  return () => {
    displayStore = undefined;
  };
}
export function invalidateDisplayReaders() {
  displayStore?.resetReaders();
  for (const listener of listeners) listener();
}
export function clearDisplayData(id?: string, kind?: string) {
  try {
    displayStore?.clear(id, kind);
    displayStore?.invalidate?.(id);
  } finally {
    for (const listener of listeners) listener();
  }
}
export function useDisplayGenerations(ids: readonly string[]) {
  return useSyncExternalStore(subscribe, () =>
    JSON.stringify(ids.map((id) => [id, displayStore?.generation(id)])),
  );
}
export function useDisplayGeneration(id: string) {
  return useSyncExternalStore(subscribe, () => displayStore?.generation(id) ?? "");
}
