// @vitest-environment jsdom
// /board in the thread composer (Cycle 06): listed only when the thread has a board here, and picking it clears the
// trigger and calls onOpenBoard (ThreadMode toggles the right panel's Board tab), through the real editor and menu.
import { act, createElement, useRef, useState } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, expect, it } from "vitest";
import { ComposerPromptEditor, type ComposerEditorHandle } from "./ComposerPromptEditor.tsx";
import { ComposerTriggerMenu } from "./ComposerTriggerMenu.tsx";
import { useComposerTriggers } from "./useComposerTriggers.ts";
import { __resetComposerTriggerCachesForTests } from "./useComposerTriggerSources.ts";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

let host: HTMLDivElement;
let root: Root;
beforeEach(() => {
  window.localStorage.clear();
  __resetComposerTriggerCachesForTests();
  host = document.createElement("div");
  document.body.appendChild(host);
  root = createRoot(host);
});
afterEach(() => {
  act(() => root.unmount());
  host.remove();
  document.querySelectorAll("body > [data-v1-portal]").forEach((el) => el.remove());
});

function render(boardAvailable: boolean) {
  const opened: number[] = [];
  const state: { editor: ComposerEditorHandle | null; value: string } = { editor: null, value: "" };
  function Harness() {
    const [value, setValue] = useState("");
    const ref = useRef<ComposerEditorHandle | null>(null);
    const triggers = useComposerTriggers({
      cwd: "/repo", threadId: "t-board", sideChatAvailable: false, canFork: true, boardAvailable, editorRef: ref,
      onOpenBoard: () => opened.push(1),
    });
    return createElement("div", null,
      createElement(ComposerPromptEditor, {
        ref: (instance: ComposerEditorHandle | null) => { ref.current = instance; state.editor = instance; },
        value, placeholder: "Ask anything",
        onChange: (next: string) => { state.value = next; setValue(next); },
        onSubmit: () => {}, onTriggerEvent: triggers.onTriggerEvent, onEditorKeyDown: triggers.onEditorKeyDown,
      }),
      createElement(ComposerTriggerMenu, {
        open: triggers.open, triggerKind: triggers.trigger?.kind ?? null, items: triggers.items,
        highlightedIndex: triggers.highlightedIndex, isLoading: triggers.isLoading, emptyMessage: triggers.emptyMessage,
        onHighlightIndex: triggers.setHighlightedIndex, onSelect: triggers.selectItem, onDismiss: triggers.dismiss,
      }));
  }
  act(() => root.render(createElement(Harness)));
  const type = (text: string) => act(() => { state.editor!.insertText(text); });
  return { opened, state, type };
}

it("picking /board clears the trigger and opens the board", () => {
  const { opened, state, type } = render(true);
  type("/boa");
  const option = document.querySelector<HTMLElement>('[data-composer-item-id="slash:board"]');
  expect(option?.textContent).toContain("/board");
  act(() => option!.click());
  expect(state.value).toBe("");
  expect(opened).toEqual([1]);
});

it("does not offer /board for a thread without a board here", () => {
  const { opened, type } = render(false);
  type("/boa");
  expect(document.querySelector('[data-composer-item-id="slash:board"]')).toBeNull();
  expect(opened).toEqual([]);
});
