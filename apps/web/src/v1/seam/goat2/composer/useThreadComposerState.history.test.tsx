// @vitest-environment jsdom
// Prompt history browsing ends for good once the text leaves the recalled entry (the cursor is let go in the render
// that sees the edit), so editing back to the same text and pressing ArrowDown does not replace it with the saved draft.
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { __resetComposerDraftStoreForTests } from "./composerDraftStore.ts";
import { __resetPromptHistoryForTests } from "./composerPromptHistory.ts";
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

function mount(threadId: string): { readonly current: ThreadComposerState } {
  const latest = {} as { current: ThreadComposerState };
  function Harness() {
    latest.current = useThreadComposerState({ threadId, editorRef: { current: null } });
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
