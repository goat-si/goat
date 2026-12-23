import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { Editor } from "@tiptap/core";
import StarterKit from "@tiptap/starter-kit";
import {
  parseMarkdownToTiptapContent,
  resolveComposerEnterSubmission,
  serializeComposerDoc,
} from "./composerMarkdown.ts";

const shouldSubmitComposerOnEnter = (
  input: Omit<Parameters<typeof resolveComposerEnterSubmission>[0], "isRunning">,
): boolean => resolveComposerEnterSubmission({ ...input, isRunning: false }) !== null;
import {
  __resetComposerDraftStoreForTests,
  addComposerLargePaste,
  clearComposerDraft,
  COMPOSER_DRAFT_PERSIST_DEBOUNCE_MS,
  COMPOSER_DRAFTS_STORAGE_KEY,
  composerDraftKeyForThread,
  expandComposerLargePaste,
  flushComposerDraftPersistence,
  getComposerDraft,
  MAX_PERSISTED_DRAFTS,
  NEW_THREAD_DRAFT_KEY,
  removeComposerLargePaste,
  setComposerDraft,
  setComposerDraftText,
} from "./composerDraftStore.ts";
import {
  __resetPromptHistoryForTests,
  COMPOSER_HISTORY_STORAGE_KEY,
  getRecordedPrompts,
  mergePromptHistoryEntries,
  recordSentPrompt,
  stepPromptHistory,
} from "./composerPromptHistory.ts";
import {
  __resetPromptStashForTests,
  isPromptStashShortcut,
  MAX_STASH_ENTRIES,
  PROMPT_STASH_STORAGE_KEY,
  stashEntrySnippet,
  usePromptStashStore,
} from "./promptStashStore.ts";
import {
  COMPOSER_PASTE_COLLAPSE_MIN_BYTES,
  COMPOSER_PASTE_COLLAPSE_MIN_LINES,
  COMPOSER_PASTE_INLINE_UNWRAP_MAX_CHARS,
} from "@goat2/client";
import {
  createLargePasteChip,
  createPasteAsTextArm,
  evaluateLargePaste,
  expandComposerPayload,
  isPasteAsPlainTextShortcut,
  utf8ByteLength,
} from "./largePaste.ts";
import { splitDroppedComposerFiles } from "./folderDrop.ts";

class MemoryStorage implements Storage {
  private readonly map = new Map<string, string>();
  public throwOnSet = false;
  get length(): number {
    return this.map.size;
  }
  clear(): void {
    this.map.clear();
  }
  getItem(key: string): string | null {
    return this.map.get(key) ?? null;
  }
  key(index: number): string | null {
    return Array.from(this.map.keys())[index] ?? null;
  }
  removeItem(key: string): void {
    this.map.delete(key);
  }
  setItem(key: string, value: string): void {
    if (this.throwOnSet) {
      throw new DOMException("Quota exceeded", "QuotaExceededError");
    }
    this.map.set(key, value);
  }
}

let storage: MemoryStorage;

beforeEach(() => {
  storage = new MemoryStorage();
  vi.stubGlobal("localStorage", storage);
  __resetComposerDraftStoreForTests();
  __resetPromptHistoryForTests();
  __resetPromptStashForTests();
});

afterEach(() => {
  vi.unstubAllGlobals();
});

describe("composerMarkdown (TipTap schema round-trip & Enter shortcut rules)", () => {
  function roundTrip(markdown: string, richText = true): string {
    const editor = new Editor({
      extensions: [
        StarterKit.configure({
          link: false,
          underline: false,
          dropcursor: false,
          gapcursor: false,
          trailingNode: false,
          ...(richText
            ? {}
            : {
                bold: false,
                italic: false,
                strike: false,
                code: false,
                codeBlock: false,
                blockquote: false,
                bulletList: false,
                orderedList: false,
                listItem: false,
                heading: false,
                horizontalRule: false,
              }),
        }),
      ],
      content: parseMarkdownToTiptapContent(markdown, richText),
    });
    const out = serializeComposerDoc(editor.state.doc, richText);
    editor.destroy();
    return out;
  }

  it("round-trips inline marks, blockquotes, lists, headings, hr, and fenced code blocks", () => {
    const sample = [
      "# Heading",
      "Some **bold**, *italic*, ~~strike~~, and `code`",
      "> Quoted assistant line",
      "> Second quoted line",
      "- bullet one",
      "- bullet two",
      "1. first",
      "2. second",
      "```ts",
      "const x = 1;",
      "```",
      "---",
    ].join("\n");
    expect(roundTrip(sample, true)).toBe(sample);
  });

  it("preserves literal markdown tokens when richText is disabled", () => {
    const raw = "**not bold**\n> not a quote\n`raw`";
    expect(roundTrip(raw, false)).toBe(raw);
  });

  it("honors sendShortcut modes and blocks Enter during IME composition", () => {
    const base = { key: "Enter", shiftKey: false, altKey: false, ctrlKey: false, metaKey: false };
    expect(shouldSubmitComposerOnEnter({ event: base, sendShortcut: "enter", prompt: "hi", macPlatform: true })).toBe(true);
    expect(shouldSubmitComposerOnEnter({ event: { ...base, shiftKey: true }, sendShortcut: "enter", prompt: "hi", macPlatform: true })).toBe(false);
    expect(shouldSubmitComposerOnEnter({ event: { ...base, isComposing: true }, sendShortcut: "enter", prompt: "hi", macPlatform: true })).toBe(false);
    expect(shouldSubmitComposerOnEnter({ event: { ...base, keyCode: 229 }, sendShortcut: "enter", prompt: "hi", macPlatform: true })).toBe(false);
    expect(shouldSubmitComposerOnEnter({ event: { ...base, repeat: true }, sendShortcut: "enter", prompt: "hi", macPlatform: true })).toBe(false);

    // mod-enter always
    expect(shouldSubmitComposerOnEnter({ event: base, sendShortcut: "mod-enter", prompt: "hi", macPlatform: true })).toBe(false);
    expect(shouldSubmitComposerOnEnter({ event: { ...base, metaKey: true }, sendShortcut: "mod-enter", prompt: "hi", macPlatform: true })).toBe(true);
    expect(shouldSubmitComposerOnEnter({ event: { ...base, ctrlKey: true }, sendShortcut: "mod-enter", prompt: "hi", macPlatform: false })).toBe(true);

    // mod-enter-multiline
    expect(shouldSubmitComposerOnEnter({ event: base, sendShortcut: "mod-enter-multiline", prompt: "single line", macPlatform: true })).toBe(true);
    expect(shouldSubmitComposerOnEnter({ event: base, sendShortcut: "mod-enter-multiline", prompt: "line 1\nline 2", macPlatform: true })).toBe(false);
    expect(shouldSubmitComposerOnEnter({ event: { ...base, metaKey: true }, sendShortcut: "mod-enter-multiline", prompt: "line 1\nline 2", macPlatform: true })).toBe(true);

    // P2-7: inside codeBlock or listItem, plain Enter does not submit under "enter"; Mod+Enter still submits
    expect(shouldSubmitComposerOnEnter({ event: base, sendShortcut: "enter", prompt: "- item", macPlatform: true, inMultilineBlock: true })).toBe(false);
    expect(shouldSubmitComposerOnEnter({ event: { ...base, metaKey: true }, sendShortcut: "enter", prompt: "- item", macPlatform: true, inMultilineBlock: true })).toBe(true);
  });

  it("resolves one-shot opposite-mode modifier chords while running and preserves IME guards", () => {
    const base = { key: "Enter", shiftKey: false, altKey: false, ctrlKey: false, metaKey: false };

    // sendShortcut = "enter": Enter sends normally; Mod+Enter sends opposite while running
    expect(resolveComposerEnterSubmission({ event: base, sendShortcut: "enter", prompt: "hi", macPlatform: true, isRunning: true })).toEqual({ alternateModifier: false });
    expect(resolveComposerEnterSubmission({ event: { ...base, metaKey: true }, sendShortcut: "enter", prompt: "hi", macPlatform: true, isRunning: true })).toEqual({ alternateModifier: true });
    expect(resolveComposerEnterSubmission({ event: { ...base, ctrlKey: true }, sendShortcut: "enter", prompt: "hi", macPlatform: false, isRunning: true })).toEqual({ alternateModifier: true });
    expect(resolveComposerEnterSubmission({ event: { ...base, metaKey: true, shiftKey: true }, sendShortcut: "enter", prompt: "hi", macPlatform: true, isRunning: true })).toBeNull();
    // Idle: Mod+Enter submits normally (not alternate)
    expect(resolveComposerEnterSubmission({ event: { ...base, metaKey: true }, sendShortcut: "enter", prompt: "hi", macPlatform: true, isRunning: false })).toEqual({ alternateModifier: false });

    // sendShortcut = "mod-enter": Mod+Enter sends normally; Mod+Shift+Enter sends opposite while running
    expect(resolveComposerEnterSubmission({ event: { ...base, metaKey: true }, sendShortcut: "mod-enter", prompt: "hi", macPlatform: true, isRunning: true })).toEqual({ alternateModifier: false });
    expect(resolveComposerEnterSubmission({ event: { ...base, metaKey: true, shiftKey: true }, sendShortcut: "mod-enter", prompt: "hi", macPlatform: true, isRunning: true })).toEqual({ alternateModifier: true });
    expect(resolveComposerEnterSubmission({ event: { ...base, ctrlKey: true, shiftKey: true }, sendShortcut: "mod-enter", prompt: "hi", macPlatform: false, isRunning: true })).toEqual({ alternateModifier: true });
    expect(resolveComposerEnterSubmission({ event: { ...base, metaKey: true, shiftKey: true }, sendShortcut: "mod-enter", prompt: "hi", macPlatform: true, isRunning: false })).toBeNull();

    // sendShortcut = "mod-enter-multiline": Mod+Enter for single-line, Mod+Shift+Enter for multiline
    expect(resolveComposerEnterSubmission({ event: { ...base, metaKey: true }, sendShortcut: "mod-enter-multiline", prompt: "single line", macPlatform: true, isRunning: true })).toEqual({ alternateModifier: true });
    expect(resolveComposerEnterSubmission({ event: { ...base, metaKey: true }, sendShortcut: "mod-enter-multiline", prompt: "line 1\nline 2", macPlatform: true, isRunning: true })).toEqual({ alternateModifier: false });
    expect(resolveComposerEnterSubmission({ event: { ...base, metaKey: true, shiftKey: true }, sendShortcut: "mod-enter-multiline", prompt: "line 1\nline 2", macPlatform: true, isRunning: true })).toEqual({ alternateModifier: true });

    // Mod+Enter / Mod+Shift+Enter chords still submit during Korean/CJK IME composition (plain Enter stays blocked above).
    expect(resolveComposerEnterSubmission({ event: { ...base, metaKey: true, isComposing: true }, sendShortcut: "enter", prompt: "한글", macPlatform: true, isRunning: true })).toEqual({ alternateModifier: true });
    expect(resolveComposerEnterSubmission({ event: { ...base, metaKey: true, shiftKey: true, keyCode: 229 }, sendShortcut: "mod-enter", prompt: "한글", macPlatform: true, isRunning: true })).toEqual({ alternateModifier: true });
    expect(resolveComposerEnterSubmission({ event: { ...base, ctrlKey: true, isComposing: true }, sendShortcut: "mod-enter", prompt: "한글", macPlatform: false, isRunning: false })).toEqual({ alternateModifier: false });
  });
});

describe("composerDraftStore (per-thread & new-thread persistence, quota & malformed JSON safety)", () => {
  it("persists per-thread and new-thread drafts + large pastes across reload and clears on send", () => {
    const newKey = composerDraftKeyForThread(null);
    expect(newKey).toBe(NEW_THREAD_DRAFT_KEY);

    setComposerDraftText("t-1", "Draft for thread 1");
    const chip = createLargePasteChip("x".repeat(COMPOSER_PASTE_COLLAPSE_MIN_BYTES), { id: "p-1" });
    addComposerLargePaste("t-1", chip);
    setComposerDraftText(newKey, "New thread thought");
    flushComposerDraftPersistence();

    // Simulate reload by resetting in-memory state while keeping localStorage intact.
    __resetComposerDraftStoreForTests();
    expect(getComposerDraft("t-1").text).toBe("Draft for thread 1");
    expect(getComposerDraft("t-1").largePastes).toHaveLength(1);
    expect(getComposerDraft("t-1").largePastes[0]?.id).toBe("p-1");
    expect(getComposerDraft(newKey).text).toBe("New thread thought");

    // Clear after successful send removes entry from storage too.
    clearComposerDraft("t-1");
    __resetComposerDraftStoreForTests();
    expect(getComposerDraft("t-1").text).toBe("");
    expect(getComposerDraft("t-1").largePastes).toEqual([]);
  });

  it("expands or removes large paste chips cleanly", () => {
    setComposerDraftText("t-2", "Intro");
    const chip = createLargePasteChip("line A\nline B", { id: "p-inline" });
    addComposerLargePaste("t-2", chip);
    const expanded = expandComposerLargePaste("t-2", "p-inline");
    expect(expanded).toBe("Intro\n\nline A\nline B");
    expect(getComposerDraft("t-2").largePastes).toHaveLength(0);

    addComposerLargePaste("t-2", createLargePasteChip("keep", { id: "p-del" }));
    removeComposerLargePaste("t-2", "p-del");
    expect(getComposerDraft("t-2").largePastes).toHaveLength(0);
  });

  it("survives malformed JSON and QuotaExceededError without crashing", () => {
    storage.setItem(COMPOSER_DRAFTS_STORAGE_KEY, "{not-valid-json");
    __resetComposerDraftStoreForTests();
    expect(getComposerDraft("t-bad").text).toBe("");

    storage.throwOnSet = true;
    expect(() => setComposerDraft("t-quota", { text: "Still in memory" })).not.toThrow();
    expect(getComposerDraft("t-quota").text).toBe("Still in memory");
  });

  it("bounds persisted draft count to MAX_PERSISTED_DRAFTS and debounces high-frequency typing writes", () => {
    vi.useFakeTimers();
    try {
      const setItemSpy = vi.spyOn(storage, "setItem");
      for (let i = 0; i < MAX_PERSISTED_DRAFTS + 10; i += 1) {
        setComposerDraftText(`thread-${i}`, `draft ${i}`);
      }
      // High-frequency typing must not synchronously hammer localStorage on every keystroke.
      expect(setItemSpy).toHaveBeenCalledTimes(0);
      vi.advanceTimersByTime(COMPOSER_DRAFT_PERSIST_DEBOUNCE_MS);
      expect(setItemSpy).toHaveBeenCalledTimes(1);
      const raw = JSON.parse(storage.getItem(COMPOSER_DRAFTS_STORAGE_KEY)!) as { byKey: Record<string, unknown> };
      expect(Object.keys(raw.byKey).length).toBeLessThanOrEqual(MAX_PERSISTED_DRAFTS);
    } finally {
      vi.useRealTimers();
    }
  });
});

describe("composerPromptHistory (ArrowUp/ArrowDown stepping from empty composer)", () => {
  it("refuses to hijack ArrowUp on a non-empty draft, and steps backward/forward from an empty composer", () => {
    const entries = ["first prompt", "second prompt", "third prompt"];
    const draftChip = createLargePasteChip("a".repeat(COMPOSER_PASTE_COLLAPSE_MIN_BYTES), { id: "p-hist" });

    // P2-8: ArrowUp on a non-empty draft (text or largePastes) must NOT overwrite what the user is typing.
    expect(
      stepPromptHistory({
        direction: "backward",
        entries,
        cursor: null,
        currentText: "work in progress",
        currentLargePastes: [],
      }),
    ).toBeNull();
    expect(
      stepPromptHistory({
        direction: "backward",
        entries,
        cursor: null,
        currentText: "",
        currentLargePastes: [draftChip],
      }),
    ).toBeNull();

    // ArrowUp from an empty composer recalls newest entry.
    const up1 = stepPromptHistory({
      direction: "backward",
      entries,
      cursor: null,
      currentText: "",
      currentLargePastes: [],
    });
    expect(up1?.text).toBe("third prompt");
    expect(up1?.largePastes).toEqual([]);

    // ArrowUp again -> second prompt
    const up2 = stepPromptHistory({
      direction: "backward",
      entries,
      cursor: up1!.cursor,
      currentText: up1!.text,
      currentLargePastes: [],
    });
    expect(up2?.text).toBe("second prompt");

    // ArrowDown -> third prompt
    const down1 = stepPromptHistory({
      direction: "forward",
      entries,
      cursor: up2!.cursor,
      currentText: up2!.text,
      currentLargePastes: [],
    });
    expect(down1?.text).toBe("third prompt");

    // ArrowDown past newest -> returns to empty composer
    const down2 = stepPromptHistory({
      direction: "forward",
      entries,
      cursor: down1!.cursor,
      currentText: down1!.text,
      currentLargePastes: [],
    });
    expect(down2?.cursor).toBeNull();
    expect(down2?.text).toBe("");
    expect(down2?.largePastes).toEqual([]);
  });

  it("persists recorded prompts per thread and merges with timeline prompts without adjacent duplicates", () => {
    recordSentPrompt("t-1", "alpha");
    recordSentPrompt("t-1", "alpha"); // consecutive dup ignored
    recordSentPrompt("t-1", "beta");
    __resetPromptHistoryForTests();
    expect(getRecordedPrompts("t-1")).toEqual(["alpha", "beta"]);
    expect(mergePromptHistoryEntries(["zero", "alpha"], getRecordedPrompts("t-1"))).toEqual([
      "zero",
      "alpha",
      "beta",
    ]);

    // Malformed storage tolerance
    storage.setItem(COMPOSER_HISTORY_STORAGE_KEY, "broken");
    __resetPromptHistoryForTests();
    expect(getRecordedPrompts("t-1")).toEqual([]);
  });
});

describe("promptStashStore (persistent bounded stash, pop/restore, delete, shortcuts)", () => {
  it("stashes, persists across reload, pops on restore, and deletes cleanly", () => {
    const chip = createLargePasteChip("z".repeat(COMPOSER_PASTE_COLLAPSE_MIN_BYTES), { id: "p-stash" });
    const res = usePromptStashStore.getState().stashPrompt({
      prompt: "Investigate TipTap migration",
      largePastes: [chip],
      id: "s-1",
    });
    expect(res.written).toBe(true);
    expect(res.durable).toBe(true);
    expect(stashEntrySnippet(res.entry!)).toBe("Investigate TipTap migration");

    // Simulate reload
    __resetPromptStashForTests();
    expect(usePromptStashStore.getState().entries).toHaveLength(1);
    expect(usePromptStashStore.getState().entries[0]?.largePastes[0]?.id).toBe("p-stash");

    // Pop/restore removes entry
    const taken = usePromptStashStore.getState().takeEntry("s-1");
    expect(taken.entry?.prompt).toBe("Investigate TipTap migration");
    expect(usePromptStashStore.getState().entries).toHaveLength(0);

    // Delete works
    const res2 = usePromptStashStore.getState().stashPrompt({ prompt: "Delete me", id: "s-2" });
    expect(res2.written).toBe(true);
    expect(usePromptStashStore.getState().deleteEntry("s-2").removed).toBe(true);
    expect(usePromptStashStore.getState().entries).toHaveLength(0);
  });

  it("swaps stashed entry atomically (succeeds at MAX_STASH_ENTRIES and rolls back cleanly on QuotaExceededError)", () => {
    for (let i = 0; i < MAX_STASH_ENTRIES; i += 1) {
      expect(usePromptStashStore.getState().stashPrompt({ prompt: `entry ${i}`, id: `s-${i}` }).written).toBe(true);
    }
    // Even at 100/100 capacity, atomic swap succeeds without dropping entries
    const swapped = usePromptStashStore.getState().swapEntry("s-0", { prompt: "active draft" });
    expect(swapped.written).toBe(true);
    expect(swapped.entry?.prompt).toBe("entry 0");
    expect(usePromptStashStore.getState().entries).toHaveLength(MAX_STASH_ENTRIES);
    expect(usePromptStashStore.getState().entries[0]?.prompt).toBe("active draft");

    // P1-5: On QuotaExceededError, swapEntry leaves stash untouched and returns written=false
    storage.throwOnSet = true;
    const failedSwap = usePromptStashStore.getState().swapEntry("s-1", { prompt: "precious unsaved draft" });
    expect(failedSwap.written).toBe(false);
    expect(failedSwap.entry).toBeNull();
    expect(usePromptStashStore.getState().entries.some((e) => e.id === "s-1")).toBe(true);
  });

  it("enforces MAX_STASH_ENTRIES without dropping existing entries and handles malformed JSON / quota errors", () => {
    for (let i = 0; i < MAX_STASH_ENTRIES; i += 1) {
      expect(usePromptStashStore.getState().stashPrompt({ prompt: `entry ${i}` }).written).toBe(true);
    }
    const overflow = usePromptStashStore.getState().stashPrompt({ prompt: "overflow" });
    expect(overflow.full).toBe(true);
    expect(overflow.written).toBe(false);
    expect(usePromptStashStore.getState().entries).toHaveLength(MAX_STASH_ENTRIES);

    storage.setItem(PROMPT_STASH_STORAGE_KEY, "{corrupt");
    __resetPromptStashForTests();
    expect(usePromptStashStore.getState().entries).toEqual([]);

    storage.throwOnSet = true;
    const failed = usePromptStashStore.getState().stashPrompt({ prompt: "quota fail" });
    expect(failed.written).toBe(false);
    expect(usePromptStashStore.getState().entries).toHaveLength(0);
  });

  it("matches ONLY Mod+S (Cmd+S / Ctrl+S) and never hijacks Alt+S (Option+S -> ß on macOS)", () => {
    expect(isPromptStashShortcut({ key: "s", metaKey: true, ctrlKey: false, altKey: false, shiftKey: false }, true)).toBe(true);
    expect(isPromptStashShortcut({ key: "s", metaKey: false, ctrlKey: true, altKey: false, shiftKey: false }, false)).toBe(true);
    // P1-6: Alt+S must NOT trigger stash
    expect(isPromptStashShortcut({ key: "s", metaKey: false, ctrlKey: false, altKey: true, shiftKey: false }, true)).toBe(false);
    expect(isPromptStashShortcut({ key: "ß", code: "KeyS", metaKey: false, ctrlKey: false, altKey: true, shiftKey: false }, true)).toBe(false);
    expect(isPromptStashShortcut({ key: "s", metaKey: true, ctrlKey: false, altKey: false, shiftKey: true }, true)).toBe(false);
  });
});

describe("largePaste (5 KiB UTF-8 / 25-line threshold, smart bypasses, reverse unwrap, Cmd/Ctrl+Shift+V)", () => {
  it("triggers collapse at exact 5 KiB UTF-8 byte boundary and 25-line threshold including multibyte Korean text", () => {
    expect(evaluateLargePaste({ text: "a".repeat(COMPOSER_PASTE_COLLAPSE_MIN_BYTES - 1) }).disposition).toBe("inline");
    expect(evaluateLargePaste({ text: "a".repeat(COMPOSER_PASTE_COLLAPSE_MIN_BYTES) }).disposition).toBe("attachment");
    expect(evaluateLargePaste({ text: "a".repeat(COMPOSER_PASTE_COLLAPSE_MIN_BYTES), bypass: true }).disposition).toBe("inline");

    // 1,707 Korean chars = 5,121 UTF-8 bytes >= 5,120 even though .length is 1,707
    const multibyte = "가".repeat(1_707);
    expect(multibyte.length).toBeLessThan(COMPOSER_PASTE_COLLAPSE_MIN_BYTES);
    expect(utf8ByteLength(multibyte)).toBeGreaterThanOrEqual(COMPOSER_PASTE_COLLAPSE_MIN_BYTES);
    expect(evaluateLargePaste({ text: multibyte }).disposition).toBe("attachment");

    // 24 lines stays inline; 25 lines collapses even when < 5 KiB
    const lines24 = Array.from({ length: COMPOSER_PASTE_COLLAPSE_MIN_LINES - 1 }, (_, i) => `l${i}`).join("\n");
    const lines25 = Array.from({ length: COMPOSER_PASTE_COLLAPSE_MIN_LINES }, (_, i) => `l${i}`).join("\n");
    expect(evaluateLargePaste({ text: lines24 }).disposition).toBe("inline");
    expect(evaluateLargePaste({ text: lines25 }).disposition).toBe("attachment");

    // Smart bypasses: single URL and inside code block stay inline unless exceeding 120K limit
    const longUrl = `https://example.com/${"x".repeat(COMPOSER_PASTE_COLLAPSE_MIN_BYTES)}`;
    expect(evaluateLargePaste({ text: longUrl }).disposition).toBe("inline");
    expect(evaluateLargePaste({ text: "a".repeat(COMPOSER_PASTE_COLLAPSE_MIN_BYTES), inCodeBlock: true }).disposition).toBe("inline");
    expect(evaluateLargePaste({ text: longUrl, wouldExceedInputLimit: true }).disposition).toBe("attachment");
  });

  it("expands only non-uploaded collapsed large-paste pills in exact insertion order and guards 25K inline unwrap", () => {
    const p1 = createLargePasteChip("FIRST_BLOCK\nline 2", { id: "p1", existingNames: [] });
    const p2 = createLargePasteChip("SECOND_BLOCK", { id: "p2", existingNames: [p1.fileName] });
    expect(p1.fileName).toBe("pasted-text.txt");
    expect(p2.fileName).toBe("pasted-text-2.txt");
    expect(p1.label).toContain("2 lines");
    expect(expandComposerPayload("Please review:", [p1, p2])).toBe(
      "Please review:\n\nFIRST_BLOCK\nline 2\n\nSECOND_BLOCK",
    );
    // Chips backed by live ready .txt uploads are omitted from inline text expansion.
    expect(expandComposerPayload("Please review:", [p1, p2], new Set(["p1"]))).toBe(
      "Please review:\n\nSECOND_BLOCK",
    );
    expect(expandComposerPayload("", [p1, p2])).toBe("FIRST_BLOCK\nline 2\n\nSECOND_BLOCK");
    expect(expandComposerPayload("plain only", [])).toBe("plain only");

    // 25K inline unwrap safety guard refuses oversized chips without mutating draft
    const huge = createLargePasteChip("z".repeat(COMPOSER_PASTE_INLINE_UNWRAP_MAX_CHARS + 1), { id: "p-huge" });
    expect(huge.canInlineUnwrap).toBe(false);
    addComposerLargePaste("t-unwrap-cap", huge);
    expect(expandComposerLargePaste("t-unwrap-cap", "p-huge")).toBeNull();
    expect(getComposerDraft("t-unwrap-cap").largePastes).toHaveLength(1);
  });

  it("splits local workspace non-media drops into zero-copy @ chips while uploading NSIRD_*, media, and remote drops", () => {
    const srcFile = new File(["const x = 1;"], "index.ts", { type: "text/plain" });
    const imgFile = new File(["png"], "shot.png", { type: "image/png" });
    const dragTempFile = new File(["temp"], "preview.txt", { type: "text/plain" });
    const paths = new Map<File, string>([
      [srcFile, "/Users/dev/repo/src/index.ts"],
      [imgFile, "/Users/dev/repo/shot.png"],
      [dragTempFile, "/var/folders/ab/cd/T/TemporaryItems/NSIRD_Preview/preview.txt"],
    ]);
    const local = splitDroppedComposerFiles({
      files: [srcFile, imgFile, dragTempFile],
      workspaceCwd: "/Users/dev/repo",
      remote: false,
      resolveFilePath: (f) => paths.get(f) ?? null,
    });
    expect(local.workspaceChips).toHaveLength(1);
    expect(local.workspaceChips[0]?.attrs.source).toContain("src/index.ts");
    expect(local.uploadFiles).toEqual([imgFile, dragTempFile]);

    const remote = splitDroppedComposerFiles({
      files: [srcFile],
      workspaceCwd: "/Users/dev/repo",
      remote: true,
      resolveFilePath: (f) => paths.get(f) ?? null,
    });
    expect(remote.workspaceChips).toHaveLength(0);
    expect(remote.uploadFiles).toEqual([srcFile]);
  });

  it("detects Cmd+Shift+V (mac) / Ctrl+Shift+V (non-mac) and arms one-shot paste window", () => {
    expect(
      isPasteAsPlainTextShortcut({ key: "V", code: "KeyV", metaKey: true, ctrlKey: false, altKey: false, shiftKey: true }, true),
    ).toBe(true);
    expect(
      isPasteAsPlainTextShortcut({ key: "v", code: "KeyV", metaKey: false, ctrlKey: true, altKey: false, shiftKey: true }, false),
    ).toBe(true);
    // Non-Latin layout fallback via KeyV
    expect(
      isPasteAsPlainTextShortcut({ key: "ㅍ", code: "KeyV", metaKey: true, ctrlKey: false, altKey: false, shiftKey: true }, true),
    ).toBe(true);
    expect(
      isPasteAsPlainTextShortcut({ key: "v", code: "KeyV", metaKey: true, ctrlKey: false, altKey: false, shiftKey: false }, true),
    ).toBe(false);

    const arm = createPasteAsTextArm(1000);
    expect(arm.isArmed(100)).toBe(false);
    arm.arm(100);
    expect(arm.isArmed(500)).toBe(true);
    expect(arm.consume(500)).toBe(true);
    // One-shot consume clears arm
    expect(arm.consume(501)).toBe(false);
    // Expired arm returns false
    arm.arm(100);
    expect(arm.consume(1200)).toBe(false);
  });
});
