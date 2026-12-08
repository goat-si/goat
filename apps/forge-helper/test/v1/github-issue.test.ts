import assert from "node:assert/strict";
import { test } from "node:test";
import { makeGitHubAdapter } from "../../src/drivers/github.ts";
import { isIssueSearchPage } from "../../src/drivers/github-issue.ts";
import { credential, harness, key, signal } from "./github-harness.ts";

const issue = { number: 7, html_url: "https://github.com/acme/web/issues/7", title: "Example", state: "closed", state_reason: "completed", body: "Details", comments: 4, updated_at: "2026-12-01T00:00:00Z", user: { login: "alice", name: null, avatar_url: null }, labels: [{ name: "bug", color: "ff0000" }], assignees: [{ login: "bob", name: null, avatar_url: null }] };
test("issue read uses the pinned account and returns a bounded issue", async () => {
  const h = harness((request) => { assert.equal(request.url, "https://api.github.com/repos/acme/web/issues/7"); return { body: issue }; });
  try {
    const adapter = await makeGitHubAdapter(h.runtime);
    const result = await adapter.getIssue!(key, credential("fixture", "alice"), signal());
    assert.deepEqual(result, { host: "github.com", repository: "acme/web", number: 7, url: issue.html_url, title: "Example", state: "closed", stateReason: "completed", body: "Details", commentCount: 4, author: { login: "alice", name: null, avatarUrl: null }, labels: [{ name: "bug", color: "ff0000" }], assignees: [{ login: "bob", name: null, avatarUrl: null }] });
    assert.ok(h.requests.every((request) => request.authorization === "Bearer fixture")); assert.ok(h.noReplay.every(Boolean));
  } finally { await h.runtime.dispose(); }
});
for (const [label, value] of [["foreign URL", { ...issue, html_url: "https://evil.example/acme/web/issues/7" }], ["wrong issue", { ...issue, number: 8 }], ["pull request", { ...issue, pull_request: {} }], ["bad labels", { ...issue, labels: [{ name: "bug", color: "bad" }] }]] as const) {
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
    assert.equal(request.url, "https://api.github.com/repos/acme/web/issues/7/comments?per_page=20&page=2");
    return { body: [{ id: 4, html_url: "https://github.com/acme/web/issues/7#issuecomment-4", body: "Older comment", created_at: "2026-12-01T00:00:00Z", user: { login: "alice", name: null, avatar_url: null } }] };
  });
  try {
    const adapter = await makeGitHubAdapter(h.runtime);
    const comments = await adapter.getIssueComments!({ ...key, page: 2 }, credential("fixture"), signal());
    assert.equal(comments.items[0]?.body, "Older comment");
    assert.equal(h.requests[0]?.authorization, "Bearer fixture");
    assert.ok(h.noReplay.every(Boolean));
    await assert.rejects(adapter.getIssueComments!({ ...key, page: -1 }, credential("fixture"), signal()));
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

test("uncertain create search is scoped to the viewer and creation time, including closed issues", async () => {
  const h = harness((request) => {
    if (request.query.includes("IssueWritePermissions")) return { body: { data: { repository: { viewerPermission: "WRITE", viewerCanCreateIssues: true, issue: null }, viewer: { id: "viewer-1" } } } };
    const url = new URL(request.url);
    assert.equal(url.searchParams.get("q"), "repo:acme/web is:issue author:@me created:>=2026-12-08T12:00:00Z");
    assert.equal(url.searchParams.get("sort"), "created");
    assert.equal(url.searchParams.get("order"), "desc");
    assert.equal(url.searchParams.get("per_page"), "30");
    return { body: { total_count: 1, incomplete_results: false, items: [issue] } };
  });
  try {
    const adapter = await makeGitHubAdapter(h.runtime);
    const page = await adapter.searchIssues!({ ...key, state: "open", query: "", labels: [], assignedToMe: false, page: 1, createdSince: "2026-12-08T12:00:00Z", expectedAccountId: "viewer-1" }, credential("fixture"), signal());
    assert.equal(page.items[0]?.state, "closed");
    assert.equal(h.requests.filter((request) => new URL(request.url).pathname === "/search/issues").length, 1);
  } finally { await h.runtime.dispose(); }
});

test("uncertain create search refuses a different viewer before searching", async () => {
  const h = harness(() => ({ body: { data: { repository: { viewerPermission: "WRITE", viewerCanCreateIssues: true, issue: null }, viewer: { id: "other-viewer" } } } }));
  try {
    const adapter = await makeGitHubAdapter(h.runtime);
    await assert.rejects(adapter.searchIssues!({ ...key, state: "open", query: "", labels: [], assignedToMe: false, page: 1, createdSince: "2026-12-08T12:00:00Z", expectedAccountId: "viewer-1" }, credential("fixture"), signal()));
    assert.equal(h.requests.filter((request) => new URL(request.url).pathname === "/search/issues").length, 0);
  } finally { await h.runtime.dispose(); }
});

test("issue search cannot advertise another page beyond its bound", () => {
  const input = { ...key, state: "open" as const, query: "", labels: [], assignedToMe: false, page: 34 };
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

test("latest issue comments use GitHub's last page instead of an earlier detail count", async () => {
  const h = harness((request) => {
    const url = new URL(request.url);
    if (url.pathname.endsWith("/issues/7")) return { body: { ...issue, comments: 100 } };
    assert.equal(url.searchParams.get("per_page"), "20");
    if (url.searchParams.get("page") === "1") return { headers: { link: '<https://api.github.com/repos/acme/web/issues/7/comments?per_page=20&page=2>; rel="next", <https://api.github.com/repos/acme/web/issues/7/comments?per_page=20&page=5>; rel="last"' }, body: [] };
    assert.equal(url.searchParams.get("page"), "5");
    return { body: [{ id: 3, html_url: "https://github.com/acme/web/issues/7#issuecomment-3", body: "New arrival", created_at: "2026-12-01T00:00:00Z", user: null }] };
  });
  try { const adapter = await makeGitHubAdapter(h.runtime); const detail = await adapter.getIssue!(key, credential("fixture"), signal()); assert.equal(detail.commentCount, 100); const result = await adapter.getIssueComments!({ ...key, page: 0 }, credential("fixture"), signal()); assert.equal(result.page, 5); assert.equal(result.items[0]?.body, "New arrival"); assert.equal(h.requests.length, 3); }
  finally { await h.runtime.dispose(); }
});

test("comment pagination refuses foreign links and follows a newly extended last page", async () => {
  const bad = harness(() => ({ headers: { link: '<https://evil.example/repos/acme/web/issues/7/comments?per_page=20&page=2>; rel="last"' }, body: [] }));
  try { const adapter = await makeGitHubAdapter(bad.runtime); await assert.rejects(adapter.getIssueComments!({ ...key, page: 0 }, credential("fixture"), signal())); assert.equal(bad.requests.length, 1); }
  finally { await bad.runtime.dispose(); }
  const growing = harness((request) => {
    const page = Number(new URL(request.url).searchParams.get("page"));
    if (page < 3) return { headers: { link: `<https://api.github.com/repos/acme/web/issues/7/comments?per_page=20&page=${page + 1}>; rel="next"` }, body: [] };
    return { body: [{ id: 5, html_url: "https://github.com/acme/web/issues/7#issuecomment-5", body: "Just arrived", created_at: "2026-12-01T00:00:00Z", user: null }] };
  });
  try { const adapter = await makeGitHubAdapter(growing.runtime); const page = await adapter.getIssueComments!({ ...key, page: 0 }, credential("fixture"), signal()); assert.equal(page.page, 3); assert.equal(page.items[0]?.body, "Just arrived"); }
  finally { await growing.runtime.dispose(); }
});

test("valid large comment and issue pages above 512 KiB are accepted", async () => {
  const longBody = "\0".repeat(65536);
  const comments = Array.from({ length: 20 }, (_, i) => ({ id: i + 1, html_url: `https://github.com/acme/web/issues/7#issuecomment-${i + 1}`, body: longBody, created_at: "2026-12-01T00:00:00Z", user: null }));
  const search = { total_count: 30, incomplete_results: false, items: Array.from({ length: 30 }, (_, i) => ({ ...issue, number: i + 1, html_url: `https://github.com/acme/web/issues/${i + 1}`, state: "open", body: longBody })) };
  assert.ok(Buffer.byteLength(JSON.stringify(comments)) > 524288); assert.ok(Buffer.byteLength(JSON.stringify(search)) > 524288);
  const h = harness((request) => request.url.includes("/comments?") ? { body: comments } : { body: search });
  try {
    const adapter = await makeGitHubAdapter(h.runtime);
    const page = await adapter.getIssueComments!({ ...key, page: 1 }, credential("fixture"), signal());
    assert.equal(page.items.length, 20); assert.ok(page.items.every((item) => item.truncated === true && Buffer.byteLength(item.body) <= 4096)); assert.ok(Buffer.byteLength(JSON.stringify(page)) < 1048576);
    const searchResult = await adapter.searchIssues!({ ...key, state: "open", query: "", labels: [], assignedToMe: false, page: 1 }, credential("fixture"), signal());
    assert.equal(searchResult.items.length, 30); assert.equal(Object.hasOwn(searchResult.items[0] ?? {}, "body"), false); assert.ok(Buffer.byteLength(JSON.stringify(searchResult)) < 1048576);
  } finally { await h.runtime.dispose(); }
});

test("issue detail bounds a long body and marks it truncated", async () => {
  const h = harness(() => ({ body: { ...issue, body: "🦊".repeat(3000) } }));
  try { const adapter = await makeGitHubAdapter(h.runtime); const detail = await adapter.getIssue!(key, credential("fixture"), signal()); assert.equal(detail.bodyTruncated, true); assert.ok(Buffer.byteLength(detail.body) <= 4096); assert.ok(!detail.body.endsWith("�")); }
  finally { await h.runtime.dispose(); }
});

test("search response backstop resumes within the same page without skipping rows", async () => {
  const labels = Array.from({ length: 100 }, () => ({ name: `x${"\0".repeat(255)}`, color: "ff0000" }));
  const raw = { total_count: 30, incomplete_results: false, items: Array.from({ length: 30 }, (_, i) => ({ ...issue, number: i + 1, html_url: `https://github.com/acme/web/issues/${i + 1}`, state: "open", labels })) };
  const h = harness(() => ({ body: raw }));
  try {
    const adapter = await makeGitHubAdapter(h.runtime); let offset = 0; const numbers: number[] = [];
    do {
      const result = await adapter.searchIssues!({ ...key, state: "open", query: "", labels: [], assignedToMe: false, page: 1, offset }, credential("fixture"), signal());
      assert.ok(Buffer.byteLength(JSON.stringify(result)) < 1048576); numbers.push(...result.items.map((item) => item.number));
      if (result.nextPage !== 1) break; assert.ok(result.nextOffset !== undefined && result.nextOffset > offset); offset = result.nextOffset;
    } while (numbers.length < 30);
    assert.deepEqual(numbers, Array.from({ length: 30 }, (_, i) => i + 1));
  } finally { await h.runtime.dispose(); }
});
test("a pull request returned by the issue endpoint is not found", async () => {
  const h = harness(() => ({ body: { ...issue, pull_request: {} } }));
  try { const adapter = await makeGitHubAdapter(h.runtime); await assert.rejects(adapter.getIssue!(key, credential("fixture"), signal()), (error: unknown) => (error as { code?: string }).code === "not_found"); }
  finally { await h.runtime.dispose(); }
});
