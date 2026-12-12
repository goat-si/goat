import { describe, expect, it } from "vitest";
import { formatThreadLink } from "~/lib/threadLinks.ts";
import { threadLinkMarkdown } from "./threadLinkMarkdown.ts";

// threadLinkMarkdown writes a local thread's link itself (it must not load packages/shared/src/threadLinks.ts, P14-5);
// with no page to link from, it has to stay the link formatThreadLink writes.
describe("threadLinkMarkdown", () => {
  const titles = ["Fix the build", "Fix [the] build", "back\\slash and\nnew line\r\n", "   ", "", "tabs\tand  spaces", "(parens) stay", "한국어 제목 [1]"];
  const ids = ["thr_1", "thr_(odd)", "x%2Fy"];
  it("writes a local thread's link as formatThreadLink does", () => {
    for (const id of ids) for (const title of titles) expect(threadLinkMarkdown({ id, title }, null)).toBe(formatThreadLink(id, title));
  });
  it("writes a thread on another machine as the machine-scoped composer link", () => {
    expect(threadLinkMarkdown({ id: "thr 1", title: "  ", machine: { nodeId: "node/a" } }, null)).toBe("[Thread: thr 1](thread:node%2Fa:thr%201)");
    expect(threadLinkMarkdown({ id: "thr_1", title: "Fix [the]\nbuild", machine: { nodeId: "n" } }, null)).toBe("[Thread: Fix the build](thread:n:thr_1)");
  });
  // #5665: the copied link opens the thread from outside GOAT: the desktop app's own channel scheme, a browser's origin.
  it("links the desktop channel scheme or the page's origin, the machine as a parameter", () => {
    const nightly = { kind: "scheme", scheme: "goat2-nightly" } as const;
    expect(threadLinkMarkdown({ id: "thr_1", title: "Fix [the] build" }, nightly)).toBe("[Fix the build](goat2-nightly://threads/thr_1)");
    expect(threadLinkMarkdown({ id: "thr_(odd)", title: "" }, nightly)).toBe("[thr_(odd)](<goat2-nightly://threads/thr_(odd)>)");
    expect(threadLinkMarkdown({ id: "thr_1", title: "Remote", machine: { nodeId: "node:b" } }, nightly)).toBe("[Remote](goat2-nightly://threads/thr_1?machine=node%3Ab)");
    expect(threadLinkMarkdown({ id: "thr_1", title: "Web" }, { kind: "origin", origin: "https://app.trygoat.ai" })).toBe("[Web](https://app.trygoat.ai/threads/thr_1)");
  });
  it("keeps the in-app form where there is no page to link from (no window)", () => {
    expect(typeof window).toBe("undefined");
    expect(threadLinkMarkdown({ id: "thr_1", title: "Here" })).toBe(formatThreadLink("thr_1", "Here"));
  });
});
