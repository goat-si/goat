// Client-side localStorage persistence for composer mention/skill pick frecency & query latches.
// Merges seamlessly with host-provided `usage` metadata so day-1 learning is immediate.
import type { MentionLatchRecord, MentionUsageMetadata } from "./composerCatalogTypes.ts";
import { LATCH_DECAY_PER_DAY, normalizeQueryForLatch } from "./mentionRanking.ts";

const STORAGE_KEY = "goat2.composer.mentionUsage.v1";
const MS_PER_DAY = 86_400_000;
const MAX_STORED_ITEMS = 400;
const MAX_PICKS_PER_ITEM = 24;
const MAX_LATCHES_PER_ITEM = 16;
const PRUNE_AGE_DAYS = 180;

interface StoredItemUsage {
  readonly pickTimestamps: ReadonlyArray<number>;
  readonly lastUsedAt: number;
  readonly latches: Readonly<Record<string, MentionLatchRecord>>;
}

type StoredUsageMap = Record<string, StoredItemUsage>;

let memoryCache: StoredUsageMap | null = null;
let storageListenerAttached = false;
const listeners = new Set<() => void>();

function notify(): void {
  for (const listener of Array.from(listeners)) {
    listener();
  }
}

function parseStoredUsage(raw: string | null): StoredUsageMap {
  if (!raw) return {};
  try {
    const parsed: unknown = JSON.parse(raw);
    if (!parsed || typeof parsed !== "object" || Array.isArray(parsed)) return {};
    const sanitized: StoredUsageMap = {};
    for (const [id, entry] of Object.entries(parsed as Record<string, unknown>)) {
      if (!entry || typeof entry !== "object" || Array.isArray(entry)) continue;
      const obj = entry as Record<string, unknown>;
      const picks = Array.isArray(obj.pickTimestamps)
        ? obj.pickTimestamps.filter((v): v is number => typeof v === "number" && Number.isFinite(v))
        : [];
      const lastUsedAt =
        typeof obj.lastUsedAt === "number" && Number.isFinite(obj.lastUsedAt)
          ? obj.lastUsedAt
          : (picks.at(-1) ?? 0);
      const latches: Record<string, MentionLatchRecord> = {};
      if (obj.latches && typeof obj.latches === "object" && !Array.isArray(obj.latches)) {
        for (const [q, rec] of Object.entries(obj.latches as Record<string, unknown>)) {
          if (!rec || typeof rec !== "object" || Array.isArray(rec)) continue;
          const r = rec as Record<string, unknown>;
          if (
            typeof r.u === "number" &&
            Number.isFinite(r.u) &&
            typeof r.updatedAt === "number" &&
            Number.isFinite(r.updatedAt)
          ) {
            latches[q] = { u: r.u, updatedAt: r.updatedAt };
          }
        }
      }
      sanitized[id] = { pickTimestamps: picks, lastUsedAt, latches };
    }
    return sanitized;
  } catch {
    return {};
  }
}

function readFreshStorage(): StoredUsageMap {
  if (typeof window === "undefined" || !window.localStorage) return {};
  try {
    return parseStoredUsage(window.localStorage.getItem(STORAGE_KEY));
  } catch {
    return {};
  }
}

function ensureStorageListener(): void {
  if (storageListenerAttached || typeof window === "undefined") return;
  storageListenerAttached = true;
  window.addEventListener("storage", (event: StorageEvent) => {
    if (event.key !== null && event.key !== STORAGE_KEY) return;
    if (event.key === null || event.newValue === null) {
      memoryCache = {};
    } else {
      const external = readFreshStorage();
      const merged = memoryCache ? mergeUsageMaps(memoryCache, external, Date.now()) : external;
      memoryCache = merged;
      if (JSON.stringify(merged) !== JSON.stringify(external)) {
        try {
          window.localStorage.setItem(STORAGE_KEY, JSON.stringify(merged));
        } catch {
          // Quota exceeded or restricted storage — keep merged in-memory cache working.
        }
      }
    }
    notify();
  });
}

function mergeUsageEntries(
  local: StoredItemUsage,
  external: StoredItemUsage,
  cutoff: number,
): StoredItemUsage {
  const picks = [...new Set([...external.pickTimestamps, ...local.pickTimestamps])]
    .filter((ts) => ts >= cutoff)
    .sort((a, b) => a - b)
    .slice(-MAX_PICKS_PER_ITEM);
  const latches: Record<string, MentionLatchRecord> = { ...external.latches };
  for (const [query, rec] of Object.entries(local.latches)) {
    const prev = latches[query];
    if (!prev || rec.updatedAt >= prev.updatedAt) {
      latches[query] = rec;
    }
  }
  const latchKeys = Object.keys(latches);
  if (latchKeys.length > MAX_LATCHES_PER_ITEM) {
    latchKeys.sort((a, b) => (latches[a]?.updatedAt ?? 0) - (latches[b]?.updatedAt ?? 0));
    for (const oldestKey of latchKeys.slice(0, latchKeys.length - MAX_LATCHES_PER_ITEM)) {
      delete latches[oldestKey];
    }
  }
  return {
    pickTimestamps: picks,
    lastUsedAt: Math.max(local.lastUsedAt, external.lastUsedAt, picks.at(-1) ?? 0),
    latches,
  };
}

function mergeUsageMaps(local: StoredUsageMap, external: StoredUsageMap, now: number): StoredUsageMap {
  const cutoff = now - PRUNE_AGE_DAYS * MS_PER_DAY;
  const merged: StoredUsageMap = { ...external };
  for (const [id, entry] of Object.entries(local)) {
    const ext = merged[id];
    merged[id] = ext ? mergeUsageEntries(entry, ext, cutoff) : entry;
  }
  return merged;
}

function readStorage(): StoredUsageMap {
  ensureStorageListener();
  if (memoryCache !== null) return memoryCache;
  memoryCache = readFreshStorage();
  return memoryCache;
}

function writeStorage(next: StoredUsageMap): void {
  ensureStorageListener();
  memoryCache = next;
  if (typeof window !== "undefined" && window.localStorage) {
    try {
      window.localStorage.setItem(STORAGE_KEY, JSON.stringify(next));
    } catch {
      // Quota exceeded or restricted storage — keep in-memory cache working.
    }
  }
  notify();
}

export function subscribeMentionUsageStore(listener: () => void): () => void {
  ensureStorageListener();
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
}

export function getMentionUsage(itemId: string): MentionUsageMetadata | undefined {
  const map = readStorage();
  const entry = map[itemId];
  if (!entry) return undefined;
  return {
    pickTimestamps: entry.pickTimestamps,
    lastUsedAt: entry.lastUsedAt,
    latches: entry.latches,
  };
}

export function getAllMentionUsage(): Readonly<Record<string, MentionUsageMetadata>> {
  return readStorage();
}

/**
 * Records a user picking `itemId` while searching `rawQuery`.
 * Merges with fresh localStorage before persisting so competing tabs do not clobber each other.
 * Updates frecency pick history and query latch (`u = min(10, 0.9 * decayed_u + 1)`).
 */
export function recordMentionPick(
  itemId: string,
  rawQuery: string,
  now = Date.now(),
): void {
  if (!itemId) return;
  const current = mergeUsageMaps(readStorage(), readFreshStorage(), now);
  const prev = current[itemId];
  const cutoff = now - PRUNE_AGE_DAYS * MS_PER_DAY;
  const prevPicks = (prev?.pickTimestamps ?? []).filter((ts) => ts >= cutoff);
  const nextPicks = [...prevPicks, now].slice(-MAX_PICKS_PER_ITEM);

  const nextLatches: Record<string, MentionLatchRecord> = { ...prev?.latches };
  const foldedQuery = normalizeQueryForLatch(rawQuery);
  if (foldedQuery.length > 0) {
    const existing = nextLatches[foldedQuery];
    let decayedU = 0;
    if (existing && existing.u > 0) {
      const ageDays = Math.max(0, (now - existing.updatedAt) / MS_PER_DAY);
      decayedU = existing.u * Math.pow(LATCH_DECAY_PER_DAY, ageDays);
    }
    const nextU = Math.min(10, 0.9 * decayedU + 1);
    nextLatches[foldedQuery] = { u: nextU, updatedAt: now };

    const latchKeys = Object.keys(nextLatches);
    if (latchKeys.length > MAX_LATCHES_PER_ITEM) {
      latchKeys.sort(
        (a, b) => (nextLatches[a]?.updatedAt ?? 0) - (nextLatches[b]?.updatedAt ?? 0),
      );
      for (const oldestKey of latchKeys.slice(0, latchKeys.length - MAX_LATCHES_PER_ITEM)) {
        delete nextLatches[oldestKey];
      }
    }
  }

  current[itemId] = {
    pickTimestamps: nextPicks,
    lastUsedAt: now,
    latches: nextLatches,
  };

  // Prune least-recently-used items if over global cap.
  const allIds = Object.keys(current);
  if (allIds.length > MAX_STORED_ITEMS) {
    allIds.sort((a, b) => (current[a]?.lastUsedAt ?? 0) - (current[b]?.lastUsedAt ?? 0));
    for (const dropId of allIds.slice(0, allIds.length - MAX_STORED_ITEMS)) {
      delete current[dropId];
    }
  }

  writeStorage(current);
}

export function __resetMentionUsageStoreForTests(): void {
  memoryCache = {};
  if (typeof window !== "undefined" && window.localStorage) {
    try {
      window.localStorage.removeItem(STORAGE_KEY);
    } catch {
      // ignore
    }
  }
  notify();
}
