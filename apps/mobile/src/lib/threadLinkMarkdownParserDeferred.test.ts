import * as ThreadLinkMarkdownParser from "@goat2/shared/threadLinkMarkdownParser";
import { describe, expect, it } from "vite-plus/test";

import { createDeferredThreadLinkMarkdownParser } from "./threadLinkMarkdownParserDeferred";

function countingDeferred() {
  let loads = 0;
  const deferred = createDeferredThreadLinkMarkdownParser(() => {
    loads += 1;
    return ThreadLinkMarkdownParser;
  });
  return { deferred, loads: () => loads };
}

const SAMPLES: ReadonlyArray<readonly [string, boolean]> = [
  ["", false],
  ["plain text", false],
  ["Korean 한글 [link](goat-thread://v1/thr_a)", false],
  ["    ```\n    [hidden](goat-thread://v1/thr_b)\n    ```", false],
  ["text[^1]\n\n[^1]:\n    ```\n    [prose](goat-thread://v1/thr_c)\n    ```", true],
  ["| a | b |\n|---|---|\n| [x](goat-thread://v1/thr_d) | ~~y~~ |", true],
];

describe("deferred thread-link Markdown parser", () => {
  it("loads nothing until the first parse", () => {
    const { loads } = countingDeferred();
    expect(loads()).toBe(0);
  });

  it("parses the same trees as the real parser and loads it once", () => {
    const { deferred, loads } = countingDeferred();
    for (const [markdown, footnotes] of SAMPLES) {
      expect(deferred.parseThreadLinkMarkdown(markdown, footnotes), markdown).toEqual(
        ThreadLinkMarkdownParser.parseThreadLinkMarkdown(markdown, footnotes),
      );
    }
    expect(loads()).toBe(1);
  });

  it("parses footnotes with GFM only when asked", () => {
    // packages/shared/src/threadLinks.test.ts covers what thread-link scanning does with the tree.
    const { deferred } = countingDeferred();
    const markdown = "Note[^n].\n\n[^n]: note\n\n    ~~~\n    [old](goat-thread://v1/code)\n    ~~~";
    const types = (footnotes: boolean) =>
      deferred.parseThreadLinkMarkdown(markdown, footnotes).children.map((node) => node.type);
    expect(types(true)).toContain("footnoteDefinition");
    expect(types(false)).not.toContain("footnoteDefinition");
  });
});
