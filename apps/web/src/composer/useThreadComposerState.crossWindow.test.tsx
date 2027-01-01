// @vitest-environment jsdom
// #5628: a pasted-text chip that reaches an open composer without being pasted there (another window's draft write
// when a popout docks back, a failed send's restore) starts its upload, and an upload staged for a chip that left the
// draft (another window sent or removed it, also while this composer was offline or unmounted) is let go, except while
// a send is in flight, whose message may already name it.
import { act, createElement, useRef, useSyncExternalStore } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, expect, it } from "vitest";
import type { ComposerEditorHandle } from "./ComposerPromptEditor.tsx";
import { __resetComposerDraftStoreForTests, getComposerDraft, setComposerDraft } from "./composerDraftStore.ts";
import { createLargePasteChip } from "./largePaste.ts";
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

/** The uploads staged for one draft, kept outside the composer as useComposerAttachmentUploads keeps them. */
function stagedUploads(initial: ReadonlyArray<string> = []) {
  let ids: ReadonlyArray<string> = initial;
  const listeners = new Set<() => void>();
  const write = (next: ReadonlyArray<string>) => {
    ids = next;
    for (const listener of listeners) listener();
  };
  return {
    subscribe: (listener: () => void) => {
      listeners.add(listener);
      return () => listeners.delete(listener);
    },
    read: () => ids,
    add: (id: string) => { if (!ids.includes(id)) write([...ids, id]); },
    remove: (id: string) => write(ids.filter((staged) => staged !== id)),
  };
}

function mount(options: { readonly threadId: string; readonly available: boolean; readonly staged?: ReturnType<typeof stagedUploads> }) {
  const staged = options.staged ?? stagedUploads();
  const uploaded: string[] = [];
  const released: string[] = [];
  let state: ReturnType<typeof useThreadComposerState> | null = null;
  function Harness(props: { readonly available: boolean; readonly held: boolean }) {
    const editorRef = useRef<ComposerEditorHandle | null>(null);
    const ids = useSyncExternalStore(staged.subscribe, staged.read, staged.read);
    state = useThreadComposerState({
      threadId: options.threadId,
      editorRef,
      onPasteUpload: (chip) => {
        uploaded.push(chip.id);
        if (props.available) staged.add(chip.id);
      },
      onReleasePasteUpload: (chipId) => {
        released.push(chipId);
        staged.remove(chipId);
      },
      pasteUploadsAvailable: props.available,
      pasteUploadChipIds: ids,
      pasteUploadsHeld: props.held,
    });
    return null;
  }
  const render = (available: boolean, held: boolean) =>
    act(() => root.render(createElement(Harness, { available, held })));
  render(options.available, false);
  return { uploaded, released, staged, state: () => state!, render };
}

const chip = (name: string) => createLargePasteChip((name + "\n").repeat(40), { id: "paste-" + name });

it("uploads a chip another window wrote into this draft, and lets it go when another window removes it", () => {
  const view = mount({ threadId: "t-popout", available: true });
  const synced = chip("synced");
  // The popout docked back: its draft write reaches this window's store (composerDraftStore adopt).
  act(() => setComposerDraft("t-popout", { text: "", largePastes: [synced] }));
  expect(view.uploaded).toEqual([synced.id]);
  expect(view.staged.read()).toEqual([synced.id]);
  // Re-renders with nothing changed ask no further.
  view.render(true, false);
  expect(view.uploaded).toEqual([synced.id]);
  // Sent or removed in the other window: this window's upload of it would ride with the next message.
  act(() => setComposerDraft("t-popout", { text: "", largePastes: [] }));
  expect(view.released).toEqual([synced.id]);
  expect(view.staged.read()).toEqual([]);
});

it("uploads a chip a failed send puts back after its upload was let go", () => {
  const view = mount({ threadId: "t-restore", available: true });
  act(() => view.state().handleLargePaste("restored\n".repeat(40)));
  const [pasted] = view.state().largePastes;
  const snapshot = view.state().snapshotForSend();
  act(() => view.state().removeLargePaste(pasted!.id));
  expect(view.released).toEqual([pasted!.id]);
  act(() => view.state().restoreAfterFailedSend(snapshot));
  expect(getComposerDraft("t-restore").largePastes.map((item) => item.id)).toEqual([pasted!.id]);
  expect(view.uploaded).toEqual([pasted!.id, pasted!.id]);
  expect(view.staged.read()).toEqual([pasted!.id]);
});

it("keeps a staged upload while a send is in flight and lets it go once the send settles", () => {
  const view = mount({ threadId: "t-held", available: true });
  act(() => view.state().handleLargePaste("held\n".repeat(40)));
  const [pasted] = view.state().largePastes;
  view.render(true, true);
  act(() => setComposerDraft("t-held", { text: "", largePastes: [] }));
  expect(view.released).toEqual([]);
  view.render(true, false);
  expect(view.released).toEqual([pasted!.id]);
});

it("lets go of an upload whose chip left the draft while the composer was offline or unmounted", () => {
  const gone = chip("gone");
  const kept = chip("kept");
  setComposerDraft("t-offline", { text: "", largePastes: [kept] });
  const view = mount({ threadId: "t-offline", available: false, staged: stagedUploads([gone.id, kept.id]) });
  expect(view.released).toEqual([gone.id]);
  expect(view.staged.read()).toEqual([kept.id]);
  // Uploads come back: the kept chip already has its upload, so nothing is asked.
  view.render(true, false);
  expect(view.uploaded).toEqual([]);
});

// A chip removed, put inline, replaced or stashed while a send waits (dock.beforeSend, startThread) may still be named
// by that send: its upload is let go only once the send settles.
it("lets go of an upload removed, inlined, replaced or stashed during a send only once the send settles", () => {
  const view = mount({ threadId: "t-held-local", available: true });
  act(() => view.state().handleLargePaste("one\n".repeat(40)));
  act(() => view.state().handleLargePaste("two\n".repeat(40)));
  act(() => view.state().handleLargePaste("three\n".repeat(40)));
  const [first, second, third] = view.state().largePastes;
  view.render(true, true);
  act(() => view.state().removeLargePaste(first!.id));
  const revision = { ...createLargePasteChip("two edited\n".repeat(40), { id: "paste-rev-two" }), fileName: second!.fileName };
  act(() => { view.state().replaceLargePaste(second!.id, revision); });
  act(() => { view.state().expandLargePaste(third!.id); });
  expect(view.released).toEqual([]);
  expect(view.uploaded).toEqual([first!.id, second!.id, third!.id, revision.id]);
  view.render(true, false);
  expect([...view.released].sort()).toEqual([first!.id, second!.id, third!.id].sort());
  expect(view.staged.read()).toEqual([revision.id]);
});

it("never asks or releases twice for chips pasted, replaced and sent here", () => {
  const view = mount({ threadId: "t-local", available: true });
  act(() => view.state().handleLargePaste("one\n".repeat(40)));
  act(() => view.state().handleLargePaste("two\n".repeat(40)));
  const [first, second] = view.state().largePastes;
  const revision = { ...createLargePasteChip("one edited\n".repeat(40), { id: "paste-rev" }), fileName: first!.fileName };
  act(() => { view.state().replaceLargePaste(first!.id, revision); });
  expect(view.uploaded).toEqual([first!.id, second!.id, revision.id]);
  expect(view.released).toEqual([first!.id]);
  // A send clears the chips, then the caller drops their uploads in the same task (clearSent): nothing to release.
  act(() => {
    view.state().setDraft("next message");
    view.state().clearAfterSend(null, view.state().largePastes);
    view.staged.remove(revision.id);
    view.staged.remove(second!.id);
  });
  expect(view.state().draft).toBe("next message");
  expect(view.state().largePastes).toEqual([]);
  expect(view.uploaded).toEqual([first!.id, second!.id, revision.id]);
  expect(view.released).toEqual([first!.id]);
});
