import { getActiveHostClient } from "../host/HostProvider.tsx";
import { hostDraftScope } from "../host/hostIdentity.ts";
import { joinTyped, registerTypedCarrier } from "../host/ownerHandover.ts";
import { registerUpdateDraftFlusher, setUpdateDraftBlocker } from "../desktop/updateDraftGuard.ts";
import { pruneDraftChips, type ComposerDraftChips } from "./composerDraftChips.ts";
// Per-thread and new-thread persistent composer draft store (bounded, quota-safe). Storage is written by
// composerDraftPersistence.ts (P14-6): typing waits for a 300 ms pause and then an idle period, discrete changes
// wait only for the idle period, lifecycle transitions write synchronously, and drafts over 16 KiB live in IndexedDB.
import type { ComposerContextRecord, QuotedMessage } from "@goat2/contracts-rs";
import { fallbackText } from "@goat2/client/quoted-reply";
import { sanitizeQuotedMessage } from "../quote/quotedMessage.ts";
import { create } from "zustand";
import {
  areContextRecordsEqual,
  mergeContextRecords,
  pruneStaleTabContextRecords,
  sanitizeContextRecords,
} from "./composerContextRecords.ts";
import { createDraftPersistence } from "./composerDraftPersistence.ts";
import {
  hydrateLargePasteChip,
  unwrapLargePasteIntoText,
  type LargePasteChip,
} from "./largePaste.ts";
import { getLocalStorageSafe } from "~/lib/browserStorage.ts";

export const COMPOSER_DRAFTS_STORAGE_KEY = "goat2:composer-drafts:v1";
export const NEW_THREAD_DRAFT_KEY = "__new_thread__";
export const MAX_PERSISTED_DRAFTS = 50;
// Keep total persisted draft storage well under typical 5MB localStorage quotas.
export const MAX_PERSISTED_TOTAL_CHARS = 1_500_000;
export const COMPOSER_DRAFT_PERSIST_DEBOUNCE_MS = 300;

/** The bot a bot-chat draft is addressed to, when that is not the chat's own bot ("Sending to ..."). */
export interface ComposerBotTarget {
  readonly botId: string;
  readonly name: string;
}

export interface ComposerDraftEntry {
  readonly text: string;
  readonly largePastes: ReadonlyArray<LargePasteChip>;
  readonly contextRecords?: ReadonlyArray<ComposerContextRecord>;
  readonly draftChips?: ComposerDraftChips;
  /** Kept with the text, so text typed for one bot can never come back as a message to another. */
  readonly botTarget?: ComposerBotTarget;
  /** The message the draft replies to. */
  readonly quotedMessage?: QuotedMessage;
  readonly updatedAt: number;
}

export function sanitizeBotTarget(raw: unknown): ComposerBotTarget | undefined {
  if (typeof raw !== "object" || raw === null) return undefined;
  const { botId, name } = raw as Record<string, unknown>;
  if (typeof botId !== "string" || botId.trim() === "") return undefined;
  return { botId, name: typeof name === "string" && name.trim() !== "" ? name : botId };
}

const isEmptyDraft = (entry: Pick<ComposerDraftEntry, "text" | "largePastes" | "botTarget" | "quotedMessage">) =>
  entry.text.length === 0 && entry.largePastes.length === 0 && entry.botTarget === undefined && entry.quotedMessage === undefined;

const EMPTY_CONTEXT_RECORDS: ReadonlyArray<ComposerContextRecord> = Object.freeze([]);

export const EMPTY_COMPOSER_DRAFT: ComposerDraftEntry = Object.freeze({
  text: "",
  largePastes: Object.freeze([]),
  updatedAt: 0,
});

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
  const botTarget = sanitizeBotTarget(candidate.botTarget);
  const quotedMessage = sanitizeQuotedMessage(candidate.quotedMessage);
  if (text.length === 0 && largePastes.length === 0 && !botTarget && !quotedMessage) return null;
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
    ...(botTarget ? { botTarget } : {}),
    ...(quotedMessage ? { quotedMessage } : {}),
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
    .filter(([, entry]) => !isEmptyDraft(entry))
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

interface ComposerDraftStoreState {
  readonly byKey: Readonly<Record<string, ComposerDraftEntry>>;
}

const persistence = createDraftPersistence({
  storageKey: COMPOSER_DRAFTS_STORAGE_KEY,
  blobDatabase: "goat2-composer-drafts",
  debounceMs: COMPOSER_DRAFT_PERSIST_DEBOUNCE_MS,
  storage: getLocalStorageSafe,
  snapshot: () => {
    const drafts = pruneDrafts(useComposerDraftStoreInternal.getState().byKey);
    for (const key of Object.keys(drafts)) if (key.startsWith("volatile:")) delete drafts[key];
    return drafts;
  },
  sanitize: sanitizeDraftEntry,
  // A spilled draft read back from IndexedDB (never one this window changed since its last write).
  hydrate: (key, entry) => {
    const { byKey } = useComposerDraftStoreInternal.getState();
    if (byKey[key] !== entry) useComposerDraftStoreInternal.setState({ byKey: { ...byKey, [key]: entry } });
  },
  // P15: a desktop thread popout is a second window on this storage, and the drafts are one stored map. When the other
  // window writes it (its storage event, or found right before this window writes), this window takes every draft
  // except the ones it changed itself since its last write. So docking a popout back shows the draft typed there, and
  // neither window's write drops a draft the other typed or puts back one the other sent.
  adopt: (stored, keep) => {
    const { byKey } = useComposerDraftStoreInternal.getState();
    const merged: Record<string, ComposerDraftEntry> = Object.fromEntries(stored);
    for (const key of keep) {
      const own = byKey[key];
      if (own !== undefined) merged[key] = own;
    }
    const keys = Object.keys(merged);
    const same = keys.length === Object.keys(byKey).length && keys.every((key) => byKey[key] === merged[key]);
    if (!same) useComposerDraftStoreInternal.setState({ byKey: merged });
  },
});

function readStoredDrafts(): Record<string, ComposerDraftEntry> {
  return pruneDrafts(persistence.load());
}

const useComposerDraftStoreInternal = create<ComposerDraftStoreState>()(() => ({
  byKey: readStoredDrafts(),
}));

/** Immediately writes any pending draft change to storage (what pagehide and visibilitychange(hidden) run). */
export function flushComposerDraftPersistence(): boolean {
  const ok = persistence.flush();
  setUpdateDraftBlocker("composer-storage", !ok);
  return ok;
}

registerUpdateDraftFlusher(flushComposerDraftPersistence);

function updateKey(
  key: string,
  updater: (current: ComposerDraftEntry) => {
    readonly text: string;
    readonly largePastes: ReadonlyArray<LargePasteChip>;
    readonly contextRecords?: ReadonlyArray<ComposerContextRecord>;
    readonly draftChips?: ComposerDraftChips;
    /** Absent keeps the current target; null clears it. */
    readonly botTarget?: ComposerBotTarget | null;
    /** Absent keeps the current quote; null clears it. */
    readonly quotedMessage?: QuotedMessage | null;
  },
  options?: { readonly immediatePersist?: boolean },
): void {
  const immediate = options?.immediatePersist === true;
  let changed = false;
  let clears = false;
  useComposerDraftStoreInternal.setState((state) => {
    const current = state.byKey[key] ?? EMPTY_COMPOSER_DRAFT;
    const nextContent = updater(current);
    const botTarget = nextContent.botTarget === undefined ? current.botTarget : nextContent.botTarget ?? undefined;
    const quotedMessage = nextContent.quotedMessage === undefined ? current.quotedMessage : nextContent.quotedMessage ?? undefined;
    const kept = { ...(botTarget ? { botTarget } : {}), ...(quotedMessage ? { quotedMessage } : {}) };
    const empty = isEmptyDraft({ text: nextContent.text, largePastes: nextContent.largePastes, ...kept });
    clears = empty;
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
    const sameTarget = botTarget?.botId === current.botTarget?.botId && botTarget?.name === current.botTarget?.name;
    if (sameText && samePastes && sameContextRecords && sameChips && sameTarget && quotedMessage === current.quotedMessage) return state;

    changed = true;
    const nextByKey: Record<string, ComposerDraftEntry> = { ...state.byKey };
    if (empty) {
      delete nextByKey[key];
    } else {
      nextByKey[key] = {
        text: nextContent.text,
        largePastes: nextContent.largePastes,
        draftChips,
        ...(nextContextRecords.length > 0 ? { contextRecords: nextContextRecords } : {}),
        ...kept,
        updatedAt: Date.now(),
      };
    }
    const pruned = immediate ? pruneDrafts(nextByKey) : nextByKey;
    return { byKey: pruned };
  });
  // A real change to a draft whose spilled body is still being read back replaces that body (newer typing wins), and
  // so does a discrete clear (a send). A no-op (the editor reporting the same chips or records) leaves it to load.
  // Only a real change, or a clear of a body still loading, makes the draft this window's own (P15): a clear that
  // found nothing here (an attachment-only send) leaves another window's draft for that thread alone.
  const superseded = (changed || (immediate && clears)) && persistence.supersede(key, changed);
  if (changed || superseded) persistence.schedule(immediate);
  else if (immediate) persistence.expedite();
}

export function composerDraftKeyForThread(threadId: string | null): string {
  const key = threadId ?? NEW_THREAD_DRAFT_KEY;
  const scope = hostDraftScope(getActiveHostClient());
  return scope ? `${scope}:${key}` : key;
}

export function getComposerDraft(key: string): ComposerDraftEntry {
  return useComposerDraftStoreInternal.getState().byKey[key] ?? EMPTY_COMPOSER_DRAFT;
}

/** A long draft is still being read back from IndexedDB: `getComposerDraft` does not know it yet. */
export function composerDraftLoading(key: string): boolean {
  return persistence.loading(key);
}

/** A long draft is stored but could not be read back here. The next write of this key replaces it. */
export function composerDraftUnread(key: string): boolean {
  return persistence.unread(key);
}

/** Runs `run` once this draft is read back or cannot be, at once when nothing is loading. Returns a cancel. */
export function whenComposerDraftLoaded(key: string, run: () => void): () => void {
  return persistence.whenLoaded(key, run);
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
    readonly botTarget?: ComposerBotTarget | null;
  },
): void {
  updateKey(
    key,
    (current) => ({
      ...(next.botTarget !== undefined ? { botTarget: next.botTarget } : {}),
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

export function setComposerDraftBotTarget(key: string, botTarget: ComposerBotTarget | null): void {
  updateKey(
    key,
    (current) => ({
      text: current.text,
      largePastes: current.largePastes,
      ...(current.contextRecords ? { contextRecords: current.contextRecords } : {}),
      botTarget,
    }),
    { immediatePersist: true },
  );
}

/** Sets or clears the message the draft replies to. */
export function setComposerDraftQuote(key: string, quotedMessage: QuotedMessage | null): void {
  updateKey(
    key,
    (current) => ({
      text: current.text,
      largePastes: current.largePastes,
      ...(current.contextRecords ? { contextRecords: current.contextRecords } : {}),
      quotedMessage,
    }),
    { immediatePersist: true },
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
  updateKey(key, () => ({ text: "", largePastes: [], contextRecords: [], botTarget: null, quotedMessage: null }), {
    immediatePersist: true,
  });
}

const sameQuote = (one: QuotedMessage, other: QuotedMessage) =>
  one.messageId === other.messageId && one.excerpt === other.excerpt && one.selectedText === other.selectedText;

/**
 * What was typed under a client nobody was confirmed for goes to the window's next client. A draft that is already there
 * stays: its text comes first and the newly typed text after it, with the pastes, chips and records of both. A draft
 * has one recipient: the newer draft's. An earlier draft that is still being read back is waited for.
 */
registerTypedCarrier((from) => (to) => {
  const [before, after] = [hostDraftScope(from), hostDraftScope(to)];
  if (before === null || after === null) return;
  for (const [key, typed] of Object.entries(useComposerDraftStoreInternal.getState().byKey)) {
    if (!key.startsWith(`${before}:`)) continue;
    const target = after + key.slice(before.length);
    whenComposerDraftLoaded(target, () => {
      updateKey(target, (earlier) => ({
        // A draft holds one quote. The earlier one stays, and another one is written above the words it was chosen for.
        text: joinTyped(earlier.text, typed.quotedMessage && earlier.quotedMessage && !sameQuote(typed.quotedMessage, earlier.quotedMessage)
          ? fallbackText(typed.quotedMessage, typed.text)
          : typed.text),
        quotedMessage: earlier.quotedMessage ?? typed.quotedMessage ?? null,
        largePastes: [...earlier.largePastes, ...typed.largePastes.filter((chip) => !earlier.largePastes.some((known) => known.contentHash === chip.contentHash))],
        contextRecords: mergeContextRecords(earlier.contextRecords ?? [], typed.contextRecords ?? []),
        draftChips: {
          pullRequestChips: [...(earlier.draftChips?.pullRequestChips ?? []), ...(typed.draftChips?.pullRequestChips ?? [])],
          skillChips: [...(earlier.draftChips?.skillChips ?? []), ...(typed.draftChips?.skillChips ?? [])],
        },
        botTarget: typed.botTarget ?? null,
      }), { immediatePersist: true });
      clearComposerDraft(key);
    });
  }
});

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
    readonly botTarget?: ComposerBotTarget | null;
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
    botTarget: entry.botTarget ?? null,
    quotedMessage: entry.quotedMessage ?? null,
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
    persistence.reset();
    getLocalStorageSafe()?.removeItem(COMPOSER_DRAFTS_STORAGE_KEY);
  } else {
    // Simulated page reload runs the same lifecycle flush as beforeunload/pagehide.
    flushComposerDraftPersistence();
    persistence.reset();
  }
  useComposerDraftStoreInternal.setState({ byKey: readStoredDrafts() });
}
