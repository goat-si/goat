// @vitest-environment jsdom
import { act, createElement, useRef, useState } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { createTestDom, installComposerMedia } from "../test/virtualListLayout.ts";
import { ComposerPromptEditor, type ComposerEditorHandle } from "./ComposerPromptEditor.tsx";
import { DESKTOP_PASTE_AS_TEXT_EVENT } from "./largePaste.ts";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
const dom = createTestDom();

function pasteEvent(opts: { plain?: string; html?: string; files?: File[] }): ClipboardEvent {
  const event = new Event("paste", { bubbles: true, cancelable: true }) as ClipboardEvent;
  Object.defineProperty(event, "clipboardData", {
    value: {
      getData: (type: string) => (type === "text/plain" ? (opts.plain ?? "") : type === "text/html" ? (opts.html ?? "") : ""),
      files: opts.files ?? [],
      items: [],
      types: [...(opts.plain !== undefined ? ["text/plain"] : []), ...(opts.html !== undefined ? ["text/html"] : [])],
    },
  });
  return event;
}

beforeEach(() => { window.localStorage.clear(); installComposerMedia(); });
afterEach(() => { dom.cleanup(); vi.restoreAllMocks(); });

describe("composerImeKeys & Finder non-media paste", () => {
  it("submits Mod+Enter during active Korean IME composition, flushes deferred Hangul on Mod+S and blur, and clears DOM via state", () => {
    const submitted: Array<{ text: string; alternate: boolean }> = [];
    const stashed: string[] = [];
    const changes: string[] = [];
    let handle: ComposerEditorHandle | null = null;
    let latest = "안녕";

    function Harness() {
      const [value, setValue] = useState("안녕");
      const latestRef = useRef(value);
      latestRef.current = value;
      return createElement(ComposerPromptEditor, {
        ref: (inst) => { handle = inst; },
        value,
        placeholder: "Message",
        sendShortcut: "mod-enter",
        onChange: (next) => { latest = next; latestRef.current = next; changes.push(next); setValue(next); },
        onSubmit: (opts) => { submitted.push({ text: latestRef.current, alternate: opts?.alternateModifier === true }); setValue(""); },
        onStash: () => { stashed.push(latestRef.current); setValue(""); return true; },
      });
    }

    const host = dom.render(createElement(Harness));
    const textbox = host.querySelector<HTMLElement>('[role="textbox"]')!;

    act(() => { textbox.dispatchEvent(new Event("compositionstart", { bubbles: true })); handle!.insertText("하세요"); });
    act(() => { textbox.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", isComposing: true, keyCode: 229, bubbles: true, cancelable: true })); });
    expect(submitted).toEqual([]);

    const modEnter = new KeyboardEvent("keydown", { key: "Enter", ctrlKey: true, isComposing: true, keyCode: 229, bubbles: true, cancelable: true });
    act(() => { textbox.dispatchEvent(modEnter); });
    expect(modEnter.defaultPrevented).toBe(true);
    expect(submitted).toEqual([{ text: "안녕하세요", alternate: false }]);
    expect(changes.at(-1)).toBe("안녕하세요");
    expect(handle!.getValue()).toBe("");
    expect(textbox.textContent).toBe("");

    act(() => { handle!.setValue("초안"); textbox.dispatchEvent(new Event("compositionstart", { bubbles: true })); handle!.insertText("완성"); });
    expect(latest).toBe("초안");
    act(() => { textbox.dispatchEvent(new KeyboardEvent("keydown", { key: "s", code: "KeyS", ctrlKey: true, isComposing: true, bubbles: true, cancelable: true })); });
    expect(stashed).toEqual(["초안완성"]);
    expect(handle!.getValue()).toBe("");

    act(() => { handle!.setValue("테스트"); textbox.dispatchEvent(new Event("compositionstart", { bubbles: true })); handle!.insertText("중"); });
    const processEnter = new KeyboardEvent("keydown", { key: "Process", code: "Enter", keyCode: 229, ctrlKey: true, isComposing: true, bubbles: true, cancelable: true });
    act(() => { textbox.dispatchEvent(processEnter); });
    expect(processEnter.defaultPrevented).toBe(true);
    expect(submitted.at(-1)).toEqual({ text: "테스트중", alternate: false });
    expect(handle!.getValue()).toBe("");

    act(() => { handle!.setValue("블러"); textbox.dispatchEvent(new Event("compositionstart", { bubbles: true })); handle!.insertText("추가"); });
    act(() => { textbox.dispatchEvent(new FocusEvent("blur", { bubbles: true })); });
    expect(latest).toBe("블러추가");
  });

  it("attaches Finder-copied PDF/CSV/ZIP/code files while honoring paste-as-plain-text", () => {
    const pastedFiles: File[][] = [];
    let handle: ComposerEditorHandle | null = null;
    function Harness() {
      const [value, setValue] = useState("");
      return createElement(ComposerPromptEditor, {
        ref: (inst) => { handle = inst; }, value, placeholder: "Message",
        onChange: setValue, onSubmit: () => {}, onPasteFiles: (files) => pastedFiles.push([...files]),
      });
    }
    const host = dom.render(createElement(Harness));
    const textbox = host.querySelector<HTMLElement>('[role="textbox"]')!;

    const pdf = new File(["%PDF-1.4"], "report.pdf", { type: "application/pdf" });
    const pdfPaste = pasteEvent({ plain: "report.pdf", html: "", files: [pdf] });
    act(() => { textbox.dispatchEvent(pdfPaste); });
    expect(pdfPaste.defaultPrevented).toBe(true);
    expect(pastedFiles[0]?.map((f) => f.name)).toEqual(["report.pdf"]);
    expect(handle!.getValue()).toBe("");

    const multi = [
      new File(["a,b\n1,2"], "data.csv", { type: "text/csv" }),
      new File(["PK"], "archive.zip", { type: "application/zip" }),
      new File(["export const x = 1;"], "app.ts", { type: "text/plain" }),
    ];
    const multiPaste = pasteEvent({ plain: "data.csv\narchive.zip\napp.ts", html: "", files: multi });
    act(() => { textbox.dispatchEvent(multiPaste); });
    expect(multiPaste.defaultPrevented).toBe(true);
    expect(pastedFiles[1]?.map((f) => f.name)).toEqual(["data.csv", "archive.zip", "app.ts"]);

    act(() => { window.dispatchEvent(new Event(DESKTOP_PASTE_AS_TEXT_EVENT)); textbox.dispatchEvent(pasteEvent({ plain: "report.pdf", html: "", files: [pdf] })); });
    expect(pastedFiles).toHaveLength(2);
    expect(handle!.getValue()).toBe("report.pdf");
  });
});
