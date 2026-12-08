import assert from "node:assert/strict";
import { test } from "node:test";
import { readFileSync } from "node:fs";
import { coreResponse } from "../../../../packages/v1/source-control-github/src/server/gitHubPullRequestTestFixtures.ts";
import { makeGitHubAdapter } from "../../src/drivers/github.ts";
import { credential, harness, signal } from "./github-harness.ts";

test("GitHub thread hunk metadata survives paged and outdated comments", async () => {
  const activity = JSON.parse(readFileSync(new URL("../fixtures/pr-watch/github-activity.json", import.meta.url), "utf8"));
  const threads = JSON.parse(readFileSync(new URL("../fixtures/pr-watch/github-review-threads.json", import.meta.url), "utf8"));
  const connection = threads.data.repository.pullRequest.reviewThreads;
  const thread = connection.nodes[0];
  const original = thread.comments.nodes[0];
  const hunk = "@@ -1,2 +1,2 @@\n context\n-old\n+new\n";
  Object.assign(original, { diffHunk: hunk, originalStartLine: 1, originalLine: 2 });
  thread.isOutdated = true;
  thread.comments.totalCount = 5;
  thread.comments.pageInfo = { hasNextPage: true, endCursor: "page-two" };
  connection.nodes = [thread]; connection.totalCount = 1; connection.pageInfo = { hasNextPage: false, endCursor: null };
  const comments = [
    { ...original, id: "partial", diffHunk: hunk, originalStartLine: null, originalLine: 2 },
    { ...original, id: "missing", diffHunk: "", originalStartLine: null, originalLine: null },
    { ...original, id: "malformed", diffHunk: "not a hunk", originalStartLine: 1, originalLine: 2 },
    { ...original, id: "huge", diffHunk: "é".repeat(4097), originalStartLine: 1, originalLine: 2 },
  ];
  const key = { cwd: "/synthetic", host: "github.com", repository: "storytold/deckcraft", number: 2582 };
  const h = harness((request) => {
    if (request.url === "https://api.github.com/user") return { body: { id: 123, login: "fixture-viewer" } };
    if (request.url.includes("/check-runs?")) return { body: { check_runs: [] } };
    if (request.query.includes("PullRequestActivity")) return { body: activity };
    if (request.query.includes("ReviewThreadComments")) return { body: { data: { viewer: { login: "fixture-viewer" }, repository: { pullRequest: { id: "PR_1" } }, node: { __typename: "PullRequestReviewThread", pullRequest: { id: "PR_1" }, comments: { pageInfo: { hasNextPage: false, endCursor: null }, nodes: comments } } } } };
    if (request.query.includes("ReviewThreads")) return { body: threads };
    if (request.query.includes("PullRequestCore")) return { body: coreResponse({ number: 2582, url: "https://github.com/storytold/deckcraft/pull/2582", state: "CLOSED", headRefOid: "a".repeat(40) }) };
    throw new Error("unexpected GitHub request");
  });
  try {
    const adapter = await makeGitHubAdapter(h.runtime);
    const result = await adapter.getPullRequestTimeline!(key, credential("fixture"), signal());
    const found = result.reviewThreads[0]!;
    assert.equal(found.isOutdated, true);
    assert.deepEqual(found.comments.map((item) => item.id), [original.id, "partial", "missing", "malformed", "huge"]);
    assert.equal(found.comments[0]?.diffHunk, hunk);
    assert.equal(found.comments[0]?.originalStartLine, 1);
    assert.equal(found.comments[0]?.originalLine, 2);
    assert.equal(found.comments[1]?.originalStartLine, undefined);
    assert.equal(found.comments[2]?.diffHunk, undefined);
    assert.equal(found.comments[3]?.diffHunk, "not a hunk");
    assert.equal(found.comments[4]?.diffHunk, undefined);
    assert.equal(found.comments[4]?.originalLine, undefined);
  } finally { await h.runtime.dispose(); }
});
