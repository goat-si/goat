// @vitest-environment jsdom
// #5665: "Copy > Thread link" writes a link a person can open outside GOAT (the desktop channel scheme, or this page's
// origin in a browser); pasted back into a composer it is the same thread chip as GOAT's goat-thread:// link.
import { act, createElement, useState } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, expect, it } from "vitest";
import { ComposerPromptEditor, type ComposerEditorHandle } from "./ComposerPromptEditor.tsx";
import { __resetComposerDraftStoreForTests } from "./composerDraftStore.ts";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

let host: HTMLDivElement;
let root: Root;

beforeEach(() => {
  window.localStorage.clear();
  window.matchMedia ??= ((query: string) => ({
    matches: false, media: query, onchange: null, addListener: () => {}, removeListener: () => {},
    addEventListener: () => {}, removeEventListener: () => {}, dispatchEvent: () => false,
  })) as unknown as typeof window.matchMedia;
  __resetComposerDraftStoreForTests();
  host = document.createElement("div");
  document.body.appendChild(host);
  root = createRoot(host);
});

afterEach(() => {
  act(() => root.unmount());
  host.remove();
});

function paste(plain: string): ClipboardEvent {
  const event = new Event("paste", { bubbles: true, cancelable: true }) as ClipboardEvent;
  const data = { getData: (type: string) => (type === "text/plain" ? plain : ""), files: [], items: [], types: ["text/plain"] };
  Object.defineProperty(event, "clipboardData", { value: data });
  return event;
}

it("turns a copied desktop or same-origin thread link into a thread chip", async () => {
  let handle: ComposerEditorHandle | null = null;
  function Harness() {
    const [value, setValue] = useState("");
    return createElement(ComposerPromptEditor, { ref: (instance) => { handle = instance; }, value, placeholder: "Message", onChange: setValue, onSubmit: () => {} });
  }
  act(() => root.render(createElement(Harness)));
  const editor = host.querySelector('[contenteditable="true"]')!;
  const event = paste(
    `[Fix login](goat2-nightly://threads/thr_a)\n[Wave F](goat2-nightly://threads/thr_b?machine=node-cc05)\n[Web](${window.location.origin}/threads/thr_c)\n`,
  );
  await act(async () => editor.dispatchEvent(event));
  expect(event.defaultPrevented).toBe(true);
  expect(handle!.getValue()).toBe("[Thread: Fix login](thread:thr_a) [Thread: Wave F](thread:node-cc05:thr_b) [Thread: Web](thread:thr_c) ");
  expect(Array.from(host.querySelectorAll('[data-composer-chip="thread"]'), (chip) => chip.textContent)).toEqual(["Fix login", "Wave F· node-cc05", "Web"]);
  expect(host.textContent).not.toContain("://threads/");
});
