import assert from "node:assert/strict";
import { test } from "node:test";
import { makeGitHubAdapter } from "../../src/drivers/github.ts";
import { credential, harness, key, response, signal } from "./github-harness.ts";

const headSha = "a".repeat(40);
const run = { id: 7, head_sha: headSha, repository: { full_name: key.repository }, head_repository: { full_name: key.repository }, head_branch: "feature", event: "pull_request", pull_requests: [{ number: 7 }], status: "waiting" };
const pending = [{ environment: { id: 4, name: "production" }, current_user_can_approve: true }];
const detail = { state: "OPEN", headRefOid: headSha, headRepositoryOwner: { __typename: "Organization", login: "acme" }, headRepository: { nameWithOwner: key.repository, viewerPermission: "WRITE" }, headRef: { id: "ref-1" } };

test("real GitHub adapter reads head deployments and reviews with the admitted credential", async () => {
  const h = harness((request) => {
    if (request.url.includes("/deployments?")) return { body: [{ id: 1, sha: headSha, environment: "production" }] };
    if (request.url.includes("/deployments/1/statuses?")) return { body: [{ state: "success", environment_url: "https://example.test/" }] };
    if (request.url.endsWith("/actions/runs/7/pending_deployments")) return { body: pending };
    if (request.url.includes("/actions/runs?")) return { body: { total_count: request.url.includes("status=waiting") ? 1 : 0, workflow_runs: request.url.includes("status=waiting") ? [run] : [] } };
    return response(request, "Pull request 7", detail);
  });
  try {
    const adapter = await makeGitHubAdapter(h.runtime);
    const result = await adapter.getPullRequestDeployments!(key, credential("fixture"), signal());
    assert.equal(result.deployments[0]?.environmentUrl, "https://example.test/");
    assert.deepEqual(result.pendingReviews[0], { runId: 7, environments: [{ id: 4, name: "production" }], canApprove: true });
    assert.ok(h.requests.every((request) => request.authorization === "Bearer fixture"));
  } finally { await h.runtime.dispose(); }
});

test("real GitHub adapter reviews once with no write replay", async () => {
  const h = harness((request) => {
    if (request.url.endsWith("/actions/runs/7/pending_deployments")) return request.method === "POST" ? { body: [{ id: 1, sha: headSha }] } : { body: pending };
    if (request.url.endsWith("/actions/runs/7")) return { body: run };
    if (request.url.includes("/actions/runs?")) return { body: { total_count: 0, workflow_runs: [] } };
    return response(request, "Pull request 7", detail);
  });
  try {
    const adapter = await makeGitHubAdapter(h.runtime);
    await adapter.writePullRequest!("pr.run_action", key, { action: "approve-deployment", headSha, runId: 7, environmentIds: [4], message: "ship" }, credential("fixture"), signal());
    const writes = h.requests.filter((request) => request.method === "POST" && request.url.endsWith("/pending_deployments"));
    assert.equal(writes.length, 1);
    assert.deepEqual(writes[0]?.body, { environment_ids: [4], state: "approved", comment: "ship" });
    assert.equal(h.noReplay.at(-1), true);
  } finally { await h.runtime.dispose(); }
});

test("real GitHub adapter refuses a non-reviewer and never replays an ambiguous POST", async () => {
  for (const allowed of [false, true]) {
    const h = harness((request) => {
      if (request.url.endsWith("/actions/runs/7/pending_deployments")) return request.method === "POST" ? { status: 500, body: {} } : { body: [{ ...pending[0], current_user_can_approve: allowed }] };
      if (request.url.endsWith("/actions/runs/7")) return { body: run };
      if (request.url.includes("/actions/runs?")) return { body: { total_count: 0, workflow_runs: [] } };
      return response(request, "Pull request 7", detail);
    });
    try {
      const adapter = await makeGitHubAdapter(h.runtime);
      await assert.rejects(adapter.writePullRequest!("pr.run_action", key, { action: "reject-deployment", headSha, runId: 7, environmentIds: [4], message: "" }, credential("fixture"), signal()));
      assert.equal(h.requests.filter((request) => request.method === "POST" && request.url.endsWith("/pending_deployments")).length, allowed ? 1 : 0);
      assert.equal(h.noReplay.at(-1), true);
    } finally { await h.runtime.dispose(); }
  }
});

test("real GitHub adapter refuses a PR head that moves during review admission", async () => {
  let detailReads = 0;
  const h = harness((request) => {
    if (request.url.endsWith("/actions/runs/7/pending_deployments")) return { body: pending };
    if (request.url.endsWith("/actions/runs/7")) return { body: run };
    if (request.url.includes("/actions/runs?")) return { body: { total_count: 0, workflow_runs: [] } };
    if (request.query.includes("PullRequestCore")) detailReads++;
    return response(request, "Pull request 7", { ...detail, headRefOid: detailReads > 1 ? "b".repeat(40) : headSha });
  });
  try {
    const adapter = await makeGitHubAdapter(h.runtime);
    await assert.rejects(adapter.writePullRequest!("pr.run_action", key, { action: "approve-deployment", headSha, runId: 7, environmentIds: [4], message: "" }, credential("fixture"), signal()));
    assert.ok(detailReads >= 2);
    assert.equal(h.requests.filter((request) => request.method === "POST" && request.url.endsWith("/pending_deployments")).length, 0);
  } finally { await h.runtime.dispose(); }
});
