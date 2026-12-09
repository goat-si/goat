import { describe, expect, it } from "vite-plus/test";
import { findPastedThreadLinks, splitPastedThreadLinks } from "./threadLinkPaste.ts";

describe("findPastedThreadLinks", () => {
  it("reads GOAT thread links, machine-scoped chip links and bare links", () => {
    const text = [
      "[Fix login](goat-thread://v1/thr_a)",
      "[Thread: Wave F](thread:node%3A05:thr_b)",
      "[Thread: Local](thread:thr_c)",
      "see goat-thread://v1/thr_d.",
      "[Wrapped](<goat-thread://v1/thr_(e)>)",
    ].join("\n");
    expect(findPastedThreadLinks(text).map(({ threadId, host, title }) => ({ threadId, host, title }))).toEqual([
      { threadId: "thr_a", host: null, title: "Fix login" },
      { threadId: "thr_b", host: "node:05", title: "Wave F" },
      { threadId: "thr_c", host: null, title: "Local" },
      { threadId: "thr_d", host: null, title: null },
      { threadId: "thr_(e)", host: null, title: "Wrapped" },
    ]);
    expect(findPastedThreadLinks("plain text")).toEqual([]);
  });

  it("keeps sentence punctuation out of a bare link's range", () => {
    const [link] = findPastedThreadLinks("see goat-thread://v1/thr_d.");
    expect("see goat-thread://v1/thr_d.".slice(link?.start, link?.end)).toBe("goat-thread://v1/thr_d");
  });

  it("takes a whole link whose title holds brackets", () => {
    const text = "x [Fix [the] build](goat-thread://v1/thr_1) y";
    const [link] = findPastedThreadLinks(text);
    expect(link).toMatchObject({ threadId: "thr_1", title: "Fix [the] build" });
    expect(text.slice(link?.start, link?.end)).toBe("[Fix [the] build](goat-thread://v1/thr_1)");
  });
});

describe("splitPastedThreadLinks", () => {
  it("stacks a paste of only links in one row", () => {
    const segments = splitPastedThreadLinks("[A](goat-thread://v1/a)\n\n[B](goat-thread://v1/b)\n");
    expect(segments.map((segment) => (segment.kind === "text" ? segment.text : segment.link.threadId))).toEqual([
      "a", " ", "b", " ",
    ]);
  });
  it("keeps prose around links in place", () => {
    const segments = splitPastedThreadLinks("Compare [A](goat-thread://v1/a) with this");
    expect(segments.map((segment) => (segment.kind === "text" ? segment.text : segment.link.threadId))).toEqual([
      "Compare ", "a", " with this",
    ]);
  });
});
