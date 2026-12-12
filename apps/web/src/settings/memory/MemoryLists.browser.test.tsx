// #5718: memory markdown lists show their bullets and numbers in the read view and the Live WYSIWYG editor, under
// the app stylesheet (whose Tailwind preflight resets every list to list-style: none), measured in Chromium.
// The browser project does not run the Tailwind plugin, so its preflight (the list reset) is loaded as the app has it.
import "tailwindcss/preflight.css";
import "../../index.css";
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, describe, expect, it } from "vitest";
import type { MemoryFileDocument } from "../../host/memory.ts";
import { MemoryEditor } from "./MemoryEditor.tsx";
import { MemoryFileView } from "./MemoryFileView.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const FIXTURE = [
  "# Format matrix",
  "",
  "### Nested steps",
  "",
  "5. First step",
  "6. Second step",
  "   * nested raw",
  "   * nested second",
  "",
  "* star bullet one",
  "* star bullet two",
  "",
  "- [ ] open task",
  "- [x] done task",
].join("\n");

function doc(content: string): MemoryFileDocument {
  return {
    path: "projects/format-matrix.md",
    kind: "concept",
    content,
    revision: "rev-1",
    bytes: content.length,
    updatedAt: "2026-12-01T12:00:00.000Z",
    synced: true,
    virtualMerged: false,
    conflicts: [],
    history: [],
  } as MemoryFileDocument;
}

const roots: Root[] = [];
afterEach(() => {
  for (const root of roots.splice(0)) act(() => root.unmount());
  document.body.innerHTML = "";
});

function mount(node: React.ReactNode): HTMLElement {
  const container = document.createElement("div");
  document.body.append(container);
  const root = createRoot(container);
  roots.push(root);
  act(() => root.render(node));
  return container;
}

const style = (el: Element | null | undefined) => {
  expect(el).toBeTruthy();
  return getComputedStyle(el as Element);
};

describe("memory markdown list markers (#5718)", () => {
  it("runs under the app's list reset (control: a bare list has no marker)", () => {
    const bare = mount(
      <ul>
        <li>bare</li>
      </ul>,
    );
    expect(style(bare.querySelector("ul")).listStyleType).toBe("none");
  });

  it("the read view shows numbers from the source start, bullets by depth, and no marker on task items", () => {
    const view = mount(
      <MemoryFileView
        file={doc(FIXTURE)}
        loading={false}
        loadingHistory={false}
        error={null}
        showHistory={false}
        onToggleHistory={() => {}}
        onEdit={() => {}}
        onForgetFile={() => {}}
        onForgetHistoryLine={() => {}}
      />,
    );
    const body = view.querySelector("[data-memory-markdown-body]");
    const ol = body?.querySelector("ol");
    expect(ol?.getAttribute("start")).toBe("5");
    expect(style(ol).listStyleType).toBe("decimal");
    expect(style(ol).display).toBe("block");
    expect(style(ol?.querySelector("li")).display).toBe("list-item");
    expect(style(ol?.querySelector("ul")).listStyleType).toBe("circle");
    const topLevel = [...(body?.querySelectorAll(":scope > ul") ?? [])];
    expect(topLevel).toHaveLength(2);
    expect(style(topLevel[0]).listStyleType).toBe("disc");
    expect(style(topLevel[0]?.querySelector("li")).display).toBe("list-item");
    const task = topLevel[1]?.querySelector("li");
    expect(task?.classList.contains("task-list-item")).toBe(true);
    expect(style(task).listStyleType).toBe("none");
    expect(task?.querySelector("input[type=checkbox]")).not.toBeNull();
  });

  it("the Live WYSIWYG editor shows numbers and bullets on its real list DOM", () => {
    const view = mount(
      <MemoryEditor
        path="projects/format-matrix.md"
        initialContent={FIXTURE}
        saving={false}
        error={null}
        conflict={null}
        requireShrinkConfirm={false}
        onCancel={() => {}}
        onSave={() => {}}
        onLoadTheirs={() => {}}
        onKeepMine={() => {}}
        onDismissShrinkPrompt={() => {}}
      />,
    );
    const canvas = view.querySelector(".memory-wysiwyg-canvas");
    const ol = canvas?.querySelector("ol");
    expect(ol?.getAttribute("start")).toBe("5");
    expect(style(ol).listStyleType).toBe("decimal");
    expect(style(ol?.querySelector("li")).display).toBe("list-item");
    expect(style(ol?.querySelector("ul")).listStyleType).toBe("circle");
    const bullets = canvas?.querySelector(":scope > ul");
    expect(style(bullets).listStyleType).toBe("disc");
  });
});

