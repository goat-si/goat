import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { Editor } from "@tiptap/core";
import StarterKit from "@tiptap/starter-kit";
import {
  parseMarkdownToTiptapContent,
  resolveComposerEnterSubmission,
  serializeComposerDoc,
  shouldSubmitComposerOnEnter,
} from "./composerMarkdown.ts";
import {
  __resetComposerDraftStoreForTests,
  addComposerLargePaste,
  clearComposerDraft,
  COMPOSER_DRAFTS_STORAGE_KEY,
  composerDraftKeyForThread,
  expandComposerLargePaste,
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
  createLargePasteChip,
  createPasteAsTextArm,
  expandComposerPayload,
  isPasteAsPlainTextShortcut,
  LARGE_PASTE_THRESHOLD_BYTES,
  shouldCollapseLargePaste,
  utf8ByteLength,
} from "./largePaste.ts";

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
    const chip = createLargePasteChip("x".repeat(LARGE_PASTE_THRESHOLD_BYTES), { id: "p-1" });
    addComposerLargePaste("t-1", chip);
    setComposerDraftText(newKey, "New thread thought");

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

  it("bounds persisted draft count to MAX_PERSISTED_DRAFTS", () => {
    for (let i = 0; i < MAX_PERSISTED_DRAFTS + 10; i += 1) {
      setComposerDraftText(`thread-${i}`, `draft ${i}`);
    }
    const raw = JSON.parse(storage.getItem(COMPOSER_DRAFTS_STORAGE_KEY)!) as { byKey: Record<string, unknown> };
    expect(Object.keys(raw.byKey).length).toBeLessThanOrEqual(MAX_PERSISTED_DRAFTS);
  });
});

describe("composerPromptHistory (ArrowUp/ArrowDown stepping from empty composer)", () => {
  it("refuses to hijack ArrowUp on a non-empty draft, and steps backward/forward from an empty composer", () => {
    const entries = ["first prompt", "second prompt", "third prompt"];
    const draftChip = createLargePasteChip("a".repeat(LARGE_PASTE_THRESHOLD_BYTES), { id: "p-hist" });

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
    const chip = createLargePasteChip("z".repeat(LARGE_PASTE_THRESHOLD_BYTES), { id: "p-stash" });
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

describe("largePaste (32KB UTF-8 threshold, payload expansion, Cmd/Ctrl+Shift+V)", () => {
  it("triggers collapse at exact 32KB UTF-8 byte boundary including multibyte characters", () => {
    expect(shouldCollapseLargePaste("a".repeat(LARGE_PASTE_THRESHOLD_BYTES - 1))).toBe(false);
    expect(shouldCollapseLargePaste("a".repeat(LARGE_PASTE_THRESHOLD_BYTES))).toBe(true);
    expect(shouldCollapseLargePaste("a".repeat(LARGE_PASTE_THRESHOLD_BYTES), { bypass: true })).toBe(false);

    // 11,000 Korean chars = 33,000 UTF-8 bytes >= 32,768 even though .length is 11,000
    const multibyte = "가".repeat(11_000);
    expect(multibyte.length).toBeLessThan(LARGE_PASTE_THRESHOLD_BYTES);
    expect(utf8ByteLength(multibyte)).toBeGreaterThanOrEqual(LARGE_PASTE_THRESHOLD_BYTES);
    expect(shouldCollapseLargePaste(multibyte)).toBe(true);
  });

  it("expands multiple collapsed large-paste pills in exact insertion order", () => {
    const p1 = createLargePasteChip("FIRST_BLOCK\nline 2", { id: "p1" });
    const p2 = createLargePasteChip("SECOND_BLOCK", { id: "p2" });
    expect(p1.label).toContain("2 lines");
    expect(expandComposerPayload("Please review:", [p1, p2])).toBe(
      "Please review:\n\nFIRST_BLOCK\nline 2\n\nSECOND_BLOCK",
    );
    expect(expandComposerPayload("", [p1, p2])).toBe("FIRST_BLOCK\nline 2\n\nSECOND_BLOCK");
    expect(expandComposerPayload("plain only", [])).toBe("plain only");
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
