import assert from "node:assert/strict";
import { test } from "node:test";
import { makeGitHubAdapter } from "../../src/drivers/github.ts";
import { credential, harness, key, response, signal } from "./github-harness.ts";

test("fresh merge-hold read refuses an incomplete labels page after capability admission", async () => {
  let labelCount = 0;
  const h = harness((request) => request.url === "https://api.github.com/user" ? { body: { id: 42, login: "fixture-viewer" } } : response(request, "Pull request 7", { state: "OPEN", labels: { nodes: Array.from({ length: labelCount }, (_, i) => ({ name: `label-${i}`, color: "ffffff", description: null })), totalCount: labelCount === 100 ? 101 : labelCount, pageInfo: { hasNextPage: labelCount === 100 } } }));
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

test("a proven complete 100-label page is not treated as truncated", async () => {
  const labels = { nodes: Array.from({ length: 100 }, (_, i) => ({ name: `label-${i}`, color: "ffffff", description: null })), totalCount: 100, pageInfo: { hasNextPage: false } };
  const h = harness((request) => request.url === "https://api.github.com/user" ? { body: { id: 42, login: "fixture-viewer" } } : response(request, "Pull request 7", { state: "OPEN", labels }));
  try {
    const adapter = await makeGitHubAdapter(h.runtime);
    const caps = await adapter.writePullRequest!("pr.capabilities", key, {}, credential("synthetic-write"), signal()) as { viewerPermissions: { actions: string[] } };
    assert.ok(caps.viewerPermissions.actions.includes("enqueue-merge-queue"));
    assert.deepEqual(await adapter.writePullRequest!("pr.merge_hold", key, {}, credential("synthetic-write"), signal()), { reason: null });
  } finally { await h.runtime.dispose(); }
});

for (const [name, labels] of [
  ["null connection", null],
  ["null nodes", { nodes: null, totalCount: 1, pageInfo: { hasNextPage: false } }],
  ["null node in a full page", { nodes: [...Array.from({ length: 99 }, (_, i) => ({ name: `label-${i}`, color: "ffffff", description: null })), null], totalCount: 100, pageInfo: { hasNextPage: false } }],
  ["next page", { nodes: [{ name: "safe", color: "ffffff", description: null }], totalCount: 1, pageInfo: { hasNextPage: true } }],
  ["malformed label name", { nodes: [{ name: "   ", color: "ffffff", description: null }], totalCount: 1, pageInfo: { hasNextPage: false } }],
  ["malformed label color", { nodes: [{ name: "safe", color: "invalid", description: null }], totalCount: 1, pageInfo: { hasNextPage: false } }],
  ["total exceeds nodes", { nodes: [{ name: "safe", color: "ffffff", description: null }], totalCount: 2, pageInfo: { hasNextPage: false } }],
] as const) {
  test(`incomplete raw labels fail closed in capability and hold reads: ${name}`, async () => {
    const h = harness((request) => request.url === "https://api.github.com/user" ? { body: { id: 42, login: "fixture-viewer" } } : response(request, "Pull request 7", { state: "OPEN", labels }));
    try {
      const adapter = await makeGitHubAdapter(h.runtime);
      const caps = await adapter.writePullRequest!("pr.capabilities", key, {}, credential("synthetic-write"), signal()) as { viewerPermissions: { actions: string[] } };
      assert.ok(!caps.viewerPermissions.actions.includes("enqueue-merge-queue"));
      await assert.rejects(adapter.writePullRequest!("pr.merge_hold", key, {}, credential("synthetic-write"), signal()), { code: "unavailable" });
      assert.equal(h.requests.filter((request) => request.query.includes("EnqueuePullRequest")).length, 0);
    } finally { await h.runtime.dispose(); }
  });
}

test("a structurally malformed raw label fails both reads closed", async () => {
  const labels = { nodes: [{ name: null, color: "ffffff", description: null }], totalCount: 1, pageInfo: { hasNextPage: false } };
  const h = harness((request) => request.url === "https://api.github.com/user" ? { body: { id: 42, login: "fixture-viewer" } } : response(request, "Pull request 7", { state: "OPEN", labels }));
  try {
    const adapter = await makeGitHubAdapter(h.runtime);
    await assert.rejects(adapter.writePullRequest!("pr.capabilities", key, {}, credential("synthetic-write"), signal()));
    await assert.rejects(adapter.writePullRequest!("pr.merge_hold", key, {}, credential("synthetic-write"), signal()));
    assert.equal(h.requests.filter((request) => request.query.includes("EnqueuePullRequest")).length, 0);
  } finally { await h.runtime.dispose(); }
});
