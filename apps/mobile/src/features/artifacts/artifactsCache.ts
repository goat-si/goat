import { utf8ByteLength } from "@goat2/client";

import type { HotShellKvStore } from "../../persistence/hot-shell-store";
import type { ArtifactDetail, ArtifactRecord } from "./artifactsModel";

// Offline copies of what this phone already read from a machine, in the hot-shell key-value store.
// Versions are immutable, so a text is keyed by artifact, version id and content hash and never goes
// stale; only its lifetime in the cache is bounded. Shown offline with a "Cached copy" badge. A live list
// read to its last page that leaves an artifact out (deleted on the machine) drops its cached versions and texts.

export const ARTIFACT_PREFIX = "artifacts:v1";
/** Texts kept per machine; the least recently read go first. */
export const ARTIFACT_CACHE_MAX_TEXTS = 16;
/** Largest text kept (the host caps a version at 1 MiB; a larger one is read live). */
export const ARTIFACT_CACHE_MAX_TEXT_BYTES = 512 * 1024;
/**
 * Stored size of every cached text of one machine together. They live in goat-hot-shell.db,
 * which a startup reads synchronously; 40 texts of up to 1 MiB per machine had no total bound.
 */
export const ARTIFACT_CACHE_MAX_TOTAL_TEXT_BYTES = 1024 * 1024;
/** Artifact details kept per machine; the least recently written go first. */
export const ARTIFACT_CACHE_MAX_DETAILS = 32;

export interface Cached<T> {
  readonly value: T;
  readonly savedAtMs: number;
}

interface TextIndex {
  readonly keys: ReadonlyArray<string>;
  /** UTF-8 size of each key's value, in the same order (missing in indexes of older versions). */
  readonly sizes?: ReadonlyArray<number>;
}

function parse<T>(raw: string | null): T | null {
  if (raw === null) return null;
  try {
    return JSON.parse(raw) as T;
  } catch {
    return null;
  }
}

export interface ArtifactCache {
  readonly warmText?: (id: string, version: string, sha: string) => Promise<void>;
  readonly current?: () => boolean;
  readonly remove: (artifactId: string) => void;
  readonly clear: () => void;
  readonly readList: () => Cached<ReadonlyArray<ArtifactRecord>> | null;
  /** `complete`: the list holds every artifact on the machine, so cached copies of the others can go. */
  readonly writeList: (
    list: ReadonlyArray<ArtifactRecord>,
    now: number,
    options?: { readonly complete: boolean },
  ) => void;
  readonly readDetail: (artifactId: string) => Cached<ArtifactDetail> | null;
  readonly writeDetail: (detail: ArtifactDetail, now: number) => void;
  readonly readText: (artifactId: string, versionId: string, sha: string) => Cached<string> | null;
  readonly writeText: (artifactId: string, versionId: string, sha: string, text: string, now: number) => void;
  /** Ids of artifacts whose cached versions include a pinned one. */
  readonly pinnedIds: (list: ReadonlyArray<ArtifactRecord>) => ReadonlySet<string>;
}

export function createArtifactCache(kv: HotShellKvStore, environmentId: string): ArtifactCache {
  const base = ARTIFACT_PREFIX + ":" + environmentId;
  const listKey = base + ":list";
  const detailKey = (id: string) => base + ":detail:" + id;
  const textKey = (id: string, versionId: string, sha: string) => base + ":text:" + id + ":" + versionId + ":" + sha;
  const indexKey = base + ":text-index";
  // `<base>:text:<artifactId>:<versionId>:<sha>`: the artifact id is what lies between the prefix and the last two parts.
  const textKeyArtifactId = (key: string): string | null => {
    const prefix = base + ":text:";
    if (!key.startsWith(prefix)) return null;
    const shaAt = key.lastIndexOf(":");
    const versionAt = key.lastIndexOf(":", shaAt - 1);
    return versionAt < prefix.length ? null : key.slice(prefix.length, versionAt);
  };
  let closed = false;
  const safe = (fn: () => void) => {
    if (closed) return;
    try {
      fn();
    } catch {
      // A full or unavailable store only loses the offline copy; the live view is unaffected.
    }
  };
  // An index from an older version has no sizes: count each such text at the largest size.
  const readTextIndex = (): Array<{ key: string; size: number }> => {
    const index = parse<TextIndex>(kv.getStringSync(indexKey));
    return (index?.keys ?? []).map((key, position) => ({
      key,
      size: index?.sizes?.[position] ?? ARTIFACT_CACHE_MAX_TEXT_BYTES,
    }));
  };
  const writeTextIndex = (entries: ReadonlyArray<{ key: string; size: number }>) =>
    kv.setStringSync(
      indexKey,
      JSON.stringify({ keys: entries.map((entry) => entry.key), sizes: entries.map((entry) => entry.size) }),
    );
  const read = <T>(key: string): Cached<T> | null => {
    if (closed) return null;
    try {
      return parse<Cached<T>>(kv.getStringSync(key));
    } catch {
      return null;
    }
  };
  const cache: ArtifactCache = {
    remove: (id) => safe(() => {
      kv.deleteKeySync(detailKey(id));
      const entries = readTextIndex();
      const kept = entries.filter(({ key }) => {
        if (textKeyArtifactId(key) !== id) return true;
        kv.deleteKeySync(key);
        return false;
      });
      if (kept.length !== entries.length) writeTextIndex(kept);
      const listed = cache.readList();
      if (listed !== null) kv.setStringSync(listKey, JSON.stringify({
        ...listed, value: listed.value.filter((item) => item.artifactId !== id),
      }));
    }),
    clear: () => {
      closed = true;
      const keys = parse<TextIndex>(kv.getStringSync(indexKey))?.keys ?? [];
      for (const key of keys) if (textKeyArtifactId(key) !== null) kv.deleteKeySync(key);
      for (const id of parse<string[]>(kv.getStringSync(base + ":details")) ?? []) kv.deleteKeySync(detailKey(id));
      kv.deleteKeySync(base + ":details");
      kv.deleteKeySync(indexKey);
      kv.deleteKeySync(listKey);
    },
    readList: () => read<ReadonlyArray<ArtifactRecord>>(listKey),
    writeList: (list, now, options) =>
      safe(() => {
        const listed = new Set(list.map((record) => record.artifactId));
        const unlisted = (read<ReadonlyArray<ArtifactRecord>>(listKey)?.value ?? []).filter(
          (record) => !listed.has(record.artifactId),
        );
        const complete = options?.complete === true;
        // A list cut at the page cap leaves out artifacts that still exist: it removes nothing and keeps them listed
        // after what it returned, so their copies stay reachable offline and a later complete read can still drop them.
        const stored = complete ? list : [...list, ...unlisted];
        kv.setStringSync(listKey, JSON.stringify({ value: stored, savedAtMs: now }));
        if (!complete) return;
        const gone = new Set(unlisted.map((record) => record.artifactId));
        if (gone.size === 0) return;
        for (const id of gone) kv.deleteKeySync(detailKey(id));
        const index = readTextIndex();
        const kept = index.filter(({ key }) => {
          const id = textKeyArtifactId(key);
          if (id === null || !gone.has(id)) return true;
          kv.deleteKeySync(key);
          return false;
        });
        if (kept.length !== index.length) writeTextIndex(kept);
      }),
    readDetail: (id) => read<ArtifactDetail>(detailKey(id)),
    writeDetail: (detail, now) =>
      safe(() => {
        const id = detail.artifact.artifactId;
        const known = parse<string[]>(kv.getStringSync(base + ":details")) ?? [];
        // Most recently written last; the oldest go past ARTIFACT_CACHE_MAX_DETAILS.
        const keys = [...known.filter((key) => key !== id), id];
        const evicted = keys.slice(0, Math.max(0, keys.length - ARTIFACT_CACHE_MAX_DETAILS));
        for (const old of evicted) kv.deleteKeySync(detailKey(old));
        const kept = keys.slice(evicted.length);
        if (kept.length !== known.length || known[known.length - 1] !== id) {
          kv.setStringSync(base + ":details", JSON.stringify(kept));
        }
        kv.setStringSync(detailKey(id), JSON.stringify({ value: detail, savedAtMs: now }));
      }),
    readText: (id, versionId, sha) => read<string>(textKey(id, versionId, sha)),
    writeText: (id, versionId, sha, text, now) =>
      safe(() => {
        // UTF-8 takes at least one byte per UTF-16 unit: a longer text is rejected unread.
        if (text.length > ARTIFACT_CACHE_MAX_TEXT_BYTES) return;
        const key = textKey(id, versionId, sha);
        // The limit holds for what is stored: escaping (newlines, quotes) can double a text.
        const stored = JSON.stringify({ value: text, savedAtMs: now });
        const storedBytes = utf8ByteLength(stored, ARTIFACT_CACHE_MAX_TEXT_BYTES);
        if (storedBytes > ARTIFACT_CACHE_MAX_TEXT_BYTES) return;
        const entries = readTextIndex().filter((entry) => entry.key !== key);
        entries.push({ key, size: storedBytes });
        let total = entries.reduce((sum, entry) => sum + entry.size, 0);
        let drop = 0;
        // Oldest first; the text being written always stays.
        while (
          drop < entries.length - 1 &&
          (entries.length - drop > ARTIFACT_CACHE_MAX_TEXTS || total > ARTIFACT_CACHE_MAX_TOTAL_TEXT_BYTES)
        ) {
          kv.deleteKeySync(entries[drop]!.key);
          total -= entries[drop]!.size;
          drop += 1;
        }
        kv.setStringSync(key, stored);
        writeTextIndex(entries.slice(drop));
      }),
    pinnedIds: (list) => {
      const ids = new Set<string>();
      for (const record of list) {
        const detail = read<ArtifactDetail>(detailKey(record.artifactId));
        if (detail?.value.versions.some((v) => v.pinned)) ids.add(record.artifactId);
      }
      return ids;
    },
  };
  return cache;
}

