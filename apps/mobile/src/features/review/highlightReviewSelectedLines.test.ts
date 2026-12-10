import { describe, expect, it, vi } from "vite-plus/test";

const lexer = vi.hoisted(() => ({ calls: [] as number[] }));
vi.mock("expo", async () => {
  const { createWasmHighlightsModule } = await import("../../lib/highlights.testing");
  const highlights = createWasmHighlightsModule();
  return {
    requireOptionalNativeModule: () => ({
      tokenize(source: string, language: number) {
        lexer.calls.push(source.length);
        return highlights.tokenize(source, language);
      },
    }),
  };
});

import { highlightReviewSelectedLines } from "./highlightReviewSelectedLines";
import type { ReviewRenderableLineRow } from "./reviewModel";

const row = (index: number, content: string): ReviewRenderableLineRow => ({
  kind: "line",
  id: `line-${index}`,
  change: "context",
  oldLineNumber: index + 1,
  newLineNumber: index + 1,
  content,
  additionTokenIndex: null,
  deletionTokenIndex: null,
  comparison: null,
});
const rows = (count: number) =>
  Array.from({ length: count }, (_, index) => row(index, `export const value${index} = compute(${index}, 2);`));

// A selection can span a whole file (buildReviewCommentTarget takes any anchor and line), and the
// comment sheet renders every highlighted token of it as a nested Text, highlighted on the JS thread.
describe("highlightReviewSelectedLines", () => {
  it("colours a selection of a few lines", () => {
    lexer.calls.length = 0;
    const highlighted = highlightReviewSelectedLines({ filePath: "a.ts", lines: rows(3), theme: "dark" });
    expect(Object.keys(highlighted)).toEqual(["line-0", "line-1", "line-2"]);
    expect(highlighted["line-0"]!.length).toBeGreaterThan(1);
    expect(lexer.calls.length).toBeGreaterThan(0);
  });

  it("leaves a selection of thousands of lines plain without lexing it", () => {
    lexer.calls.length = 0;
    const highlighted = highlightReviewSelectedLines({ filePath: "a.ts", lines: rows(5_000), theme: "dark" });
    expect(highlighted).toEqual({});
    expect(lexer.calls).toEqual([]);
  });
});
