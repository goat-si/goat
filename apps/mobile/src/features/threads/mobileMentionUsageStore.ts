import { useSyncExternalStore } from "react";
import { defaultHotShellKvStore, type HotShellKvStore } from "../../persistence/hot-shell-store";

const STORAGE_KEY = "goat2.composer.mentionUsage.v1";
const MS_PER_DAY = 86_400_000;
const MAX_STORED_ITEMS = 400;
const MAX_PICKS_PER_ITEM = 24;
const MAX_LATCHES_PER_ITEM = 16;
const PRUNE_AGE_DAYS = 180;
const LATIN_COMBINING_MARKS = /[\u0300-\u036f]/g;

export const MOBILE_MAX_LATCH_QUERY_LENGTH = 32;
export const MOBILE_LATCH_DECAY_PER_DAY = 0.975;
export const MOBILE_LATCH_MIN_TEXT_MATCH = 0.5;
export const MOBILE_MAX_LATCH_BONUS = 25;

export type MobileUsageRankKind = "capability" | "skill" | "app" | "thread" | "file" | "model";

export const MOBILE_FRECENCY_HALF_LIFE_DAYS: Readonly<Record<MobileUsageRankKind, number>> = {
  capability: 30,
  skill: 30,
  app: 7,
  thread: 3,
  file: 14,
  model: 14,
};

export interface MobileMentionLatchRecord {
  readonly u: number;
  readonly updatedAt: number;
}

export interface MobileMentionUsageRecord {
  readonly pickTimestamps: ReadonlyArray<number>;
  readonly lastUsedAt: number;
  readonly latches: Readonly<Record<string, MobileMentionLatchRecord>>;
}

type StoredUsageMap = Record<string, MobileMentionUsageRecord>;

let memoryCache: StoredUsageMap | null = null;
let storeVersion = 0;
const listeners = new Set<() => void>();

function notify(): void {
  storeVersion += 1;
  for (const listener of listeners) {
    listener();
  }
}

export function normalizeMobileLatchQuery(query: string): string {
  if (!query) return "";
  return query
    .normalize("NFKD")
    .replace(LATIN_COMBINING_MARKS, "")
    .normalize("NFC")
    .toLowerCase()
    .replace(/\s+/g, " ")
    .trim()
    .slice(0, MOBILE_MAX_LATCH_QUERY_LENGTH);
}

function parseStoredUsageMap(raw: string | null): StoredUsageMap {
  if (!raw) return {};
  try {
    const parsed: unknown = JSON.parse(raw);
    if (!parsed || typeof parsed !== "object" || Array.isArray(parsed)) {
      return {};
    }
    const sanitized: StoredUsageMap = {};
    for (const [id, entry] of Object.entries(parsed as Record<string, unknown>)) {
      if (!entry || typeof entry !== "object" || Array.isArray(entry)) continue;
      const obj = entry as Record<string, unknown>;
      const picks = Array.isArray(obj.pickTimestamps)
        ? obj.pickTimestamps.filter(
            (value): value is number => typeof value === "number" && Number.isFinite(value),
          )
        : [];
      const lastUsedAt =
        typeof obj.lastUsedAt === "number" && Number.isFinite(obj.lastUsedAt)
          ? obj.lastUsedAt
          : (picks.at(-1) ?? 0);
      const latches: Record<string, MobileMentionLatchRecord> = {};
      if (obj.latches && typeof obj.latches === "object" && !Array.isArray(obj.latches)) {
        for (const [queryKey, record] of Object.entries(obj.latches as Record<string, unknown>)) {
          if (!record || typeof record !== "object" || Array.isArray(record)) continue;
          const rec = record as Record<string, unknown>;
          if (
            typeof rec.u === "number" &&
            Number.isFinite(rec.u) &&
            typeof rec.updatedAt === "number" &&
            Number.isFinite(rec.updatedAt)
          ) {
            latches[queryKey] = { u: rec.u, updatedAt: rec.updatedAt };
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

function readStorage(kv: HotShellKvStore): StoredUsageMap {
  if (kv === defaultHotShellKvStore && memoryCache !== null) {
    return memoryCache;
  }
  let parsed: StoredUsageMap = {};
  try {
    parsed = parseStoredUsageMap(kv.getStringSync(STORAGE_KEY));
  } catch {
    parsed = {};
  }
  if (kv === defaultHotShellKvStore) {
    memoryCache = parsed;
  }
  return parsed;
}

function writeStorage(next: StoredUsageMap, kv: HotShellKvStore): void {
  if (kv === defaultHotShellKvStore) {
    memoryCache = next;
  }
  try {
    kv.setStringSync(STORAGE_KEY, JSON.stringify(next));
  } catch {
    // Keep in-memory cache working if storage is temporarily unavailable.
  }
  notify();
}

export function subscribeMobileMentionUsageStore(listener: () => void): () => void {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
}

export function useMobileMentionUsageVersion(): number {
  return useSyncExternalStore(
    subscribeMobileMentionUsageStore,
    () => storeVersion,
    () => 0,
  );
}

export function getMobileMentionUsage(
  itemId: string,
  kv: HotShellKvStore = defaultHotShellKvStore,
): MobileMentionUsageRecord | undefined {
  return readStorage(kv)[itemId];
}

/**
 * Records a user selecting `itemId` while searching `rawQuery`.
 * Updates frecency pick history and query latch (`u = min(10, 0.9 * decayed_u + 1)`),
 * matching desktop `apps/web/src/composer/mentionUsageStore.ts`.
 */
export function recordMobileMentionPick(
  itemId: string,
  rawQuery: string,
  now = Date.now(),
  kv: HotShellKvStore = defaultHotShellKvStore,
): void {
  if (!itemId) return;
  const current: StoredUsageMap = { ...readStorage(kv) };
  const prev = current[itemId];
  const cutoff = now - PRUNE_AGE_DAYS * MS_PER_DAY;
  const prevPicks = (prev?.pickTimestamps ?? []).filter((ts) => ts >= cutoff);
  const nextPicks = [...prevPicks, now].slice(-MAX_PICKS_PER_ITEM);

  const nextLatches: Record<string, MobileMentionLatchRecord> = { ...prev?.latches };
  const foldedQuery = normalizeMobileLatchQuery(rawQuery);
  if (foldedQuery.length > 0) {
    const existing = nextLatches[foldedQuery];
    let decayedU = 0;
    if (existing && existing.u > 0) {
      const ageDays = Math.max(0, (now - existing.updatedAt) / MS_PER_DAY);
      decayedU = existing.u * Math.pow(MOBILE_LATCH_DECAY_PER_DAY, ageDays);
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

  const allIds = Object.keys(current);
  if (allIds.length > MAX_STORED_ITEMS) {
    allIds.sort((a, b) => (current[a]?.lastUsedAt ?? 0) - (current[b]?.lastUsedAt ?? 0));
    for (const dropId of allIds.slice(0, allIds.length - MAX_STORED_ITEMS)) {
      delete current[dropId];
    }
  }

  writeStorage(current, kv);
}

/**
 * Computes frecency `F` in `[0, 1]`:
 * `S = sum 2^(-ageDays / halfLife[kind])`, `F = min(1, log2(1 + S) / log2(9))`.
 */
export function computeMobileFrecency(
  kind: MobileUsageRankKind,
  usage: MobileMentionUsageRecord | undefined,
  now: number,
): number {
  if (!usage || usage.pickTimestamps.length === 0) return 0;
  const halfLife = MOBILE_FRECENCY_HALF_LIFE_DAYS[kind];
  let sum = 0;
  for (const timestamp of usage.pickTimestamps) {
    const ageDays = Math.max(0, (now - timestamp) / MS_PER_DAY);
    sum += Math.pow(2, -ageDays / halfLife);
  }
  return sum > 0 ? Math.min(1, Math.log2(1 + sum) / Math.log2(9)) : 0;
}

/**
 * Computes learned query latch `L` in `[0, 25]` when `textMatch >= 0.5`.
 * Decays `u` by `0.975^days`; `L = min(25, 2.5 * u * (exact ? 2 : 1))`.
 */
export function computeMobileLatchBonus(
  rawQuery: string,
  textMatch: number,
  usage: MobileMentionUsageRecord | undefined,
  now: number,
): number {
  if (textMatch < MOBILE_LATCH_MIN_TEXT_MATCH || !usage) return 0;
  const q = normalizeMobileLatchQuery(rawQuery);
  if (!q) return 0;

  let best = 0;
  for (const [storedQuery, record] of Object.entries(usage.latches)) {
    if (!storedQuery || record.u <= 0) continue;
    const isExact = storedQuery === q;
    const isPrefixMatch = !isExact && (q.startsWith(storedQuery) || storedQuery.startsWith(q));
    if (!isExact && !isPrefixMatch) continue;
    const ageDays = Math.max(0, (now - record.updatedAt) / MS_PER_DAY);
    const decayedU = record.u * Math.pow(MOBILE_LATCH_DECAY_PER_DAY, ageDays);
    const candidateL = Math.min(MOBILE_MAX_LATCH_BONUS, 2.5 * decayedU * (isExact ? 2 : 1));
    if (candidateL > best) best = candidateL;
  }
  return best;
}

export function __reloadMobileMentionUsageStoreFromKvForTests(): void {
  memoryCache = null;
  notify();
}

export function __resetMobileMentionUsageStoreForTests(
  kv: HotShellKvStore = defaultHotShellKvStore,
): void {
  if (kv === defaultHotShellKvStore) {
    memoryCache = {};
  }
  try {
    kv.deleteKeySync(STORAGE_KEY);
  } catch {
    // ignore
  }
  notify();
}
