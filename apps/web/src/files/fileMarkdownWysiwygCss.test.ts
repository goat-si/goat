import { readFileSync } from "node:fs";
import { describe, expect, it } from "vitest";

describe("markdown editor blockquotes", () => {
  it("uses a full semantic border instead of a side accent", () => {
    const css = readFileSync(new URL("./fileMarkdownWysiwyg.css", import.meta.url), "utf8");
    const rule = css.match(/\.goat2-md-wysiwyg-canvas blockquote\s*\{([^}]*)\}/)?.[1];
    expect(rule).toBeDefined();
    expect(rule).toMatch(/border:\s*1px solid var\(--border-strong\)/);
    expect(rule).not.toMatch(/border-(?:left|right|top|bottom)\s*:/);
  });
});
