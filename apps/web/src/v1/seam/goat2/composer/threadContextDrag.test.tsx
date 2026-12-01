// @vitest-environment jsdom
import { act, createElement, useRef, useState } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { ThreadContextDragGhost } from "../../components/chat/ThreadContextDragGhost.tsx";
import { endThreadContextDrag } from "../../../components/chat/threadContextDrag.ts";
import { useThreadContextDragHandle } from "../../components/sidebar/useThreadContextDrag.ts";
import { createThreadChipAttrs } from "./composerChipNodes.tsx";
import { __resetComposerDraftStoreForTests } from "./composerDraftStore.ts";
import { ComposerPromptEditor, type ComposerEditorHandle } from "./ComposerPromptEditor.tsx";
import { __resetPromptHistoryForTests } from "./composerPromptHistory.ts";
import { __resetPromptStashForTests } from "./promptStashStore.ts";
import {
  parseThreadContextDragData,
  THREAD_CONTEXT_DRAG_MIME,
  V1ThreadComposer,
  type DroppedThreadContextRef,
} from "./V1ThreadComposer.tsx";
import type { ComposerUploads } from "../useComposerAttachmentUploads.ts";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

let host: HTMLDivElement;
let root: Root;

beforeEach(() => {
  window.localStorage.clear();
  __resetComposerDraftStoreForTests();
  __resetPromptHistoryForTests();
  __resetPromptStashForTests();
  endThreadContextDrag();

  if (typeof window.matchMedia !== "function") {
    Object.defineProperty(window, "matchMedia", {
      writable: true,
      configurable: true,
      value: (query: string) => ({
        matches: false,
        media: query,
        onchange: null,
        addListener: () => {},
        removeListener: () => {},
        addEventListener: () => {},
        removeEventListener: () => {},
        dispatchEvent: () => false,
      }),
    });
  }

  host = document.createElement("div");
  document.body.appendChild(host);
  root = createRoot(host);
});

afterEach(() => {
  endThreadContextDrag();
  act(() => root.unmount());
  host.remove();
  vi.restoreAllMocks();
});

describe("Wave 5-S3: Attachment & Thread Context Chip Drag Parity", () => {
  it("parses HTML5 application/x-goat-thread-context drag payloads safely", () => {
    expect(parseThreadContextDragData("")).toEqual([]);
    expect(parseThreadContextDragData("not-json")).toEqual([]);
    expect(parseThreadContextDragData(JSON.stringify({ threadId: "t-1", title: "Release Plan" }))).toEqual([
      { threadId: "t-1", title: "Release Plan" },
    ]);
    expect(
      parseThreadContextDragData(
        JSON.stringify([
          { id: "t-2", title: "Bug Triage" },
          { threadId: "  " },
          { threadId: "t-3", environmentId: "env-1" },
        ]),
      ),
    ).toEqual([
      { threadId: "t-2", title: "Bug Triage" },
      { threadId: "t-3", environmentId: "env-1" },
    ]);
  });

  it("drags a sidebar thread handle via SidebarPointerSensor into V1ThreadComposer, renders ghost + hover highlight, and inserts deduplicated readable chips", async () => {
    let editorHandle: ComposerEditorHandle | null = null;
    const droppedLog: DroppedThreadContextRef[][] = [];

    function DragDropHarness() {
      const editorRef = useRef<ComposerEditorHandle | null>(null);
      const [draft, setDraft] = useState("Compare with");
      const dragHandle = useThreadContextDragHandle({
        threadKey: "goat2-local:thread-ctx-42",
        title: "Design Doc [v2]",
        disabled: false,
      });

      return createElement(
        "div",
        null,
        createElement(ThreadContextDragGhost),
        createElement(
          "div",
          {
            "data-sidebar-row": "thread-ctx-42",
            ...dragHandle,
          },
          createElement("span", null, "Design Doc [v2]"),
          createElement("button", { type: "button", "data-row-action": "true" }, "Pin"),
        ),
        createElement(V1ThreadComposer, {
          variant: "thread",
          runtimeMode: "full-access",
          onRuntimeModeChange: () => {},
          dropTargetKey: "thread:active-1",
          onDropThreadContext: (refs) => {
            droppedLog.push([...refs]);
            editorRef.current?.insertChips(
              refs.map((ref) => createThreadChipAttrs(ref.threadId, ref.title ?? ref.threadId)).map((attrs) => ({
                type: "composer-thread" as const,
                attrs,
              })),
            );
          },
          picker: createElement("span", null, "Model"),
          send: createElement("button", { type: "button" }, "Send"),
          input: createElement(ComposerPromptEditor, {
            ref: (inst) => {
              editorRef.current = inst;
              editorHandle = inst;
            },
            value: draft,
            placeholder: "Message",
            onChange: setDraft,
            onSubmit: () => {},
          }),
        }),
      );
    }

    act(() => root.render(createElement(DragDropHarness)));

    const row = host.querySelector<HTMLElement>('[data-sidebar-row="thread-ctx-42"]')!;
    const rowActionBtn = host.querySelector<HTMLButtonElement>('[data-row-action="true"]')!;
    const surface = host.querySelector<HTMLElement>('[data-chat-composer-surface="true"]')!;
    expect(surface.getAttribute("data-thread-context-drop")).toBe("true");

    // Pointing at surface coordinates resolves composer drop target
    const origElementFromPoint = document.elementFromPoint;
    document.elementFromPoint = vi.fn((x: number, y: number) => (x >= 200 && y >= 200 ? surface : row));

    try {
      // Pressing an interactive child button inside the row does NOT start a context drag
      act(() => {
        rowActionBtn.dispatchEvent(
          new PointerEvent("pointerdown", {
            pointerId: 1,
            isPrimary: true,
            button: 0,
            buttons: 1,
            clientX: 10,
            clientY: 10,
            bubbles: true,
          }),
        );
        document.dispatchEvent(
          new PointerEvent("pointermove", {
            pointerId: 1,
            buttons: 1,
            clientX: 240,
            clientY: 240,
            bubbles: true,
          }),
        );
      });
      expect(surface.getAttribute("data-thread-context-over")).toBeNull();

      // Dragging the row body > 6px over composer activates hover state + ghost
      act(() => {
        row.dispatchEvent(
          new PointerEvent("pointerdown", {
            pointerId: 2,
            isPrimary: true,
            button: 0,
            buttons: 1,
            clientX: 20,
            clientY: 20,
            bubbles: true,
          }),
        );
        document.dispatchEvent(
          new PointerEvent("pointermove", {
            pointerId: 2,
            buttons: 1,
            clientX: 240,
            clientY: 240,
            bubbles: true,
          }),
        );
      });
      expect(surface.getAttribute("data-thread-context-over")).toBe("true");
      const ghostEl = document.querySelector<HTMLElement>('[data-thread-context-drag-ghost="true"]');
      expect(ghostEl).not.toBeNull();
      expect(ghostEl?.textContent).toContain("Design Doc [v2]");
      // Ghost MUST portal inside [data-v1][data-v1-portal] so v1 Tailwind utilities apply and body overflow:hidden never clips it
      expect(ghostEl?.closest("[data-v1][data-v1-portal]")).not.toBeNull();

      // Releasing over composer drops the thread chip cleanly (readable markdown, no goat-context://)
      await act(async () => {
        document.dispatchEvent(
          new PointerEvent("pointerup", {
            pointerId: 2,
            buttons: 0,
            clientX: 240,
            clientY: 240,
            bubbles: true,
          }),
        );
      });
      expect(surface.getAttribute("data-thread-context-over")).toBeNull();
      expect(droppedLog).toHaveLength(1);
      expect(droppedLog[0]?.[0]?.threadId).toBe("thread-ctx-42");

      const serialized = editorHandle!.getValue();
      expect(serialized).toContain("[Thread: Design Doc &#91;v2&#93;](thread:thread-ctx-42)");
      expect(serialized).not.toContain("goat-context://");
      expect(host.querySelectorAll('[data-composer-chip="thread"]').length).toBe(1);

      // Dropping the same thread a second time deduplicates cleanly
      await act(async () => {
        row.dispatchEvent(
          new PointerEvent("pointerdown", {
            pointerId: 3,
            isPrimary: true,
            button: 0,
            buttons: 1,
            clientX: 20,
            clientY: 20,
            bubbles: true,
          }),
        );
        document.dispatchEvent(
          new PointerEvent("pointermove", {
            pointerId: 3,
            buttons: 1,
            clientX: 240,
            clientY: 240,
            bubbles: true,
          }),
        );
        document.dispatchEvent(
          new PointerEvent("pointerup", {
            pointerId: 3,
            buttons: 0,
            clientX: 240,
            clientY: 240,
            bubbles: true,
          }),
        );
      });
      expect(host.querySelectorAll('[data-composer-chip="thread"]').length).toBe(1);
    } finally {
      document.elementFromPoint = origElementFromPoint;
    }
  });

  it("handles HTML5 thread context drop alongside attachment file drop and clears stale drag highlight when disabled", () => {
    const addedFiles: File[][] = [];
    const droppedThreads: DroppedThreadContextRef[][] = [];
    let setCanAttach!: (next: boolean) => void;

    function HtmlDropHarness() {
      const [available, setAvail] = useState(true);
      setCanAttach = setAvail;
      const uploads: ComposerUploads = {
        available,
        add: (files) => addedFiles.push(files),
        remove: () => {},
        retry: () => {},
        clearSent: () => {},
        items: [],
        attachments: [],
        pending: false,
        hasFailed: false,
      };
      return createElement(V1ThreadComposer, {
        variant: "thread",
        attachments: uploads,
        onDropThreadContext: (refs) => droppedThreads.push([...refs]),
        picker: createElement("span", null, "Model"),
        send: createElement("button", { type: "button" }, "Send"),
        input: createElement(ComposerPromptEditor, {
          value: "",
          placeholder: "Message",
          onChange: () => {},
          onSubmit: () => {},
        }),
      });
    }

    act(() => root.render(createElement(HtmlDropHarness)));
    const surface = host.querySelector<HTMLElement>('[data-chat-composer-surface="true"]')!;

    // 1. HTML5 thread context dragover + drop
    const threadDt = {
      types: [THREAD_CONTEXT_DRAG_MIME],
      files: [],
      dropEffect: "",
      getData: (type: string) =>
        type === THREAD_CONTEXT_DRAG_MIME
          ? JSON.stringify({ threadId: "t-html-1", title: "HTML Drag Thread" })
          : "",
    };
    const threadOver = new Event("dragover", { bubbles: true, cancelable: true });
    Object.defineProperty(threadOver, "dataTransfer", { value: threadDt });
    act(() => {
      surface.dispatchEvent(threadOver);
    });
    expect(surface.getAttribute("data-drag-over")).toBe("true");

    const threadDrop = new Event("drop", { bubbles: true, cancelable: true });
    Object.defineProperty(threadDrop, "dataTransfer", { value: threadDt });
    act(() => {
      surface.dispatchEvent(threadDrop);
    });
    expect(surface.hasAttribute("data-drag-over")).toBe(false);
    expect(droppedThreads).toEqual([[{ threadId: "t-html-1", title: "HTML Drag Thread" }]]);

    // 2. Stale isDragOver resets when canAttach toggles false -> true
    const file = new File(["data"], "spec.md", { type: "text/markdown" });
    const fileDt = { types: ["Files"], files: [file], dropEffect: "" };
    const fileOver = new Event("dragover", { bubbles: true, cancelable: true });
    Object.defineProperty(fileOver, "dataTransfer", { value: fileDt });
    act(() => {
      surface.dispatchEvent(fileOver);
    });
    expect(surface.getAttribute("data-drag-over")).toBe("true");
    act(() => setCanAttach(false));
    expect(surface.hasAttribute("data-drag-over")).toBe(false);
    act(() => setCanAttach(true));
    expect(surface.hasAttribute("data-drag-over")).toBe(false);

    // 3. File drop still works cleanly
    const fileDrop = new Event("drop", { bubbles: true, cancelable: true });
    Object.defineProperty(fileDrop, "dataTransfer", { value: fileDt });
    act(() => {
      surface.dispatchEvent(fileDrop);
    });
    expect(addedFiles).toHaveLength(1);
    expect(addedFiles[0]?.[0]?.name).toBe("spec.md");
  });
});
