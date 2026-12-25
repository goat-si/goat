// #7315: which codex: links a message keeps. A link to a session stays, in lower case; every other one loses its href.
import remarkParse from "remark-parse";
import remarkRehype from "remark-rehype";
import { unified } from "unified";
import { describe, expect, it } from "vitest";
import { CHAT_MARKDOWN_REHYPE_PLUGINS } from "./markdownPipeline.ts";
import { parseThreadLinkHref } from "./threadLinks.ts";

const SESSION = "019a2b3c-4d5e-7f60-8a9b-0c1d2e3f4a5b";

async function hrefs(markdown: string): Promise<Array<string | undefined>> {
  const processor = unified().use(remarkParse).use(remarkRehype).use(CHAT_MARKDOWN_REHYPE_PLUGINS);
  const tree = await processor.run(processor.parse(markdown));
  const out: Array<string | undefined> = [];
  const visit = (node: { type?: string; tagName?: string; properties?: { href?: string }; children?: unknown[] }) => {
    if (node.type === "element" && node.tagName === "a") out.push(node.properties?.href);
    for (const child of node.children ?? []) visit(child as never);
  };
  visit(tree as never);
  return out;
}

describe("Codex app links in messages", () => {
  it("keeps a link to a session", async () => {
    expect(await hrefs("[a](codex://threads/" + SESSION + ") [b](CODEX://threads/" + SESSION.toUpperCase() + ")"))
      .toEqual(["codex://threads/" + SESSION, "codex://threads/" + SESSION]);
    expect(parseThreadLinkHref("codex://threads/" + SESSION)).toBe("codex://threads/" + SESSION);
  });

  it("strips every other codex: link", async () => {
    for (const href of ["codex://threads/new", "codex://settings", "codex:run?cmd=x", "codex://threads/" + SESSION + "/x", "codex://threads/" + SESSION + "?prompt=x"]) {
      expect(await hrefs("[x](" + href + ")"), href).toEqual([undefined]);
      expect(parseThreadLinkHref(href), href).toBeNull();
    }
  });
});
