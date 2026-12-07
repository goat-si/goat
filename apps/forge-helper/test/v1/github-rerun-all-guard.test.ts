import assert from "node:assert/strict";
import { test } from "node:test";
import { makeGitHubAdapter } from "../../src/drivers/github.ts";
import { WritePreconditionError } from "../../src/pr-writes.ts";
import { credential, harness, key, response, signal } from "./github-harness.ts";

test("a moved PR head refuses rerun-all before any Actions POST", async () => {
  const h = harness((request) => request.url.includes("/actions/runs?") ? { body: { total_count: 0, workflow_runs: [] } } : request.url === "https://api.github.com/user" ? { body: { id: 42, login: "fixture-viewer" } } : response(request, "Pull request 7", { state: "OPEN", headRefOid: "b".repeat(40) }));
  try {
    const adapter = await makeGitHubAdapter(h.runtime);
    await assert.rejects(adapter.writePullRequest!("pr.run_action", key, { action: "rerun-all-checks", headSha: "a".repeat(40) }, credential("fixture-token"), signal()), WritePreconditionError);
    assert.equal(h.requests.filter((request) => request.method === "POST" && request.url.includes("/actions/runs/")).length, 0);
  } finally { await h.runtime.dispose(); }
});
