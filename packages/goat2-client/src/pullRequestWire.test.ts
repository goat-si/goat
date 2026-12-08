import { describe, expect, it } from "vitest";
import {
  normalizePullRequestCheckStatus,
  normalizePullRequestChecksState,
  normalizePullRequestMergeability,
  normalizePullRequestReviewDecision,
  normalizePullRequestState,
  readOnlyPullRequestCapabilities,
  readOnlyPullRequestViewerPermissions,
} from "./pullRequestWire.ts";

describe("pull request wire values", () => {
  it("keeps known values and reads unknown ones the same way on every client", () => {
    expect(["open", "closed", "merged", "locked", undefined].map(normalizePullRequestState)).toEqual([
      "open",
      "closed",
      "merged",
      "open",
      "open",
    ]);
    expect(["mergeable", "conflicting", "unknown", "blocked", undefined].map(normalizePullRequestMergeability)).toEqual([
      "mergeable",
      "conflicting",
      "unknown",
      "unknown",
      "unknown",
    ]);
    expect(
      ["approved", "changes-requested", "review-required", "commented", undefined].map(
        normalizePullRequestReviewDecision,
      ),
    ).toEqual(["approved", "changes-requested", "review-required", undefined, undefined]);
    expect(["passing", "failing", "pending", "mixed", undefined].map(normalizePullRequestChecksState)).toEqual([
      "passing",
      "failing",
      "pending",
      undefined,
      undefined,
    ]);
  });

  it("reads an unknown check status as neutral so a finished run never shows as running", () => {
    const known = ["pending", "action-required", "success", "failure", "skipped", "neutral", "cancelled"];
    expect(known.map(normalizePullRequestCheckStatus)).toEqual(known);
    expect(normalizePullRequestCheckStatus("queued")).toBe("neutral");
    expect(normalizePullRequestCheckStatus("")).toBe("neutral");
  });

  it("hands out a fresh read-only capability set per call", () => {
    const first = readOnlyPullRequestCapabilities();
    const second = readOnlyPullRequestCapabilities();
    expect(first).toEqual({
      diff: false,
      comment: false,
      actions: [],
      mergeMethods: [],
      search: false,
      review: { inlineComment: false, reply: false, resolve: false, verdicts: [] },
      reviewers: { request: false, listCandidates: false },
    });
    expect(first).not.toBe(second);
    expect(first.review).not.toBe(second.review);
    expect(readOnlyPullRequestViewerPermissions()).toEqual({
      actions: [],
      comment: false,
      resolve: false,
      verdicts: [],
      requestReviewers: false,
    });
  });
});
