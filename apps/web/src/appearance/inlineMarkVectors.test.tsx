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
    links: [...host.querySelectorAll("a")].map((link) => link.getAttribute("href")),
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

// The scanner reads these correctly. What the renderer's other plugins do with the text of a mark is the question here.
describe("marks around text that other plugins change", () => {
  it.each([
    [":mark[See https://github.com/a/b/pull/7331]{rank=1} for details.", "See https://github.com/a/b/pull/7331 for details.", ["See https://github.com/a/b/pull/7331"], ["https://github.com/a/b/pull/7331"]],
    [":mark[www.example.com/a]{rank=1}, and more", "www.example.com/a, and more", ["www.example.com/a"], ["http://www.example.com/a"]],
    [":mark[https://example.com]{rank=1}", "https://example.com", ["https://example.com"], ["https://example.com"]],
    [":mark[https://a.example/x] https://b.example/y", "https://a.example/x https://b.example/y", ["https://a.example/x"], ["https://a.example/x", "https://b.example/y"]],
    ["https://a.example/x[1]{rank=1} :mark[b]", "https://a.example/x[1]{rank=1} b", ["b"], ["https://a.example/x%5B1%5D%7Brank=1%7D"]],
    [":mark[https://a.example/x。다음]{rank=1} 끝", "https://a.example/x。다음 끝", ["https://a.example/x。다음"], ["https://a.example/x"]],
    [":mark[https://a.example/x]{rank=1}。다음 https://b.example/y。끝", "https://a.example/x。다음 https://b.example/y。끝", ["https://a.example/x"], ["https://a.example/x", "https://b.example/y"]],
    ["-       Text :mark[Key]{rank=1} more", "Text Key more", ["Key"], []],
    ["-       :mark[Key https://x.test/a]{rank=1} text", "Key https://x.test/a text", ["Key https://x.test/a"], ["https://x.test/a"]],
  ])("draws %s", async (source, text, marks, links) => {
    for (const streaming of [false, true]) {
      const drawn = await draw(source, streaming);
      expect(drawn.text).toBe(text);
      expect(drawn.marks.map((mark) => mark.text)).toEqual(marks);
      expect(drawn.links).toEqual(links);
    }
  });

  it("keeps a mark around a file path", async () => {
    const drawn = await draw(":mark[See /Users/jun/a.ts:12]{rank=1} now");
    expect(drawn.marks).toHaveLength(1);
    expect(drawn.marks[0]?.text).toContain("a.ts");
    expect(drawn.text).not.toMatch(/mark|rank/);
  });
});
