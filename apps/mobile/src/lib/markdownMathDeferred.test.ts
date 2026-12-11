import * as MarkdownMath from "@goat2/shared/markdownMath";
import { describe, expect, it } from "vite-plus/test";

import { createDeferredMarkdownMath } from "./markdownMathDeferred";

function countingDeferred() {
  let loads = 0;
  const deferred = createDeferredMarkdownMath(() => {
    loads += 1;
    return MarkdownMath;
  });
  return { deferred, loads: () => loads };
}

const SAMPLES = [
  "",
  "plain text with no formulas",
  "Korean 한글 text, emoji 🐐 and a URL https://example.com/a?b=c#d",
  "$skill chips and a $5 price",
  "costs $5 and $6",
  "inline $x^2$ math",
  "display $$\\frac{a}{b}$$ math",
  "paren \\(a+b\\) and bracket \\[c\\]",
  "a backslash path C:\\Users\\goat",
  "```math\nx = 1\n```",
  "~~~math\ny = 2\n~~~",
  "```ts\nconst a = 1;\n```",
  "| a | $b$ |\n|---|---|\n| $c$ | d |",
  "\uFEFFbom $z$",
];

describe("deferred markdown math", () => {
  it("finds the same ranges as the real parser", () => {
    const { deferred } = countingDeferred();
    for (const sample of SAMPLES) {
      expect(deferred.markdownMathRanges(sample), sample).toEqual(
        MarkdownMath.markdownMathRanges(sample),
      );
    }
  });

  it("never loads the parser for text without a math opener", () => {
    const { deferred, loads } = countingDeferred();
    expect(deferred.markdownMathRanges("plain text")).toEqual([]);
    expect(deferred.markdownMathRanges("Korean 한글 and https://example.com")).toEqual([]);
    expect(deferred.mathKind("language-ts")).toBeNull();
    expect(deferred.mathKind(undefined)).toBeNull();
    expect(loads()).toBe(0);
  });

  it("loads the parser once, on the first text that can hold math", () => {
    const { deferred, loads } = countingDeferred();
    expect(deferred.markdownMathRanges("$5 price")).toEqual([]);
    expect(loads()).toBe(1);
    expect(deferred.markdownMathRanges("inline $x$ math")).toHaveLength(1);
    expect(deferred.mathKind("language-math math-display")).toBe("display");
    expect(deferred.parseMarkdownWithMath("$y$").type).toBe("root");
    expect(loads()).toBe(1);
  });

  it("forwards a parsed tree to the real parser", () => {
    const { deferred, loads } = countingDeferred();
    const source = "plain";
    const tree = MarkdownMath.parseMarkdownWithMath(source);
    expect(deferred.markdownMathRanges(source, tree)).toEqual(
      MarkdownMath.markdownMathRanges(source, tree),
    );
    expect(loads()).toBe(1);
  });
});
