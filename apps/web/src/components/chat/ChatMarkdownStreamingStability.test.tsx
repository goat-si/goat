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
