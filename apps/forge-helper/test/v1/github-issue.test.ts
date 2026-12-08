import assert from "node:assert/strict";
import { test } from "node:test";
import { makeGitHubAdapter } from "../../src/drivers/github.ts";
import { credential, harness, key, signal } from "./github-harness.ts";

const issue = { number: 7, html_url: "https://github.com/acme/web/issues/7", title: "Example", state: "closed", state_reason: "completed", body: "Details", comments: 4, user: { login: "alice", name: null, avatar_url: null }, labels: [{ name: "bug", color: "ff0000" }], assignees: [{ login: "bob", name: null, avatar_url: null }] };
test("issue read uses the pinned account and returns a bounded issue", async () => {
  const h = harness((request) => { assert.equal(request.url, "https://api.github.com/repos/acme/web/issues/7"); return { body: issue }; });
  try {
    const adapter = await makeGitHubAdapter(h.runtime);
    const result = await adapter.getIssue!(key, credential("fixture", "alice"), signal());
    assert.deepEqual(result, { host: "github.com", repository: "acme/web", number: 7, url: issue.html_url, title: "Example", state: "closed", stateReason: "completed", body: "Details", commentCount: 4, author: { login: "alice", name: null, avatarUrl: null }, labels: [{ name: "bug", color: "ff0000" }], assignees: [{ login: "bob", name: null, avatarUrl: null }] });
    assert.ok(h.requests.every((request) => request.authorization === "Bearer fixture")); assert.ok(h.noReplay.every(Boolean));
  } finally { await h.runtime.dispose(); }
});
for (const [label, value] of [["foreign URL", { ...issue, html_url: "https://evil.example/acme/web/issues/7" }], ["wrong issue", { ...issue, number: 8 }], ["pull request", { ...issue, pull_request: {} }], ["oversized body", { ...issue, body: "x".repeat(65537) }], ["bad labels", { ...issue, labels: [{ name: "bug", color: "bad" }] }]] as const) {
  test(`issue read rejects ${label}`, async () => {
    const h = harness(() => ({ body: value }));
    try { const adapter = await makeGitHubAdapter(h.runtime); await assert.rejects(adapter.getIssue!(key, credential("fixture"), signal())); }
    finally { await h.runtime.dispose(); }
  });
}

for (const status of [401, 404, 302]) {
  test(`issue read refuses HTTP ${status} without following a redirect`, async () => {
    const h = harness(() => ({ status, headers: { location: "https://evil.example/issues/7" } }));
    try {
      const adapter = await makeGitHubAdapter(h.runtime);
      await assert.rejects(adapter.getIssue!(key, credential("fixture"), signal()));
      assert.equal(h.requests.length, 1); assert.deepEqual(h.noReplay, [true]);
    } finally { await h.runtime.dispose(); }
  });
}

test("issue reads do not share credentials or send a token to another host", async () => {
  const h = harness(() => ({ body: issue }));
  try {
    const adapter = await makeGitHubAdapter(h.runtime);
    await adapter.getIssue!(key, credential("token-a", "alice"), signal());
    await adapter.getIssue!(key, credential("token-b", "bob"), signal());
    assert.deepEqual(h.requests.map((request) => request.authorization), ["Bearer token-a", "Bearer token-b"]);
    await assert.rejects(adapter.getIssue!({ ...key, host: "evil.example" }, credential("token-a", "alice"), signal()));
    assert.equal(h.requests.length, 2);
  } finally { await h.runtime.dispose(); }
});
