import { describe, expect, it } from "vitest";
import { parsePullRequestAnchor as parse, pullRequestLinkCommit as commit } from "./pullRequestAnchor.ts";

const url = "https://github.com/owner/repo/pull/7";
const gitlab = "https://gitlab.com/group/repo/-/merge_requests/7";
const sha = "a".repeat(40);
const permalink = url + "/commits/" + sha;
const missing = [null, undefined, ""];
const invalidLines = ["#diff-abcR0", "#diff-abcR9999999999999999999"];
const timeline = (anchor: string) => ({ kind: "timeline", anchor });
const diff = (digest: string, range: object | null = null) => ({ kind: "diff", digest, range });
const line = (start: number, side: "left" | "right") => ({ start, side, end: start, endSide: side });

describe("parsePullRequestAnchor", () => {
  it.each(["discussion_r123", "r123", "discussion-diff-123R5-L9", "discussion-diff-123"])(
    "resolves review comment alias %s", (hash) => {
      expect(parse(url + "#" + hash)).toEqual(timeline("discussion_r123"));
    },
  );
  it.each(["pullrequestreview-123", "issuecomment-123", "commitcomment-123", "event-123", "note_123", "comment-123"])(
    "preserves timeline anchor %s", (anchor) => {
      expect(parse(url + "#" + anchor)).toEqual(timeline(anchor));
    },
  );
  it.each(["a".repeat(32), "b".repeat(64)])("reads file and cross-side line ranges for %s", (digest) => {
    const hash = "#diff-" + digest;
    const cross = { start: 12, side: "left", end: 15, endSide: "right" };
    expect(parse(url + "/files" + hash)).toEqual(diff(digest));
    expect(parse(url + "/changes" + hash + "L12-R15")).toEqual(diff(digest, cross));
    expect(parse(url + hash + "R42")).toEqual(diff(digest, line(42, "right")));
  });
  it("handles encoded hashes and rejects invalid line numbers and URLs", () => {
    expect(parse(url + "#%64iscussion_r123")).toEqual(timeline("discussion_r123"));
    for (const hash of invalidLines) expect(parse(url + hash)).toBeNull();
    expect(parse("invalid")).toBeNull();
    expect(parse(url)).toBeNull();
    expect(parse(url + "#unknown")).toEqual({ kind: "summary", anchor: "unknown" });
    for (const path of ["/files-not-a-tab", "/commits/main", "/checks/extra"]) expect(parse(url + path)).toBeNull();
  });
  it.each([
    [url + "/files", "code"], [url + "/files/", "code"], [url + "/changes", "code"], [permalink, "code"],
    [url + "/commits", "commits"], [url + "/checks?check_run_id=1", "checks"],
    [gitlab + "/diffs", "code"], [gitlab + "/commits", "commits"], [gitlab + "/pipelines", "checks"],
  ] as const)("keeps unknown and missing hashes in the tab %s names", (path, kind) => {
    for (const hash of ["", "#unknown", ...invalidLines, "#%ZZ"]) expect(parse(path + hash)).toEqual({ kind });
    expect(parse(path + "#issuecomment-123")).toEqual(timeline("issuecomment-123"));
  });
  it("reads GitLab merge request file and line anchors", () => {
    const digest = "0cd3702f060909d3161d1095b8347d4d07671427";
    const file = gitlab + "/diffs#" + digest;
    expect(parse(file)).toEqual(diff(digest));
    expect(parse(file + "_248_253")).toEqual(diff(digest, line(253, "right")));
    expect(parse(file + "_12_0")).toEqual(diff(digest, line(12, "left")));
  });
  it("returns null for missing URLs and lowercases digests", () => {
    for (const value of missing) expect(parse(value)).toBeNull();
    expect(parse(url + "#diff-ABCDEFl3")).toEqual(diff("abcdef", line(3, "left")));
    expect(parse(gitlab + "/diffs#" + "A".repeat(40) + "_0_0")).toEqual({ kind: "code" });
  });
  it("reads Forgejo and Gitea pulls paths and tab names in any case", () => {
    const forgejo = "https://codeberg.org/owner/repo/pulls/7";
    expect(parse(forgejo + "/files")).toEqual({ kind: "code" });
    expect(parse(forgejo + "/COMMITS")).toEqual({ kind: "commits" });
    expect(parse(url + "/Checks")).toEqual({ kind: "checks" });
    expect(parse(permalink + "/")).toEqual({ kind: "code" });
  });
});

describe("pullRequestLinkCommit", () => {
  it("keeps the commit scope of a PR diff permalink", () => {
    expect(commit(permalink + "#diff-abcR5")).toBe(sha);
    expect(commit(url + "/files#diff-abcR5")).toBeNull();
  });
  it("reads GitHub and Forgejo commit paths only, and returns null for missing or invalid URLs", () => {
    expect(commit("https://codeberg.org/o/r/pulls/3/commits/" + sha + "/")).toBe(sha);
    for (const value of [
      gitlab + "/commits/" + sha, url + "/commits/" + "a".repeat(39), permalink + "/extra", ...missing, "not a url",
    ]) expect(commit(value)).toBeNull();
  });
});
