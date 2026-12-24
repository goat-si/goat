// @vitest-environment jsdom
// The vectors every client passes (packages/goat2-client inline_marks_vectors.json), through the real chat renderer and the
// theme painter: which words are marked, that no word is lost, and which color and ink each rank and tone gets.
import { act } from "react";
import { createRoot } from "react-dom/client";
import { describe, expect, it } from "vitest";
import ChatMarkdown from "../components/ChatMarkdown.tsx";
import vectors from "../../../../packages/goat2-client/src/shared/inline_marks_vectors.json" with { type: "json" };
import { applyMarkStyle, readMarkStyle } from "./markTheme.ts";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const flat = (text: string | null) => (text ?? "").replace(/\s+/g, " ").trim();
async function draw(text: string, streaming = false) {
  const host = document.createElement("div");
  const root = createRoot(host);
  await act(async () => root.render(<ChatMarkdown text={text} cwd={undefined} isStreaming={streaming} />));
  const drawn = {
    text: flat(host.textContent),
    marks: [...host.querySelectorAll<HTMLElement>("mark")].map((mark) => ({ text: flat(mark.textContent), rank: Number(mark.dataset["markRank"]), tone: mark.dataset["markTone"] })),
  };
  await act(async () => root.unmount());
  return drawn;
}

// The theme's color as it was written, in the long form the vectors use.
const hex = (color: string) => color.toLowerCase().replace(/^#([0-9a-f]{3,4})$/, (_, digits: string) => `#${[...digits].map((digit) => digit + digit).join("")}`);

describe("the shared vectors", () => {
  it.each(vectors.cases)("draws $name ($input)", async ({ input, text, marks, streaming }) => {
    const drawn = await draw(input, streaming === true);
    expect(drawn.text).toBe((await draw(text)).text);
    const labels = [];
    for (const { start, end, rank, tone } of marks) labels.push({ text: (await draw(text.slice(start, end))).text, rank, tone });
    expect(drawn.marks).toEqual(labels);
  });

  it.each(vectors.palette)("paints $name", ({ marks, variantMarks, dark, styles }) => {
    const root = document.createElement("div");
    applyMarkStyle(readMarkStyle(variantMarks, readMarkStyle(marks)), dark ? "dark" : "light", root);
    const painted = styles.filter((style) => style.painted);
    expect(root.getAttribute("data-mark-shape") !== null).toBe(painted.length > 0);
    for (const { rank, tone, background, foreground, line } of painted) {
      const name = tone === "neutral" ? String(rank) : tone;
      const where = `rank ${rank} ${tone}`;
      expect(hex(root.style.getPropertyValue(`--mark-color-${name}`)), where).toBe(background ?? line);
      if (background) expect(root.style.getPropertyValue(`--mark-ink-${name}`), where).toBe(foreground ?? "");
    }
  });
});
