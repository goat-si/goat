import remarkParse from "remark-parse";
import { unified } from "unified";
import { assert, describe, expect, it } from "vite-plus/test";

import { serializeComposerFileLink } from "@goat2/client/composer-trigger";
import { resolveMarkdownFileLinkTarget } from "@goat2/client/markdown-links";

describe("serializeComposerFileLink cross-platform and markdown-escaping safety", () => {
  it("disambiguates colon filenames, encodes markdown-sensitive/Windows paths, and preserves literal HTML entities", () => {
    const colonLink = serializeComposerFileLink("reports:final.md");
    expect(colonLink).toBe("[reports:final.md](./reports:final.md)");
    expect(resolveMarkdownFileLinkTarget("./reports:final.md", "/workspace")).toBe(
      "/workspace/reports:final.md",
    );

    expect(serializeComposerFileLink("docs/My File (draft).md")).toBe(
      "[My File (draft).md](docs/My%20File%20%28draft%29.md)",
    );
    expect(serializeComposerFileLink("C:\\repo\\src\\index.ts")).toBe(
      "[index.ts](C:%5Crepo%5Csrc%5Cindex.ts)",
    );
    expect(serializeComposerFileLink("@scope/package.json")).toBe(
      "[package.json](@scope/package.json)",
    );

    const path = "docs/R&copy;.md";
    const paragraph = unified().use(remarkParse).parse(serializeComposerFileLink(path)).children[0];
    assert(paragraph?.type === "paragraph");
    const link = paragraph.children[0];
    assert(link?.type === "link");
    expect(link.children).toMatchObject([{ type: "text", value: "R&copy;.md" }]);
    expect(resolveMarkdownFileLinkTarget(link.url, "/workspace")).toBe(`/workspace/${path}`);
  });
});
