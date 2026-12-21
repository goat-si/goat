// @vitest-environment jsdom
import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it } from "vitest";
import ChatMarkdown from "../ChatMarkdown";
import { ThinkingTimelineRow } from "./TimelineWorkGroupRows";
import {
  TimelineRowActivityCtx,
  TimelineRowCtx,
  type TimelineRowActivityState,
  type TimelineRowSharedState,
} from "./timelineRowContext";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const cleanups: Array<() => void> = [];

afterEach(() => {
  for (const fn of cleanups.splice(0).reverse()) fn();
  document.body.innerHTML = "";
});

function mount(element: ReturnType<typeof createElement>) {
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  act(() => root.render(element));
  cleanups.push(() => {
    act(() => root.unmount());
    container.remove();
  });
  return {
    container,
    rerender(next: ReturnType<typeof createElement>) {
      act(() => root.render(next));
    },
  };
}

describe("RENDER-STABILITY-01: streaming markdown block stability & zero opacity replay", () => {
  it("preserves split MarkdownSource block DOM nodes when isStreaming transitions true -> false", () => {
    const markdown = "First paragraph block.\n\nSecond paragraph block.\n\nThird paragraph block.";
    const { container, rerender } = mount(
      createElement(ChatMarkdown, {
        text: markdown,
        cwd: undefined,
        isStreaming: true,
        streamingId: "stream-stable-1",
      }),
    );

    const paragraphsBefore = [...container.querySelectorAll("p")];
    expect(paragraphsBefore.map((p) => p.textContent)).toEqual([
      "First paragraph block.",
      "Second paragraph block.",
      "Third paragraph block.",
    ]);

    rerender(
      createElement(ChatMarkdown, {
        text: markdown,
        cwd: undefined,
        isStreaming: false,
        streamingId: "stream-stable-1",
      }),
    );

    const paragraphsAfter = [...container.querySelectorAll("p")];
    expect(paragraphsAfter).toHaveLength(3);
    // Block 1 and Block 2 MUST NOT unmount/remount into a collapsed single block on stream end.
    expect(paragraphsAfter[0]).toBe(paragraphsBefore[0]);
    expect(paragraphsAfter[1]).toBe(paragraphsBefore[1]);
    expect(paragraphsAfter[2]).toBe(paragraphsBefore[2]);
  });

  it("does not apply @starting-style opacity:0 fade-in replay on streaming markdown blocks in v1/index.css", () => {
    const css = readFileSync(resolve(import.meta.dirname, "../../index.css"), "utf8");
    expect(css).not.toMatch(/\.chat-markdown\[data-streaming\]\s*>\s*\*[\s\S]{0,240}@starting-style/);
    expect(css).not.toMatch(/\.chat-markdown\[data-streaming\]\s*\.chat-markdown-shiki[\s\S]{0,240}opacity:\s*0/);
  });

  it("reserves a stable min-h-[28px] row slot for ThinkingTimelineRow across all states", () => {
    const sharedState = {
      onToggleWorkGroup: () => {},
    } as unknown as TimelineRowSharedState;
    const baseActivity: TimelineRowActivityState = {
      isWorking: true,
      isCompacting: false,
      isRevertingCheckpoint: false,
      backgroundWorktreeSetup: null,
      activeTurnInProgress: true,
      awaitingUser: false,
      isPreparingWorktree: false,
      providerStartingLabel: null,
      latestRunId: null,
      liveAnswerPreview: null,
    };

    const renderThinking = (
      row: { id: string; kind: "thinking"; label?: string; groupId?: string; expanded?: boolean },
      activity: TimelineRowActivityState = baseActivity,
    ) =>
      createElement(
        TimelineRowCtx.Provider,
        { value: sharedState },
        createElement(
          TimelineRowActivityCtx.Provider,
          { value: activity },
          createElement(ThinkingTimelineRow, {
            row: row as Parameters<typeof ThinkingTimelineRow>[0]["row"],
          }),
        ),
      );

    // 1) Standalone thinking row (groupId === undefined)
    const ungrouped = mount(renderThinking({ id: "t-1", kind: "thinking", label: "Thinking" }));
    expect(ungrouped.container.firstElementChild?.className).toContain("min-h-[28px]");

    // 2) Grouped thinking row (groupId !== undefined)
    const grouped = mount(
      renderThinking({ id: "t-2", kind: "thinking", label: "Wrapping up", groupId: "g-1" }),
    );
    expect(grouped.container.firstElementChild?.className).toContain("min-h-[28px]");

    // 3) Preparing/compacting placeholder row
    const preparing = mount(
      renderThinking(
        { id: "t-3", kind: "thinking" },
        { ...baseActivity, isPreparingWorktree: true },
      ),
    );
    expect(preparing.container.firstElementChild?.className).toContain("min-h-[28px]");
  });
});

it.each(["$12\\mu", "$$\\lambda = ..."])("leaves %s literal until closed without remounting earlier math", (partial) => {
  const delimiter = partial.startsWith("$$") ? "$$" : "$";
  const message = (tail: string, isStreaming: boolean) => createElement(ChatMarkdown, {
    text: "First $1/B$.\n\nNext " + tail,
    cwd: undefined,
    isStreaming,
    streamingId: "math-stream",
  });
  const { container, rerender } = mount(message(partial, true));
  const first = container.querySelector("[data-markdown-math]");
  expect(first).not.toBeNull();
  expect(container.textContent).toContain("Next " + partial);
  expect(container.querySelectorAll("[data-markdown-math]")).toHaveLength(1);
  for (const streaming of [true, false]) {
    rerender(message(partial + delimiter, streaming));
    const formulas = container.querySelectorAll("[data-markdown-math]");
    expect(formulas).toHaveLength(2);
    expect(formulas[0]).toBe(first);
    expect(formulas[1]?.getAttribute("data-markdown-math")).toBe(delimiter === "$" ? "inline" : "display");
  }
});

describe("mid-stream block stability without N -> 1 collapse", () => {
  it("keeps finalized paragraph DOM nodes mounted when display math ($$) arrives mid-stream", () => {
    const prefix = "First paragraph block.\n\nSecond paragraph block.";
    const { container, rerender } = mount(
      createElement(ChatMarkdown, {
        text: prefix,
        cwd: undefined,
        isStreaming: true,
        streamingId: "stream-mid-math",
      }),
    );
    const [p1, p2] = [...container.querySelectorAll("p")];
    expect(p1?.textContent).toBe("First paragraph block.");
    expect(p2?.textContent).toBe("Second paragraph block.");

    rerender(
      createElement(ChatMarkdown, {
        text: `${prefix}\n\n$$\n\\lambda = 1`,
        cwd: undefined,
        isStreaming: true,
        streamingId: "stream-mid-math",
      }),
    );
    const paragraphsMid = [...container.querySelectorAll("p")];
    expect(paragraphsMid[0]).toBe(p1);
    expect(paragraphsMid[1]).toBe(p2);

    rerender(
      createElement(ChatMarkdown, {
        text: `${prefix}\n\n$$\n\\lambda = 1\n$$\n\nClosing paragraph.`,
        cwd: undefined,
        isStreaming: false,
        streamingId: "stream-mid-math",
      }),
    );
    const paragraphsAfter = [...container.querySelectorAll("p")];
    expect(paragraphsAfter[0]).toBe(p1);
    expect(paragraphsAfter[1]).toBe(p2);
    expect(container.querySelector("[data-markdown-math='display']")).not.toBeNull();
    expect(container.textContent).toContain("Closing paragraph.");
  });

  it("keeps finalized paragraph DOM nodes mounted when container directives (:::) arrive mid-stream", () => {
    const prefix = "Alpha paragraph.\n\nBeta paragraph.";
    const { container, rerender } = mount(
      createElement(ChatMarkdown, {
        text: prefix,
        cwd: undefined,
        isStreaming: true,
        streamingId: "stream-mid-directive",
      }),
    );
    const [p1, p2] = [...container.querySelectorAll("p")];
    expect(p1?.textContent).toBe("Alpha paragraph.");
    expect(p2?.textContent).toBe("Beta paragraph.");

    rerender(
      createElement(ChatMarkdown, {
        text: `${prefix}\n\n:::note\nDirective body`,
        cwd: undefined,
        isStreaming: true,
        streamingId: "stream-mid-directive",
      }),
    );
    expect(container.querySelectorAll("p")[0]).toBe(p1);
    expect(container.querySelectorAll("p")[1]).toBe(p2);

    rerender(
      createElement(ChatMarkdown, {
        text: `${prefix}\n\n:::note\nDirective body\n:::\n\nFinal note.`,
        cwd: undefined,
        isStreaming: false,
        streamingId: "stream-mid-directive",
      }),
    );
    expect(container.querySelectorAll("p")[0]).toBe(p1);
    expect(container.querySelectorAll("p")[1]).toBe(p2);
  });

  it("maintains block stability across non-fenced multi-paragraph streaming and resolves retroactive reference links safely", () => {
    const { container, rerender } = mount(
      createElement(ChatMarkdown, {
        text: "Paragraph one.\n\nParagraph two.",
        cwd: undefined,
        isStreaming: true,
        streamingId: "stream-non-fenced",
      }),
    );
    const [p1, p2] = [...container.querySelectorAll("p")];
    for (const tail of [
      "\n\nParagraph three",
      "\n\nParagraph three keeps growing",
      "\n\nParagraph three keeps growing.\n\nParagraph four.",
    ]) {
      rerender(
        createElement(ChatMarkdown, {
          text: `Paragraph one.\n\nParagraph two.${tail}`,
          cwd: undefined,
          isStreaming: true,
          streamingId: "stream-non-fenced",
        }),
      );
      expect(container.querySelectorAll("p")[0]).toBe(p1);
      expect(container.querySelectorAll("p")[1]).toBe(p2);
    }

    // Retroactive reference link definition still resolves links in earlier paragraphs safely.
    const refMount = mount(
      createElement(ChatMarkdown, {
        text: "Read [the spec][spec].\n\nMore context.",
        cwd: undefined,
        isStreaming: true,
        streamingId: "stream-retro-ref",
      }),
    );
    refMount.rerender(
      createElement(ChatMarkdown, {
        text: "Read [the spec][spec].\n\nMore context.\n\n[spec]: https://example.com/spec",
        cwd: undefined,
        isStreaming: false,
        streamingId: "stream-retro-ref",
      }),
    );
    const link = refMount.container.querySelector("a");
    expect(link?.getAttribute("href")).toBe("https://example.com/spec");
    expect(link?.textContent).toBe("the spec");
  });
});
