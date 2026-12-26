// Persistent bounded Prompt Stash store (localStorage-backed, synchronous durable writes).
// Adapted from GOAT v1 apps/web/src/promptStashStore.ts (@916b5ccc1b2, MIT; docs/PROVENANCE.md).
import type { QuotedMessage } from "@goat2/contracts-rs";
import { create } from "zustand";
import { sanitizeQuotedMessage } from "../quote/quotedMessage.ts";
import { resolveShortcutCommand } from "../keybindings";
import { getResolvedKeybindings } from "../keybindingsStore.ts";
import {
  formatLargePasteLabel,
  hydrateLargePasteChip,
  type LargePasteChip,
} from "./largePaste.ts";
import { getLocalStorageSafe } from "~/lib/browserStorage.ts";
import { sanitizeBotTarget, type ComposerBotTarget } from "./composerDraftStore.ts";
import "../i18n/groups/composerView.ts";
import { webT, type useWebT } from "../i18n/index.ts";

export const PROMPT_STASH_STORAGE_KEY = "goat2:prompt-stash:v1";
export const MAX_STASH_ENTRIES = 100;
const SNIPPET_MAX_CHARS = 90;

export interface PromptStashEntry {
  readonly id: string;
  readonly createdAt: string;
  readonly prompt: string;
  readonly largePastes: ReadonlyArray<LargePasteChip>;
  /** The bot the stashed text was addressed to, put back with it in a bot chat. */
  readonly botTarget?: ComposerBotTarget;
  /** The message the stashed text replies to. */
  readonly quotedMessage?: QuotedMessage;
}

interface PersistedPromptStashPayload {
  readonly version: 1;
  readonly entries: ReadonlyArray<PromptStashEntry>;
}

function sanitizeLargePaste(raw: unknown): LargePasteChip | null {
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

function sanitizeEntry(raw: unknown): PromptStashEntry | null {
  if (typeof raw !== "object" || raw === null) return null;
  const candidate = raw as Record<string, unknown>;
  if (typeof candidate.id !== "string" || candidate.id.length === 0) return null;
  const prompt = typeof candidate.prompt === "string" ? candidate.prompt : "";
  const rawPastes = Array.isArray(candidate.largePastes) ? candidate.largePastes : [];
  const largePastes = rawPastes
    .map(sanitizeLargePaste)
    .filter((chip): chip is LargePasteChip => chip !== null);
  if (prompt.trim().length === 0 && largePastes.length === 0) return null;
  const createdAt =
    typeof candidate.createdAt === "string" && candidate.createdAt.length > 0
      ? candidate.createdAt
      : new Date(0).toISOString();
  const botTarget = sanitizeBotTarget(candidate.botTarget);
  const quotedMessage = sanitizeQuotedMessage(candidate.quotedMessage);
  return { id: candidate.id, createdAt, prompt, largePastes, ...(botTarget ? { botTarget } : {}), ...(quotedMessage ? { quotedMessage } : {}) };
}

function readStoredEntries(): ReadonlyArray<PromptStashEntry> | null {
  const storage = getLocalStorageSafe();
  if (!storage) return null;
  try {
    const raw = storage.getItem(PROMPT_STASH_STORAGE_KEY);
    if (!raw) return null;
    const parsed: unknown = JSON.parse(raw);
    if (typeof parsed !== "object" || parsed === null) return null;
    const entries = (parsed as { entries?: unknown }).entries;
    if (!Array.isArray(entries)) return null;
    return entries.map(sanitizeEntry).filter((entry): entry is PromptStashEntry => entry !== null);
  } catch {
    return null;
  }
}

function persistEntries(entries: ReadonlyArray<PromptStashEntry>): {
  readonly written: boolean;
  readonly durable: boolean;
} {
  const storage = getLocalStorageSafe();
  if (!storage) return { written: true, durable: false };
  try {
    const payload: PersistedPromptStashPayload = { version: 1, entries };
    storage.setItem(PROMPT_STASH_STORAGE_KEY, JSON.stringify(payload));
    return { written: true, durable: true };
  } catch {
    return { written: false, durable: false };
  }
}

let stashSeq = 0;
function nextStashId(): string {
  stashSeq += 1;
  if (typeof crypto !== "undefined" && typeof crypto.randomUUID === "function") {
    return `stash-${crypto.randomUUID()}`;
  }
  return `stash-${Date.now()}-${stashSeq}`;
}

export function stashEntrySnippet(entry: PromptStashEntry, t: ReturnType<typeof useWebT> = webT): string {
  const trimmed = entry.prompt.trim().replace(/\s+/g, " ");
  if (trimmed.length > 0) {
    if (trimmed.length <= SNIPPET_MAX_CHARS) return trimmed;
    const last = trimmed.charCodeAt(SNIPPET_MAX_CHARS - 1);
    const end = last >= 0xd800 && last <= 0xdbff ? SNIPPET_MAX_CHARS - 1 : SNIPPET_MAX_CHARS;
    return `${trimmed.slice(0, end).trimEnd()}…`;
  }
  if (entry.largePastes.length > 0) {
    const onlyPaste = entry.largePastes[0];
    return entry.largePastes.length === 1 && onlyPaste !== undefined
      ? formatLargePasteLabel(onlyPaste.byteLength, onlyPaste.lineCount, t)
      : t("composerView.stashPastes", { count: entry.largePastes.length });
  }
  return t("composerView.stashBlank");
}

/**
 * Matches the active `composer.stash` keybinding (default Mod+S: Cmd+S on macOS,
 * Ctrl+S on Windows/Linux), honoring custom rebinds and unassigns without
 * hijacking Alt+S (Option+S -> ß on macOS).
 */
export function isPromptStashShortcut(
  event: Pick<KeyboardEvent, "key" | "metaKey" | "ctrlKey" | "altKey" | "shiftKey"> & {
    readonly code?: string;
  },
  macPlatform: boolean,
): boolean {
  return (
    resolveShortcutCommand(event, getResolvedKeybindings(), {
      platform: macPlatform ? "MacIntel" : "Linux",
      context: { terminalFocus: false, editableFocus: true, composerFocus: true },
    }) === "composer.stash"
  );
}

export interface StashWriteResult {
  readonly entry: PromptStashEntry | null;
  readonly full: boolean;
  readonly written: boolean;
  readonly durable: boolean;
}

export interface StashSwapResult {
  readonly entry: PromptStashEntry | null;
  readonly written: boolean;
  readonly durable: boolean;
}

interface PromptStashStoreState {
  readonly entries: ReadonlyArray<PromptStashEntry>;
  readonly stashPrompt: (input: {
    readonly prompt: string;
    readonly largePastes?: ReadonlyArray<LargePasteChip>;
    readonly botTarget?: ComposerBotTarget | null;
    readonly quotedMessage?: QuotedMessage | null;
    readonly id?: string;
    readonly now?: () => Date;
  }) => StashWriteResult;
  readonly takeEntry: (entryId: string) => {
    readonly entry: PromptStashEntry | null;
    readonly durable: boolean;
  };
  /**
   * Atomically pops `entryId` and (when `replacement` has content) stashes `replacement` in one write.
   * If storage rejects the write, leaves both the stash and caller's draft completely untouched.
   */
  readonly swapEntry: (
    entryId: string,
    replacement: {
      readonly prompt: string;
      readonly largePastes?: ReadonlyArray<LargePasteChip>;
      readonly botTarget?: ComposerBotTarget | null;
      readonly quotedMessage?: QuotedMessage | null;
      readonly now?: () => Date;
    } | null,
  ) => StashSwapResult;
  readonly deleteEntry: (entryId: string) => {
    readonly removed: boolean;
    readonly durable: boolean;
  };
}

function latestEntries(memory: ReadonlyArray<PromptStashEntry>): ReadonlyArray<PromptStashEntry> {
  return readStoredEntries() ?? memory;
}

export const usePromptStashStore = create<PromptStashStoreState>()((set, get) => ({
  entries: readStoredEntries() ?? [],
  stashPrompt: (input) => {
    const prompt = input.prompt;
    const largePastes = input.largePastes ?? [];
    if (prompt.trim().length === 0 && largePastes.length === 0) {
      return { entry: null, full: false, written: false, durable: false };
    }
    const currentEntries = latestEntries(get().entries);
    if (currentEntries.length >= MAX_STASH_ENTRIES) {
      return { entry: null, full: true, written: false, durable: false };
    }
    const entry: PromptStashEntry = {
      id: input.id ?? nextStashId(),
      createdAt: (input.now ? input.now() : new Date()).toISOString(),
      prompt,
      largePastes,
      ...(input.botTarget ? { botTarget: input.botTarget } : {}),
      ...(input.quotedMessage ? { quotedMessage: input.quotedMessage } : {}),
    };
    const nextEntries = [entry, ...currentEntries];
    const { written, durable } = persistEntries(nextEntries);
    if (!written) {
      return { entry: null, full: false, written: false, durable: false };
    }
    set({ entries: nextEntries });
    return { entry, full: false, written: true, durable };
  },
  takeEntry: (entryId) => {
    const entries = latestEntries(get().entries);
    const entry = entries.find((candidate) => candidate.id === entryId) ?? null;
    if (!entry) return { entry: null, durable: true };
    const nextEntries = entries.filter((candidate) => candidate.id !== entryId);
    const { durable } = persistEntries(nextEntries);
    set({ entries: nextEntries });
    return { entry, durable };
  },
  swapEntry: (entryId, replacement) => {
    const entries = latestEntries(get().entries);
    const entry = entries.find((candidate) => candidate.id === entryId) ?? null;
    if (!entry) return { entry: null, written: false, durable: true };
    const remaining = entries.filter((candidate) => candidate.id !== entryId);
    const replacementPastes = replacement?.largePastes ?? [];
    const hasReplacement =
      replacement !== null &&
      (replacement.prompt.trim().length > 0 || replacementPastes.length > 0);
    const nextEntries = hasReplacement
      ? [
          {
            id: nextStashId(),
            createdAt: (replacement.now ? replacement.now() : new Date()).toISOString(),
            prompt: replacement.prompt,
            largePastes: replacementPastes,
            ...(replacement.botTarget ? { botTarget: replacement.botTarget } : {}),
            ...(replacement.quotedMessage ? { quotedMessage: replacement.quotedMessage } : {}),
          },
          ...remaining,
        ]
      : remaining;
    const { written, durable } = persistEntries(nextEntries);
    if (!written) {
      return { entry: null, written: false, durable: false };
    }
    set({ entries: nextEntries });
    return { entry, written: true, durable };
  },
  deleteEntry: (entryId) => {
    const entries = latestEntries(get().entries);
    if (!entries.some((candidate) => candidate.id === entryId)) {
      return { removed: false, durable: true };
    }
    const nextEntries = entries.filter((candidate) => candidate.id !== entryId);
    const { durable } = persistEntries(nextEntries);
    set({ entries: nextEntries });
    return { removed: true, durable };
  },
}));

export function __resetPromptStashForTests(options?: { readonly clearStorage?: boolean }): void {
  if (options?.clearStorage) {
    getLocalStorageSafe()?.removeItem(PROMPT_STASH_STORAGE_KEY);
  }
  usePromptStashStore.setState({ entries: readStoredEntries() ?? [] });
}
