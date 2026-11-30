// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import { publishMainComposer } from "../../../../threads/mainComposer.ts";
import type { TerminalContextSelection } from "../../../lib/terminalContext";
import {
  formatTerminalContextInsert,
  insertTerminalContextIntoComposer,
  useTerminalContextInserter,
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
});
