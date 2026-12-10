// pullRequestAnchor.ts: exact cases and a parity sweep against GOAT 1's packages/v1/shared/src/pullRequestAnchor.ts.
import * as v1 from "@goat/shared/pullRequestAnchor";
import { describe, expect, it } from "vitest";
import { parsePullRequestAnchor, pullRequestAnchorMatchesUrl, pullRequestLinkCommit, resolvePullRequestReviewAnchor } from "./pullRequestAnchor";

const SHA = "0123456789abcdef0123456789abcdef01234567";
const BASES = ["https://github.com/o/r/pull/7", "https://github.com/o/r/pulls/7", "https://gitlab.com/g/p/-/merge_requests/7", "https://h.test/o/r/pull/x", "not a url", "", null, undefined];
const PATHS = ["", "/files", "/changes", "/diffs", "/commits", "/commits/", "/commits/" + SHA, "/commits/" + SHA + "/", "/commits/abc", "/checks", "/checks/run", "/pipelines", "/Files", "/other"];
const HASHES = ["", "#", "#diff-abc", "#diff-ABCDEF12R3", "#diff-abcL1-R9", "#diff-abcL0", "#diff-abcR3-L0", "#" + SHA, "#" + SHA + "_4_0", "#" + SHA + "_0_5", "#" + SHA + "_0_0",
  "#issuecomment-12", "#pullrequestreview-9", "#discussion_r5", "#r5", "#r5L1-R2", "#discussion-diff-77R3", "#commitcomment-1", "#event-2", "#note_3", "#comment-4",
  "#summary-x", "#%E2%9C%93", "#%zz"];

function urls(): Array<string | null | undefined> {
  const out: Array<string | null | undefined> = [];
  for (const base of BASES) for (const path of PATHS) for (const hash of HASHES) out.push(typeof base === "string" ? base + path + hash : base);
  return out;
}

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

  it("matches GOAT 1 for parse, commit and anchor matching over generated links", () => {
    let compared = 0;
    for (const url of urls()) {
      expect(parsePullRequestAnchor(url), String(url)).toEqual(v1.parsePullRequestAnchor(url));
      expect(pullRequestLinkCommit(url), String(url)).toBe(v1.pullRequestLinkCommit(url));
      for (const anchor of ["discussion_r5", "issuecomment-12", "", "pullrequestreview-9"]) {
        expect(pullRequestAnchorMatchesUrl(anchor, url)).toBe(v1.pullRequestAnchorMatchesUrl(anchor, url));
      }
      compared++;
    }
    expect(compared).toBe(BASES.length * PATHS.length * HASHES.length);
  });

  it("matches GOAT 1 when resolving a review anchor to its earliest posted comment", () => {
    const review = "https://github.com/o/r/pull/7#pullrequestreview-9";
    const comment = (url: string | null, createdAt: string, reviewUrl?: string | null) => ({ url, createdAt, reviewUrl });
    const threads = [
      { comments: [comment("https://github.com/o/r/pull/7#discussion_r30", "2026-01-03", review), comment(null, "2026-01-01", review)] },
      { comments: [comment("https://github.com/o/r/pull/7#r20", "2026-01-02", review), comment("https://github.com/o/r/pull/7#r10", "2026-01-01", "https://x#pullrequestreview-8")] },
    ];
    const cases: Array<[string, ReadonlyArray<{ url: string | null }>, typeof threads]> = [
      ["pullrequestreview-9", [], threads],
      ["pullrequestreview-9", [{ url: review }], threads],
      ["pullrequestreview-9", [], []],
      ["pullrequestreview-8", [], threads],
      ["issuecomment-1", [], threads],
    ];
    expect(resolvePullRequestReviewAnchor("pullrequestreview-9", [], threads)).toBe("discussion_r20");
    for (const [anchor, comments, reviewThreads] of cases) {
      expect(resolvePullRequestReviewAnchor(anchor, comments, reviewThreads)).toBe(v1.resolvePullRequestReviewAnchor(anchor, comments, reviewThreads));
    }
  });
});
