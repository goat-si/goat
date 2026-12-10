// @vitest-environment jsdom
import { createElement, act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import ChatMarkdown from "../ChatMarkdown";
import { StreamingWordReveal } from "../../../motion/StreamingWordReveal";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
const cleanups: Array<() => void> = [];
afterEach(() => {
  for (const cleanup of cleanups.splice(0)) cleanup();
  document.documentElement.removeAttribute("data-reduced-motion");
  vi.useRealTimers();
});
function mount(text: string, streaming = true) {
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  const render = (next: string, active = true) => act(() => root.render(createElement(ChatMarkdown, {
    text: next, cwd: undefined, isStreaming: active, streamingId: "test-reveal", ...{ revealStreamingTail: true },
  })));
  render(text, streaming);
  cleanups.push(() => { act(() => root.unmount()); container.remove(); });
  return { container, render };
}
const spans = (node: ParentNode) => node.querySelectorAll("[data-goat-reveal-word]");

describe("streaming assistant markdown reveal", () => {
  it("holds selected text when the shared reveal becomes inactive", () => {
    const container = document.createElement("div");
    document.body.appendChild(container);
    const root = createRoot(container);
    cleanups.push(() => { act(() => root.unmount()); container.remove(); });
    const render = (text: string, active: boolean) => act(() => root.render(createElement(StreamingWordReveal, { text, active })));
    render("Initial text", true);
    const selected = container.querySelector("span")!.firstChild!;
    const selection = window.getSelection()!;
    const range = document.createRange();
    range.setStart(selected, 0); range.setEnd(selected, 4);
    selection.removeAllRanges(); selection.addRange(range);
    act(() => document.dispatchEvent(new Event("selectionchange")));
    render("Initial text complete", false);
    expect(selected.isConnected).toBe(true);
    expect(selection.toString()).toBe("Init");
    selection.removeAllRanges();
    act(() => document.dispatchEvent(new Event("selectionchange")));
    expect(container.textContent).toBe("Initial text complete");
    expect(spans(container)).toHaveLength(0);
  });
  it("reveals only the tail and keeps settled paragraph identity", () => {
    const { container, render } = mount("Settled text.\n\nLive");
    const first = container.querySelector("p");
    render("Settled text.\n\nLive new words");
    const paragraphs = container.querySelectorAll("p");
    expect(paragraphs[0]).toBe(first);
    expect(spans(paragraphs[0]!)).toHaveLength(0);
    expect(spans(paragraphs[1]!).length).toBeGreaterThan(0);
    render("Settled text.\n\nLive new words", false);
    expect(spans(container)).toHaveLength(0);
    expect(container.querySelector("p")).toBe(first);
  });
  it("bounds and settles spans across many chunks", () => {
    vi.useFakeTimers();
    const { container, render } = mount("Start");
    let text = "Start";
    for (let i = 0; i < 120; i++) {
      text += ` word${i}`;
      render(text);
      expect(spans(container).length).toBeLessThanOrEqual(64);
    }
    expect(spans(container).length).toBeGreaterThan(0);
    act(() => vi.advanceTimersByTime(2000));
    expect(spans(container)).toHaveLength(0);
  });
  it("does not fade reduced motion or markdown markup", () => {
    document.documentElement.setAttribute("data-reduced-motion", "true");
    const { container, render } = mount("Start");
    render("Start next word");
    expect(spans(container)).toHaveLength(0);
    document.documentElement.removeAttribute("data-reduced-motion");
    render("Start **bold**");
    expect(container.querySelector("strong")?.textContent).toBe("bold");
    expect(spans(container)).toHaveLength(0);
  });
  it.each([
    ["Text `code`", "code", "code"],
    ["Text [link](https://example.org)", "a", "link"],
    ["- list item", "li", "list item"],
  ])("preserves rich tail markup for %s", (text, selector, content) => {
    const { container, render } = mount("Start");
    render(text);
    expect(container.querySelector(selector)?.textContent).toBe(content);
    expect(spans(container)).toHaveLength(0);
  });
  it("holds a selection in a settled tail until release", () => {
    const { container, render } = mount("Initial text");
    const paragraph = container.querySelector("p")!;
    const selected = paragraph.querySelector("span")!.firstChild!;
    const selection = window.getSelection()!;
    const range = document.createRange();
    range.setStart(selected, 0); range.setEnd(selected, 4);
    selection.removeAllRanges(); selection.addRange(range);
    act(() => document.dispatchEvent(new Event("selectionchange")));
    render("Initial text next");
    expect(selection.toString()).toBe("Init");
    expect(selected.isConnected).toBe(true);
    selection.removeAllRanges();
    act(() => document.dispatchEvent(new Event("selectionchange")));
    expect(paragraph.textContent).toBe("Initial text next");
  });
  it.each(["new block", "stream ends"])("preserves selected nodes when the tail settles: %s", (transition) => {
    const { container, render } = mount("Initial text");
    render("Initial text more words");
    const paragraph = container.querySelector("p")!;
    const selected = document.createTreeWalker(paragraph, NodeFilter.SHOW_TEXT).nextNode()!;
    const selection = window.getSelection()!;
    const range = document.createRange();
    range.setStart(selected, 0); range.setEnd(selected, 4);
    selection.removeAllRanges(); selection.addRange(range);
    act(() => document.dispatchEvent(new Event("selectionchange")));
    const finalText = "Initial text more words";
    render(transition === "new block" ? finalText + "\n\nNext paragraph" : finalText, transition !== "stream ends");
    expect(container.querySelector("p")).toBe(paragraph);
    expect(selected.isConnected).toBe(true);
    expect(selection.toString()).toBe("Init");
    selection.removeAllRanges();
    act(() => document.dispatchEvent(new Event("selectionchange")));
    expect(paragraph.textContent).toBe(finalText);
    expect(spans(paragraph)).toHaveLength(0);
  });
  it("does not rewrite selected text while new chunks arrive", () => {
    vi.useFakeTimers();
    const { container, render } = mount("Start text");
    render("Start text first word");
    const paragraph = container.querySelector("p")!;
    const walker = document.createTreeWalker(paragraph, NodeFilter.SHOW_TEXT);
    const selected = walker.nextNode()!;
    const selection = window.getSelection()!;
    const range = document.createRange();
    range.setStart(selected, 0);
    range.setEnd(selected, Math.min(3, selected.textContent!.length));
    selection.removeAllRanges(); selection.addRange(range);
    act(() => document.dispatchEvent(new Event("selectionchange")));
    render("Start text first word more words");
    act(() => vi.advanceTimersByTime(2000));
    expect(selection.toString()).toBe("Sta");
    expect(selected.isConnected).toBe(true);
    selection.removeAllRanges();
    act(() => document.dispatchEvent(new Event("selectionchange")));
    expect(paragraph.textContent).toBe("Start text first word more words");
    act(() => vi.advanceTimersByTime(2000));
    expect(spans(paragraph)).toHaveLength(0);
  });
});
