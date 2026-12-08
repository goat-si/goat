import assert from "node:assert/strict";
import { test } from "node:test";
import { makeGitHubAdapter } from "../../src/drivers/github.ts";
import { isIssueSearchPage } from "../../src/drivers/github-issue.ts";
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

test("issue comment pages use the pinned credential and a bounded page size", async () => {
  const h = harness((request) => {
    assert.equal(request.url, "https://api.github.com/repos/acme/web/issues/7/comments?per_page=30&page=2");
    return { body: [{ id: 4, html_url: "https://github.com/acme/web/issues/7#issuecomment-4", body: "Older comment", created_at: "2026-12-01T00:00:00Z", user: { login: "alice", name: null, avatar_url: null } }] };
  });
  try {
    const adapter = await makeGitHubAdapter(h.runtime);
    const comments = await adapter.getIssueComments!({ ...key, page: 2 }, credential("fixture"), signal());
    assert.equal(comments.items[0]?.body, "Older comment");
    assert.equal(h.requests[0]?.authorization, "Bearer fixture");
    assert.ok(h.noReplay.every(Boolean));
    await assert.rejects(adapter.getIssueComments!({ ...key, page: 0 }, credential("fixture"), signal()));
  } finally { await h.runtime.dispose(); }
});

test("issue search is repository-scoped and excludes pull requests", async () => {
  const h = harness((request) => {
    const url = new URL(request.url);
    assert.equal(url.pathname, "/search/issues");
    assert.equal(url.searchParams.get("q"), 'repo:acme/web is:issue is:open assignee:@me label:"bug" "cache"');
    return { body: { total_count: 1, incomplete_results: false, items: [{ ...issue, state: "open" }] } };
  });
  try {
    const adapter = await makeGitHubAdapter(h.runtime);
    const page = await adapter.searchIssues!({ ...key, state: "open", query: "cache", labels: ["bug"], assignedToMe: true, page: 1 }, credential("fixture"), signal());
    assert.equal(page.items[0]?.title, "Example");
    assert.equal(h.requests[0]?.authorization, "Bearer fixture");
  } finally { await h.runtime.dispose(); }
});

test("issue search cannot advertise another page beyond its bound", () => {
  const input = { ...key, state: "open" as const, query: "", labels: [], assignedToMe: false, page: 33 };
  assert.equal(isIssueSearchPage({ items: [], hasMore: true, incomplete: true }, input), false);
  assert.equal(isIssueSearchPage({ items: [], hasMore: false, incomplete: true }, input), true);
});

test("issue search treats punctuation and qualifier-like text as literal terms", async () => {
  const h = harness((request) => {
    const url = new URL(request.url);
    assert.equal(url.searchParams.get("q"), 'repo:acme/web is:issue is:open "C++" "repo:evil/project"');
    return { body: { total_count: 0, incomplete_results: false, items: [] } };
  });
  try {
    const adapter = await makeGitHubAdapter(h.runtime);
    await adapter.searchIssues!({ ...key, state: "open", query: "C++ repo:evil/project", labels: [], assignedToMe: false, page: 1 }, credential("fixture"), signal());
  } finally { await h.runtime.dispose(); }
});
