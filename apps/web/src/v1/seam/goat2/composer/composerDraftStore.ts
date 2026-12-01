// Per-thread and new-thread persistent composer draft store (localStorage-backed, bounded, quota-safe).
// Adapted from GOAT v1 apps/web/src/composerDraftStore.ts & composerDraftPersistStorage.ts (@916b5ccc1b2, MIT).
import { useCallback } from "react";
import { create } from "zustand";
import {
  countLines,
  formatLargePasteLabel,
  utf8ByteLength,
  type LargePasteChip,
} from "./largePaste.ts";

export const COMPOSER_DRAFTS_STORAGE_KEY = "goat2:composer-drafts:v1";
export const NEW_THREAD_DRAFT_KEY = "__new_thread__";
export const MAX_PERSISTED_DRAFTS = 50;
// Keep total persisted draft storage well under typical 5MB localStorage quotas.
export const MAX_PERSISTED_TOTAL_CHARS = 1_500_000;

export type ComposerInteractionMode = "default" | "plan";

export interface ComposerDraftEntry {
  readonly text: string;
  readonly largePastes: ReadonlyArray<LargePasteChip>;
  readonly interactionMode: ComposerInteractionMode;
  readonly updatedAt: number;
}

export const EMPTY_COMPOSER_DRAFT: ComposerDraftEntry = Object.freeze({
  text: "",
  largePastes: Object.freeze([]),
  interactionMode: "default",
  updatedAt: 0,
});

function hasDraftData(entry: Pick<ComposerDraftEntry, "text" | "largePastes" | "interactionMode">): boolean {
  return entry.text.length > 0 || entry.largePastes.length > 0 || entry.interactionMode === "plan";
}

interface PersistedDraftsPayload {
  readonly version: 1;
  readonly byKey: Record<string, ComposerDraftEntry>;
}

function getLocalStorageSafe(): Storage | null {
  try {
    if (typeof window !== "undefined" && window.localStorage) {
      return window.localStorage;
    }
    if (typeof localStorage !== "undefined") {
      return localStorage;
    }
  } catch {
    // SecurityError or restricted storage context
  }
  return null;
}

function sanitizeLargePasteChip(raw: unknown): LargePasteChip | null {
  if (typeof raw !== "object" || raw === null) return null;
  const candidate = raw as Record<string, unknown>;
  if (typeof candidate.id !== "string" || candidate.id.length === 0) return null;
  if (typeof candidate.text !== "string" || candidate.text.length === 0) return null;
  const byteLength =
    typeof candidate.byteLength === "number" && Number.isFinite(candidate.byteLength) && candidate.byteLength > 0
      ? Math.floor(candidate.byteLength)
      : utf8ByteLength(candidate.text);
  const lineCount =
    typeof candidate.lineCount === "number" && Number.isFinite(candidate.lineCount) && candidate.lineCount > 0
      ? Math.floor(candidate.lineCount)
      : countLines(candidate.text);
  const createdAt =
    typeof candidate.createdAt === "string" && candidate.createdAt.length > 0
      ? candidate.createdAt
      : new Date(0).toISOString();
  const label =
    typeof candidate.label === "string" && candidate.label.length > 0
      ? candidate.label
      : formatLargePasteLabel(byteLength, lineCount);
  return { id: candidate.id, text: candidate.text, byteLength, lineCount, createdAt, label };
}

function sanitizeDraftEntry(raw: unknown): ComposerDraftEntry | null {
  if (typeof raw !== "object" || raw === null) return null;
  const candidate = raw as Record<string, unknown>;
  const text = typeof candidate.text === "string" ? candidate.text : "";
  const rawPastes = Array.isArray(candidate.largePastes) ? candidate.largePastes : [];
  const largePastes = rawPastes
    .map(sanitizeLargePasteChip)
    .filter((chip): chip is LargePasteChip => chip !== null);
  const interactionMode: ComposerInteractionMode =
    candidate.interactionMode === "plan" ? "plan" : "default";
  if (!hasDraftData({ text, largePastes, interactionMode })) return null;
  const updatedAt =
    typeof candidate.updatedAt === "number" && Number.isFinite(candidate.updatedAt)
      ? candidate.updatedAt
      : 0;
  return { text, largePastes, interactionMode, updatedAt };
}

function entryCharWeight(entry: ComposerDraftEntry): number {
  let total = entry.text.length;
  for (const paste of entry.largePastes) {
    total += paste.text.length + paste.label.length + 64;
  }
  return total;
}

function pruneDrafts(
  byKey: Readonly<Record<string, ComposerDraftEntry>>,
): Record<string, ComposerDraftEntry> {
  const entries = Object.entries(byKey)
    .filter(([, entry]) => hasDraftData(entry))
    .sort((a, b) => b[1].updatedAt - a[1].updatedAt);

  const kept: Record<string, ComposerDraftEntry> = {};
  let count = 0;
  let totalChars = 0;
  for (const [key, entry] of entries) {
    if (count >= MAX_PERSISTED_DRAFTS) break;
    const weight = entryCharWeight(entry);
    // Always keep the newest draft even if it has a large paste, unless completely impossible to serialize.
    if (count > 0 && totalChars + weight > MAX_PERSISTED_TOTAL_CHARS) continue;
    kept[key] = entry;
    count += 1;
    totalChars += weight;
  }
  return kept;
}

function readStoredDrafts(): Record<string, ComposerDraftEntry> {
  const storage = getLocalStorageSafe();
  if (!storage) return {};
  try {
    const raw = storage.getItem(COMPOSER_DRAFTS_STORAGE_KEY);
    if (!raw) return {};
    const parsed: unknown = JSON.parse(raw);
    if (typeof parsed !== "object" || parsed === null) return {};
    const map = (parsed as { byKey?: unknown }).byKey;
    if (typeof map !== "object" || map === null || Array.isArray(map)) return {};
    const result: Record<string, ComposerDraftEntry> = {};
    for (const [key, value] of Object.entries(map as Record<string, unknown>)) {
      if (!key) continue;
      const sanitized = sanitizeDraftEntry(value);
      if (sanitized) result[key] = sanitized;
    }
    return pruneDrafts(result);
  } catch {
    return {};
  }
}

function persistDrafts(byKey: Readonly<Record<string, ComposerDraftEntry>>): boolean {
  const storage = getLocalStorageSafe();
  if (!storage) return false;
  const pruned = pruneDrafts(byKey);
  const keys = Object.keys(pruned);
  if (keys.length === 0) {
    try {
      storage.removeItem(COMPOSER_DRAFTS_STORAGE_KEY);
      return true;
    } catch {
      return false;
    }
  }
  try {
    const payload: PersistedDraftsPayload = { version: 1, byKey: pruned };
    storage.setItem(COMPOSER_DRAFTS_STORAGE_KEY, JSON.stringify(payload));
    return true;
  } catch {
    // QuotaExceededError: try saving only the most recent entry's text without large pastes.
    const newest = Object.entries(pruned).sort((a, b) => b[1].updatedAt - a[1].updatedAt)[0];
    if (!newest) return false;
    try {
      const fallback: PersistedDraftsPayload = {
        version: 1,
        byKey:
          newest[1].text.length > 0 || newest[1].interactionMode === "plan"
            ? {
                [newest[0]]: {
                  text: newest[1].text,
                  largePastes: [],
                  interactionMode: newest[1].interactionMode,
                  updatedAt: newest[1].updatedAt,
                },
              }
            : {},
      };
      storage.setItem(COMPOSER_DRAFTS_STORAGE_KEY, JSON.stringify(fallback));
      return true;
    } catch {
      return false;
    }
  }
}

interface ComposerDraftStoreState {
  readonly byKey: Readonly<Record<string, ComposerDraftEntry>>;
}

const useComposerDraftStoreInternal = create<ComposerDraftStoreState>()(() => ({
  byKey: readStoredDrafts(),
}));

function updateKey(
  key: string,
  updater: (current: ComposerDraftEntry) => {
    readonly text: string;
    readonly largePastes: ReadonlyArray<LargePasteChip>;
    readonly interactionMode?: ComposerInteractionMode;
  },
): void {
  useComposerDraftStoreInternal.setState((state) => {
    const current = state.byKey[key] ?? EMPTY_COMPOSER_DRAFT;
    const nextContent = updater(current);
    const nextInteractionMode: ComposerInteractionMode =
      nextContent.interactionMode ?? current.interactionMode;
    const sameText = nextContent.text === current.text;
    const samePastes =
      nextContent.largePastes.length === current.largePastes.length &&
      nextContent.largePastes.every((p, i) => p === current.largePastes[i]);
    const sameInteractionMode = nextInteractionMode === current.interactionMode;
    if (sameText && samePastes && sameInteractionMode) return state;

    const nextByKey: Record<string, ComposerDraftEntry> = { ...state.byKey };
    if (
      !hasDraftData({
        text: nextContent.text,
        largePastes: nextContent.largePastes,
        interactionMode: nextInteractionMode,
      })
    ) {
      delete nextByKey[key];
    } else {
      nextByKey[key] = {
        text: nextContent.text,
        largePastes: nextContent.largePastes,
        interactionMode: nextInteractionMode,
        updatedAt: Date.now(),
      };
    }
    const pruned = pruneDrafts(nextByKey);
    persistDrafts(pruned);
    return { byKey: pruned };
  });
}

export function composerDraftKeyForThread(threadId: string | null): string {
  return threadId ?? NEW_THREAD_DRAFT_KEY;
}

export function getComposerDraft(key: string): ComposerDraftEntry {
  return useComposerDraftStoreInternal.getState().byKey[key] ?? EMPTY_COMPOSER_DRAFT;
}

export function setComposerDraftText(
  key: string,
  update: string | ((current: string) => string),
): void {
  updateKey(key, (current) => ({
    text: typeof update === "function" ? update(current.text) : update,
    largePastes: current.largePastes,
  }));
}

export function setComposerDraft(
  key: string,
  next: {
    readonly text: string;
    readonly largePastes?: ReadonlyArray<LargePasteChip>;
    readonly interactionMode?: ComposerInteractionMode;
  },
): void {
  updateKey(key, (current) => ({
    text: next.text,
    largePastes: next.largePastes ?? current.largePastes,
    interactionMode: next.interactionMode ?? current.interactionMode,
  }));
}

export function setComposerDraftInteractionMode(
  key: string,
  interactionMode: ComposerInteractionMode,
): void {
  updateKey(key, (current) => ({
    text: current.text,
    largePastes: current.largePastes,
    interactionMode,
  }));
}

export function toggleComposerDraftInteractionMode(key: string): ComposerInteractionMode {
  const current = getComposerDraft(key);
  const next: ComposerInteractionMode = current.interactionMode === "plan" ? "default" : "plan";
  setComposerDraftInteractionMode(key, next);
  return next;
}

export function transferComposerDraftInteractionMode(fromKey: string, toKey: string): void {
  if (fromKey === toKey) return;
  const fromEntry = getComposerDraft(fromKey);
  if (fromEntry.interactionMode === "plan") {
    setComposerDraftInteractionMode(toKey, "plan");
    setComposerDraftInteractionMode(fromKey, "default");
  }
}

export function addComposerLargePaste(key: string, chip: LargePasteChip): void {
  updateKey(key, (current) => ({
    text: current.text,
    largePastes: [...current.largePastes, chip],
  }));
}

export function removeComposerLargePaste(key: string, chipId: string): void {
  updateKey(key, (current) => ({
    text: current.text,
    largePastes: current.largePastes.filter((chip) => chip.id !== chipId),
  }));
}

export function expandComposerLargePaste(key: string, chipId: string): string | null {
  const current = getComposerDraft(key);
  const chip = current.largePastes.find((item) => item.id === chipId);
  if (!chip) return null;
  const nextText =
    current.text.length === 0
      ? chip.text
      : current.text.endsWith("\n")
        ? `${current.text}${chip.text}`
        : `${current.text}\n\n${chip.text}`;
  updateKey(key, (entry) => ({
    text: nextText,
    largePastes: entry.largePastes.filter((item) => item.id !== chipId),
  }));
  return nextText;
}

export function clearComposerDraft(key: string): void {
  updateKey(key, () => ({ text: "", largePastes: [], interactionMode: "default" }));
}

export function useComposerDraft(key: string | null) {
  const entry = useComposerDraftStoreInternal((state) =>
    key === null ? EMPTY_COMPOSER_DRAFT : state.byKey[key] ?? EMPTY_COMPOSER_DRAFT,
  );
  const setText = useCallback(
    (update: string | ((current: string) => string)) => {
      if (key !== null) setComposerDraftText(key, update);
    },
    [key],
  );
  const setDraft = useCallback(
    (next: {
      readonly text: string;
      readonly largePastes?: ReadonlyArray<LargePasteChip>;
      readonly interactionMode?: ComposerInteractionMode;
    }) => {
      if (key !== null) setComposerDraft(key, next);
    },
    [key],
  );
  const addLargePaste = useCallback(
    (chip: LargePasteChip) => {
      if (key !== null) addComposerLargePaste(key, chip);
    },
    [key],
  );
  const removeLargePaste = useCallback(
    (chipId: string) => {
      if (key !== null) removeComposerLargePaste(key, chipId);
    },
    [key],
  );
  const expandLargePaste = useCallback(
    (chipId: string) => (key !== null ? expandComposerLargePaste(key, chipId) : null),
    [key],
  );
  const setInteractionMode = (mode: ComposerInteractionMode) => {
    if (key !== null) setComposerDraftInteractionMode(key, mode);
  };
  const toggleInteractionMode = () => {
    if (key !== null) toggleComposerDraftInteractionMode(key);
  };
  const clear = useCallback(() => {
    if (key !== null) clearComposerDraft(key);
  }, [key]);

  return {
    text: entry.text,
    largePastes: entry.largePastes,
    interactionMode: entry.interactionMode,
    setText,
    setDraft,
    addLargePaste,
    removeLargePaste,
    expandLargePaste,
    setInteractionMode,
    toggleInteractionMode,
    clear,
  };
}

export function __resetComposerDraftStoreForTests(options?: { readonly clearStorage?: boolean }): void {
  if (options?.clearStorage) {
    getLocalStorageSafe()?.removeItem(COMPOSER_DRAFTS_STORAGE_KEY);
  }
  useComposerDraftStoreInternal.setState({ byKey: readStoredDrafts() });
}
