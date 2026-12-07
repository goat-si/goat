import assert from "node:assert/strict";
import { test } from "node:test";
import { makeGitHubAdapter } from "../../src/drivers/github.ts";
import { credential, harness, key, signal } from "./github-harness.ts";

const pr = { number: 7, updatedAt: "2026-12-08T00:00:00Z", headRefOid: "abc", state: "OPEN", mergeable: "MERGEABLE", isDraft: false, reviewDecision: null, comments: { totalCount: 3 }, reviews: { totalCount: 2 }, reviewThreads: { totalCount: 1 }, commits: { nodes: [{ commit: { statusCheckRollup: { state: "PENDING" } } }] } };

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
    const result = await adapter.writePullRequest!("pr.watch_fingerprints", key, { items: [{ repository: "acme/web", number: 7 }, { repository: "acme/other", number: 8 }] }, credential("synthetic-watch"), signal()) as { fingerprints: Array<string | null> };
    assert.match(result.fingerprints[0]!, /^[a-f0-9]{64}$/u);
    assert.equal(result.fingerprints[1], null);
    assert.equal(h.requests.length, 1);
  } finally { await h.runtime.dispose(); }
});
