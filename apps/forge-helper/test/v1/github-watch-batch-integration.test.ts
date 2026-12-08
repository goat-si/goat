import assert from "node:assert/strict";
import { test } from "node:test";
import { makeGitHubAdapter } from "../../src/drivers/github.ts";
import { ForgeError } from "../../src/protocol.ts";
import { credential, harness, key, signal } from "./github-harness.ts";

const pr = {
  number: 7, state: "OPEN", mergeable: "MERGEABLE", mergeStateStatus: "CLEAN", isDraft: false, headRefOid: "abc", updatedAt: "2026-12-07T00:00:00Z",
  comments: { totalCount: 3, nodes: [] }, reviews: { totalCount: 2, nodes: [] }, reviewThreads: { totalCount: 1 },
  mergeQueueRemovals: { filteredCount: 0 },
  commits: { nodes: [{ commit: { statusCheckRollup: null } }] },
};
const items = [{ repository: "acme/web", number: 7 }, { repository: "acme/other", number: 8 }];

test("batch RPC sends one pinned GraphQL request and falls back per null alias", async () => {
  const h = harness((request) => {
    assert.match(request.query, /PullRequestWatchBatch/);
    assert.match(request.query, /p0:repository/);
    assert.equal(request.authorization, "Bearer synthetic-watch");
    assert.equal(request.variables?.a0, true);
    assert.equal(request.variables?.a1, true);
    assert.equal(request.variables?.a2, false);
    return { body: { data: { p0: { nameWithOwner: "acme/web", pullRequest: pr }, p1: null } } };
  });
  try {
    const adapter = await makeGitHubAdapter(h.runtime);
    const result = await adapter.writePullRequest!("pr.watch_fingerprints", key, { items }, credential("synthetic-watch"), signal()) as { fingerprints: Array<{ status: string; remarks: string } | null> };
    assert.match(result.fingerprints[0]!.status, /^[a-f0-9]{64}$/u);
    assert.match(result.fingerprints[0]!.remarks, /^[a-f0-9]{64}$/u);
    assert.equal(result.fingerprints[1], null);
    assert.equal(h.requests.length, 1);
  } finally { await h.runtime.dispose(); }
});

test("a GitHub rate limit answers rate_limited with its retry time", async () => {
  const reset = Math.floor(Date.now() / 1000) + 600;
  const h = harness(() => ({ status: 403, headers: { "x-ratelimit-remaining": "0", "x-ratelimit-reset": String(reset) }, body: { message: "API rate limit exceeded" } }));
  try {
    const adapter = await makeGitHubAdapter(h.runtime);
    await assert.rejects(adapter.writePullRequest!("pr.watch_fingerprints", key, { items }, credential("synthetic-watch"), signal()),
      (error: unknown) => error instanceof ForgeError && error.code === "rate_limited" && typeof error.retryAt === "number" && error.retryAt >= reset * 1000);
  } finally { await h.runtime.dispose(); }
});
