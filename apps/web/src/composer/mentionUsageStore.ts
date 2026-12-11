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
// Two tabs can race only while one's write is fresh: another tab that read storage before this write and
// writes after it drops the pick. Past this window a snapshot without the pick means the other tab saw it
// and pruned it on purpose, so this tab lets it go.
const OWN_PICK_CONFIRM_WINDOW_MS = 10_000;

interface StoredItemUsage {
  readonly pickTimestamps: ReadonlyArray<number>;
  readonly lastUsedAt: number;
  readonly latches: Readonly<Record<string, MentionLatchRecord>>;
}

type StoredUsageMap = Record<string, StoredItemUsage>;

let memoryCache: StoredUsageMap | null = null;
// Entries this tab wrote that no later storage event has shown back yet. Only these are merged into
// another tab's snapshot, so a tab that merely read the store never writes on a storage event and
// never brings back entries another tab pruned.
let ownUnconfirmed: StoredUsageMap = {};
// When this tab wrote each unconfirmed entry (wall clock), for OWN_PICK_CONFIRM_WINDOW_MS.
let ownWrittenAt: Record<string, number> = {};
let storageListenerAttached = false;
let pendingWrite = false;
let pendingMergeTime = 0;
let idleHandle: number | undefined;
let timerHandle: ReturnType<typeof setTimeout> | undefined;

function cancelScheduledWrite(): void {
  if (timerHandle !== undefined) clearTimeout(timerHandle);
  if (idleHandle !== undefined && typeof window.cancelIdleCallback === "function") window.cancelIdleCallback(idleHandle);
  timerHandle = undefined;
  idleHandle = undefined;
}

function scheduleWrite(): void {
  if (pendingWrite) return;
  pendingWrite = true;
  if (typeof window !== "undefined" && typeof window.requestIdleCallback === "function") {
    idleHandle = window.requestIdleCallback(flushMentionUsageWrites, { timeout: 1000 });
  } else {
    timerHandle = setTimeout(flushMentionUsageWrites, 1000);
  }
}

export function flushMentionUsageWrites(): void {
  if (!pendingWrite) return;
  cancelScheduledWrite();
  pendingWrite = false;
  const merged = mergeUsageMaps(ownUnconfirmed, readFreshStorage(), pendingMergeTime);
  const ids = Object.keys(merged);
  if (ids.length > MAX_STORED_ITEMS) {
    ids.sort((a, b) => (merged[a]?.lastUsedAt ?? 0) - (merged[b]?.lastUsedAt ?? 0));
    for (const id of ids.slice(0, ids.length - MAX_STORED_ITEMS)) {
      delete merged[id];
      delete ownUnconfirmed[id];
      delete ownWrittenAt[id];
    }
  }
  memoryCache = merged;
  if (persist(merged)) {
    for (const id of Object.keys(ownUnconfirmed)) ownWrittenAt[id] = Date.now();
  }
  notify();
}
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

function storageAvailable(): boolean {
  return typeof window !== "undefined" && !!window.localStorage;
}

function readFreshStorage(): StoredUsageMap {
  if (!storageAvailable()) return {};
  try {
    return parseStoredUsage(window.localStorage.getItem(STORAGE_KEY));
  } catch {
    return {};
  }
}

function persist(map: StoredUsageMap): boolean {
  if (!storageAvailable()) return false;
  try {
    window.localStorage.setItem(STORAGE_KEY, JSON.stringify(map));
    return true;
  } catch {
    // Quota exceeded or restricted storage — keep the in-memory cache working.
    return false;
  }
}

/**
 * Drops own picks the external snapshot already holds, and those written longer ago than the race window;
 * returns whether any own pick is still missing.
 */
function settleOwnUnconfirmed(external: StoredUsageMap): boolean {
  const now = Date.now();
  for (const [id, own] of Object.entries(ownUnconfirmed)) {
    const ext = external[id];
    const held = ext !== undefined && own.pickTimestamps.every((ts) => ext.pickTimestamps.includes(ts));
    const expired = !pendingWrite && now - (ownWrittenAt[id] ?? 0) > OWN_PICK_CONFIRM_WINDOW_MS;
    if (held || expired) {
      delete ownUnconfirmed[id];
      delete ownWrittenAt[id];
    }
  }
  return Object.keys(ownUnconfirmed).length > 0;
}

function ensureStorageListener(): void {
  if (storageListenerAttached || typeof window === "undefined") return;
  storageListenerAttached = true;
  window.addEventListener("pagehide", flushMentionUsageWrites);
  document.addEventListener("visibilitychange", () => {
    if (document.visibilityState === "hidden") flushMentionUsageWrites();
  });
  window.addEventListener("storage", (event: StorageEvent) => {
    if (event.key !== null && event.key !== STORAGE_KEY) return;
    if (event.key === null || event.newValue === null) {
      memoryCache = pendingWrite ? { ...ownUnconfirmed } : {};
      if (!pendingWrite) {
        ownUnconfirmed = {};
        ownWrittenAt = {};
      }
    } else {
      const external = readFreshStorage();
      if (settleOwnUnconfirmed(external)) {
        // The other tab's snapshot missed a pick this tab made (a race between two writers): restore only those.
        const merged = mergeUsageMaps(ownUnconfirmed, external, Date.now());
        memoryCache = merged;
        if (!pendingWrite) persist(merged);
      } else {
        memoryCache = external;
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
 * Starts from fresh localStorage plus this tab's own unconfirmed picks, so competing tabs do not clobber
 * each other and entries another tab pruned are not written back from a stale cache.
 * Updates frecency pick history and query latch (`u = min(10, 0.9 * decayed_u + 1)`).
 */
export function recordMentionPick(
  itemId: string,
  rawQuery: string,
  now = Date.now(),
): void {
  if (!itemId) return;
  ensureStorageListener();
  if (!pendingWrite) settleOwnUnconfirmed({});
  const current = { ...readStorage() };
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
      delete ownUnconfirmed[dropId];
      delete ownWrittenAt[dropId];
    }
  }

  memoryCache = current;
  const written = current[itemId];
  if (written) {
    ownUnconfirmed[itemId] = written;
    ownWrittenAt[itemId] = Date.now();
  }
  pendingMergeTime = now;
  scheduleWrite();
  notify();
}

/** `keepStorage` simulates a freshly loaded tab: memory is dropped and reloaded from localStorage on next read. */
export function __resetMentionUsageStoreForTests(options?: { readonly keepStorage?: boolean }): void {
  cancelScheduledWrite();
  pendingWrite = false;
  memoryCache = options?.keepStorage ? null : {};
  ownUnconfirmed = {};
  ownWrittenAt = {};
  if (!options?.keepStorage && typeof window !== "undefined" && window.localStorage) {
    try {
      window.localStorage.removeItem(STORAGE_KEY);
    } catch {
      // ignore
    }
  }
  notify();
}
