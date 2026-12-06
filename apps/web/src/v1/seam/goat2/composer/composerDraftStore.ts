import { pruneDraftChips, type ComposerDraftChips } from "./composerDraftChips.ts";
// Per-thread and new-thread persistent composer draft store (localStorage-backed, bounded, quota-safe).
// Adapted from GOAT v1 apps/web/src/composerDraftStore.ts & composerDraftPersistStorage.ts (@916b5ccc1b2, MIT).
import { useCallback } from "react";
import type { ComposerContextRecord } from "@goat2/contracts-rs";
import { create } from "zustand";
import {
  areContextRecordsEqual,
  pruneStaleTabContextRecords,
  sanitizeContextRecords,
} from "./composerContextRecords.ts";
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

export interface ComposerDraftEntry {
  readonly text: string;
  readonly largePastes: ReadonlyArray<LargePasteChip>;
  readonly contextRecords?: ReadonlyArray<ComposerContextRecord>;
  readonly draftChips?: ComposerDraftChips;
  readonly updatedAt: number;
}

const EMPTY_CONTEXT_RECORDS: ReadonlyArray<ComposerContextRecord> = Object.freeze([]);

export const EMPTY_COMPOSER_DRAFT: ComposerDraftEntry = Object.freeze({
  text: "",
  largePastes: Object.freeze([]),
  updatedAt: 0,
});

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
  if (text.length === 0 && largePastes.length === 0) return null;
  const contextRecords = pruneStaleTabContextRecords(
    text,
    sanitizeContextRecords(candidate.contextRecords),
  );
  const rawChips = candidate.draftChips;
  const draftChips = rawChips && typeof rawChips === "object" ? rawChips as ComposerDraftChips : undefined;
  const updatedAt =
    typeof candidate.updatedAt === "number" && Number.isFinite(candidate.updatedAt)
      ? candidate.updatedAt
      : 0;
  return {
    text,
    largePastes,
    ...(draftChips && Array.isArray(draftChips.pullRequestChips) && Array.isArray(draftChips.skillChips) ? { draftChips: pruneDraftChips(text, { pullRequestChips: draftChips.pullRequestChips.filter((c) => c && typeof c.source === "string" && typeof c.tabId === "string" && typeof c.title === "string" && typeof c.url === "string" && c.isPullRequest === true), skillChips: draftChips.skillChips.filter((c) => c && typeof c.source === "string" && typeof c.name === "string" && typeof c.label === "string") }) } : {}),
    ...(contextRecords.length > 0 ? { contextRecords } : {}),
    updatedAt,
  };
}

function entryCharWeight(entry: ComposerDraftEntry): number {
  let total = entry.text.length;
  for (const paste of entry.largePastes) {
    total += paste.text.length + paste.label.length + 64;
  }
  if (entry.contextRecords && entry.contextRecords.length > 0) {
    total += JSON.stringify(entry.contextRecords).length;
  }
  if (entry.draftChips) total += JSON.stringify(entry.draftChips).length;
  return total;
}

function pruneDrafts(
  byKey: Readonly<Record<string, ComposerDraftEntry>>,
): Record<string, ComposerDraftEntry> {
  const entries = Object.entries(byKey)
    .filter(([, entry]) => entry.text.length > 0 || entry.largePastes.length > 0)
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
        byKey: newest[1].text.length > 0
          ? { [newest[0]]: { text: newest[1].text, largePastes: [], updatedAt: newest[1].updatedAt } }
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
    readonly contextRecords?: ReadonlyArray<ComposerContextRecord>;
    readonly draftChips?: ComposerDraftChips;
  },
): void {
  useComposerDraftStoreInternal.setState((state) => {
    const current = state.byKey[key] ?? EMPTY_COMPOSER_DRAFT;
    const nextContent = updater(current);
    const nextContextRecords = pruneStaleTabContextRecords(
      nextContent.text,
      nextContent.contextRecords ?? [],
    );
    const draftChips = pruneDraftChips(nextContent.text, nextContent.draftChips ?? current.draftChips);
    const sameChips = JSON.stringify(draftChips) === JSON.stringify(pruneDraftChips(current.text, current.draftChips));
    const sameText = nextContent.text === current.text;
    const samePastes =
      nextContent.largePastes.length === current.largePastes.length &&
      nextContent.largePastes.every((p, i) => p === current.largePastes[i]);
    const sameContextRecords = areContextRecordsEqual(nextContextRecords, current.contextRecords);
    if (sameText && samePastes && sameContextRecords && sameChips) return state;

    const nextByKey: Record<string, ComposerDraftEntry> = { ...state.byKey };
    if (nextContent.text.length === 0 && nextContent.largePastes.length === 0) {
      delete nextByKey[key];
    } else {
      nextByKey[key] = {
        text: nextContent.text,
        largePastes: nextContent.largePastes,
        draftChips,
        ...(nextContextRecords.length > 0 ? { contextRecords: nextContextRecords } : {}),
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
    ...(current.contextRecords ? { contextRecords: current.contextRecords } : {}),
  }));
}

export function setComposerDraft(
  key: string,
  next: {
    readonly text: string;
    readonly largePastes?: ReadonlyArray<LargePasteChip>;
    readonly contextRecords?: ReadonlyArray<ComposerContextRecord>;
  },
): void {
  updateKey(key, (current) => ({
    text: next.text,
    largePastes: next.largePastes ?? current.largePastes,
    ...(next.contextRecords !== undefined
      ? { contextRecords: next.contextRecords }
      : current.contextRecords
        ? { contextRecords: current.contextRecords }
        : {}),
  }));
}

export function setComposerDraftChips(key: string, draftChips: ComposerDraftChips): void {
  updateKey(key, (current) => ({ text: current.text, largePastes: current.largePastes, ...(current.contextRecords ? { contextRecords: current.contextRecords } : {}), draftChips }));
}

export function setComposerDraftContextRecords(
  key: string,
  contextRecords: ReadonlyArray<ComposerContextRecord>,
): void {
  updateKey(key, (current) => ({
    text: current.text,
    largePastes: current.largePastes,
    contextRecords,
  }));
}

export function addComposerLargePaste(key: string, chip: LargePasteChip): void {
  updateKey(key, (current) => ({
    text: current.text,
    largePastes: [...current.largePastes, chip],
    ...(current.contextRecords ? { contextRecords: current.contextRecords } : {}),
  }));
}

export function removeComposerLargePaste(key: string, chipId: string): void {
  updateKey(key, (current) => ({
    text: current.text,
    largePastes: current.largePastes.filter((chip) => chip.id !== chipId),
    ...(current.contextRecords ? { contextRecords: current.contextRecords } : {}),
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
    ...(entry.contextRecords ? { contextRecords: entry.contextRecords } : {}),
  }));
  return nextText;
}

export function clearComposerDraft(key: string): void {
  updateKey(key, () => ({ text: "", largePastes: [], contextRecords: [] }));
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
      readonly contextRecords?: ReadonlyArray<ComposerContextRecord>;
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
  const clear = useCallback(() => {
    if (key !== null) clearComposerDraft(key);
  }, [key]);

  return {
    text: entry.text,
    largePastes: entry.largePastes,
    contextRecords: entry.contextRecords ?? EMPTY_CONTEXT_RECORDS,
    draftChips: entry.draftChips,
    setText,
    setDraft,
    addLargePaste,
    removeLargePaste,
    expandLargePaste,
    clear,
  };
}

export function __resetComposerDraftStoreForTests(options?: { readonly clearStorage?: boolean }): void {
  if (options?.clearStorage) {
    getLocalStorageSafe()?.removeItem(COMPOSER_DRAFTS_STORAGE_KEY);
  }
  useComposerDraftStoreInternal.setState({ byKey: readStoredDrafts() });
}
