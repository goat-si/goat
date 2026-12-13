// @vitest-environment jsdom
// PRD Part 5-02 §2.5: a streamed word fade never starts inside a grapheme cluster, so a combining mark, a variation
// selector, a ZWJ emoji part or a conjoining jamo that arrives in its own chunk is never drawn apart from its base.
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import { StreamingWordReveal } from "./index.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

// A code point that only ever continues a cluster: combining marks, voiced kana marks, variation selectors, ZWJ,
// emoji modifiers, and Hangul medial vowels and final consonants.
const CONTINUES_CLUSTER = /^(?:\p{M}|[\uFE00-\uFE0F\u200D\u1160-\u11FF\u{1F3FB}-\u{1F3FF}])/u;

const cleanups: Array<() => void> = [];
afterEach(() => {
  for (const cleanup of cleanups.splice(0)) cleanup();
  vi.useRealTimers();
});

/** Streams the chunks; with "settle" each chunk arrives after the previous one's fade window closed. */
function streamChunks(chunks: readonly string[], settle: boolean): string[] {
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  cleanups.push(() => {
    act(() => root.unmount());
    container.remove();
  });
  const starts: string[] = [];
  let text = "";
  for (const chunk of chunks) {
    if (settle) act(() => vi.advanceTimersByTime(400));
    text += chunk;
    act(() => root.render(createElement(StreamingWordReveal, { text, active: true })));
    for (const span of container.querySelectorAll("[data-goat-reveal-word]")) starts.push(span.textContent ?? "");
    expect(container.textContent).toBe(text);
  }
  return starts;
}

describe("StreamingWordReveal grapheme safety", () => {
  it.each([
    ["decomposed kana", ["Start ", "\u304B", "\u3099\u304F next"]],
    ["emoji presentation selector", ["Love ", "\u2764", "\uFE0F more"]],
    ["ZWJ sequence", ["Dev ", "\u{1F469}", "\u200D\u{1F4BB} ok"]],
    ["skin tone modifier", ["Wave ", "\u{1F44B}", "\u{1F3FF} hi"]],
    ["conjoining jamo", ["Han ", "\u1112", "\u1161\u11AB guk"]],
    ["combining acute", ["Cafe", "\u0301 au lait"]],
  ])("%s", (_name, chunks) => {
    const burst = streamChunks(["Seed text. ", ...chunks], false);
    for (const start of burst) expect(start).not.toMatch(CONTINUES_CLUSTER);
    vi.useFakeTimers({ toFake: ["performance", "setTimeout", "clearTimeout", "Date"] });
    const settled = streamChunks(["Seed text. ", ...chunks], true);
    expect(settled.length).toBeGreaterThan(0);
    for (const start of settled) expect(start).not.toMatch(CONTINUES_CLUSTER);
  });

  it("marks a cluster extended after the fade window as settled so it never blinks from opacity 0", () => {
    vi.useFakeTimers({ toFake: ["performance", "setTimeout", "clearTimeout", "Date"] });
    const container = document.createElement("div");
    document.body.appendChild(container);
    const root = createRoot(container);
    cleanups.push(() => {
      act(() => root.unmount());
      container.remove();
    });
    act(() => root.render(createElement(StreamingWordReveal, { text: "Seed text. ", active: true })));
    act(() => root.render(createElement(StreamingWordReveal, { text: "Seed text. \u304B", active: true })));
    const initialSpan = container.querySelector<HTMLElement>("[data-goat-reveal-word]");
    expect(initialSpan?.textContent).toBe("\u304B");
    expect(initialSpan?.hasAttribute("data-goat-reveal-settled")).toBe(false);

    // Let the base character settle into plain text.
    act(() => vi.advanceTimersByTime(400));
    expect(container.querySelectorAll("[data-goat-reveal-word]").length).toBe(0);

    // A combining voiced mark extends the already-settled base; the grown cluster must stay at opacity 1,
    // while the brand-new word after it fades in normally.
    act(() => root.render(createElement(StreamingWordReveal, { text: "Seed text. \u304B\u3099 next", active: true })));
    const spans = [...container.querySelectorAll<HTMLElement>("[data-goat-reveal-word]")];
    const extended = spans.find((span) => span.textContent === "\u304B\u3099");
    const fresh = spans.find((span) => span.textContent?.includes("next"));
    expect(extended?.hasAttribute("data-goat-reveal-settled")).toBe(true);
    expect(fresh?.hasAttribute("data-goat-reveal-settled")).toBe(false);
  });
});

