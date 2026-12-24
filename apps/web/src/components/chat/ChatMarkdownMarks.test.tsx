// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it } from "vitest";
import ChatMarkdown from "../ChatMarkdown";
import { chatMarkdownClipboardPayload } from "../../markdown-clipboard";
import { splitStreamingMarkdownBlocks } from "./markdownStreamBlocks";
import { markdownPlainText } from "./timelineMinimapItems";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
const cleanups: Array<() => void> = [];
afterEach(() => {
  for (const cleanup of cleanups.splice(0)) cleanup();
});

function mount(text: string, isStreaming = false) {
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  const render = (next: string, streaming = isStreaming) =>
    act(() => root.render(createElement(ChatMarkdown, { text: next, cwd: undefined, isStreaming: streaming, streamingId: "marks" })));
  render(text);
  cleanups.push(() => {
    act(() => root.unmount());
    container.remove();
  });
  return { container, render };
}

describe("inline marks in chat Markdown", () => {
  it("renders the documented hooks on the mark and its block", () => {
    const { container } = mount("- plain\n- a :mark[**low**]{rank=3} and :mark[top]{rank=1 tone=danger}\n\nEnd.");
    const marks = [...container.querySelectorAll("mark")];
    expect(marks.map((mark) => [mark.dataset.markRank, mark.dataset.markTone, mark.textContent])).toEqual([
      ["3", "neutral", "low"],
      ["1", "danger", "top"],
    ]);
    const blocks = [...container.querySelectorAll("[data-has-mark-rank]")];
    expect(blocks.map((block) => [block.tagName, block.getAttribute("data-has-mark-rank")])).toEqual([["LI", "1"]]);
    expect(container.textContent).not.toMatch(/:mark|rank=/);
  });

  it("shows marks from raw HTML only with documented values", () => {
    const { container } = mount('<mark data-mark-rank="7" data-mark-tone="good" style="color:red" onclick="x()">a</mark>');
    expect(container.querySelector("mark")?.outerHTML).toBe('<mark data-mark-tone="good">a</mark>');
  });

  it("never shows syntax while streaming and keeps finished paragraphs mounted", () => {
    const text = "First **bold** line.\n\nThen :mark[Key]: value :mark[two **bold**]{rank=1 tone=good}.\n\nLast.";
    const { container, render } = mount("First", true);
    let first: Element | null = null;
    for (let end = 5; end <= text.length; end += 1) {
      render(text.slice(0, end), true);
      expect(container.textContent, text.slice(0, end)).not.toMatch(/:m[ark]*\b|\]|\{|rank/);
      if (end > 40) first ??= container.querySelector("p");
    }
    expect(container.querySelectorAll("mark")).toHaveLength(2);
    render(text, false);
    expect(container.querySelector("p")).toBe(first);
    expect(container.querySelectorAll("mark")).toHaveLength(2);
  });

  it("does not mistake a mark's bracket for a link definition when it splits blocks", () => {
    expect(splitStreamingMarkdownBlocks(":mark[a]\n\nb :mark[Key]: value\n\nc")?.blocks).toHaveLength(3);
    expect(splitStreamingMarkdownBlocks("[a]\n\nb\n\n[a]: https://a.test")).toBeNull();
  });

  it("copies the text without marks, as Markdown and as HTML", () => {
    const { container } = mount("A **bold :mark[key]{rank=1}** point");
    const selection = window.getSelection()!;
    selection.selectAllChildren(container);
    const payload = chatMarkdownClipboardPayload(selection)!;
    selection.removeAllRanges();
    expect(payload.text).toBe("A **bold key** point");
    expect(payload.html).not.toMatch(/<mark|data-has-mark/);
  });

  it("keeps marks out of the minimap", () => {
    expect(markdownPlainText("A :mark[key]{rank=1} point")).toBe("A key point");
  });
});
