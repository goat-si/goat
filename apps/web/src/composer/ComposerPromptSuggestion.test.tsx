// @vitest-environment jsdom
import type { PromptSuggestion } from "@goat2/contracts-rs";
import { act, createElement, useRef, useState } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it } from "vitest";

import { ComposerPromptEditor, type ComposerEditorHandle } from "./ComposerPromptEditor.tsx";
import {
  shownPromptSuggestion,
  useComposerPromptSuggestion,
  type PromptSuggestionGate,
} from "./useComposerPromptSuggestion.ts";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const suggestion = (text: string, sourceRunId = "run-1"): PromptSuggestion => ({
  text,
  sourceRunId,
  generatedAt: "2026-12-12T00:00:00Z",
});
const idle = (s: PromptSuggestion | null): PromptSuggestionGate => ({
  suggestion: s,
  idle: true,
  needsYou: false,
  planMode: false,
});

let host: HTMLDivElement;
let root: Root;
let handle: ComposerEditorHandle | null;
let submitted: string[];

beforeEach(() => {
  host = document.createElement("div");
  document.body.appendChild(host);
  root = createRoot(host);
  handle = null;
  submitted = [];
});

afterEach(() => {
  act(() => root.unmount());
  host.remove();
});

function Harness(props: { readonly gate: PromptSuggestionGate }) {
  const [value, setValue] = useState("");
  const ref = useRef<ComposerEditorHandle | null>(null);
  const offered = useComposerPromptSuggestion(props.gate);
  return createElement(ComposerPromptEditor, {
    ref: (instance) => {
      ref.current = instance;
      handle = instance;
    },
    value,
    placeholder: "Message",
    suggestion: offered,
    onChange: setValue,
    onSubmit: () => submitted.push(ref.current?.getValue() ?? value),
  });
}

const render = (gate: PromptSuggestionGate) => act(() => root.render(createElement(Harness, { gate })));
const ghost = () => host.querySelector<HTMLElement>('[data-composer-suggestion="true"]');
const textbox = () => host.querySelector<HTMLElement>('[role="textbox"]')!;
const press = (key: string, init: KeyboardEventInit = {}) =>
  act(() => {
    textbox().dispatchEvent(new KeyboardEvent("keydown", { key, bubbles: true, cancelable: true, ...init }));
  });

describe("composer prompt suggestion", () => {
  it("shows the suggestion as quiet ghost text in place of the placeholder, with a Tab keycap", () => {
    render(idle(suggestion("Run the tests again")));
    expect(ghost()?.textContent).toBe("Run the tests againTab");
    expect(ghost()?.getAttribute("aria-live")).toBe("off");
    expect(ghost()?.getAttribute("aria-description")).toBe("Press Tab to accept suggestion");
    expect(host.querySelector('[data-composer-placeholder="true"]')).toBeNull();
    expect(ghost()?.querySelector("svg")).toBeNull();
  });

  it("puts it in the composer on Tab without sending, and keeps it away for that run", () => {
    render(idle(suggestion("Run the tests again")));
    press("Tab");
    expect(handle!.getValue()).toBe("Run the tests again");
    expect(submitted).toEqual([]);
    expect(ghost()).toBeNull();
    act(() => handle!.setValue(""));
    expect(ghost()).toBeNull();
  });

  it("takes it in on ArrowRight and on the keycap, never with a modifier", () => {
    render(idle(suggestion("Open a pull request")));
    press("Tab", { shiftKey: true });
    press("ArrowRight", { metaKey: true });
    expect(handle!.getValue()).toBe("");
    press("ArrowRight");
    expect(handle!.getValue()).toBe("Open a pull request");

    act(() => root.unmount());
    root = createRoot(host);
    render(idle(suggestion("Commit the fix", "run-2")));
    act(() => ghost()!.querySelector("button")!.click());
    expect(handle!.getValue()).toBe("Commit the fix");
    expect(submitted).toEqual([]);
  });

  it("dismisses on Esc and on typing, and shows the next run's suggestion again", () => {
    render(idle(suggestion("Run the tests again")));
    press("Escape");
    expect(ghost()).toBeNull();
    expect(handle!.getValue()).toBe("");

    render(idle(suggestion("Commit the fix", "run-2")));
    expect(ghost()?.textContent).toContain("Commit the fix");
    act(() => handle!.insertTextAtCursor("x"));
    expect(ghost()).toBeNull();
    act(() => handle!.setValue(""));
    expect(ghost()).toBeNull();
  });

  it("offers nothing while a run goes, someone waits for the person, or plan mode is on", () => {
    const s = suggestion("Run the tests again");
    expect(shownPromptSuggestion(idle(s), null)).toEqual(s);
    expect(shownPromptSuggestion({ ...idle(s), idle: false }, null)).toBeNull();
    expect(shownPromptSuggestion({ ...idle(s), needsYou: true }, null)).toBeNull();
    expect(shownPromptSuggestion({ ...idle(s), planMode: true }, null)).toBeNull();
    expect(shownPromptSuggestion(idle(s), "run-1")).toBeNull();
    expect(shownPromptSuggestion(idle(null), null)).toBeNull();
  });
});
