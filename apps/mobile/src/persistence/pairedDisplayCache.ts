import { queryDenied } from "./queryDenied";
import { useSyncExternalStore } from "react";
import type { HotShellKvStore } from "./hot-shell-store";

export const DISPLAY_TTL = 7 * 24 * 60 * 60 * 1000;
type Dependencies = {
  invalidate?: (id?: string) => void;
  kv: HotShellKvStore;
  now: () => number;
  initialDraftIdentity?: (id: string) => Promise<string | null>;
  scopes: (id: string, live: boolean) => Promise<readonly string[]>;
  seal: (value: string) => Promise<string>;
  open: (value: string) => Promise<string>;
};
const INDEX = "display:v1";
const keyOf = (id: string, kind: string) => INDEX + JSON.stringify([id, kind]);

/** The index contains identifiers only. Never use an index value as an arbitrary storage key. */
export function createDisplayStore({ kv, now, scopes, initialDraftIdentity, seal, open, invalidate }: Dependencies) {
  const generations = new Map<string, number>();
  const revocationKey = (id?: string) => INDEX + ":epoch:" + JSON.stringify(id ?? null);
  const fence = (id: string) =>
    [kv.getStringSync(revocationKey()), kv.getStringSync(revocationKey(id))].join(":");
  const pending = new Map<string, object>();
  let global = 0;
  const generation = (id: string) => global + ":" + (generations.get(id) ?? 0);
  const denied = new Map<string, Set<string>>();
  const queryEpochs = new Map<string, number>();
  const queryGeneration = (id: string) => generation(id) + ":" + (queryEpochs.get(id) ?? 0);
  const queryKey = (id: string) => INDEX + ":queries:" + JSON.stringify(id);
  function refuseQueries(id: string, resource: string) {
    const key = queryKey(id);
    kv.setStringSync(key, String(Number(kv.getStringSync(key) ?? "0") + 1));
    const refused = denied.get(id) ?? new Set<string>();
    if (refused.has(resource)) return false;
    refused.add(resource);
    denied.set(id, refused);
    queryEpochs.set(id, (queryEpochs.get(id) ?? 0) + 1);
    return true;
  }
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
    if (id === undefined) denied.clear();
    else denied.delete(id);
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
    const value = await unpack(id, key, raw, false);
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
      const sealed = await pack(id, key, value, false);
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
  const proof = (id: string, query: boolean) =>
    query ? fence(id) + ":" + kv.getStringSync(queryKey(id)) : fence(id);
  async function pack(id: string, key: string, value: string, query = true) {
    const epoch = generation(id);
    const stamp = proof(id, query);
    const [owner] = await scopes(id, true);
    if (!owner || generation(id) !== epoch) return null;
    const raw = await seal(JSON.stringify({ id, key, owner, at: now(), fence: stamp, value }));
    if (generation(id) !== epoch || proof(id, query) !== stamp) return null;
    if (query) denied.get(id)?.delete(key);
    return raw;
  }
  async function unpack(
    id: string,
    key: string,
    raw: string,
    query = true,
  ): Promise<string | null> {
    const epoch = generation(id);
    const [payload, owners] = await Promise.all([open(raw), scopes(id, false)]);
    const item = JSON.parse(payload);
    return generation(id) === epoch &&
      item.id === id &&
      item.key === key &&
      owners.includes(item.owner) &&
      item.fence === proof(id, query) &&
      Number.isSafeInteger(item.at) &&
      item.at <= now() &&
      now() - item.at < DISPLAY_TTL &&
      typeof item.value === "string"
      ? item.value
      : null;
  }
  // The roster already verified every candidate pairing. Bind the exact proof
  // to the sealed bytes instead of taking a second, possibly different route.
  function rosterLease(id: string, owner: string) {
    const epoch = generation(id);
    const stamp = fence(id);
    const current = () => generation(id) === epoch && fence(id) === stamp;
    return {
      async seal(value: string, readAt: number) {
        const raw = await seal(JSON.stringify({ id, owner, fence: stamp, readAt, value }));
        return current() ? raw : null;
      },
      async open(raw: string, readAt: number) {
        const row = JSON.parse(await open(raw));
        return current() && row?.id === id && row.owner === owner && row.fence === stamp &&
          row.readAt === readAt && Number.isSafeInteger(readAt) && readAt <= now() &&
          now() - readAt < DISPLAY_TTL && typeof row.value === "string"
          ? row.value as string : null;
      },
    };
  }
  return {
    rosterLease,
    read,
    write,
    clear,
    remove,
    generation,
    queryGeneration,
    refuseQueries,
    scopes,
    initialDraftIdentity,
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
// Only mounted editors subscribe. No text, files or credentials enter the display cache.
const draftListeners = new Set<(id: string | undefined, temporary: boolean) => void>();
export function onDraftBoundary(listener: (id: string | undefined, temporary: boolean) => void) {
  draftListeners.add(listener);
  return () => { draftListeners.delete(listener); };
}
export function retireLocalDrafts(id?: string) {
  for (const listener of draftListeners) listener(id, false);
}

export function clearDisplayData(id?: string, kind?: string, source?: "connection-refusal") {
  try {
    displayStore?.clear(id, kind);
    displayStore?.invalidate?.(id);
  } finally {
    // The refusal writer separately retires confirmed removals, including repeated ones.
    for (const listener of draftListeners) listener(id, source === "connection-refusal");
    for (const listener of listeners) listener();
  }
}
export function queryGeneration(id: string) {
  return displayStore?.queryGeneration(id) ?? "";
}
export function refuseCachedQueries(id: string, error: unknown, resource: string) {
  if (!queryDenied(error) || !displayStore?.refuseQueries(id, resource)) return;
  for (const listener of listeners) listener();
}
export function useQueryGenerations(ids: readonly string[]) {
  return useSyncExternalStore(subscribe, () =>
    JSON.stringify(ids.map((id) => [id, queryGeneration(id)])),
  );
}
export function useDisplayGenerations(ids: readonly string[]) {
  return useSyncExternalStore(subscribe, () =>
    JSON.stringify(ids.map((id) => [id, displayStore?.generation(id)])),
  );
}
export function useDisplayGeneration(id: string) {
  return useSyncExternalStore(subscribe, () => displayStore?.generation(id) ?? "");
}
