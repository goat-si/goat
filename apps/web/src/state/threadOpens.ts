// GOAT 2 seam (Search Web Parity): persists v1 thread open frecency & palette query picks
// (`opens: { openedAt, score, picks }`) in localStorage as a bounded LRU so CommandPalette's
// paletteSearch.ts frecency and query-pick learning survive reloads.
import type { OrchestrationV2ThreadOpens } from "@goat2/contracts";
import { pickedQuery, recordThreadOpen } from "@goat2/client/runtime/shared/paletteRanking";

export const THREAD_OPENS_STORAGE_KEY = "goat2.threadOpens.v1";
export const MAX_THREAD_OPENS_ENTRIES = 500;
const MAX_PICKS = 3;

let loaded = false;
let version = 0;
const entries = new Map<string, OrchestrationV2ThreadOpens>();
const listeners = new Set<() => void>();

function emit(): void {
  version += 1;
  for (const listener of listeners) listener();
}

function getStorage(): Storage | null {
  try {
    if (typeof window === "undefined") return null;
    return window.localStorage ?? null;
  } catch {
    return null;
  }
}

function sanitizeOpens(raw: unknown): OrchestrationV2ThreadOpens | null {
  if (!raw || typeof raw !== "object") return null;
  const obj = raw as Record<string, unknown>;
  const openedAt = obj.openedAt;
  const score = obj.score;
  if (
    typeof openedAt !== "number" ||
    !Number.isFinite(openedAt) ||
    typeof score !== "number" ||
    !Number.isFinite(score) ||
    score < 0
  ) {
    return null;
  }
  const rawPicks = Array.isArray(obj.picks) ? obj.picks : [];
  const picks: Array<{ readonly query: string; readonly at: number }> = [];
  for (const candidate of rawPicks) {
    if (picks.length >= MAX_PICKS) break;
    if (!candidate || typeof candidate !== "object") continue;
    const item = candidate as Record<string, unknown>;
    if (typeof item.query !== "string" || typeof item.at !== "number" || !Number.isFinite(item.at)) {
      continue;
    }
    const query = pickedQuery(item.query);
    if (!query) continue;
    picks.push({ query, at: item.at });
  }
  return { openedAt, score, picks };
}

function trimToLimit(): void {
  while (entries.size > MAX_THREAD_OPENS_ENTRIES) {
    const oldest = entries.keys().next().value;
    if (oldest === undefined) break;
    entries.delete(oldest);
  }
}

function ensureLoaded(): void {
  if (loaded) return;
  loaded = true;
  const storage = getStorage();
  if (!storage) return;
  try {
    const raw = storage.getItem(THREAD_OPENS_STORAGE_KEY);
    if (!raw) return;
    const parsed: unknown = JSON.parse(raw);
    if (!parsed || typeof parsed !== "object" || Array.isArray(parsed)) return;
    for (const [threadId, value] of Object.entries(parsed as Record<string, unknown>)) {
      if (!threadId) continue;
      const sanitized = sanitizeOpens(value);
      if (sanitized !== null) entries.set(threadId, sanitized);
    }
    trimToLimit();
  } catch {
    // Ignore corrupt JSON or storage access errors.
  }
}

function persist(): void {
  const storage = getStorage();
  if (!storage) return;
  try {
    storage.setItem(THREAD_OPENS_STORAGE_KEY, JSON.stringify(Object.fromEntries(entries)));
  } catch {
    // Ignore quota / privacy mode write errors.
  }
}

/** Reads persisted open stats for `threadId`, or null when never recorded. */
export function readLocalThreadOpens(threadId: string): OrchestrationV2ThreadOpens | null {
  ensureLoaded();
  return entries.get(threadId) ?? null;
}

/** Records a thread open (and optional palette search query pick) with v1 frecency decay & bounded LRU persistence. */
export function recordLocalThreadOpen(
  threadId: string,
  at: number = Date.now(),
  searchQuery?: string,
): OrchestrationV2ThreadOpens {
  ensureLoaded();
  const previous = entries.get(threadId) ?? null;
  const next = recordThreadOpen(previous, at, searchQuery);
  entries.delete(threadId);
  entries.set(threadId, next);
  trimToLimit();
  persist();
  emit();
  return next;
}

export function subscribeThreadOpens(listener: () => void): () => void {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
}

export function readThreadOpensVersion(): number {
  return version;
}

/** Simulates a full page reload in unit tests by dropping in-memory state without clearing localStorage. */
export function resetThreadOpensMemoryForTests(): void {
  entries.clear();
  loaded = false;
  emit();
}

/** Clears both in-memory state and persisted localStorage entries for test isolation. */
export function clearThreadOpensForTests(): void {
  entries.clear();
  loaded = false;
  const storage = getStorage();
  try {
    storage?.removeItem(THREAD_OPENS_STORAGE_KEY);
  } catch {
    // Ignore storage errors in tests.
  }
  emit();
}
