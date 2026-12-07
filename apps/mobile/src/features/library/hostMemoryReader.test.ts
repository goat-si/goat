import { describe, expect, it } from "vite-plus/test";

import { prepareHostMemoryReadView } from "./hostMemoryReader";

describe("prepareHostMemoryReadView", () => {
  it("keeps comment-like text inside code and the text after a multi-line comment", () => {
    const view = prepareHostMemoryReadView(
      [
        "Use `<!-- fact:x -->` markers. <!-- observed:2026-12-01 -->",
        "<!-- a note",
        "spanning lines --> visible tail",
        "",
        "    <!-- indented code -->",
      ].join("\n"),
    );
    expect(view.lines.map((line) => [line.kind, line.text])).toEqual([
      ["text", "Use `<!-- fact:x -->` markers."],
      ["text", "visible tail"],
      ["text", ""],
      ["code", "    <!-- indented code -->"],
    ]);
    expect(view.lines[0]?.meta).toEqual({ observed: "2026-12-01", source: null, superseded: null });
  });

  it("puts fact metadata on the next bullet and nested bullets stay bullets", () => {
    const view = prepareHostMemoryReadView(
      ["## Current", "<!-- fact:a observed:2026-12-02 src:user -->", "- Top", "    - Nested"].join("\n"),
    );
    expect(view.lines.map((line) => line.kind)).toEqual(["heading", "bullet", "bullet"]);
    expect(view.lines[1]?.meta?.source).toBe("user");
    expect(view.lines[2]?.meta).toBeNull();
  });
});
