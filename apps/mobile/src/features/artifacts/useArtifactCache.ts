import { useEffect, useState, useSyncExternalStore } from "react";
import {
  displayStore,
  DISPLAY_TTL,
  useDisplayGeneration,
} from "../../persistence/pairedDisplayCache";
import { ARTIFACT_PREFIX, createArtifactCache, type ArtifactCache } from "./artifactsCache";

// Hydrate the small index separately. A version body is decrypted only when that version opens.
const metadata = "artifact-index";
const failures = () => console.warn("Could not update the offline artifact copy.");
const artifactEpochs = new Map<string, number>();
const listeners = new Set<() => void>();
const subscribe = (notify: () => void) => {
  listeners.add(notify);
  return () => { listeners.delete(notify); };
};
// Library and viewer are separate routes. One index per pairing prevents either route's
// refresh overwriting details added by the other, including before an encrypted write finishes.
const shared = new WeakMap<
  NonNullable<typeof displayStore>,
  Map<
    string,
    {
      generation: string;
      entries: Promise<Map<string, string>>;
    }
  >
>();
async function indexFor(id: string) {
  const store = displayStore;
  if (!store) return new Map<string, string>();
  const machines =
    shared.get(store) ??
    new Map<string, { generation: string; entries: Promise<Map<string, string>> }>();
  shared.set(store, machines);
  const generation = store.generation(id);
  const previous = machines.get(id);
  if (previous?.generation === generation) return previous.entries;
  const entries = store
    .read(id, metadata)
    .then((raw) => new Map<string, string>(raw ? JSON.parse(raw) : []))
    .catch(() => {
      failures();
      return new Map<string, string>();
    });
  machines.set(id, { generation, entries });
  return entries;
}

export async function openArtifactCache(id: string): Promise<ArtifactCache> {
  const store = displayStore;
  const generation = store?.generation(id);
  const artifactEpoch = artifactEpochs.get(id);
  const base = ARTIFACT_PREFIX + ":" + id + ":text:";
  let closed = false;
  const current = () => !closed && displayStore === store && store?.generation(id) === generation &&
    artifactEpochs.get(id) === artifactEpoch;
  const entries = await indexFor(id);
  const texts = new Map<string, string>();
  let scheduled = false;
  function saveIndex() {
    if (scheduled || !current()) return;
    scheduled = true;
    // One encrypted write for a list reconciliation, even when it evicts many old versions.
    queueMicrotask(() => {
      scheduled = false;
      if (current()) void store?.write(id, metadata, JSON.stringify([...entries])).catch(failures);
    });
  }
  function forget(key: string) {
    if (!current()) return;
    if (key.startsWith(base)) {
      texts.delete(key);
      store?.remove(id, key);
    } else {
      entries.delete(key);
      saveIndex();
    }
  }
  const cache = createArtifactCache(
    {
      getStringSync(key) {
        if (!current()) return null;
        const value = (key.startsWith(base) ? texts : entries).get(key);
        if (!value) return null;
        const record = JSON.parse(value);
        if ("savedAtMs" in record && Date.now() - record.savedAtMs >= DISPLAY_TTL) return null;
        return value;
      },
      setStringSync(key, value) {
        if (!current()) return;
        if (key.startsWith(base)) {
          texts.set(key, value);
          void store?.write(id, key, value).catch(failures);
        } else {
          entries.set(key, value);
          saveIndex();
        }
      },
      deleteKeySync: forget,
      clearAllSync: () => {
        throw new Error("Only scoped eviction is allowed");
      },
    },
    id,
  );
  return {
    ...cache,
    current,
    async warmText(artifact, version, sha) {
      const key = base + artifact + ":" + version + ":" + sha;
      if (texts.has(key) || !current()) return;
      const value = await store?.read(id, key).catch(failures);
      if (current() && value && !texts.has(key)) texts.set(key, value);
    },
    clear() {
      if (!current()) return;
      try {
        cache.clear();
      } finally {
        closed = true;
        entries.clear();
        artifactEpochs.set(id, (artifactEpoch ?? 0) + 1);
        if (store) {
          shared.get(store)?.delete(id);
          store.remove(id, metadata);
        }
        for (const notify of listeners) notify();
      }
    },
  };
}

export function useArtifactCache(id: string) {
  const generation = useDisplayGeneration(id);
  const deniedAt = useSyncExternalStore(subscribe, () => artifactEpochs.get(id));
  const [loaded, setLoaded] = useState<{
    id: string;
    generation: string;
    cache: ArtifactCache;
    openedAt: number | undefined;
  } | null>(null);
  // oxlint-disable-next-line goat/react-effect-budget -- Read encrypted, pairing-bound metadata on entry and after invalidation.
  useEffect(() => {
    let active = true;
    const openedAt = artifactEpochs.get(id);
    void openArtifactCache(id).then((cache) => {
      if (active) setLoaded({ id, generation, cache, openedAt });
    });
    return () => {
      active = false;
    };
  }, [id, generation]);
  if (loaded?.id !== id || loaded.generation !== generation) return null;
  return loaded.openedAt === deniedAt ? loaded.cache : "denied";
}
