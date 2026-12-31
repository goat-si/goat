// @vitest-environment jsdom
// discipline-allow: test-bloat-ratio covers composerPromptHistory.ts through the hook that writes it
// Prompt history browsing ends for good once the text leaves the recalled entry (the cursor is let go in the render
// that sees the edit), so editing back to the same text and pressing ArrowDown does not replace it with the saved draft.
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { __resetComposerDraftStoreForTests } from "./composerDraftStore.ts";
import { __resetPromptHistoryForTests, COMPOSER_HISTORY_STORAGE_KEY, forgetScrubbedPrompts, getRecordedPrompts, MAX_HISTORY_ENTRIES_PER_THREAD, recordSentPrompt } from "./composerPromptHistory.ts";
import { __resetPromptStashForTests } from "./promptStashStore.ts";
import { useThreadComposerState, type ThreadComposerState } from "./useThreadComposerState.ts";

let host: HTMLDivElement;
let root: Root;

beforeEach(() => {
  window.localStorage.clear();
  __resetComposerDraftStoreForTests();
  __resetPromptHistoryForTests();
  __resetPromptStashForTests();
  host = document.createElement("div");
  document.body.appendChild(host);
  root = createRoot(host);
});

afterEach(() => {
  act(() => root.unmount());
  host.remove();
});

type Lines = ReadonlyArray<{ readonly type: string; readonly seq: number }>;

function mount(threadId: string | null, lines?: Lines): { readonly current: ThreadComposerState } {
  const latest = {} as { current: ThreadComposerState };
  function Harness() {
    latest.current = useThreadComposerState({ threadId, lines, editorRef: { current: null } });
    return null;
  }
  act(() => root.render(createElement(Harness)));
  return latest;
}

describe("useThreadComposerState prompt history cursor", () => {
  it("walks back and forward to the saved draft while the recalled text is untouched", () => {
    const state = mount("t-history-walk");
    act(() => state.current.recordSent("first"));
    act(() => { expect(state.current.navigateHistory("backward")).toBe(true); });
    expect(state.current.draft).toBe("first");
    act(() => { expect(state.current.navigateHistory("forward")).toBe(true); });
    expect(state.current.draft).toBe("");
  });

  it("stops browsing after an edit away from the recalled entry, even when the text is edited back", () => {
    const state = mount("t-history-edit");
    act(() => state.current.recordSent("first"));
    act(() => { expect(state.current.navigateHistory("backward")).toBe(true); });
    act(() => state.current.setDraft("first!"));
    act(() => state.current.setDraft("first"));
    act(() => { expect(state.current.navigateHistory("forward")).toBe(false); });
    expect(state.current.draft).toBe("first");
  });
});

describe("sent prompts in browser storage", () => {
  const stored = () => JSON.stringify({ ...window.localStorage });

  it("leave out a message with a key, and keep one that only looks like it", async () => {
    const state = mount("t-history-key");
    await act(async () => {
      state.current.recordSent("use ghp_abcdefghij1234567890klmnop");
      state.current.recordSent("a task-list");
      await vi.dynamicImportSettled();
    });
    expect(stored()).not.toContain("ghp_abcdefghij");
    expect(getRecordedPrompts("t-history-key")).toEqual(["a task-list"]);
    expect(getRecordedPrompts(null)).toEqual(["a task-list"]);
  });

  it("go once the host took a secret out of the thread, and later ones stay when the same line is read again", () => {
    const other = mount("t-other");
    act(() => other.current.recordSent("elsewhere"));
    const earlier = mount("t-scrubbed");
    act(() => earlier.current.recordSent("my password is swordfish"));
    const lines = [{ type: "input.accepted", seq: 3 }, { type: "secret.scrubbed", seq: 9 }];
    const state = mount("t-scrubbed", lines);
    expect(stored()).not.toContain("swordfish");
    expect(getRecordedPrompts(null)).toEqual(["elsewhere"]);
    act(() => state.current.recordSent("thanks"));
    __resetPromptHistoryForTests();
    mount("t-other");
    mount("t-scrubbed", [...lines]);
    expect(getRecordedPrompts("t-scrubbed")).toEqual(["thanks"]);
    mount("t-scrubbed", [...lines, { type: "secret.scrubbed", seq: 12 }]);
    expect(getRecordedPrompts("t-scrubbed")).toEqual([]);
  });

  it("can all be forgotten: the first of a new thread, those of another window and those a full list let go", () => {
    const fresh = mount(null);
    act(() => fresh.current.recordSent("first swordfish", "t-new"));
    recordSentPrompt("t-new", "second");
    const before = window.localStorage.getItem(COMPOSER_HISTORY_STORAGE_KEY)!;
    forgetScrubbedPrompts("t-new", 5);
    expect(stored()).not.toContain("swordfish");
    // Another window forgets first, and this one records after that.
    window.localStorage.setItem(COMPOSER_HISTORY_STORAGE_KEY, before);
    recordSentPrompt("t-x", "x");
    window.localStorage.setItem(COMPOSER_HISTORY_STORAGE_KEY, JSON.stringify({ version: 1, global: [], byThread: {}, threadOrder: [] }));
    recordSentPrompt("t-x", "y");
    expect(getRecordedPrompts(null)).toEqual(["y"]);
    for (let index = 0; index <= MAX_HISTORY_ENTRIES_PER_THREAD; index += 1) recordSentPrompt("t-long", "prompt " + index);
    forgetScrubbedPrompts("t-long", 5);
    expect(getRecordedPrompts(null)).toEqual(["y"]);
  });

  it("follow each thread of a bot by itself", () => {
    recordSentPrompt("bot:b", "old");
    forgetScrubbedPrompts("bot:b", 500, null, "t-1");
    recordSentPrompt("bot:b", "new swordfish");
    forgetScrubbedPrompts("bot:b", 20, null, "t-2");
    expect(getRecordedPrompts("bot:b")).toEqual([]);
  });
});
