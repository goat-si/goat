import { describe, expect, it } from "vitest";
import { formatThreadLink } from "~/runtime-overrides/shared/threadLinks.ts";
import { threadLinkMarkdown } from "./threadLinkMarkdown.ts";

// threadLinkMarkdown writes a local thread's link itself (it must not load packages/shared/src/threadLinks.ts, P14-5);
// it has to stay the link formatThreadLink writes.
describe("threadLinkMarkdown", () => {
  const titles = ["Fix the build", "Fix [the] build", "back\\slash and\nnew line\r\n", "   ", "", "tabs\tand  spaces", "(parens) stay", "한국어 제목 [1]"];
  const ids = ["thr_1", "thr_(odd)", "x%2Fy"];
  it("writes a local thread's link as formatThreadLink does", () => {
    for (const id of ids) for (const title of titles) expect(threadLinkMarkdown({ id, title })).toBe(formatThreadLink(id, title));
  });
  it("writes a thread on another machine as the machine-scoped composer link", () => {
    expect(threadLinkMarkdown({ id: "thr 1", title: "  ", machine: { nodeId: "node/a" } })).toBe("[Thread: thr 1](thread:node%2Fa:thr%201)");
    expect(threadLinkMarkdown({ id: "thr_1", title: "Fix [the]\nbuild", machine: { nodeId: "n" } })).toBe("[Thread: Fix the build](thread:n:thr_1)");
  });
});
