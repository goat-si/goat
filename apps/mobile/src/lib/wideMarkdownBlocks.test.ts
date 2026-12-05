import { describe, expect, it } from "vite-plus/test";

import { hasWideMarkdownBlock } from "./wideMarkdownBlocks";

describe("hasWideMarkdownBlock", () => {
  it("ignores prose, inline code, and emphasis", () => {
    expect(hasWideMarkdownBlock("just a message")).toBe(false);
    expect(hasWideMarkdownBlock("I found it in `secteurs_intervention` earlier")).toBe(false);
    expect(hasWideMarkdownBlock("a | b in a sentence")).toBe(false);
    expect(hasWideMarkdownBlock("an em dash — and a rule\n\n---\n")).toBe(false);
  });

  it("detects indented code blocks", () => {
    const prompt = 'before\n\n    def search(x):\n        return x\n\n"""\n\nafter';
    expect(hasWideMarkdownBlock(prompt)).toBe(true);
    expect(hasWideMarkdownBlock("before\n\n\treturn x\n\nafter")).toBe(true);
    expect(hasWideMarkdownBlock("before\n\n \treturn x\n\nafter")).toBe(true);
    expect(hasWideMarkdownBlock(">     return x")).toBe(true);
    expect(hasWideMarkdownBlock("> >  \treturn x")).toBe(true);
    expect(hasWideMarkdownBlock("    1. indented code")).toBe(true);
    expect(hasWideMarkdownBlock("    - code-like bullet")).toBe(true);
    expect(hasWideMarkdownBlock("before\n   not code\nafter")).toBe(false);
    expect(hasWideMarkdownBlock("before\n    \nafter")).toBe(false);
    expect(hasWideMarkdownBlock("before\n \t\nafter")).toBe(false);
  });

  it("detects fenced code, blockquotes, ordered lists, nested ordered lists, and tables", () => {
    expect(hasWideMarkdownBlock("intro\n```ts\nconst x = 1;\n```")).toBe(true);
    expect(hasWideMarkdownBlock("intro\n~~~sh\nls\n~~~")).toBe(true);
    expect(hasWideMarkdownBlock("> quoted text")).toBe(false);
    expect(hasWideMarkdownBlock("> quoted text", { includeBlockquotes: true })).toBe(true);
    expect(hasWideMarkdownBlock("1. first item")).toBe(true);
    expect(hasWideMarkdownBlock("1. first item", { includeOrderedLists: false })).toBe(false);
    expect(hasWideMarkdownBlock("> 2) quoted ordered")).toBe(true);
    expect(hasWideMarkdownBlock("- parent\n    1. nested ordered")).toBe(true);
    expect(hasWideMarkdownBlock("- parent\n\n    1. nested ordered after blank")).toBe(true);
    expect(hasWideMarkdownBlock("a | b\n--- | ---\n1 | 2")).toBe(true);
    expect(hasWideMarkdownBlock("a | b\n:---: | ---:")).toBe(true);
    expect(hasWideMarkdownBlock("")).toBe(false);
    expect(hasWideMarkdownBlock("\n\n")).toBe(false);
  });
});
