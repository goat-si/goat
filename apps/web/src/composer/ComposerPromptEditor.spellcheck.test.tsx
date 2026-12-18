// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { ComposerPromptEditor } from "./ComposerPromptEditor.tsx";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

let host: HTMLDivElement;
let root: Root;

beforeEach(() => {
  host = document.createElement("div");
  document.body.appendChild(host);
  root = createRoot(host);
});

afterEach(() => {
  act(() => root.unmount());
  host.remove();
});

describe("ComposerPromptEditor spellcheck", () => {
  const props = { value: "", placeholder: "Message", onChange: () => {}, onSubmit: () => {} };

  it("turns off browser spellcheck on the editable root so Korean, identifiers and CLI flags get no red underline", () => {
    act(() => root.render(createElement(ComposerPromptEditor, props)));
    const editable = host.querySelector('[data-testid="composer-editor"]');
    expect(editable?.getAttribute("contenteditable")).toBe("true");
    expect(editable?.getAttribute("spellcheck")).toBe("false");
  });

  it("keeps spellcheck off after the editor is disabled and enabled again", () => {
    act(() => root.render(createElement(ComposerPromptEditor, { ...props, disabled: true })));
    act(() => root.render(createElement(ComposerPromptEditor, { ...props, disabled: false })));
    const editable = host.querySelector('[data-testid="composer-editor"]');
    expect(editable?.getAttribute("contenteditable")).toBe("true");
    expect(editable?.getAttribute("spellcheck")).toBe("false");
  });
});
