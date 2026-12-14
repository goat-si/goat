// Sent prompt history store and ArrowUp / ArrowDown stepping state machine.
// Adapted from GOAT v1 apps/web/src/components/chat/composerPromptHistory.ts (@916b5ccc1b2, MIT).
import { ownerStores } from "../host/secureSnapshot.ts";
import type { HostClient } from "../host/client.ts";
import type { LargePasteChip } from "./largePaste.ts";

export const COMPOSER_HISTORY_STORAGE_KEY = "goat2:composer-history:v1";
export const MAX_HISTORY_ENTRIES_PER_THREAD = 50;
export const MAX_GLOBAL_HISTORY_ENTRIES = 100;
export const MAX_HISTORY_THREADS = 40;
// Skip persisting huge pasted blobs directly in history to protect localStorage quota.
export const MAX_HISTORY_ENTRY_CHARS = 16_384;

export interface SavedHistoryDraft {
  readonly text: string;
  readonly largePastes: ReadonlyArray<LargePasteChip>;
}

export interface PromptHistoryCursor {
  readonly index: number;
  readonly recalledText: string;
  readonly savedDraft: SavedHistoryDraft;
}

export interface PromptHistoryStepResult {
  readonly cursor: PromptHistoryCursor | null;
  readonly text: string;
  readonly largePastes: ReadonlyArray<LargePasteChip>;
}

interface PersistedHistoryPayload {
  readonly version: 1;
  readonly global: string[];
  readonly byThread: Record<string, string[]>;
  readonly threadOrder: string[];
}

function getLocalStorageSafe(): Storage | null {
  try {
    if (typeof window !== "undefined" && window.localStorage) return window.localStorage;
    if (typeof localStorage !== "undefined") return localStorage;
  } catch {
    // Restricted storage environment
  }
  return null;
}

function pushBoundedUnique(list: ReadonlyArray<string>, value: string, limit: number): string[] {
  const next = list[list.length - 1] === value ? [...list] : [...list, value];
  return next.length > limit ? next.slice(next.length - limit) : next;
}

function emptyPayload(): PersistedHistoryPayload {
  return { version: 1, global: [], byThread: {}, threadOrder: [] };
}

function sanitizeStringArray(raw: unknown, limit: number): string[] {
  if (!Array.isArray(raw)) return [];
  const out: string[] = [];
  for (const item of raw) {
    if (typeof item !== "string") continue;
    const trimmed = item.trim();
    if (trimmed.length === 0) continue;
    if (out[out.length - 1] === trimmed) continue;
    out.push(trimmed);
  }
  return out.length > limit ? out.slice(out.length - limit) : out;
}

type Owner = HostClient | null;
const historyKey = (owner: Owner) => owner?.storageScope ? `goat2:composer-history:v2:${owner.storageScope}` : COMPOSER_HISTORY_STORAGE_KEY;
const historyStore = (owner: Owner) => owner?.storageScope ? ownerStores.get(owner) : getLocalStorageSafe();

function readStoredHistory(owner: Owner): PersistedHistoryPayload {
  const storage = historyStore(owner);
  if (!storage) return emptyPayload();
  try {
    const raw = storage.getItem(historyKey(owner));
    if (!raw) return emptyPayload();
    const parsed: unknown = JSON.parse(raw);
    if (typeof parsed !== "object" || parsed === null) return emptyPayload();
    const obj = parsed as Record<string, unknown>;
    const global = sanitizeStringArray(obj.global, MAX_GLOBAL_HISTORY_ENTRIES);
    const byThread: Record<string, string[]> = {};
    const rawByThread =
      typeof obj.byThread === "object" && obj.byThread !== null && !Array.isArray(obj.byThread)
        ? (obj.byThread as Record<string, unknown>)
        : {};
    for (const [key, value] of Object.entries(rawByThread)) {
      if (!key) continue;
      const entries = sanitizeStringArray(value, MAX_HISTORY_ENTRIES_PER_THREAD);
      if (entries.length > 0) byThread[key] = entries;
    }
    const rawOrder = Array.isArray(obj.threadOrder)
      ? obj.threadOrder.filter((id): id is string => typeof id === "string" && id in byThread)
      : [];
    const seen = new Set(rawOrder);
    for (const key of Object.keys(byThread)) {
      if (!seen.has(key)) rawOrder.push(key);
    }
    while (rawOrder.length > MAX_HISTORY_THREADS) {
      const evicted = rawOrder.shift();
      if (evicted) delete byThread[evicted];
    }
    return { version: 1, global, byThread, threadOrder: rawOrder };
  } catch {
    return emptyPayload();
  }
}

let cachedHistory: PersistedHistoryPayload | null = null;

const ownedHistory = new WeakMap<HostClient, PersistedHistoryPayload>();

function getHistoryState(owner: Owner): PersistedHistoryPayload {
  if (owner?.storageScope) {
    const saved = ownedHistory.get(owner);
    if (saved) return saved;
    const initial = readStoredHistory(owner);
    ownedHistory.set(owner, initial);
    return initial;
  }
  cachedHistory ??= readStoredHistory(owner);
  return cachedHistory;
}

function persistHistory(payload: PersistedHistoryPayload, owner: Owner): void {
  if (owner?.storageScope) ownedHistory.set(owner, payload);
  else cachedHistory = payload;
  const storage = historyStore(owner);
  if (!storage) return;
  try {
    storage.setItem(historyKey(owner), JSON.stringify(payload));
  } catch {
    // QuotaExceededError — keep in-memory history without crashing
  }
}

/** Records a sent prompt into both the per-thread list (if threadKey is given) and the global ring buffer. */
export function recordSentPrompt(threadKey: string | null, rawPrompt: string, owner: Owner = null): void {
  const trimmed = rawPrompt.trim();
  if (trimmed.length === 0) return;
  const entry =
    trimmed.length > MAX_HISTORY_ENTRY_CHARS
      ? trimmed.slice(0, MAX_HISTORY_ENTRY_CHARS)
      : trimmed;
  const state = getHistoryState(owner);
  const nextGlobal = pushBoundedUnique(state.global, entry, MAX_GLOBAL_HISTORY_ENTRIES);
  const nextByThread: Record<string, string[]> = { ...state.byThread };
  let nextOrder = [...state.threadOrder];

  if (threadKey) {
    nextByThread[threadKey] = pushBoundedUnique(
      nextByThread[threadKey] ?? [],
      entry,
      MAX_HISTORY_ENTRIES_PER_THREAD,
    );
    nextOrder = nextOrder.filter((id) => id !== threadKey);
    nextOrder.push(threadKey);
    while (nextOrder.length > MAX_HISTORY_THREADS) {
      const evicted = nextOrder.shift();
      if (evicted) delete nextByThread[evicted];
    }
  }

  persistHistory({ version: 1, global: nextGlobal, byThread: nextByThread, threadOrder: nextOrder }, owner);
}

/** Returns recorded sent prompts (oldest -> newest) for the given thread, or global history for a new thread. */
export function getRecordedPrompts(threadKey: string | null, owner: Owner = null): ReadonlyArray<string> {
  const state = getHistoryState(owner);
  if (threadKey) {
    return state.byThread[threadKey] ?? [];
  }
  return state.global;
}

/** Merges timeline-derived user prompts with locally recorded sent prompts, deduplicating adjacent repeats. */
export function mergePromptHistoryEntries(
  timelinePrompts: ReadonlyArray<string>,
  recordedPrompts: ReadonlyArray<string>,
): string[] {
  const merged: string[] = [];
  for (const raw of [...timelinePrompts, ...recordedPrompts]) {
    const trimmed = raw.trim();
    if (trimmed.length === 0) continue;
    if (merged[merged.length - 1] === trimmed) continue;
    merged.push(trimmed);
  }
  return merged;
}

/**
 * Steps backward (ArrowUp) or forward (ArrowDown) through sent prompt history.
 * Matches GOAT v1 composerCommandKey.ts:156-158: only enters history navigation from an empty composer
 * so ArrowUp on line 1 of an active draft never unexpectedly replaces what the user is typing.
 */
export function stepPromptHistory(input: {
  readonly direction: "backward" | "forward";
  readonly entries: ReadonlyArray<string>;
  readonly cursor: PromptHistoryCursor | null;
  readonly currentText: string;
  readonly currentLargePastes: ReadonlyArray<LargePasteChip>;
}): PromptHistoryStepResult | null {
  const { direction, entries, cursor, currentText, currentLargePastes } = input;
  // If the user edited the recalled entry, treat them as no longer on that history slot.
  const activeCursor =
    cursor !== null && cursor.recalledText === currentText ? cursor : null;

  if (direction === "backward") {
    if (entries.length === 0) return null;
    if (activeCursor === null) {
      if (currentText.length > 0 || currentLargePastes.length > 0) return null;
      const nextIndex = entries.length - 1;
      const recalled = entries[nextIndex];
      if (recalled === undefined) return null;
      return {
        cursor: {
          index: nextIndex,
          recalledText: recalled,
          savedDraft: { text: currentText, largePastes: currentLargePastes },
        },
        text: recalled,
        largePastes: [],
      };
    }
    if (activeCursor.index <= 0) return null;
    const nextIndex = activeCursor.index - 1;
    const recalled = entries[nextIndex];
    if (recalled === undefined) return null;
    return {
      cursor: {
        ...activeCursor,
        index: nextIndex,
        recalledText: recalled,
      },
      text: recalled,
      largePastes: [],
    };
  }

  // Forward (ArrowDown)
  if (activeCursor === null) return null;
  const nextIndex = activeCursor.index + 1;
  if (nextIndex < entries.length) {
    const recalled = entries[nextIndex];
    if (recalled === undefined) return null;
    return {
      cursor: {
        ...activeCursor,
        index: nextIndex,
        recalledText: recalled,
      },
      text: recalled,
      largePastes: [],
    };
  }
  // Past newest history entry: restore the saved unsubmitted draft.
  return {
    cursor: null,
    text: activeCursor.savedDraft.text,
    largePastes: activeCursor.savedDraft.largePastes,
  };
}

export function __resetPromptHistoryForTests(options?: { readonly clearStorage?: boolean }): void {
  if (options?.clearStorage) {
    getLocalStorageSafe()?.removeItem(COMPOSER_HISTORY_STORAGE_KEY);
  }
  cachedHistory = null;
}
