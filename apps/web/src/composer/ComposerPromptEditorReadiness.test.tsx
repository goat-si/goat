// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { Editor } from "@tiptap/core";
import StarterKit from "@tiptap/starter-kit";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const editor = new Editor({ extensions: [StarterKit], element: null });

vi.mock("@tiptap/react", async (importOriginal) => {
  const actual = await importOriginal<typeof import("@tiptap/react")>();
  return { ...actual, useEditor: () => editor, EditorContent: () => null };
});

import { ComposerPromptEditor } from "./ComposerPromptEditor.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
let root: ReturnType<typeof createRoot> | null = null;
let container: HTMLDivElement | null = null;

beforeEach(() => {
  container = document.createElement("div");
  document.body.append(container);
  root = createRoot(container);
});

afterEach(() => {
  if (root) act(() => root?.unmount());
  container?.remove();
  root = null;
  container = null;
});

describe("ComposerPromptEditor view readiness", () => {
  it("defers DOM attributes until the real editor mounts without throwing before or after destruction", async () => {
    expect(editor.isDestroyed).toBe(true);
    await expect(act(async () => root?.render(createElement(ComposerPromptEditor, {
        value: "", placeholder: "Preview prompt", ariaLabel: "Preview editor",
        disabled: true, onChange: () => {}, onSubmit: () => {},
      })))).resolves.not.toThrow();
    expect(Object.keys((editor as unknown as { callbacks: Record<string, unknown> }).callbacks)).toContain("mount");
    const element = document.createElement("div");
    await act(async () => { editor.mount(element); });
    expect(editor.isDestroyed).toBe(false);
    expect(editor.view.dom.getAttribute("aria-label")).toBe("Preview editor");
    expect(editor.view.dom.getAttribute("aria-placeholder")).toBe("Preview prompt");
    expect(editor.view.dom.getAttribute("aria-disabled")).toBe("true");
    expect(editor.view.dom.getAttribute("aria-readonly")).toBe("true");
    act(() => { editor.destroy(); });
    expect(() => root?.unmount()).not.toThrow();
    root = null;
  });
});
