import { expect, it } from "vitest";
import {
  parsePullRequestAnchor,
  pullRequestAnchorMatchesUrl,
  pullRequestLinkCommit,
  resolvePullRequestReviewAnchor,
} from "./pullRequestAnchor.ts";

const url = "https://github.com/owner/repo/pull/7";
it.each(["discussion_r123", "r123", "discussion-diff-123R5-L9", "discussion-diff-123"])(
  "resolves review comment alias %s",
  (hash) => {
    expect(parsePullRequestAnchor(`${url}#${hash}`)).toEqual({
      kind: "timeline",
      anchor: "discussion_r123",
    });
    expect(pullRequestAnchorMatchesUrl("discussion_r123", `${url}#${hash}`)).toBe(true);
  },
);
it.each([
  "pullrequestreview-123",
  "issuecomment-123",
  "commitcomment-123",
  "event-123",
  "note_123",
  "comment-123",
])("preserves timeline anchor %s", (anchor) => {
  expect(parsePullRequestAnchor(`${url}#${anchor}`)).toEqual({ kind: "timeline", anchor });
});
it.each(["a".repeat(32), "b".repeat(64)])(
  "reads file and cross-side line ranges for %s",
  (digest) => {
    expect(parsePullRequestAnchor(`${url}/files#diff-${digest}`)).toEqual({
      kind: "diff",
      digest,
      range: null,
    });
    expect(parsePullRequestAnchor(`${url}/changes#diff-${digest}L12-R15`)).toEqual({
      kind: "diff",
      digest,
      range: { start: 12, side: "left", end: 15, endSide: "right" },
    });
    expect(parsePullRequestAnchor(`${url}#diff-${digest}R42`)).toEqual({
      kind: "diff",
      digest,
      range: { start: 42, side: "right", end: 42, endSide: "right" },
    });
  },
);
it("handles encoded hashes and rejects invalid line numbers and URLs", () => {
  expect(parsePullRequestAnchor(`${url}#%64iscussion_r123`)).toEqual({
    kind: "timeline",
    anchor: "discussion_r123",
  });
  expect(parsePullRequestAnchor(`${url}#diff-abcR0`)).toBeNull();
  expect(parsePullRequestAnchor(`${url}#diff-abcR9999999999999999999`)).toBeNull();
  expect(parsePullRequestAnchor("invalid")).toBeNull();
  expect(parsePullRequestAnchor(url)).toBeNull();
  expect(parsePullRequestAnchor(`${url}#unknown`)).toEqual({ kind: "summary", anchor: "unknown" });
  expect(parsePullRequestAnchor(`${url}/files-not-a-tab`)).toBeNull();
  expect(parsePullRequestAnchor(`${url}/commits/main`)).toBeNull();
  expect(parsePullRequestAnchor(`${url}/checks/extra`)).toBeNull();
});

it("keeps the commit scope of a PR diff permalink", () => {
  const sha = "a".repeat(40);
  expect(pullRequestLinkCommit(`${url}/commits/${sha}#diff-abcR5`)).toBe(sha);
  expect(pullRequestLinkCommit(`${url}/files#diff-abcR5`)).toBeNull();
});

const gitlab = "https://gitlab.com/group/repo/-/merge_requests/7";
it.each([
  [`${url}/files`, "code"],
  [`${url}/files/`, "code"],
  [`${url}/changes`, "code"],
  [`${url}/commits/${"a".repeat(40)}`, "code"],
  [`${url}/commits`, "commits"],
  [`${url}/checks?check_run_id=1`, "checks"],
  [`${gitlab}/diffs`, "code"],
  [`${gitlab}/commits`, "commits"],
  [`${gitlab}/pipelines`, "checks"],
] as const)("keeps unknown and missing hashes in the tab %s names", (path, kind) => {
  for (const hash of ["", "#unknown", "#diff-abcR0", "#diff-abcR9999999999999999999", "#%ZZ"]) {
    expect(parsePullRequestAnchor(`${path}${hash}`)).toEqual({ kind });
  }
  expect(parsePullRequestAnchor(`${path}#issuecomment-123`)).toEqual({
    kind: "timeline",
    anchor: "issuecomment-123",
  });
});

it("finds a review with no text of its own through the earliest comment it posted", () => {
  const review = `${url}#pullrequestreview-9`;
  const threads = [
    {
      comments: [
        { url: `${url}#discussion_r3`, createdAt: "2026-07-01T00:02:00Z", reviewUrl: review },
        { url: `${url}#discussion_r2`, createdAt: "2026-07-01T00:01:00Z", reviewUrl: review },
        { url: `${url}#discussion_r1`, createdAt: "2026-07-01T00:00:00Z" },
      ],
    },
  ];
  expect(resolvePullRequestReviewAnchor("pullrequestreview-9", [], threads)).toBe("discussion_r2");
  // A review shown in its own right, an unknown review and other anchors are kept.
  expect(resolvePullRequestReviewAnchor("pullrequestreview-9", [{ url: review }], threads)).toBe(
    "pullrequestreview-9",
  );
  expect(resolvePullRequestReviewAnchor("pullrequestreview-8", [], threads)).toBe(
    "pullrequestreview-8",
  );
  expect(resolvePullRequestReviewAnchor("issuecomment-9", [], threads)).toBe("issuecomment-9");
});

it("reads GitLab merge request file and line anchors", () => {
  const digest = "0cd3702f060909d3161d1095b8347d4d07671427";
  expect(parsePullRequestAnchor(`${gitlab}/diffs#${digest}`)).toEqual({
    kind: "diff",
    digest,
    range: null,
  });
  expect(parsePullRequestAnchor(`${gitlab}/diffs#${digest}_248_253`)).toEqual({
    kind: "diff",
    digest,
    range: { start: 253, side: "right", end: 253, endSide: "right" },
  });
  expect(parsePullRequestAnchor(`${gitlab}/diffs#${digest}_12_0`)).toMatchObject({
    range: { start: 12, side: "left" },
  });
});
