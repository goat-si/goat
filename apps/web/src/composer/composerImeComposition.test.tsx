// @vitest-environment jsdom
// P14-6 pillar 2: an IME composition update (Korean, Japanese, Chinese, dead keys) costs the same on a 3-line and a
// 3,000-line draft. While ProseMirror composes, the editor's update handler neither builds the document's text
// (doc.textContent), serializes it, nor reaches the draft store, so nothing is written to localStorage; compositionend
// hands the composed text over once.
import type { Editor } from "@tiptap/core";
import { Node as ProseMirrorNode } from "@tiptap/pm/model";
import { TextSelection } from "@tiptap/pm/state";
import { act, createElement, useRef } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { ComposerPromptEditor, type ComposerEditorHandle } from "./ComposerPromptEditor.tsx";
import { __resetComposerDraftStoreForTests, getComposerDraft, setComposerDraftText } from "./composerDraftStore.ts";
import { composerNodeHasText } from "./composerEditorPerf.ts";
import { __resetPromptHistoryForTests } from "./composerPromptHistory.ts";
import { useThreadComposerState } from "./useThreadComposerState.ts";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const THREAD = "t-ime-scan";
let host: HTMLDivElement;
let root: Root;
let idleQueue: Array<() => void> = [];

beforeEach(() => {
  vi.useFakeTimers();
  idleQueue = [];
  vi.stubGlobal("requestIdleCallback", (run: () => void) => idleQueue.push(run));
  vi.stubGlobal("cancelIdleCallback", () => {});
  window.localStorage.clear();
  __resetComposerDraftStoreForTests({ clearStorage: true });
  __resetPromptHistoryForTests();
  host = document.createElement("div");
  document.body.appendChild(host);
  root = createRoot(host);
});

afterEach(() => {
  act(() => root.unmount());
  host.remove();
  __resetComposerDraftStoreForTests({ clearStorage: true });
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
  vi.useRealTimers();
});

function settleStorageWrites(): void {
  vi.advanceTimersByTime(5_000);
  const queued = idleQueue;
  idleQueue = [];
  for (const run of queued) run();
}

it("keeps an active IME composition free of whole-document scans, serialization and storage writes", () => {
  const lines = Array.from({ length: 3_000 }, (_, index) => "line " + index + " of a long pasted log").join("\n");
  setComposerDraftText(THREAD, lines);
  settleStorageWrites();
  const changes: string[] = [];
  function Harness() {
    const editorRef = useRef<ComposerEditorHandle | null>(null);
    const state = useThreadComposerState({ threadId: THREAD, editorRef });
    return createElement(ComposerPromptEditor, {
      ref: editorRef,
      value: state.draft,
      placeholder: "Ask anything",
      onChange: (next: string) => {
        changes.push(next);
        state.setDraft(next);
      },
      onSubmit: () => {},
    });
  }
  act(() => root.render(createElement(Harness)));
  const textbox = host.querySelector<HTMLElement>('[role="textbox"]');
  const editor = (textbox as unknown as { editor?: Editor } | null)?.editor;
  if (!textbox || !editor) throw new Error("composer editor did not mount");
  expect(editor.state.doc.childCount).toBe(3_000);
  act(() => editor.view.dispatch(editor.state.tr.setSelection(TextSelection.atEnd(editor.state.doc))));

  const textContent = vi.spyOn(ProseMirrorNode.prototype, "textContent", "get");
  const setItem = vi.spyOn(Storage.prototype, "setItem");
  act(() => {
    textbox.dispatchEvent(new Event("compositionstart", { bubbles: true }));
  });
  expect(editor.view.composing).toBe(true);
  // Each compositionupdate step lands as a transaction while ProseMirror composes: ㅎ, 하, 한, 한ㄱ, 한그, 한글.
  for (const step of ["ㅎ", "하", "한", "한ㄱ", "한그", "한글"]) {
    act(() => {
      const { from } = editor.state.selection;
      const replaceFrom = from - (step.length > 1 || step === "하" ? 1 : 0);
      editor.view.dispatch(editor.state.tr.insertText(step, Math.max(1, replaceFrom), from));
    });
  }
  settleStorageWrites();
  const docScans = textContent.mock.contexts.filter((node) => (node as ProseMirrorNode).type.name === "doc");
  expect(docScans).toHaveLength(0);
  expect(changes).toEqual([]);
  expect(setItem).not.toHaveBeenCalled();

  // compositionend hands the composed text to the draft once; it then reaches storage in an idle period.
  act(() => {
    textbox.dispatchEvent(new Event("compositionend", { bubbles: true }));
  });
  expect(changes).toHaveLength(1);
  expect(changes[0]?.endsWith("한글")).toBe(true);
  expect(getComposerDraft(THREAD).text).toBe(changes[0]);
  expect(setItem).not.toHaveBeenCalled();
  settleStorageWrites();
  expect(setItem).toHaveBeenCalledTimes(1);
});

it("answers emptiness like doc.textContent without building it", () => {
  const editorHost = document.createElement("div");
  document.body.appendChild(editorHost);
  function Probe() {
    return createElement(ComposerPromptEditor, { value: "", placeholder: "Ask", onChange: () => {}, onSubmit: () => {} });
  }
  act(() => root.render(createElement(Probe)));
  const editor = (host.querySelector('[role="textbox"]') as unknown as { editor?: Editor } | null)?.editor;
  if (!editor) throw new Error("composer editor did not mount");
  for (const content of ["", "x", "<p></p><p></p>", "<p><br></p>", "<p></p><p>tail</p>", "<p>   </p>"]) {
    act(() => editor.commands.setContent(content, { emitUpdate: false }));
    expect(composerNodeHasText(editor.state.doc)).toBe(editor.state.doc.textContent.length > 0);
  }
  editorHost.remove();
});
