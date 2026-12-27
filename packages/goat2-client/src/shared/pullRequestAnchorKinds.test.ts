import { describe, expect, it } from "vitest";
import { parsePullRequestAnchor, pullRequestAnchorMatchesUrl, pullRequestLinkCommit } from "./pullRequestAnchor.ts";

const SHA = "0123456789abcdef0123456789abcdef01234567";

describe("pullRequestAnchor", () => {
  it("reads tabs, diff ranges, timeline comments and commits", () => {
    expect(parsePullRequestAnchor("https://github.com/o/r/pull/7/files")).toEqual({ kind: "code" });
    expect(parsePullRequestAnchor("https://github.com/o/r/pull/7#diff-ABCL2-R4")).toEqual({ kind: "diff", digest: "abc", range: { start: 2, side: "left", end: 4, endSide: "right" } });
    expect(parsePullRequestAnchor("https://github.com/o/r/pull/7#r12")).toEqual({ kind: "timeline", anchor: "discussion_r12" });
    expect(parsePullRequestAnchor("https://github.com/o/r/pull/7#intro")).toEqual({ kind: "summary", anchor: "intro" });
    expect(parsePullRequestAnchor("nope")).toBeNull();
    expect(pullRequestLinkCommit("https://github.com/o/r/pull/7/commits/" + SHA)).toBe(SHA);
    expect(pullRequestAnchorMatchesUrl("discussion_r5", "https://x.test/p#r5")).toBe(true);
  });
});
