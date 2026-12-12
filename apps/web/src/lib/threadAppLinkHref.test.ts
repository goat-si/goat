// @vitest-environment jsdom
// #5665: a link Copy > Thread link wrote that ends up as text in a message (pasted as plain text, echoed by an agent)
// is still GOAT's thread link: chat Markdown keeps it (the sanitizer would drop the goat2-nightly scheme) and
// parseThreadLinkHref routes it, a remote one to its machine.
import remarkParse from "remark-parse";
import remarkRehype from "remark-rehype";
import { unified } from "unified";
import { describe, expect, it } from "vitest";
import { CHAT_MARKDOWN_REHYPE_PLUGINS } from "./markdownPipeline.ts";
import { parseThreadAppLinkHref } from "./threadAppLinks.ts";
import { parseThreadLinkHref } from "./threadLinks.ts";

describe("copied thread links in messages (#5665)", () => {
  it("reads the desktop channel and this origin's thread links, and nothing else", () => {
    const origin = { origin: "https://app.trygoat.ai" };
    expect(parseThreadAppLinkHref("goat2-nightly://threads/thr_1", origin)).toEqual({ threadId: "thr_1", machineId: null });
    expect(parseThreadAppLinkHref("goat2://threads/env-1/a%25b?machine=node%3Ab", origin)).toEqual({ threadId: "a%b", machineId: "node:b" });
    expect(parseThreadAppLinkHref("https://app.trygoat.ai/threads/thr_2?machine=n", origin)).toEqual({ threadId: "thr_2", machineId: "n" });
    for (const href of [
      "https://evil.example/threads/thr_2",
      "https://app.trygoat.ai/threads/env/thr_2",
      "goat://threads/thr_1",
      "goat2-nightly://app/threads/thr_1",
      "goat2-nightly://threads/thr_1?machine=a&x=1",
      "goat2-nightly://threads/%ZZ",
      "goat2-nightly://threads/%0A",
      "goat2://threads/env-1/a%2Fb",
    ]) {
      expect(parseThreadAppLinkHref(href, origin), href).toBeNull();
    }
  });

  it("routes them as GOAT's thread links, a remote one by the machine-scoped token", () => {
    expect(parseThreadLinkHref("goat2-nightly://threads/thr_1")).toBe("thr_1");
    expect(parseThreadLinkHref("goat2-nightly://threads/x%252Fy?machine=peer-b")).toBe("thread:peer-b:x%252Fy");
    expect(parseThreadLinkHref(`${window.location.origin}/threads/thr_3`)).toBe("thr_3");
  });

  it("keeps a channel link through the chat sanitizer as the composer thread form", async () => {
    const processor = unified().use(remarkParse).use(remarkRehype).use(CHAT_MARKDOWN_REHYPE_PLUGINS);
    const hrefs = async (markdown: string) => {
      const tree = await processor.run(processor.parse(markdown));
      const out: Array<string | undefined> = [];
      const visit = (node: { type?: string; tagName?: string; properties?: { href?: string }; children?: unknown[] }) => {
        if (node.type === "element" && node.tagName === "a") out.push(node.properties?.href);
        for (const child of node.children ?? []) visit(child as never);
      };
      visit(tree as never);
      return out;
    };
    expect(await hrefs("[Fix](goat2-nightly://threads/thr_1) [Remote](goat2://threads/thr_2?machine=node%3Ab)")).toEqual([
      "thread:thr_1",
      "thread:node%3Ab:thr_2",
    ]);
    expect(await hrefs("[Bad](goat2-nightly://threads/a/b/c)")).toEqual([undefined]);
  });
});
