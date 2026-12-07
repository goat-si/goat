import assert from "node:assert/strict";
import { test } from "node:test";
import { makeGitHubAdapter } from "../../src/drivers/github.ts";
import { WritePreconditionError } from "../../src/pr-writes.ts";
import { credential, harness, key, response, signal } from "./github-harness.ts";
const head = "a".repeat(40), yaml = 'on:\n  workflow_dispatch:\n    inputs:\n      target:\n        type: choice\n        required: true\n        options: [staging, production]\n';
for (const mode of ["success", "fork", "invalid", "lost"] as const) {
  test(`dispatch ${mode} uses pinned GitHub inputs and sends at most one POST`, async () => {
    const h = harness((request) => {
      if (request.url.includes("/dispatches")) return mode === "lost" ? { status: 500 } : { status: 204 };
      if (request.url.includes("/git/ref/heads/")) return { body: { object: { sha: head } } };
      if (request.url.includes("/actions/workflows?")) return { body: { total_count: 1, workflows: [{ id: 9, name: "Deploy", state: "active", path: ".github/workflows/deploy.yml" }] } };
      if (request.url.includes("/contents/")) return { body: { encoding: "base64", content: Buffer.from(yaml).toString("base64") } };
      if (request.url.includes("/actions/runs?")) return { body: { total_count: 0, workflow_runs: [] } };
      return response(request, "Pull request 7", { state: "OPEN", headRefOid: head, headRepository: { nameWithOwner: mode === "fork" ? "other/repo" : "acme/web", viewerPermission: "WRITE" } });
    });
    try {
      const adapter = await makeGitHubAdapter(h.runtime);
      const input = { action: "dispatch-workflow", headSha: head, workflowId: 9, workflowInputs: { target: mode === "invalid" ? "wrong" : "staging" } };
      if (mode === "success") await adapter.writePullRequest!("pr.run_action", key, input, credential("token"), signal());
      else if (mode === "fork" || mode === "invalid") await assert.rejects(adapter.writePullRequest!("pr.run_action", key, input, credential("token"), signal()), WritePreconditionError);
      else await assert.rejects(adapter.writePullRequest!("pr.run_action", key, input, credential("token"), signal()));
      const posts = h.requests.filter((request) => request.url.includes("/dispatches"));
      assert.equal(posts.length, mode === "success" || mode === "lost" ? 1 : 0);
      if (mode === "success") assert.deepEqual(posts[0]?.body, { ref: "feature", inputs: { target: "staging" } });
      if (mode !== "fork") assert.ok(h.noReplay.some(Boolean));
    } finally { await h.runtime.dispose(); }
  });
}

test("workflow definitions come from the exact PR head and stay absent for forks", async () => {
  let fork = false;
  const h = harness((request) => {
    if (request.url.includes("/actions/workflows?")) return { body: { total_count: 1, workflows: [{ id: 9, name: "Deploy", state: "active", path: ".github/workflows/deploy.yml" }] } };
    if (request.url.includes("/contents/")) { assert.equal(new URL(request.url).searchParams.get("ref"), head); return { body: { encoding: "base64", content: Buffer.from(yaml).toString("base64") } }; }
    if (request.url.includes("/actions/runs?")) return { body: { total_count: 0, workflow_runs: [] } };
    return response(request, "Pull request 7", { state: "OPEN", headRefOid: head, headRepository: { nameWithOwner: fork ? "other/repo" : "acme/web", viewerPermission: "WRITE" } });
  });
  try {
    const adapter = await makeGitHubAdapter(h.runtime);
    const result = await adapter.getPullRequestWorkflowRuns!({ ...key, includeWorkflows: true }, credential("token"), signal());
    assert.deepEqual(result.workflows?.[0]?.inputs[0]?.options, ["staging", "production"]);
    fork = true; h.requests.length = 0;
    const other = await adapter.getPullRequestWorkflowRuns!({ ...key, includeWorkflows: true }, credential("token"), signal());
    assert.deepEqual(other.workflows, []); assert.equal(h.requests.some((r) => r.url.includes("/actions/workflows?")), false);
  } finally { await h.runtime.dispose(); }
});

test("a forbidden workflow list sends no dispatch POST", async () => {
  const h = harness((request) => {
    if (request.url.includes("/git/ref/heads/")) return { body: { object: { sha: head } } };
    if (request.url.includes("/actions/workflows?")) return { status: 403, body: { message: "Forbidden" } };
    if (request.url.includes("/actions/runs?")) return { body: { total_count: 0, workflow_runs: [] } };
    return response(request, "Pull request 7", { state: "OPEN", headRefOid: head, headRepository: { nameWithOwner: "acme/web", viewerPermission: "WRITE" } });
  });
  try {
    const adapter = await makeGitHubAdapter(h.runtime);
    await assert.rejects(adapter.writePullRequest!("pr.run_action", key, { action: "dispatch-workflow", headSha: head, workflowId: 9, workflowInputs: { target: "staging" } }, credential("token"), signal()));
    assert.equal(h.requests.filter((request) => request.url.includes("/dispatches")).length, 0);
  } finally { await h.runtime.dispose(); }
});

test("a workflow deleted at the PR head is skipped while other workflows remain available", async () => {
  const h = harness((request) => {
    if (request.url.includes("/actions/workflows?")) return { body: { total_count: 2, workflows: [{ id: 8, name: "Deleted", state: "active", path: ".github/workflows/deleted.yml" }, { id: 9, name: "Deploy", state: "active", path: ".github/workflows/deploy.yml" }] } };
    if (request.url.includes("deleted.yml")) return { status: 404 };
    if (request.url.includes("/contents/")) return { body: { encoding: "base64", content: Buffer.from(yaml).toString("base64") } };
    if (request.url.includes("/actions/runs?")) return { body: { total_count: 0, workflow_runs: [] } };
    return response(request, "Pull request 7", { state: "OPEN", headRefOid: head, headRepository: { nameWithOwner: "acme/web", viewerPermission: "WRITE" } });
  });
  try {
    const adapter = await makeGitHubAdapter(h.runtime);
    const result = await adapter.getPullRequestWorkflowRuns!({ ...key, includeWorkflows: true }, credential("token"), signal());
    assert.deepEqual(result.workflows?.map((workflow) => workflow.id), [9]);
  } finally { await h.runtime.dispose(); }
});

test("a malformed sibling workflow is omitted but does not block dispatch", async () => {
  const h = harness((request) => {
    if (request.url.includes("/dispatches")) return { status: 204 };
    if (request.url.includes("/git/ref/heads/")) return { body: { object: { sha: head } } };
    if (request.url.includes("/actions/workflows?")) return { body: { total_count: 2, workflows: [{ id: 8, name: "Malformed", state: "active", path: ".github/workflows/bad.yml" }, { id: 9, name: "Deploy", state: "active", path: ".github/workflows/deploy.yml" }] } };
    if (request.url.includes("/contents/")) return { body: { encoding: "base64", content: Buffer.from(request.url.includes("bad.yml") ? "on: [" : yaml).toString("base64") } };
    if (request.url.includes("/actions/runs?")) return { body: { total_count: 0, workflow_runs: [] } };
    return response(request, "Pull request 7", { state: "OPEN", headRefOid: head, headRepository: { nameWithOwner: "acme/web", viewerPermission: "WRITE" } });
  });
  try {
    const adapter = await makeGitHubAdapter(h.runtime);
    const listing = await adapter.getPullRequestWorkflowRuns!({ ...key, includeWorkflows: true }, credential("token"), signal());
    assert.equal(listing.truncated, true); assert.deepEqual(listing.workflows?.map((flow) => flow.id), [9]);
    await adapter.writePullRequest!("pr.run_action", key, { action: "dispatch-workflow", headSha: head, workflowId: 9, workflowInputs: { target: "staging" } }, credential("token"), signal());
    assert.equal(h.requests.filter((request) => request.url.includes("/dispatches")).length, 1);
  } finally { await h.runtime.dispose(); }
});
