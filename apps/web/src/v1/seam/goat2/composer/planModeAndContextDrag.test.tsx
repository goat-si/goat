// @vitest-environment jsdom
import { act, createElement, useRef, useState } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { ThreadContextDragGhost } from "../../components/chat/ThreadContextDragGhost.tsx";
import { endThreadContextDrag } from "../../../components/chat/threadContextDrag.ts";
import { useThreadContextDragHandle } from "../../components/sidebar/useThreadContextDrag.ts";
import { createThreadChipAttrs } from "./composerChipNodes.tsx";
import {
  __resetComposerDraftStoreForTests,
  COMPOSER_DRAFTS_STORAGE_KEY,
  getComposerDraft,
  NEW_THREAD_DRAFT_KEY,
  setComposerDraftInteractionMode,
  transferComposerDraftInteractionMode,
} from "./composerDraftStore.ts";
import {
  ComposerPromptEditor,
  isInteractionModeToggleShortcut,
  type ComposerEditorHandle,
} from "./ComposerPromptEditor.tsx";
import { __resetPromptHistoryForTests } from "./composerPromptHistory.ts";
import { __resetPromptStashForTests } from "./promptStashStore.ts";
import { useThreadComposerState } from "./useThreadComposerState.ts";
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

describe("Wave 5-S3: Composer Plan Mode Toggle & Shift+Tab Shortcut", () => {
  it("toggles interactionMode between default (Build) and plan (Plan) via footer control and Shift+Tab, persisting per thread", () => {
    let switchThread!: (id: string | null) => void;
    let editorHandle: ComposerEditorHandle | null = null;
    const sent: Array<{ text: string; mode: string }> = [];

    function Harness() {
      const [threadId, setThreadId] = useState<string | null>("t-plan-1");
      switchThread = setThreadId;
      const editorRef = useRef<ComposerEditorHandle | null>(null);
      const state = useThreadComposerState({ threadId, editorRef });

      const onSubmit = () => {
        const snap = state.snapshotForSend();
        const text = state.buildSubmitPayload(snap.text).trim();
        if (!text) return;
        sent.push({ text, mode: state.interactionMode });
        state.clearAfterSend(snap.text, snap.largePastes);
      };

      return createElement(V1ThreadComposer, {
        variant: "thread",
        runtimeMode: "full-access",
        onRuntimeModeChange: () => {},
        interactionMode: state.interactionMode,
        showInteractionModeToggle: true,
        onToggleInteractionMode: state.toggleInteractionMode,
        picker: createElement("span", null, "Model"),
        send: createElement("button", { type: "button", "data-send": "", onClick: onSubmit }, "Send"),
        input: createElement(ComposerPromptEditor, {
          ref: (inst) => {
            editorRef.current = inst;
            editorHandle = inst;
          },
          value: state.draft,
          placeholder: "Message",
          sendShortcut: "enter",
          onChange: state.setDraft,
          onSubmit,
          onToggleInteractionMode: state.toggleInteractionMode,
        }),
      });
    }

    act(() => root.render(createElement(Harness)));

    const composer = host.querySelector<HTMLElement>("[data-goat2-composer]")!;
    const surface = host.querySelector<HTMLElement>('[data-chat-composer-surface="true"]')!;
    const textbox = host.querySelector<HTMLElement>('[data-testid="composer-editor"]')!;

    // Default state: Build mode ("default")
    expect(composer.getAttribute("data-interaction-mode")).toBe("default");
    expect(surface.getAttribute("data-interaction-mode")).toBe("default");
    const toggleBtn = () =>
      host.querySelector<HTMLButtonElement>(
        'button[aria-label="Default mode. Click to enter plan mode"], button[aria-label="Plan mode. Click to return to normal build mode"]',
      )!;
    expect(toggleBtn().getAttribute("aria-pressed")).toBe("false");
    expect(toggleBtn().textContent).toContain("Build");

    // Clicking the footer toggle switches to Plan mode
    act(() => toggleBtn().click());
    expect(composer.getAttribute("data-interaction-mode")).toBe("plan");
    expect(surface.getAttribute("data-interaction-mode")).toBe("plan");
    expect(toggleBtn().getAttribute("aria-pressed")).toBe("true");
    expect(toggleBtn().textContent).toContain("Plan");
    expect(getComposerDraft("t-plan-1").interactionMode).toBe("plan");

    // Persisted in localStorage even when text is empty
    const stored = JSON.parse(window.localStorage.getItem(COMPOSER_DRAFTS_STORAGE_KEY) ?? "{}") as {
      byKey?: Record<string, { interactionMode?: string }>;
    };
    expect(stored.byKey?.["t-plan-1"]?.interactionMode).toBe("plan");

    // Switching to another thread keeps independent interactionMode
    act(() => switchThread("t-plan-2"));
    expect(composer.getAttribute("data-interaction-mode")).toBe("default");
    expect(toggleBtn().getAttribute("aria-pressed")).toBe("false");

    // Switching back restores Plan mode for t-plan-1
    act(() => switchThread("t-plan-1"));
    expect(composer.getAttribute("data-interaction-mode")).toBe("plan");

    // Sending preserves Plan mode across turns (clearAfterSend only clears text/pastes)
    act(() => editorHandle!.setValue("Draft an architecture plan", { focus: "end" }));
    act(() => {
      textbox.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true, cancelable: true }));
    });
    expect(sent).toEqual([{ text: "Draft an architecture plan", mode: "plan" }]);
    expect(editorHandle!.getValue()).toBe("");
    expect(composer.getAttribute("data-interaction-mode")).toBe("plan");

    // Shift+Tab inside the editor toggles Plan -> Build and keeps focus
    act(() => textbox.focus());
    const shiftTab = new KeyboardEvent("keydown", {
      key: "Tab",
      shiftKey: true,
      bubbles: true,
      cancelable: true,
    });
    act(() => {
      textbox.dispatchEvent(shiftTab);
    });
    expect(shiftTab.defaultPrevented).toBe(true);
    expect(composer.getAttribute("data-interaction-mode")).toBe("default");
    expect(document.activeElement).toBe(textbox);

    // Shift+Tab again toggles Build -> Plan
    act(() => {
      textbox.dispatchEvent(
        new KeyboardEvent("keydown", { key: "Tab", shiftKey: true, bubbles: true, cancelable: true }),
      );
    });
    expect(composer.getAttribute("data-interaction-mode")).toBe("plan");
  });

  it("guards Shift+Tab against IME composition, key repeat, extra modifiers, plain Tab, and disabled editor", () => {
    expect(
      isInteractionModeToggleShortcut({
        key: "Tab",
        shiftKey: true,
        metaKey: false,
        ctrlKey: false,
        altKey: false,
      }),
    ).toBe(true);
    expect(
      isInteractionModeToggleShortcut({
        key: "Tab",
        shiftKey: false,
        metaKey: false,
        ctrlKey: false,
        altKey: false,
      }),
    ).toBe(false);
    expect(
      isInteractionModeToggleShortcut({
        key: "Tab",
        shiftKey: true,
        metaKey: true,
        ctrlKey: false,
        altKey: false,
      }),
    ).toBe(false);
    expect(
      isInteractionModeToggleShortcut({
        key: "Tab",
        shiftKey: true,
        metaKey: false,
        ctrlKey: false,
        altKey: false,
        repeat: true,
      }),
    ).toBe(false);

    const onToggle = vi.fn();
    let setDisabled!: (next: boolean) => void;

    function GuardHarness() {
      const [disabled, setDis] = useState(false);
      setDisabled = setDis;
      return createElement(ComposerPromptEditor, {
        value: "",
        placeholder: "Message",
        disabled,
        onChange: () => {},
        onSubmit: () => {},
        onToggleInteractionMode: onToggle,
      });
    }

    act(() => root.render(createElement(GuardHarness)));
    const textbox = host.querySelector<HTMLElement>('[data-testid="composer-editor"]')!;

    act(() => {
      textbox.dispatchEvent(new KeyboardEvent("keydown", { key: "Tab", shiftKey: true, isComposing: true, bubbles: true, cancelable: true }));
      textbox.dispatchEvent(new KeyboardEvent("keydown", { key: "Tab", shiftKey: true, keyCode: 229, bubbles: true, cancelable: true }));
      textbox.dispatchEvent(new KeyboardEvent("keydown", { key: "Tab", shiftKey: true, repeat: true, bubbles: true, cancelable: true }));
      textbox.dispatchEvent(new KeyboardEvent("keydown", { key: "Tab", shiftKey: true, ctrlKey: true, bubbles: true, cancelable: true }));
      textbox.dispatchEvent(new KeyboardEvent("keydown", { key: "Tab", shiftKey: false, bubbles: true, cancelable: true }));
    });
    expect(onToggle).not.toHaveBeenCalled();

    act(() => setDisabled(true));
    act(() => {
      textbox.dispatchEvent(new KeyboardEvent("keydown", { key: "Tab", shiftKey: true, bubbles: true, cancelable: true }));
    });
    expect(onToggle).not.toHaveBeenCalled();
  });

  it("transfers new-thread Plan mode to the started thread and resets __new_thread__ back to default", () => {
    setComposerDraftInteractionMode(NEW_THREAD_DRAFT_KEY, "plan");
    expect(getComposerDraft(NEW_THREAD_DRAFT_KEY).interactionMode).toBe("plan");

    transferComposerDraftInteractionMode(NEW_THREAD_DRAFT_KEY, "t-started-9");
    expect(getComposerDraft("t-started-9").interactionMode).toBe("plan");
    expect(getComposerDraft(NEW_THREAD_DRAFT_KEY).interactionMode).toBe("default");
  });

  it("supports standalone Plan/Build toggle in variant='bot' without showing coding-only Runtime mode", () => {
    function BotPlanHarness() {
      const [mode, setMode] = useState<"default" | "plan">("default");
      return createElement(V1ThreadComposer, {
        variant: "bot",
        interactionMode: mode,
        showInteractionModeToggle: true,
        onToggleInteractionMode: () => setMode((m) => (m === "plan" ? "default" : "plan")),
        picker: createElement("span", null, "Model"),
        send: createElement("button", { type: "button" }, "Send"),
        input: createElement(ComposerPromptEditor, {
          value: "",
          placeholder: "Message GOAT",
          onChange: () => {},
          onSubmit: () => {},
        }),
      });
    }

    act(() => root.render(createElement(BotPlanHarness)));

    expect(host.querySelector('[aria-label="Runtime mode"]')).toBeNull();
    expect(host.querySelector('[data-resting-block="mode"]')).toBeNull();
    const toggle = host.querySelector<HTMLButtonElement>(
      '[data-resting-block="interaction-mode"] button[aria-pressed="false"]',
    )!;
    expect(toggle).not.toBeNull();
    act(() => toggle.click());
    expect(host.querySelector('[data-goat2-composer]')?.getAttribute("data-interaction-mode")).toBe("plan");
  });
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
