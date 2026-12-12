import { pruneDraftChips, type ComposerDraftChips } from "./composerDraftChips.ts";
// Per-thread and new-thread persistent composer draft store (localStorage-backed, bounded, quota-safe).
// Debounces high-frequency typing/chip writes (300ms) while flushing synchronously on discrete mutations
// and browser lifecycle transitions to prevent per-keystroke main-thread localStorage stalls.
import type { ComposerContextRecord } from "@goat2/contracts-rs";
import { create } from "zustand";
import {
  areContextRecordsEqual,
  pruneStaleTabContextRecords,
  sanitizeContextRecords,
} from "./composerContextRecords.ts";
import {
  hydrateLargePasteChip,
  unwrapLargePasteIntoText,
  type LargePasteChip,
} from "./largePaste.ts";

export const COMPOSER_DRAFTS_STORAGE_KEY = "goat2:composer-drafts:v1";
export const NEW_THREAD_DRAFT_KEY = "__new_thread__";
export const MAX_PERSISTED_DRAFTS = 50;
// Keep total persisted draft storage well under typical 5MB localStorage quotas.
export const MAX_PERSISTED_TOTAL_CHARS = 1_500_000;
export const COMPOSER_DRAFT_PERSIST_DEBOUNCE_MS = 300;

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
  return hydrateLargePasteChip({
    id: candidate.id,
    text: candidate.text,
    byteLength: typeof candidate.byteLength === "number" ? candidate.byteLength : undefined,
    lineCount: typeof candidate.lineCount === "number" ? candidate.lineCount : undefined,
    createdAt: typeof candidate.createdAt === "string" ? candidate.createdAt : undefined,
    label: typeof candidate.label === "string" ? candidate.label : undefined,
    fileName: typeof candidate.fileName === "string" ? candidate.fileName : undefined,
    preview: typeof candidate.preview === "string" ? candidate.preview : undefined,
    estimatedTokens:
      typeof candidate.estimatedTokens === "number" ? candidate.estimatedTokens : undefined,
    contentHash: typeof candidate.contentHash === "string" ? candidate.contentHash : undefined,
    canInlineUnwrap:
      typeof candidate.canInlineUnwrap === "boolean" ? candidate.canInlineUnwrap : undefined,
  });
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
  const draftChips =
    rawChips && typeof rawChips === "object" ? (rawChips as ComposerDraftChips) : undefined;
  const updatedAt =
    typeof candidate.updatedAt === "number" && Number.isFinite(candidate.updatedAt)
      ? candidate.updatedAt
      : 0;
  return {
    text,
    largePastes,
    ...(draftChips &&
    Array.isArray(draftChips.pullRequestChips) &&
    Array.isArray(draftChips.skillChips)
      ? {
          draftChips: pruneDraftChips(text, {
            pullRequestChips: draftChips.pullRequestChips.filter(
              (c) =>
                c &&
                typeof c.source === "string" &&
                typeof c.tabId === "string" &&
                typeof c.title === "string" &&
                typeof c.url === "string" &&
                c.isPullRequest === true,
            ),
            skillChips: draftChips.skillChips.filter(
              (c) =>
                c &&
                typeof c.source === "string" &&
                typeof c.name === "string" &&
                typeof c.label === "string",
            ),
          }),
        }
      : {}),
    ...(contextRecords.length > 0 ? { contextRecords } : {}),
    updatedAt,
  };
}

function areDraftChipsEqual(
  a: ComposerDraftChips | undefined,
  b: ComposerDraftChips | undefined,
): boolean {
  const aPr = a?.pullRequestChips ?? [];
  const bPr = b?.pullRequestChips ?? [];
  if (aPr.length !== bPr.length) return false;
  for (let i = 0; i < aPr.length; i += 1) {
    const x = aPr[i];
    const y = bPr[i];
    if (
      !x ||
      !y ||
      x.tabId !== y.tabId ||
      x.source !== y.source ||
      x.title !== y.title ||
      x.url !== y.url
    ) {
      return false;
    }
  }
  const aSkills = a?.skillChips ?? [];
  const bSkills = b?.skillChips ?? [];
  if (aSkills.length !== bSkills.length) return false;
  for (let i = 0; i < aSkills.length; i += 1) {
    const x = aSkills[i];
    const y = bSkills[i];
    if (!x || !y || x.name !== y.name || x.label !== y.label || x.source !== y.source) {
      return false;
    }
  }
  return true;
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
      unsavedKeys.clear();
      return true;
    } catch {
      return false;
    }
  }
  try {
    const payload: PersistedDraftsPayload = { version: 1, byKey: pruned };
    storage.setItem(COMPOSER_DRAFTS_STORAGE_KEY, JSON.stringify(payload));
    unsavedKeys.clear();
    return true;
  } catch {
    // QuotaExceededError: try saving only the most recent entry's text without large pastes.
    const newest = Object.entries(pruned).sort((a, b) => b[1].updatedAt - a[1].updatedAt)[0];
    if (!newest) return false;
    try {
      const fallback: PersistedDraftsPayload = {
        version: 1,
        byKey:
          newest[1].text.length > 0
            ? { [newest[0]]: { text: newest[1].text, largePastes: [], updatedAt: newest[1].updatedAt } }
            : {},
      };
      storage.setItem(COMPOSER_DRAFTS_STORAGE_KEY, JSON.stringify(fallback));
      // Only the newest draft was written: the others stay this window's own until a full write succeeds.
      unsavedKeys.delete(newest[0]);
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

// P15: a desktop thread popout is a second window on this storage, and the drafts are one stored map. Each window
// takes the other's drafts when it writes them (the storage event) and again right before it writes its own, keeping
// only the drafts it changed itself since its last write. So docking a popout back shows the draft typed there, and
// neither window's write drops a draft the other typed or puts back one the other sent.
const unsavedKeys = new Set<string>();

function withOtherWindowsDrafts(local: Readonly<Record<string, ComposerDraftEntry>>): Record<string, ComposerDraftEntry> {
  const merged: Record<string, ComposerDraftEntry> = { ...readStoredDrafts() };
  for (const key of unsavedKeys) {
    const own = local[key];
    if (own) merged[key] = own;
    else delete merged[key];
  }
  return merged;
}

function adoptOtherWindowsDrafts(): Readonly<Record<string, ComposerDraftEntry>> {
  const merged = withOtherWindowsDrafts(useComposerDraftStoreInternal.getState().byKey);
  useComposerDraftStoreInternal.setState({ byKey: merged });
  return merged;
}

if (typeof window !== "undefined" && typeof window.addEventListener === "function") {
  window.addEventListener("storage", (event) => {
    if (event.key !== null && event.key !== COMPOSER_DRAFTS_STORAGE_KEY) return;
    const storage = getLocalStorageSafe();
    if (storage === null || event.storageArea !== storage) return;
    adoptOtherWindowsDrafts();
  });
}

let persistTimer: ReturnType<typeof setTimeout> | null = null;
let persistDirty = false;
let lifecycleListenersInstalled = false;

function cancelPendingPersistTimer(): void {
  if (persistTimer !== null) {
    clearTimeout(persistTimer);
    persistTimer = null;
  }
  persistDirty = false;
}

/** Immediately writes any pending debounced draft changes to localStorage. */
export function flushComposerDraftPersistence(): boolean {
  if (persistTimer !== null) {
    clearTimeout(persistTimer);
    persistTimer = null;
  }
  if (!persistDirty) return true;
  persistDirty = false;
  return persistDrafts(adoptOtherWindowsDrafts());
}

function ensureLifecycleFlushListeners(): void {
  if (lifecycleListenersInstalled) return;
  if (typeof window === "undefined" || typeof window.addEventListener !== "function") return;
  lifecycleListenersInstalled = true;
  const onFlush = () => {
    flushComposerDraftPersistence();
  };
  window.addEventListener("beforeunload", onFlush);
  window.addEventListener("pagehide", onFlush);
  if (typeof document !== "undefined" && typeof document.addEventListener === "function") {
    document.addEventListener("visibilitychange", () => {
      if (document.visibilityState === "hidden") {
        flushComposerDraftPersistence();
      }
    });
  }
}

function schedulePersistDrafts(immediate: boolean): void {
  if (immediate) {
    cancelPendingPersistTimer();
    persistDrafts(adoptOtherWindowsDrafts());
    return;
  }
  ensureLifecycleFlushListeners();
  persistDirty = true;
  if (persistTimer !== null) {
    clearTimeout(persistTimer);
  }
  persistTimer = setTimeout(() => {
    persistTimer = null;
    if (!persistDirty) return;
    persistDirty = false;
    persistDrafts(adoptOtherWindowsDrafts());
  }, COMPOSER_DRAFT_PERSIST_DEBOUNCE_MS);
}

function updateKey(
  key: string,
  updater: (current: ComposerDraftEntry) => {
    readonly text: string;
    readonly largePastes: ReadonlyArray<LargePasteChip>;
    readonly contextRecords?: ReadonlyArray<ComposerContextRecord>;
    readonly draftChips?: ComposerDraftChips;
  },
  options?: { readonly immediatePersist?: boolean },
): void {
  const immediate = options?.immediatePersist === true;
  let changed = false;
  let nextStateByKey: Readonly<Record<string, ComposerDraftEntry>> | null = null;
  useComposerDraftStoreInternal.setState((state) => {
    const current = state.byKey[key] ?? EMPTY_COMPOSER_DRAFT;
    const nextContent = updater(current);
    const nextContextRecords = pruneStaleTabContextRecords(
      nextContent.text,
      nextContent.contextRecords ?? [],
    );
    const draftChips = pruneDraftChips(nextContent.text, nextContent.draftChips ?? current.draftChips);
    const sameChips = areDraftChipsEqual(draftChips, pruneDraftChips(current.text, current.draftChips));
    const sameText = nextContent.text === current.text;
    const samePastes =
      nextContent.largePastes.length === current.largePastes.length &&
      nextContent.largePastes.every((p, i) => p === current.largePastes[i]);
    const sameContextRecords = areContextRecordsEqual(nextContextRecords, current.contextRecords);
    if (sameText && samePastes && sameContextRecords && sameChips) return state;

    changed = true;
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
    const pruned = immediate ? pruneDrafts(nextByKey) : nextByKey;
    nextStateByKey = pruned;
    return { byKey: pruned };
  });
  if (changed && nextStateByKey !== null) {
    unsavedKeys.add(key);
    schedulePersistDrafts(immediate);
  } else if (immediate && persistDirty) {
    flushComposerDraftPersistence();
  }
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
  updateKey(
    key,
    (current) => ({
      text: typeof update === "function" ? update(current.text) : update,
      largePastes: current.largePastes,
      ...(current.contextRecords ? { contextRecords: current.contextRecords } : {}),
    }),
    { immediatePersist: false },
  );
}

export function setComposerDraft(
  key: string,
  next: {
    readonly text: string;
    readonly largePastes?: ReadonlyArray<LargePasteChip>;
    readonly contextRecords?: ReadonlyArray<ComposerContextRecord>;
  },
): void {
  updateKey(
    key,
    (current) => ({
      text: next.text,
      largePastes: next.largePastes ?? current.largePastes,
      ...(next.contextRecords !== undefined
        ? { contextRecords: next.contextRecords }
        : current.contextRecords
          ? { contextRecords: current.contextRecords }
          : {}),
    }),
    { immediatePersist: true },
  );
}

export function setComposerDraftChips(key: string, draftChips: ComposerDraftChips): void {
  updateKey(
    key,
    (current) => ({
      text: current.text,
      largePastes: current.largePastes,
      ...(current.contextRecords ? { contextRecords: current.contextRecords } : {}),
      draftChips,
    }),
    { immediatePersist: false },
  );
}

export function setComposerDraftContextRecords(
  key: string,
  contextRecords: ReadonlyArray<ComposerContextRecord>,
): void {
  updateKey(
    key,
    (current) => ({
      text: current.text,
      largePastes: current.largePastes,
      contextRecords,
    }),
    { immediatePersist: false },
  );
}

export function addComposerLargePaste(key: string, chip: LargePasteChip): void {
  updateKey(
    key,
    (current) => ({
      text: current.text,
      largePastes: [...current.largePastes, chip],
      ...(current.contextRecords ? { contextRecords: current.contextRecords } : {}),
    }),
    { immediatePersist: true },
  );
}

export function removeComposerLargePaste(key: string, chipId: string): void {
  updateKey(
    key,
    (current) => ({
      text: current.text,
      largePastes: current.largePastes.filter((chip) => chip.id !== chipId),
      ...(current.contextRecords ? { contextRecords: current.contextRecords } : {}),
    }),
    { immediatePersist: true },
  );
}

/** Swaps a chip for its next revision in place (the pasted-text viewer's line edit and undo), keeping chip order. */
export function replaceComposerLargePaste(key: string, chipId: string, next: LargePasteChip): void {
  updateKey(
    key,
    (current) => ({
      text: current.text,
      largePastes: current.largePastes.map((chip) => (chip.id === chipId ? next : chip)),
      ...(current.contextRecords ? { contextRecords: current.contextRecords } : {}),
    }),
    { immediatePersist: true },
  );
}

export function expandComposerLargePaste(key: string, chipId: string): string | null {
  const current = getComposerDraft(key);
  const chip = current.largePastes.find((item) => item.id === chipId);
  if (!chip) return null;
  const unwrapped = unwrapLargePasteIntoText(current.text, chip);
  if (!unwrapped.ok) return null;
  updateKey(
    key,
    (entry) => ({
      text: unwrapped.text,
      largePastes: entry.largePastes.filter((item) => item.id !== chipId),
      ...(entry.contextRecords ? { contextRecords: entry.contextRecords } : {}),
    }),
    { immediatePersist: true },
  );
  return unwrapped.text;
}

export function clearComposerDraft(key: string): void {
  updateKey(key, () => ({ text: "", largePastes: [], contextRecords: [] }), {
    immediatePersist: true,
  });
}

export function useComposerDraft(key: string | null) {
  const entry = useComposerDraftStoreInternal((state) =>
    key === null ? EMPTY_COMPOSER_DRAFT : state.byKey[key] ?? EMPTY_COMPOSER_DRAFT,
  );
  const setText = (update: string | ((current: string) => string)) => {
    if (key !== null) setComposerDraftText(key, update);
  };
  const setDraft = (next: {
    readonly text: string;
    readonly largePastes?: ReadonlyArray<LargePasteChip>;
    readonly contextRecords?: ReadonlyArray<ComposerContextRecord>;
  }) => {
    if (key !== null) setComposerDraft(key, next);
  };
  const addLargePaste = (chip: LargePasteChip) => {
    if (key !== null) addComposerLargePaste(key, chip);
  };
  const removeLargePaste = (chipId: string) => {
    if (key !== null) removeComposerLargePaste(key, chipId);
  };
  const replaceLargePaste = (chipId: string, next: LargePasteChip) => {
    if (key !== null) replaceComposerLargePaste(key, chipId, next);
  };
  const expandLargePaste = (chipId: string) =>
    key !== null ? expandComposerLargePaste(key, chipId) : null;
  const clear = () => {
    if (key !== null) clearComposerDraft(key);
  };

  return {
    text: entry.text,
    largePastes: entry.largePastes,
    contextRecords: entry.contextRecords ?? EMPTY_CONTEXT_RECORDS,
    draftChips: entry.draftChips,
    setText,
    setDraft,
    addLargePaste,
    removeLargePaste,
    replaceLargePaste,
    expandLargePaste,
    clear,
  };
}

export function __resetComposerDraftStoreForTests(options?: {
  readonly clearStorage?: boolean;
}): void {
  if (options?.clearStorage) {
    cancelPendingPersistTimer();
    unsavedKeys.clear();
    getLocalStorageSafe()?.removeItem(COMPOSER_DRAFTS_STORAGE_KEY);
  } else {
    // Simulated page reload runs the same lifecycle flush as beforeunload/pagehide.
    flushComposerDraftPersistence();
  }
  useComposerDraftStoreInternal.setState({ byKey: readStoredDrafts() });
}
