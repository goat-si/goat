// @vitest-environment jsdom
import { act, createElement, useRef, useState } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { ComposerPromptEditor, type ComposerEditorHandle } from "./ComposerPromptEditor.tsx";
import { V1ThreadComposer } from "./V1ThreadComposer.tsx";
import { useThreadComposerState } from "./useThreadComposerState.ts";
import { __resetComposerDraftStoreForTests } from "./composerDraftStore.ts";
import { __resetPromptHistoryForTests } from "./composerPromptHistory.ts";
import { __resetPromptStashForTests } from "./promptStashStore.ts";
import {
  COMPACT_COMPOSER_MIN_WIDTH_PX,
  MIN_COMPACT_EDITOR_SLOT_PX,
} from "./useComposerSingleRow.ts";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

let host: HTMLDivElement;
let root: Root;

interface MockResizeObserverEntry {
  target: Element;
  callback: ResizeObserverCallback;
}

let resizeCallbacks: MockResizeObserverEntry[] = [];
const origResizeObserver = globalThis.ResizeObserver;

function triggerResize(target: Element) {
  for (const entry of resizeCallbacks) {
    if (entry.target === target) {
      entry.callback([], {} as ResizeObserver);
    }
  }
}

beforeEach(() => {
  window.localStorage.clear();
  __resetComposerDraftStoreForTests();
  __resetPromptHistoryForTests();
  __resetPromptStashForTests();
  resizeCallbacks = [];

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

  globalThis.ResizeObserver = class MockResizeObserver {
    private cb: ResizeObserverCallback;
    constructor(cb: ResizeObserverCallback) {
      this.cb = cb;
    }
    observe(target: Element) {
      resizeCallbacks.push({ target, callback: this.cb });
    }
    unobserve(target: Element) {
      resizeCallbacks = resizeCallbacks.filter((e) => e.target !== target || e.callback !== this.cb);
    }
    disconnect() {
      resizeCallbacks = resizeCallbacks.filter((e) => e.callback !== this.cb);
    }
  } as unknown as typeof ResizeObserver;

  host = document.createElement("div");
  document.body.appendChild(host);
  root = createRoot(host);
});

afterEach(() => {
  act(() => root.unmount());
  host.remove();
  globalThis.ResizeObserver = origResizeObserver;
  vi.restoreAllMocks();
});

describe("V1ThreadComposer compact 1-line auto-growing layout & variant='bot'", () => {
  it("rests in compact 1-line mode on empty/short input, expands on Shift+Enter / multiline / dock / forceExpanded, and collapses cleanly after send without remounting editor", () => {
    const sent: string[] = [];
    let handle: ComposerEditorHandle | null = null;
    let setDrawerOpen!: (v: boolean) => void;
    let setForceExpanded!: (v: boolean) => void;

    function Harness() {
      const editorRef = useRef<ComposerEditorHandle | null>(null);
      const state = useThreadComposerState({ threadId: "t-compact-1", editorRef });
      const [drawerOpen, _setDrawerOpen] = useState(false);
      const [forceExpanded, _setForceExpanded] = useState(false);
      setDrawerOpen = _setDrawerOpen;
      setForceExpanded = _setForceExpanded;

      const onSubmit = () => {
        const snap = state.snapshotForSend();
        const text = state.buildSubmitPayload(snap.text).trim();
        if (!text) return;
        sent.push(text);
        state.recordSent(text);
        state.clearAfterSend(snap.text, snap.largePastes);
      };

      return createElement(V1ThreadComposer, {
        variant: "thread",
        prompt: state.draft,
        forceExpanded,
        drawer: drawerOpen ? createElement("div", { "data-chat-composer-top-drawer": "" }, "Approval dock") : null,
        runtimeMode: "full-access",
        onRuntimeModeChange: () => {},
        attachments: { title: "Attach files" },
        picker: createElement("span", { "data-test-picker": "true" }, "ModelChip"),
        send: createElement("button", { type: "button", onClick: onSubmit }, "Send"),
        input: createElement(ComposerPromptEditor, {
          ref: (inst) => {
            editorRef.current = inst;
            handle = inst;
          },
          value: state.draft,
          placeholder: "Ask anything. @ files, $ skills, / commands",
          sendShortcut: "enter",
          richTextEnabled: true,
          onChange: state.setDraft,
          onSubmit,
        }),
      });
    }

    act(() => root.render(createElement(Harness)));

    const composerRoot = () => host.querySelector<HTMLElement>("[data-goat2-composer]")!;
    const surface = () => host.querySelector<HTMLElement>("[data-chat-composer-surface]")!;
    const textboxBefore = host.querySelector<HTMLElement>('[role="textbox"][aria-label="Message"]')!;

    // 1. Empty resting state -> compact 1-line pill
    expect(composerRoot().getAttribute("data-composer-layout")).toBe("compact");
    expect(surface().getAttribute("data-composer-layout")).toBe("compact");
    // Runtime mode selector present in thread variant
    expect(composerRoot().querySelector('[aria-label="Runtime mode"]')).not.toBeNull();

    // 2. Short single-line input stays compact
    act(() => handle!.setValue("Fix auth race", { focus: "end" }));
    expect(composerRoot().getAttribute("data-composer-layout")).toBe("compact");

    // 3. Shift+Enter inserts newline -> expands automatically to 2-row WITHOUT remounting TipTap DOM!
    act(() => {
      textboxBefore.dispatchEvent(
        new KeyboardEvent("keydown", { key: "Enter", shiftKey: true, bubbles: true, cancelable: true }),
      );
    });
    expect(composerRoot().getAttribute("data-composer-layout")).toBe("expanded");
    expect(host.querySelector<HTMLElement>('[role="textbox"][aria-label="Message"]')).toBe(textboxBefore);

    // 4. Sending clears the draft -> collapses cleanly back to compact 1-line pill
    act(() => {
      textboxBefore.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true, cancelable: true }));
    });
    expect(sent).toEqual(["Fix auth race"]);
    expect(handle!.getValue()).toBe("");
    expect(composerRoot().getAttribute("data-composer-layout")).toBe("compact");

    // 5. Multiline paste/content expands, clearing collapses
    act(() => handle!.setValue("Line 1\nLine 2"));
    expect(composerRoot().getAttribute("data-composer-layout")).toBe("expanded");
    act(() => handle!.setValue(""));
    expect(composerRoot().getAttribute("data-composer-layout")).toBe("compact");

    // 6. Opening dock drawer forces expanded 2-row; closing returns to compact
    act(() => setDrawerOpen(true));
    expect(composerRoot().getAttribute("data-composer-layout")).toBe("expanded");
    act(() => setDrawerOpen(false));
    expect(composerRoot().getAttribute("data-composer-layout")).toBe("compact");

    // 7. forceExpanded (e.g. editing queued message / review comments / attachments) expands; clearing returns to compact
    act(() => setForceExpanded(true));
    expect(composerRoot().getAttribute("data-composer-layout")).toBe("expanded");
    act(() => setForceExpanded(false));
    expect(composerRoot().getAttribute("data-composer-layout")).toBe("compact");
  });

  it("expands automatically when container width drops below 460px and collapses back when widened", () => {
    let surfaceWidth = 640;

    function WidthHarness() {
      const [value, setValue] = useState("");
      return createElement(V1ThreadComposer, {
        variant: "thread",
        prompt: value,
        runtimeMode: "full-access",
        onRuntimeModeChange: () => {},
        attachments: { title: "Attach files" },
        picker: createElement("span", null, "Model"),
        send: createElement("button", { type: "button" }, "Send"),
        input: createElement(ComposerPromptEditor, {
          value,
          placeholder: "Ask anything",
          onChange: setValue,
          onSubmit: () => {},
        }),
      });
    }

    act(() => root.render(createElement(WidthHarness)));

    const composerRoot = host.querySelector<HTMLElement>("[data-goat2-composer]")!;
    const surface = host.querySelector<HTMLElement>("[data-chat-composer-surface]")!;
    const editor = host.querySelector<HTMLElement>('[data-testid="composer-editor"]')!;

    vi.spyOn(surface, "getBoundingClientRect").mockImplementation(
      () => ({ width: surfaceWidth, height: 48, top: 0, left: 0, right: surfaceWidth, bottom: 48, x: 0, y: 0, toJSON: () => ({}) }),
    );
    vi.spyOn(editor, "getBoundingClientRect").mockImplementation(
      () => ({ width: Math.max(80, surfaceWidth - 280), height: 28, top: 0, left: 0, right: Math.max(80, surfaceWidth - 280), bottom: 28, x: 0, y: 0, toJSON: () => ({}) }),
    );

    // Wide container (>= 460px) stays compact
    act(() => triggerResize(surface));
    expect(composerRoot.getAttribute("data-composer-layout")).toBe("compact");

    // Narrow container (< 460px) expands to 2-row
    surfaceWidth = COMPACT_COMPOSER_MIN_WIDTH_PX - 40;
    act(() => triggerResize(surface));
    expect(composerRoot.getAttribute("data-composer-layout")).toBe("expanded");

    // Widening back to >= 460px with usable editor slot (>= 190px) collapses cleanly to compact
    surfaceWidth = COMPACT_COMPOSER_MIN_WIDTH_PX + 100;
    act(() => triggerResize(surface));
    expect(composerRoot.getAttribute("data-composer-layout")).toBe("compact");
  });

  it("expands when editor slot is 0px or cramped (< 190px) on a measured surface, and defers flips during IME composition", () => {
    let surfaceWidth = 500;
    let editorWidth = 260;

    function CrampedHarness() {
      const [value, setValue] = useState("");
      return createElement(V1ThreadComposer, {
        variant: "thread",
        prompt: value,
        runtimeMode: "full-access",
        onRuntimeModeChange: () => {},
        attachments: { title: "Attach files" },
        picker: createElement("span", null, "Model"),
        send: createElement("button", { type: "button" }, "Send"),
        input: createElement(ComposerPromptEditor, {
          value,
          placeholder: "Ask anything",
          onChange: setValue,
          onSubmit: () => {},
        }),
      });
    }

    act(() => root.render(createElement(CrampedHarness)));

    const composerRoot = host.querySelector<HTMLElement>("[data-goat2-composer]")!;
    const surface = host.querySelector<HTMLElement>("[data-chat-composer-surface]")!;
    const editor = host.querySelector<HTMLElement>('[data-testid="composer-editor"]')!;
    const editorContainer = host.querySelector<HTMLElement>('[data-composer-editor-container="true"]')!;

    vi.spyOn(surface, "getBoundingClientRect").mockImplementation(
      () => ({ width: surfaceWidth, height: 48, top: 0, left: 0, right: surfaceWidth, bottom: 48, x: 0, y: 0, toJSON: () => ({}) }),
    );
    vi.spyOn(editor, "getBoundingClientRect").mockImplementation(
      () => ({ width: editorWidth, height: 28, top: 0, left: 0, right: editorWidth, bottom: 28, x: 0, y: 0, toJSON: () => ({}) }),
    );

    // Healthy slot (500px surface, 260px editor >= 190px) -> compact
    act(() => triggerResize(surface));
    expect(composerRoot.getAttribute("data-composer-layout")).toBe("compact");

    // 0px editor slot on measured surface -> expands (never locks compact)
    editorWidth = 0;
    act(() => triggerResize(surface));
    expect(composerRoot.getAttribute("data-composer-layout")).toBe("expanded");

    // Restore healthy slot -> collapses cleanly back to compact
    editorWidth = MIN_COMPACT_EDITOR_SLOT_PX + 70;
    act(() => triggerResize(surface));
    expect(composerRoot.getAttribute("data-composer-layout")).toBe("compact");

    // Cramped empty editor slot (500px surface, 100px editor < 190px) -> expands to 2-row tray
    editorWidth = 100;
    act(() => triggerResize(surface));
    expect(composerRoot.getAttribute("data-composer-layout")).toBe("expanded");

    // Restore healthy width (700px surface, 300px editor) -> compact
    surfaceWidth = 700;
    editorWidth = 300;
    act(() => triggerResize(surface));
    expect(composerRoot.getAttribute("data-composer-layout")).toBe("compact");

    // Active IME composition defers layout flip until compositionend
    act(() => {
      editorContainer.dispatchEvent(new Event("compositionstart", { bubbles: true }));
    });
    surfaceWidth = 400;
    act(() => triggerResize(surface));
    expect(composerRoot.getAttribute("data-composer-layout")).toBe("compact");

    act(() => {
      editorContainer.dispatchEvent(new Event("compositionend", { bubbles: true }));
    });
    expect(composerRoot.getAttribute("data-composer-layout")).toBe("expanded");
  });

  it("focuses the inline editor when clicking empty padding on the compact pill surface", () => {
    function FocusHarness() {
      const [value, setValue] = useState("");
      return createElement(V1ThreadComposer, {
        variant: "bot",
        prompt: value,
        attachments: { title: "Attach files" },
        picker: createElement("button", { type: "button", "data-test-picker-btn": "" }, "Model"),
        send: createElement("button", { type: "button", "data-test-send-btn": "" }, "Send"),
        input: createElement(ComposerPromptEditor, {
          value,
          placeholder: "Message GOAT",
          ariaLabel: "Message GOAT",
          onChange: setValue,
          onSubmit: () => {},
        }),
      });
    }

    act(() => root.render(createElement(FocusHarness)));

    const surface = host.querySelector<HTMLElement>("[data-chat-composer-surface]")!;
    const grid = host.querySelector<HTMLElement>("[data-chat-composer-layout-grid]")!;
    const editor = host.querySelector<HTMLElement>('[data-testid="composer-editor"]')!;
    const pickerBtn = host.querySelector<HTMLButtonElement>("[data-test-picker-btn]")!;

    expect(document.activeElement).not.toBe(editor);

    // Clicking empty padding on the compact pill focuses the TipTap editor
    act(() => {
      grid.dispatchEvent(new MouseEvent("mousedown", { button: 0, bubbles: true, cancelable: true }));
    });
    expect(document.activeElement).toBe(editor);

    // Clicking an interactive button does NOT steal focus back to the editor
    act(() => {
      pickerBtn.focus();
      pickerBtn.dispatchEvent(new MouseEvent("mousedown", { button: 0, bubbles: true, cancelable: true }));
    });
    expect(document.activeElement).toBe(pickerBtn);

    // Clicking outer surface padding focuses the editor again
    act(() => {
      surface.dispatchEvent(new MouseEvent("mousedown", { button: 0, bubbles: true, cancelable: true }));
    });
    expect(document.activeElement).toBe(editor);
  });

  it("renders variant='bot' without coding-only runtimeMode, supports per-bot draftKey, send/stop, and CJK IME keyCode 229 guard", () => {
    const sent: string[] = [];
    let handle: ComposerEditorHandle | null = null;
    let switchBot!: (botId: string) => void;

    function BotHarness() {
      const [botId, setBotId] = useState("main");
      switchBot = setBotId;
      const editorRef = useRef<ComposerEditorHandle | null>(null);
      const state = useThreadComposerState({
        threadId: null,
        draftKey: `bot:${botId}`,
        editorRef,
      });

      const onSubmit = () => {
        const snap = state.snapshotForSend();
        const text = state.buildSubmitPayload(snap.text).trim();
        if (!text) return;
        sent.push(`${botId}:${text}`);
        state.recordSent(text);
        state.clearAfterSend(snap.text, snap.largePastes);
      };

      return createElement(V1ThreadComposer, {
        variant: "bot",
        prompt: state.draft,
        attachments: { title: "Attach files" },
        picker: createElement("span", { "data-bot-picker": "true" }, "BotModel"),
        send: createElement("button", { type: "button", "data-send": "", onClick: onSubmit }, "Send"),
        input: createElement(ComposerPromptEditor, {
          ref: (inst) => {
            editorRef.current = inst;
            handle = inst;
          },
          value: state.draft,
          placeholder: `Message ${botId}`,
          ariaLabel: `Message ${botId}`,
          sendShortcut: "enter",
          richTextEnabled: true,
          onChange: state.setDraft,
          onSubmit,
        }),
      });
    }

    act(() => root.render(createElement(BotHarness)));

    const composerRoot = host.querySelector<HTMLElement>("[data-goat2-composer]")!;
    expect(composerRoot.getAttribute("data-composer-variant")).toBe("bot");
    expect(composerRoot.getAttribute("data-composer-layout")).toBe("compact");
    // Coding-only runtime mode control MUST NOT render in bot variant
    expect(composerRoot.querySelector('[aria-label="Runtime mode"]')).toBeNull();
    expect(composerRoot.querySelector('[data-resting-block="mode"]')).toBeNull();
    // No quota ring
    expect(composerRoot.querySelector("[data-provider-quota-ring]")).toBeNull();

    // Per-bot draft persistence across bot switches
    act(() => handle!.setValue("Draft for main bot"));
    act(() => switchBot("reviewer"));
    expect(handle!.getValue()).toBe("");
    act(() => handle!.setValue("Draft for reviewer"));
    act(() => switchBot("main"));
    expect(handle!.getValue()).toBe("Draft for main bot");

    // CJK IME guard (isComposing & keyCode === 229) blocks submit
    const textbox = host.querySelector<HTMLElement>('[role="textbox"][aria-label="Message main"]')!;
    act(() => {
      textbox.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", isComposing: true, bubbles: true, cancelable: true }));
      textbox.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", keyCode: 229, bubbles: true, cancelable: true }));
    });
    expect(sent).toEqual([]);

    // Normal Enter sends and clears
    act(() => {
      textbox.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true, cancelable: true }));
    });
    expect(sent).toEqual(["main:Draft for main bot"]);
    expect(handle!.getValue()).toBe("");
    expect(composerRoot.getAttribute("data-composer-layout")).toBe("compact");
  });
});
