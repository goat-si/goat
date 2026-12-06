// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import { publishMainComposer } from "../../../../threads/mainComposer.ts";
import type { TerminalContextSelection } from "../../../lib/terminalContext";
import {
  createTerminalAttachSelectionAction,
  formatTerminalContextInsert,
  insertTerminalContextIntoComposer,
  TERMINAL_ATTACH_SELECTION_LABEL,
  useTerminalAttachSelection,
  useTerminalContextInserter,
  type TerminalAttachSelectionAction,
} from "./terminalContextInsert.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

let cleanup: (() => void) | null = null;

afterEach(() => {
  cleanup?.();
  cleanup = null;
  document.body.innerHTML = "";
});

describe("terminalContextInsert", () => {
  it("formats single-line and multi-line terminal selections with safe Markdown fences", () => {
    const single: TerminalContextSelection = {
      terminalId: "term-1",
      terminalLabel: "Terminal 1",
      lineStart: 7,
      lineEnd: 7,
      text: "\r\nerror: ENOENT\r\n",
    };
    expect(formatTerminalContextInsert(single)).toBe(
      "Terminal context (Terminal 1 line 7):\n```\nerror: ENOENT\n```\n",
    );

    const withBackticks: TerminalContextSelection = {
      terminalId: "term-2",
      terminalLabel: "Build",
      lineStart: 12,
      lineEnd: 15,
      text: "```ts\nconst x = 1;\n```",
    };
    expect(formatTerminalContextInsert(withBackticks)).toBe(
      "Terminal context (Build lines 12-15):\n````\n```ts\nconst x = 1;\n```\n````\n",
    );

    expect(
      formatTerminalContextInsert({
        terminalId: "term-1",
        terminalLabel: "Terminal 1",
        lineStart: 1,
        lineEnd: 1,
        text: "\n\r\n",
      }),
    ).toBe("");
  });

  it("separates cleanly from an existing non-empty composer draft", () => {
    const sel: TerminalContextSelection = {
      terminalId: "term-1",
      terminalLabel: "Terminal 1",
      lineStart: 3,
      lineEnd: 4,
      text: "FAIL src/app.test.ts",
    };
    expect(formatTerminalContextInsert(sel, "Explain this:")).toBe(
      "\n\nTerminal context (Terminal 1 lines 3-4):\n```\nFAIL src/app.test.ts\n```\n",
    );
    expect(formatTerminalContextInsert(sel, "Explain this:\n")).toBe(
      "\nTerminal context (Terminal 1 lines 3-4):\n```\nFAIL src/app.test.ts\n```\n",
    );
    expect(formatTerminalContextInsert(sel, "Explain this:\n\n")).toBe(
      "Terminal context (Terminal 1 lines 3-4):\n```\nFAIL src/app.test.ts\n```\n",
    );
  });

  it("wires useTerminalContextInserter to the thread's published main composer", () => {
    const inserted: string[] = [];
    const withdraw = publishMainComposer("t-term-ctx", {
      blocked: null,
      send: vi.fn().mockResolvedValue(true),
      insert: (text) => inserted.push(text),
    });

    let addContext!: (selection: TerminalContextSelection) => void;
    function Probe({ threadId }: { readonly threadId: string | null }) {
      addContext = useTerminalContextInserter(threadId);
      return null;
    }

    const container = document.createElement("div");
    document.body.appendChild(container);
    const root = createRoot(container);
    act(() => {
      root.render(createElement(Probe, { threadId: "t-term-ctx" }));
    });
    cleanup = () => {
      act(() => root.unmount());
      container.remove();
      withdraw();
    };

    act(() => {
      addContext({
        terminalId: "term-1",
        terminalLabel: "Terminal 1",
        lineStart: 10,
        lineEnd: 12,
        text: "panic: index out of bounds",
      });
    });

    expect(inserted).toEqual([
      "Terminal context (Terminal 1 lines 10-12):\n```\npanic: index out of bounds\n```\n",
    ]);

    expect(
      insertTerminalContextIntoComposer(null, {
        terminalId: "term-1",
        terminalLabel: "Terminal 1",
        lineStart: 1,
        lineEnd: 1,
        text: "hello",
      }),
    ).toBe(false);
  });

  it("exposes TERMINAL_ATTACH_SELECTION_LABEL and createTerminalAttachSelectionAction disabled/enabled states", () => {
    expect(TERMINAL_ATTACH_SELECTION_LABEL).toBe("Attach selection as context");

    const inserted: string[] = [];
    const composer = {
      blocked: null,
      send: vi.fn().mockResolvedValue(true),
      insert: (text: string) => inserted.push(text),
    };
    const selection: TerminalContextSelection = {
      terminalId: "term-1",
      terminalLabel: "Terminal 1",
      lineStart: 10,
      lineEnd: 12,
      text: "error: connection refused",
    };

    // Disabled when composer is null
    const noComposer = createTerminalAttachSelectionAction(null, selection);
    expect(noComposer.label).toBe("Attach selection as context");
    expect(noComposer.ariaLabel).toBe("Attach selection as context (Terminal 1 lines 10-12)");
    expect(noComposer.disabled).toBe(true);
    expect(noComposer.attach()).toBe(false);

    // Disabled when selection is null
    const noSelection = createTerminalAttachSelectionAction(composer, null);
    expect(noSelection.label).toBe("Attach selection as context");
    expect(noSelection.ariaLabel).toBe("Attach selection as context");
    expect(noSelection.disabled).toBe(true);
    expect(noSelection.attach()).toBe(false);

    // Disabled when normalized selection text is empty
    const emptySelection = createTerminalAttachSelectionAction(composer, {
      ...selection,
      text: "\r\n\n",
    });
    expect(emptySelection.ariaLabel).toBe("Attach selection as context");
    expect(emptySelection.disabled).toBe(true);
    expect(emptySelection.attach()).toBe(false);

    // Enabled when both composer and usable selection exist
    const ready = createTerminalAttachSelectionAction(composer, selection, "Investigate:");
    expect(ready.label).toBe("Attach selection as context");
    expect(ready.ariaLabel).toBe("Attach selection as context (Terminal 1 lines 10-12)");
    expect(ready.disabled).toBe(false);
    expect(ready.selection).toBe(selection);
    expect(ready.attach()).toBe(true);
    expect(inserted).toEqual([
      "\n\nTerminal context (Terminal 1 lines 10-12):\n```\nerror: connection refused\n```\n",
    ]);
  });

  it("wires useTerminalAttachSelection to the thread's published main composer", () => {
    const inserted: string[] = [];
    const selection: TerminalContextSelection = {
      terminalId: "term-3",
      terminalLabel: "Build",
      lineStart: 42,
      lineEnd: 42,
      text: "TS2322: Type mismatch",
    };

    let action!: TerminalAttachSelectionAction;
    function Probe({
      threadId,
      sel,
    }: {
      readonly threadId: string | null;
      readonly sel: TerminalContextSelection | null;
    }) {
      action = useTerminalAttachSelection(threadId, sel);
      return null;
    }

    const container = document.createElement("div");
    document.body.appendChild(container);
    const root = createRoot(container);

    // Before composer is published, action is disabled
    act(() => {
      root.render(createElement(Probe, { threadId: "t-attach", sel: selection }));
    });
    expect(action.label).toBe("Attach selection as context");
    expect(action.ariaLabel).toBe("Attach selection as context (Build line 42)");
    expect(action.disabled).toBe(true);
    expect(action.attach()).toBe(false);

    // Once published, action becomes enabled and inserts into composer
    let withdraw!: () => void;
    act(() => {
      withdraw = publishMainComposer("t-attach", {
        blocked: null,
        send: vi.fn().mockResolvedValue(true),
        insert: (text) => inserted.push(text),
      });
    });
    cleanup = () => {
      act(() => root.unmount());
      container.remove();
      withdraw();
    };

    expect(action.disabled).toBe(false);
    let ok = false;
    act(() => {
      ok = action.attach();
    });
    expect(ok).toBe(true);
    expect(inserted).toEqual([
      "Terminal context (Build line 42):\n```\nTS2322: Type mismatch\n```\n",
    ]);
  });

  it("reads existing composer draft across non-English locales (TipTap editor and textarea) without hardcoding aria-label=Message (P1-2)", () => {
    const selection: TerminalContextSelection = {
      terminalId: "term-ko",
      terminalLabel: "Build",
      lineStart: 5,
      lineEnd: 5,
      text: "error: failed",
    };

    // 1. TipTap main composer in Korean locale (aria-label="메시지") with side-chat appearing earlier in DOM
    document.body.innerHTML = `
      <div data-side-chat-surface="side-1">
        <div data-goat2-composer-editor="true" role="textbox" aria-label="메시지"></div>
      </div>
      <div data-chat-column="">
        <div data-chat-composer-area="">
          <div data-goat2-composer-editor="true" role="textbox" aria-label="메시지">기존 초안</div>
        </div>
      </div>
    `;
    const insertedEditor: string[] = [];
    expect(
      insertTerminalContextIntoComposer(
        { blocked: null, send: vi.fn().mockResolvedValue(true), insert: (text) => insertedEditor.push(text) },
        selection,
      ),
    ).toBe(true);
    expect(insertedEditor).toEqual([
      "\n\nTerminal context (Build line 5):\n```\nerror: failed\n```\n",
    ]);

    // 2. Fallback textarea in Japanese locale (aria-label="メッセージ")
    document.body.innerHTML = `
      <div data-chat-column="">
        <div data-chat-composer-area="">
          <textarea aria-label="メッセージ"></textarea>
        </div>
      </div>
    `;
    const textarea = document.querySelector<HTMLTextAreaElement>("textarea")!;
    textarea.value = "確認してください";
    const insertedTextarea: string[] = [];
    expect(
      insertTerminalContextIntoComposer(
        { blocked: null, send: vi.fn().mockResolvedValue(true), insert: (text) => insertedTextarea.push(text) },
        selection,
      ),
    ).toBe(true);
    expect(insertedTextarea).toEqual([
      "\n\nTerminal context (Build line 5):\n```\nerror: failed\n```\n",
    ]);
  });
});
