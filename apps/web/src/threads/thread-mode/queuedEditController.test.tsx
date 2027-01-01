// @vitest-environment jsdom
import { act, useRef, useState } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { createTestDom, installComposerMedia } from "../../test/virtualListLayout.ts";
import { ComposerPromptEditor, type ComposerEditorHandle } from "../../composer/ComposerPromptEditor.tsx";
import { QueuedEditStatusBars } from "./QueuedEditStatusBars.tsx";
import { routeComposerPasteFiles, useQueuedEditEscape, useQueuedEditState } from "./queuedEditController.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
const dom = createTestDom();
const origRAF = globalThis.requestAnimationFrame;
const origRangeRects = Range.prototype.getClientRects;
const origRangeBCR = Range.prototype.getBoundingClientRect;
const ZERO_RECT = { top: 0, left: 0, right: 0, bottom: 0, width: 0, height: 0, x: 0, y: 0, toJSON: () => ({}) } as DOMRect;

beforeEach(() => {
  installComposerMedia();
  globalThis.requestAnimationFrame = ((cb: FrameRequestCallback) => { cb(0); return 1; }) as typeof requestAnimationFrame;
  Range.prototype.getClientRects = (() => []) as unknown as typeof Range.prototype.getClientRects;
  Range.prototype.getBoundingClientRect = () => ZERO_RECT;
  (Text.prototype as unknown as { getClientRects?: () => DOMRect[] }).getClientRects = () => [];
  (Text.prototype as unknown as { getBoundingClientRect?: () => DOMRect }).getBoundingClientRect = () => ZERO_RECT;
});
afterEach(() => {
  dom.cleanup();
  globalThis.requestAnimationFrame = origRAF;
  Range.prototype.getClientRects = origRangeRects;
  Range.prototype.getBoundingClientRect = origRangeBCR;
  delete (Text.prototype as unknown as { getClientRects?: unknown }).getClientRects;
  delete (Text.prototype as unknown as { getBoundingClientRect?: unknown }).getBoundingClientRect;
  vi.restoreAllMocks();
});

interface QueuedItem { readonly inputId: string; readonly text: string }

function mountHarness(initialQueued: ReadonlyArray<QueuedItem>, initialError: string | null = null) {
  let setQueuedItems!: (next: ReadonlyArray<QueuedItem>) => void;
  let setHostError!: (next: string | null) => void;
  let startEdit!: (item: QueuedItem) => void;
  let getDraft!: () => string;
  let insertText!: (text: string) => void;
  const uploaded: File[][] = [];

  function Harness() {
    const [queued, setQueued] = useState<ReadonlyArray<QueuedItem>>(initialQueued);
    const [draft, setDraft] = useState("");
    const [error, setError] = useState<string | null>(initialError);
    const paneRef = useRef<HTMLDivElement | null>(null);
    const inputRef = useRef<ComposerEditorHandle | null>(null);
    const [editing, editingDraft, setEditingDraft, , recoveredEdit, clearEditing, syncQueued, startQueued, restoreQueued, dismissQueued] = useQueuedEditState(inputRef);
    syncQueued(true, "t-1", queued, setError);
    useQueuedEditEscape(editing, false, paneRef, inputRef, clearEditing, setError);
    setQueuedItems = setQueued;
    setHostError = setError;
    getDraft = () => draft;
    insertText = (text) => inputRef.current?.insertText(text);
    startEdit = (item) => startQueued(item, "t-1", null, setError, (t) => ({ text: t, blocks: "" }), (t) => ({ text: t, blocks: "" }), () => inputRef.current?.focusAtEnd());
    return (
      <div data-thread-main="" ref={paneRef}>
        {error && <div role="alert">{error}</div>}
        <QueuedEditStatusBars editing={editing !== null} recovered={recoveredEdit} viewId="t-1" locale="en" onCancel={() => { clearEditing(); setError(null); }} onRestore={() => restoreQueued(draft, setDraft, () => inputRef.current?.focusAtEnd())} onDismiss={dismissQueued} />
        <ComposerPromptEditor
          ref={inputRef}
          draftIdentity={`thread:t-1:${editing ?? "draft"}`}
          value={editing !== null ? editingDraft : draft}
          placeholder="Message"
          onChange={editing !== null ? setEditingDraft : setDraft}
          onSubmit={() => {}}
          onPasteFiles={(files) => routeComposerPasteFiles(files, "/repo", false, inputRef.current, true, (f) => uploaded.push(f))}
        />
      </div>
    );
  }
  const host = dom.render(<Harness />);
  return { host, setQueuedItems: (n: ReadonlyArray<QueuedItem>) => act(() => setQueuedItems(n)), setHostError: (e: string | null) => act(() => setHostError(e)), startEdit: (q: QueuedItem) => act(() => startEdit(q)), getDraft: () => getDraft(), insertText: (t: string) => act(() => insertText(t)), uploaded };
}

describe("queuedEditController", () => {
  it("keeps Cancel bar visible alongside host errors and exits on click or bare Escape without bubbling to window", () => {
    const h = mountHarness([{ inputId: "q-1", text: "queued alpha" }]);
    h.startEdit({ inputId: "q-1", text: "queued alpha" });
    h.setHostError("Queued message changed");
    expect(h.host.querySelector('[role="alert"]')?.textContent).toContain("Queued message changed");
    expect(h.host.querySelector("[data-volatile-composer-edit]")).not.toBeNull();

    const windowEscapes: boolean[] = [];
    const onWin = (e: KeyboardEvent) => { if (e.key === "Escape") windowEscapes.push(e.defaultPrevented); };
    window.addEventListener("keydown", onWin);
    try {
      const textbox = h.host.querySelector<HTMLElement>('[role="textbox"]')!;
      const esc = new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true });
      act(() => { textbox.dispatchEvent(esc); });
      expect(esc.defaultPrevented).toBe(true);
      expect(h.host.querySelector("[data-volatile-composer-edit]")).toBeNull();
      expect(h.host.querySelector('[role="alert"]')).toBeNull();
      expect(windowEscapes).toEqual([]);
    } finally {
      window.removeEventListener("keydown", onWin);
    }
  });

  it("auto-exits on dequeue: recovers modified edits and omits recovery when unmodified", () => {
    const h = mountHarness([{ inputId: "q-1", text: "original" }]);
    h.startEdit({ inputId: "q-1", text: "original" });
    h.insertText(" + extra");

    h.setQueuedItems([]);
    expect(h.host.querySelector("[data-volatile-composer-edit]")).toBeNull();
    const restoreBtn = h.host.querySelector<HTMLButtonElement>("[data-queued-edit-restore]");
    expect(restoreBtn).not.toBeNull();
    act(() => { restoreBtn!.click(); });
    expect(h.host.querySelector("[data-queued-edit-recovery]")).toBeNull();
    expect(h.getDraft()).toContain("+ extra");

    const unchanged = { inputId: "q-2", text: "unchanged\r\nsecond line" };
    h.setQueuedItems([unchanged]);
    h.startEdit(unchanged);
    h.setQueuedItems([]);
    expect(h.host.querySelector("[data-volatile-composer-edit]")).toBeNull();
    expect(h.host.querySelector("[data-queued-edit-recovery]")).toBeNull();
  });

  it("recovers deferred Hangul if the queued item leaves during composition", () => {
    const item = { inputId: "q-1", text: "안녕" };
    const h = mountHarness([item]);
    h.insertText("regular draft");
    h.startEdit(item);
    const textbox = h.host.querySelector<HTMLElement>('[role="textbox"]')!;
    act(() => { textbox.dispatchEvent(new Event("compositionstart", { bubbles: true })); });
    h.insertText("하세요");
    expect(textbox.textContent).toBe("안녕하세요");

    h.setQueuedItems([]);
    expect(textbox.textContent).toBe("regular draft");
    act(() => { textbox.dispatchEvent(new Event("compositionend", { bubbles: true })); });
    expect(h.getDraft()).toBe("regular draft");
    const restore = h.host.querySelector<HTMLButtonElement>("[data-queued-edit-restore]");
    expect(restore).not.toBeNull();
    act(() => { restore!.click(); });
    expect(h.getDraft()).toBe("regular draft\n안녕하세요");
  });

  it("routes Finder-pasted local workspace non-media files into zero-copy mention chips", async () => {
    const h = mountHarness([]);
    const prevDesktop = (window as unknown as { goat2Desktop?: unknown }).goat2Desktop;
    (window as unknown as { goat2Desktop?: unknown }).goat2Desktop = {
      getPathForFile: (file: File) => (file.name === "app.ts" ? "/repo/src/app.ts" : null),
    };
    try {
      const textbox = h.host.querySelector<HTMLElement>('[role="textbox"]')!;
      const wsFile = new File(["export const a = 1;"], "app.ts", { type: "text/plain" });
      const paste = new Event("paste", { bubbles: true, cancelable: true }) as ClipboardEvent;
      Object.defineProperty(paste, "clipboardData", { value: { getData: (t: string) => (t === "text/plain" ? "app.ts" : ""), files: [wsFile], items: [], types: ["text/plain", "Files"] } });
      await act(async () => { textbox.dispatchEvent(paste); await Promise.resolve(); });
      expect(paste.defaultPrevented).toBe(true);
      expect(h.host.querySelector('[data-composer-chip="mention"]')).not.toBeNull();
      expect(h.uploaded).toEqual([]);
    } finally {
      if (prevDesktop === undefined) delete (window as unknown as { goat2Desktop?: unknown }).goat2Desktop;
      else (window as unknown as { goat2Desktop?: unknown }).goat2Desktop = prevDesktop;
    }
  });
});
