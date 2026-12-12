// Seam: replaces v1 apps/web/src/browserHistoryStore.ts @916b5ccc1b2 for GOAT 2's local browser history.
// Persists recent per-thread browser visits in localStorage so PreviewAddressBar suggestions and visits work locally.
// Listed in docs/PROVENANCE.md (v1 bridge table).
import { scopedThreadKey } from "@goat2/client/scoped-refs";
import type { ScopedThreadRef } from "@goat2/contracts";
import { normalizePreviewUrl } from "@goat2/shared/preview";
import { create } from "zustand";
import { createJSONStorage, persist } from "zustand/middleware";
import { useShallow } from "zustand/react/shallow";

import { resolveStorage } from "./lib/storage";

export { stripPreviewUrlUserinfo } from "@goat2/shared/preview";

export type BrowserHistoryEntry = {
  readonly url: string;
  readonly lastVisitedAt: number;
  readonly title?: string;
};

export const BROWSER_HISTORY_MAX_ENTRIES_PER_PROJECT = 50;
export const BROWSER_HISTORY_MAX_ENTRIES_PER_THREAD = 50;
export const BROWSER_HISTORY_MAX_THREADS = 50;
export const BROWSER_HISTORY_MAX_TITLE_LENGTH = 512;
const BROWSER_HISTORY_MAX_URL_LENGTH = 2048;
const MAX_VALID_DATE_MS = 8_640_000_000_000_000;
export const GOAT2_BROWSER_HISTORY_STORAGE_KEY = "goat2:browser-history:v1";

export function isValidHistoryTimestamp(value: unknown): value is number {
  return (
    typeof value === "number" && Number.isFinite(value) && Math.abs(value) <= MAX_VALID_DATE_MS
  );
}

export function normalizeHistoryUrl(raw: string): string | null {
  let parsed: URL;
  try {
    parsed = new URL(normalizePreviewUrl(raw));
  } catch {
    return null;
  }
  return parsed.href.length > BROWSER_HISTORY_MAX_URL_LENGTH ? null : parsed.href;
}

function titleLookupKey(normalized: string): string {
  const parsed = new URL(normalized);
  if (parsed.pathname !== "/" && parsed.pathname.endsWith("/")) {
    parsed.pathname = parsed.pathname.slice(0, -1);
  }
  return parsed.href;
}

export function upsertHistoryEntry(
  entries: ReadonlyArray<BrowserHistoryEntry>,
  url: string,
  at: number,
): BrowserHistoryEntry[] {
  const existing = entries.find((candidate) => candidate.url === url);
  const rest = entries.filter((candidate) => candidate.url !== url);
  const entry: BrowserHistoryEntry = existing
    ? { ...existing, url, lastVisitedAt: at }
    : { url, lastVisitedAt: at };
  return [entry, ...rest].slice(0, BROWSER_HISTORY_MAX_ENTRIES_PER_THREAD);
}

function evictExcessThreads(
  byThreadKey: Record<string, BrowserHistoryEntry[]>,
): Record<string, BrowserHistoryEntry[]> {
  const keys = Object.keys(byThreadKey);
  if (keys.length <= BROWSER_HISTORY_MAX_THREADS) return byThreadKey;
  const kept = keys
    .toSorted(
      (a, b) =>
        (byThreadKey[b]?.[0]?.lastVisitedAt ?? 0) - (byThreadKey[a]?.[0]?.lastVisitedAt ?? 0),
    )
    .slice(0, BROWSER_HISTORY_MAX_THREADS);
  return Object.fromEntries(kept.map((key) => [key, byThreadKey[key] ?? []]));
}

export function migratePersistedBrowserHistoryState(persistedState: unknown): {
  byThreadKey: Record<string, BrowserHistoryEntry[]>;
} {
  if (!persistedState || typeof persistedState !== "object") return { byThreadKey: {} };
  const raw = (persistedState as { byThreadKey?: unknown }).byThreadKey;
  if (!raw || typeof raw !== "object" || Array.isArray(raw)) return { byThreadKey: {} };
  const byThreadKey: Record<string, BrowserHistoryEntry[]> = {};
  for (const [threadKey, value] of Object.entries(raw as Record<string, unknown>)) {
    if (!Array.isArray(value)) continue;
    const seenUrls = new Set<string>();
    const entries = value
      .flatMap<BrowserHistoryEntry>((candidate) => {
        if (!candidate || typeof candidate !== "object") return [];
        const { url, lastVisitedAt, title } = candidate as Record<string, unknown>;
        if (typeof url !== "string") return [];
        const normalizedUrl = normalizeHistoryUrl(url);
        if (!normalizedUrl || !isValidHistoryTimestamp(lastVisitedAt)) return [];
        return [
          {
            url: normalizedUrl,
            lastVisitedAt,
            ...(typeof title === "string" && title.trim().length > 0
              ? { title: title.trim().slice(0, BROWSER_HISTORY_MAX_TITLE_LENGTH) }
              : {}),
          },
        ];
      })
      .toSorted((a, b) => b.lastVisitedAt - a.lastVisitedAt)
      .filter((entry) => {
        if (seenUrls.has(entry.url)) return false;
        seenUrls.add(entry.url);
        return true;
      })
      .slice(0, BROWSER_HISTORY_MAX_ENTRIES_PER_THREAD);
    if (entries.length > 0) byThreadKey[threadKey] = entries;
  }
  return { byThreadKey: evictExcessThreads(byThreadKey) };
}

interface BrowserHistoryStoreState {
  byThreadKey: Record<string, BrowserHistoryEntry[]>;
  recordVisit: (threadKey: string, url: string, at: number) => void;
  setTitleForUrl: (threadKey: string, url: string, title: string) => void;
  removeUrl: (threadKey: string, url: string) => void;
}

export const useBrowserHistoryStore = create<BrowserHistoryStoreState>()(
  persist(
    (set, get) => ({
      byThreadKey: {},
      recordVisit: (threadKey, url, at) => {
        const normalized = normalizeHistoryUrl(url);
        if (!normalized || !isValidHistoryTimestamp(at)) return;
        set((state) => ({
          byThreadKey: evictExcessThreads({
            ...state.byThreadKey,
            [threadKey]: upsertHistoryEntry(state.byThreadKey[threadKey] ?? [], normalized, at),
          }),
        }));
      },
      setTitleForUrl: (threadKey, url, title) => {
        const normalized = normalizeHistoryUrl(url);
        const state = get();
        const entries = state.byThreadKey[threadKey];
        const trimmed = title.trim().slice(0, BROWSER_HISTORY_MAX_TITLE_LENGTH);
        if (!normalized || !entries || trimmed.length === 0) return;
        const key = titleLookupKey(normalized);
        const index = entries.findIndex((candidate) => titleLookupKey(candidate.url) === key);
        if (index === -1 || entries[index]?.title === trimmed) return;
        set({
          byThreadKey: {
            ...state.byThreadKey,
            [threadKey]: entries.map((candidate, candidateIndex) =>
              candidateIndex === index ? { ...candidate, title: trimmed } : candidate,
            ),
          },
        });
      },
      removeUrl: (threadKey, url) => {
        const normalized = normalizeHistoryUrl(url);
        const state = get();
        const entries = state.byThreadKey[threadKey];
        if (!normalized || !entries) return;
        const next = entries.filter((candidate) => candidate.url !== normalized);
        if (next.length === entries.length) return;
        if (next.length === 0) {
          const { [threadKey]: _removed, ...rest } = state.byThreadKey;
          set({ byThreadKey: rest });
          return;
        }
        set({ byThreadKey: { ...state.byThreadKey, [threadKey]: next } });
      },
    }),
    {
      name: GOAT2_BROWSER_HISTORY_STORAGE_KEY,
      version: 1,
      storage: createJSONStorage(() =>
        resolveStorage(typeof window !== "undefined" ? window.localStorage : undefined),
      ),
      partialize: (state) => ({
        byThreadKey: state.byThreadKey,
      }),
      migrate: migratePersistedBrowserHistoryState,
      merge: (persistedState, currentState) => ({
        ...currentState,
        ...migratePersistedBrowserHistoryState(persistedState),
      }),
    },
  ),
);

export function recordVisitForThread(ref: ScopedThreadRef, url: string, at?: number): void {
  useBrowserHistoryStore.getState().recordVisit(scopedThreadKey(ref), url, at ?? Date.now());
}

export function recordTitleForThread(ref: ScopedThreadRef, url: string, title: string): void {
  useBrowserHistoryStore.getState().setTitleForUrl(scopedThreadKey(ref), url, title);
}

export function removeUrlForThread(ref: ScopedThreadRef, url: string): void {
  useBrowserHistoryStore.getState().removeUrl(scopedThreadKey(ref), url);
}

const EMPTY_HISTORY: ReadonlyArray<BrowserHistoryEntry> = [];

export function readThreadRecentHistory(
  ref: ScopedThreadRef,
  limit = BROWSER_HISTORY_MAX_ENTRIES_PER_THREAD,
): ReadonlyArray<BrowserHistoryEntry> {
  const entries = useBrowserHistoryStore.getState().byThreadKey[scopedThreadKey(ref)];
  return entries && entries.length > 0 ? entries.slice(0, limit) : EMPTY_HISTORY;
}

export function useThreadRecentHistory(
  ref: ScopedThreadRef,
  limit = BROWSER_HISTORY_MAX_ENTRIES_PER_THREAD,
): ReadonlyArray<BrowserHistoryEntry> {
  const threadKey = scopedThreadKey(ref);
  return useBrowserHistoryStore(
    useShallow((state) => {
      const entries = state.byThreadKey[threadKey];
      return entries && entries.length > 0 ? entries.slice(0, limit) : EMPTY_HISTORY;
    }),
  );
}

export function resetBrowserHistoryForTests(): void {
  useBrowserHistoryStore.setState({ byThreadKey: {} });
  useBrowserHistoryStore.persist.clearStorage();
}
