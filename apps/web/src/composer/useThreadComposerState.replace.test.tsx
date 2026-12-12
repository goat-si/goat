// @vitest-environment jsdom
// P15-2: replaceLargePaste swaps a chip for its revision in place and moves its upload; chips with no upload in this page
// (a draft restored after a reload, a paste made while uploads were off) start one when uploads can start.
import { act, createElement, useRef } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, expect, it } from "vitest";
import type { ComposerEditorHandle } from "./ComposerPromptEditor.tsx";
import { __resetComposerDraftStoreForTests, getComposerDraft, setComposerDraft } from "./composerDraftStore.ts";
import { createLargePasteChip, type LargePasteChip } from "./largePaste.ts";
import { useThreadComposerState } from "./useThreadComposerState.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

let host: HTMLDivElement;
let root: Root;
beforeEach(() => {
  __resetComposerDraftStoreForTests({ clearStorage: true });
  host = document.createElement("div");
  document.body.appendChild(host);
  root = createRoot(host);
});
afterEach(() => {
  act(() => root.unmount());
  host.remove();
  __resetComposerDraftStoreForTests({ clearStorage: true });
});

function mount(options: { readonly threadId: string; readonly available: boolean; readonly side?: boolean }) {
  const uploaded: string[] = [];
  const released: string[] = [];
  let state: ReturnType<typeof useThreadComposerState> | null = null;
  let sideText = "";
  function Harness(props: { readonly available: boolean }) {
    const editorRef = useRef<ComposerEditorHandle | null>(null);
    state = useThreadComposerState({
      threadId: options.threadId,
      editorRef,
      ...(options.side ? { sideChatDraft: { draft: sideText, setDraft: (next) => { sideText = typeof next === "function" ? next(sideText) : next; } } } : {}),
      onPasteUpload: (chip) => uploaded.push(chip.id),
      onReleasePasteUpload: (chipId) => released.push(chipId),
      pasteUploadsAvailable: props.available,
    });
    return null;
  }
  act(() => root.render(createElement(Harness, { available: options.available })));
  return {
    uploaded,
    released,
    state: () => state!,
    setAvailable: (available: boolean) => act(() => root.render(createElement(Harness, { available }))),
  };
}

function revisionOf(chip: LargePasteChip, text: string): LargePasteChip {
  return { ...createLargePasteChip(text, { id: "paste-rev-" + chip.id }), fileName: chip.fileName };
}

it("swaps a chip for its revision in place, releases the old upload and uploads the revision", () => {
  const view = mount({ threadId: "t-replace", available: true });
  act(() => view.state().handleLargePaste("first\n".repeat(30)));
  act(() => view.state().handleLargePaste("second\n".repeat(30)));
  const [first, second] = view.state().largePastes;
  const revision = revisionOf(first!, "first edited\n".repeat(30));
  let accepted = false;
  act(() => { accepted = view.state().replaceLargePaste(first!.id, revision); });
  expect(accepted).toBe(true);
  expect(view.state().largePastes.map((chip) => chip.id)).toEqual([revision.id, second!.id]);
  expect(getComposerDraft("t-replace").largePastes.map((chip) => chip.id)).toEqual([revision.id, second!.id]);
  expect(view.released).toEqual([first!.id]);
  expect(view.uploaded).toEqual([first!.id, second!.id, revision.id]);
  // Undo is the same swap back to the previous chip.
  act(() => { accepted = view.state().replaceLargePaste(revision.id, first!); });
  expect(accepted).toBe(true);
  expect(view.state().largePastes).toEqual([first, second]);
  expect(view.uploaded.at(-1)).toBe(first!.id);
});

it("refuses a revision whose text another chip already holds, and a chip that is gone", () => {
  const view = mount({ threadId: "t-duplicate", available: true });
  act(() => view.state().handleLargePaste("one\n".repeat(30)));
  act(() => view.state().handleLargePaste("two\n".repeat(30)));
  const [first, second] = view.state().largePastes;
  let accepted = true;
  act(() => { accepted = view.state().replaceLargePaste(first!.id, revisionOf(first!, second!.text)); });
  expect(accepted).toBe(false);
  act(() => { accepted = view.state().replaceLargePaste("paste-missing", revisionOf(first!, "x\n".repeat(30))); });
  expect(accepted).toBe(false);
  expect(view.state().largePastes).toEqual([first, second]);
  expect(view.released).toEqual([]);
});

it("swaps side-chat chips without uploading them", () => {
  const view = mount({ threadId: "t-side", available: false, side: true });
  act(() => view.state().handleLargePaste("side\n".repeat(30)));
  const [chip] = view.state().largePastes;
  const revision = revisionOf(chip!, "side edited\n".repeat(30));
  act(() => { view.state().replaceLargePaste(chip!.id, revision); });
  expect(view.state().largePastes).toEqual([revision]);
  expect(view.uploaded).toEqual([]);
});

it("starts uploads for chips restored from a saved draft once uploads can start", () => {
  const restored = createLargePasteChip("restored\n".repeat(40), { id: "paste-restored" });
  setComposerDraft("t-restored", { text: "", largePastes: [restored] });
  const view = mount({ threadId: "t-restored", available: false });
  expect(view.uploaded).toEqual([]);
  view.setAvailable(true);
  expect(view.uploaded).toEqual(["paste-restored"]);
  // Re-rendering with uploads still available asks no further.
  view.setAvailable(true);
  expect(view.uploaded).toEqual(["paste-restored"]);
});
