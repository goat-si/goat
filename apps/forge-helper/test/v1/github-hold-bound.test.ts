import assert from "node:assert/strict";
import { test } from "node:test";
import { makeGitHubAdapter } from "../../src/drivers/github.ts";
import { credential, harness, key, response, signal } from "./github-harness.ts";

test("fresh merge-hold read refuses an incomplete labels page after capability admission", async () => {
  let labelCount = 0;
  const h = harness((request) => request.url === "https://api.github.com/user" ? { body: { id: 42, login: "fixture-viewer" } } : response(request, "Pull request 7", { state: "OPEN", labels: { nodes: Array.from({ length: labelCount }, (_, i) => ({ name: `label-${i}`, color: "ffffff", description: null })) } }));
  try {
    const adapter = await makeGitHubAdapter(h.runtime);
    const caps = await adapter.writePullRequest!("pr.capabilities", key, {}, credential("synthetic-write"), signal()) as { viewerPermissions: { actions: string[] } };
    assert.ok(caps.viewerPermissions.actions.includes("enqueue-merge-queue"));
    labelCount = 99;
    assert.deepEqual(await adapter.writePullRequest!("pr.merge_hold", key, {}, credential("synthetic-write"), signal()), { reason: null });
    labelCount = 100;
    await assert.rejects(adapter.writePullRequest!("pr.merge_hold", key, {}, credential("synthetic-write"), signal()), { code: "unavailable" });
    assert.equal(h.requests.filter((request) => request.query.includes("EnqueuePullRequest")).length, 0);
  } finally { await h.runtime.dispose(); }
});
