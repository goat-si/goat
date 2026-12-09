// pullRequestAnchor.ts: GOAT 1's cases (packages/v1/shared/src/pullRequestAnchor.test.ts) for the two functions the
// seam calls, extra edge cases, and a parity sweep comparing the local copy with the GOAT 1 module.
import * as v1 from "@goat/shared/pullRequestAnchor";
import { describe, expect, expectTypeOf, it } from "vitest";
import { parsePullRequestAnchor, pullRequestLinkCommit, type PullRequestAnchor } from "./pullRequestAnchor";

const url = "https://github.com/owner/repo/pull/7";
const gitlab = "https://gitlab.com/group/repo/-/merge_requests/7";
const sha = "a".repeat(40);

describe("parsePullRequestAnchor", () => {
  it.each(["discussion_r123", "r123", "discussion-diff-123R5-L9", "discussion-diff-123"])(
    "resolves review comment alias %s (GOAT 1 case)",
    (hash) => {
      expect(parsePullRequestAnchor(url + "#" + hash)).toEqual({ kind: "timeline", anchor: "discussion_r123" });
    },
  );

  it.each(["pullrequestreview-123", "issuecomment-123", "commitcomment-123", "event-123", "note_123", "comment-123"])(
    "preserves timeline anchor %s (GOAT 1 case)",
    (anchor) => {
      expect(parsePullRequestAnchor(url + "#" + anchor)).toEqual({ kind: "timeline", anchor });
    },
  );

  it.each(["a".repeat(32), "b".repeat(64)])("reads file and cross-side line ranges for %s (GOAT 1 case)", (digest) => {
    expect(parsePullRequestAnchor(url + "/files#diff-" + digest)).toEqual({ kind: "diff", digest, range: null });
    expect(parsePullRequestAnchor(url + "/changes#diff-" + digest + "L12-R15")).toEqual({
      kind: "diff",
      digest,
      range: { start: 12, side: "left", end: 15, endSide: "right" },
    });
    expect(parsePullRequestAnchor(url + "#diff-" + digest + "R42")).toEqual({
      kind: "diff",
      digest,
      range: { start: 42, side: "right", end: 42, endSide: "right" },
    });
  });

  it("handles encoded hashes and rejects invalid line numbers and URLs (GOAT 1 case)", () => {
    expect(parsePullRequestAnchor(url + "#%64iscussion_r123")).toEqual({ kind: "timeline", anchor: "discussion_r123" });
    expect(parsePullRequestAnchor(url + "#diff-abcR0")).toBeNull();
    expect(parsePullRequestAnchor(url + "#diff-abcR9999999999999999999")).toBeNull();
    expect(parsePullRequestAnchor("invalid")).toBeNull();
    expect(parsePullRequestAnchor(url)).toBeNull();
    expect(parsePullRequestAnchor(url + "#unknown")).toEqual({ kind: "summary", anchor: "unknown" });
    expect(parsePullRequestAnchor(url + "/files-not-a-tab")).toBeNull();
    expect(parsePullRequestAnchor(url + "/commits/main")).toBeNull();
    expect(parsePullRequestAnchor(url + "/checks/extra")).toBeNull();
  });

  it.each([
    [url + "/files", "code"],
    [url + "/files/", "code"],
    [url + "/changes", "code"],
    [url + "/commits/" + sha, "code"],
    [url + "/commits", "commits"],
    [url + "/checks?check_run_id=1", "checks"],
    [gitlab + "/diffs", "code"],
    [gitlab + "/commits", "commits"],
    [gitlab + "/pipelines", "checks"],
  ] as const)("keeps unknown and missing hashes in the tab %s names (GOAT 1 case)", (path, kind) => {
    for (const hash of ["", "#unknown", "#diff-abcR0", "#diff-abcR9999999999999999999", "#%ZZ"]) {
      expect(parsePullRequestAnchor(path + hash)).toEqual({ kind });
    }
    expect(parsePullRequestAnchor(path + "#issuecomment-123")).toEqual({ kind: "timeline", anchor: "issuecomment-123" });
  });

  it("reads GitLab merge request file and line anchors (GOAT 1 case)", () => {
    const digest = "0cd3702f060909d3161d1095b8347d4d07671427";
    expect(parsePullRequestAnchor(gitlab + "/diffs#" + digest)).toEqual({ kind: "diff", digest, range: null });
    expect(parsePullRequestAnchor(gitlab + "/diffs#" + digest + "_248_253")).toEqual({
      kind: "diff",
      digest,
      range: { start: 253, side: "right", end: 253, endSide: "right" },
    });
    expect(parsePullRequestAnchor(gitlab + "/diffs#" + digest + "_12_0")).toEqual({
      kind: "diff",
      digest,
      range: { start: 12, side: "left", end: 12, endSide: "left" },
    });
  });

  it("returns null for missing URLs and lowercases digests", () => {
    expect(parsePullRequestAnchor(null)).toBeNull();
    expect(parsePullRequestAnchor(undefined)).toBeNull();
    expect(parsePullRequestAnchor("")).toBeNull();
    expect(parsePullRequestAnchor(url + "#diff-ABCDEFl3")).toEqual({
      kind: "diff",
      digest: "abcdef",
      range: { start: 3, side: "left", end: 3, endSide: "left" },
    });
    expect(parsePullRequestAnchor(gitlab + "/diffs#" + "A".repeat(40) + "_0_0")).toEqual({ kind: "code" });
  });

  it("reads Forgejo and Gitea pulls paths and tab names in any case", () => {
    const forgejo = "https://codeberg.org/owner/repo/pulls/7";
    expect(parsePullRequestAnchor(forgejo + "/files")).toEqual({ kind: "code" });
    expect(parsePullRequestAnchor(forgejo + "/COMMITS")).toEqual({ kind: "commits" });
    expect(parsePullRequestAnchor(url + "/Checks")).toEqual({ kind: "checks" });
    expect(parsePullRequestAnchor(url + "/commits/" + sha + "/")).toEqual({ kind: "code" });
  });
});

describe("pullRequestLinkCommit", () => {
  it("keeps the commit scope of a PR diff permalink (GOAT 1 case)", () => {
    expect(pullRequestLinkCommit(url + "/commits/" + sha + "#diff-abcR5")).toBe(sha);
    expect(pullRequestLinkCommit(url + "/files#diff-abcR5")).toBeNull();
  });

  it("reads GitHub and Forgejo commit paths only, and returns null for missing or invalid URLs", () => {
    expect(pullRequestLinkCommit("https://codeberg.org/o/r/pulls/3/commits/" + sha + "/")).toBe(sha);
    expect(pullRequestLinkCommit(gitlab + "/commits/" + sha)).toBeNull();
    expect(pullRequestLinkCommit(url + "/commits/" + "a".repeat(39))).toBeNull();
    expect(pullRequestLinkCommit(url + "/commits/" + sha + "/extra")).toBeNull();
    expect(pullRequestLinkCommit(null)).toBeNull();
    expect(pullRequestLinkCommit(undefined)).toBeNull();
    expect(pullRequestLinkCommit("")).toBeNull();
    expect(pullRequestLinkCommit("not a url")).toBeNull();
  });
});

const BASES = [
  url,
  "https://github.com/owner/repo/pulls/7",
  "https://codeberg.org/owner/repo/pulls/12",
  gitlab,
  "https://github.com/owner/repo/issues/7",
  "https://example.com",
];
const PATHS = [
  "",
  "/",
  "/files",
  "/files/",
  "/FILES",
  "/changes",
  "/diffs",
  "/commits",
  "/commits/",
  "/commits/" + sha,
  "/commits/" + sha + "/",
  "/commits/" + "A".repeat(40),
  "/commits/main",
  "/commits/" + sha + "/x",
  "/checks",
  "/checks/extra",
  "/pipelines",
  "/files-not-a-tab",
  "/checks?check_run_id=1",
];
const HASHES = [
  "",
  "#",
  "#unknown",
  "#%ZZ",
  "#%64iscussion_r123",
  "#diff-abc",
  "#diff-ABCR5",
  "#diff-abcR0",
  "#diff-abcL0-R5",
  "#diff-abcL3-R0",
  "#diff-abcR9999999999999999999",
  "#diff-" + "a".repeat(64) + "L12-R15",
  "#diff-" + "b".repeat(32) + "R42",
  "#diff-xyz",
  "#" + sha,
  "#" + sha + "_248_253",
  "#" + sha + "_12_0",
  "#" + sha + "_0_0",
  "#" + sha + "_99999999999999999999_0",
  "#discussion_r123",
  "#r123",
  "#R123",
  "#discussion-diff-123R5-L9",
  "#discussion-diff-123",
  "#pullrequestreview-123",
  "#issuecomment-123",
  "#commitcomment-123",
  "#event-123",
  "#note_123",
  "#comment-123",
  "#issuecomment-",
  "#Summary%20Section",
];
const ODD_INPUTS = [null, undefined, "", "invalid", "#diff-abc", "mailto:a@b.c", "file:///pull/7/files#r1"];

describe("parity with the GOAT 1 module", () => {
  it("parses every base, tab and hash the same as GOAT 1", () => {
    let compared = 0;
    const inputs: Array<string | null | undefined> = [...ODD_INPUTS];
    for (const base of BASES) for (const path of PATHS) for (const hash of HASHES) inputs.push(base + path + hash);
    for (const input of inputs) {
      expect(parsePullRequestAnchor(input), String(input)).toEqual(v1.parsePullRequestAnchor(input));
      expect(pullRequestLinkCommit(input), String(input)).toBe(v1.pullRequestLinkCommit(input));
      compared += 1;
    }
    expect(compared).toBe(ODD_INPUTS.length + BASES.length * PATHS.length * HASHES.length);
  });

  it("declares the same anchor shape as GOAT 1", () => {
    expectTypeOf<PullRequestAnchor>().toEqualTypeOf<v1.PullRequestAnchor>();
  });
});
