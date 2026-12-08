import assert from "node:assert/strict";
import { test } from "node:test";
import { makeGitHubAdapter } from "../../src/drivers/github.ts";
import { matchesUnsortedListing, searchQuery } from "../../../../packages/v1/source-control-github/src/server/gitHubPullRequestSearch.ts";
import { credential, harness, key, signal } from "./github-harness.ts";

test("assigned and mentions never widen to cross-repository search", () => {
  const item = { state: "open", author: { login: "viewer" }, hasTeamReviewRequest: true, reviewRequestLogins: ["viewer"] } as unknown as Parameters<typeof matchesUnsortedListing>[0];
  for (const involvement of ["assigned", "mentions"] as const) {
    assert.equal(searchQuery({ repositories: ["acme/web", "acme/api"], state: "all", involvement, viewer: "viewer" }), null);
    assert.equal(matchesUnsortedListing(item, { state: "all", involvement, viewer: "viewer" }), false);
  }
});

test("GitHub list sends review, checks and label search qualifiers", async () => {
  const h = harness((request) => {
    if (request.url === "https://api.github.com/user") return { body: { id: 123, login: "viewer" } };
    if (request.query.includes("PullRequestSearch")) return { body: { data: { search: { pageInfo: { hasNextPage: false, endCursor: null }, nodes: [] } } } };
    throw new Error("unexpected request");
  });
  try {
    const adapter = await makeGitHubAdapter(h.runtime);
    const input = { cwd: key.cwd, host: key.host, repository: key.repository, scopeId: "scope", state: "all", involvement: "all", limit: 20, review: "approved", checks: "passing", labels: ["needs review"] } as const;
    const page = await adapter.listPullRequests!(input, credential("synthetic"), signal());
    assert.deepEqual(page.serverFilteredFields, ["review", "checks", "labels"]);
    const query = String(h.requests.find((r) => r.query.includes("PullRequestSearch"))?.variables?.q);
    assert.match(query, /review:approved/);
    assert.match(query, /status:success/);
    assert.match(query, /label:"needs review"/);
  } finally { await h.runtime.dispose(); }
});

test("GitHub list sends pending checks as a search qualifier", async () => {
  const h = harness((request) => {
    if (request.url === "https://api.github.com/user") return { body: { id: 123, login: "viewer" } };
    if (request.query.includes("PullRequestSearch")) return { body: { data: { search: { pageInfo: { hasNextPage: false, endCursor: null }, nodes: [] } } } };
    throw new Error("unexpected request");
  });
  try {
    const adapter = await makeGitHubAdapter(h.runtime);
    const input = { cwd: key.cwd, host: key.host, repository: key.repository, scopeId: "scope", state: "all", involvement: "all", limit: 20, checks: "pending" } as const;
    await adapter.listPullRequests!(input, credential("synthetic"), signal());
    assert.match(String(h.requests.find((r) => r.query.includes("PullRequestSearch"))?.variables?.q), /status:pending/);
  } finally { await h.runtime.dispose(); }
});

test("GitHub list requires every selected label", async () => {
  const h = harness((request) => {
    if (request.url === "https://api.github.com/user") return { body: { id: 123, login: "viewer" } };
    if (request.query.includes("PullRequestSearch")) return { body: { data: { search: { pageInfo: { hasNextPage: false, endCursor: null }, nodes: [] } } } };
    throw new Error("unexpected request");
  });
  try {
    const adapter = await makeGitHubAdapter(h.runtime);
    const input = { cwd: key.cwd, host: key.host, repository: key.repository, scopeId: "scope", state: "all", involvement: "all", limit: 20, labels: ["bug", "needs review"] } as const;
    await adapter.listPullRequests!(input, credential("synthetic"), signal());
    const query = String(h.requests.find((r) => r.query.includes("PullRequestSearch"))?.variables?.q);
    assert.match(query, /label:"bug"/);
    assert.match(query, /label:"needs review"/);
  } finally { await h.runtime.dispose(); }
});

test("GitHub list scopes assigned and mentions involvement to the repository", async () => {
  const h = harness((request) => {
    if (request.url === "https://api.github.com/user") return { body: { id: 123, login: "viewer" } };
    if (request.query.includes("PullRequestSearch")) return { body: { data: { search: { pageInfo: { hasNextPage: false, endCursor: null }, nodes: [] } } } };
    throw new Error("unexpected request");
  });
  try {
    const adapter = await makeGitHubAdapter(h.runtime);
    for (const involvement of ["assigned", "mentions"] as const) {
      await adapter.listPullRequests!({ cwd: key.cwd, host: key.host, repository: key.repository, scopeId: "scope", state: "all", involvement, limit: 20 }, credential("synthetic"), signal());
      const query = String(h.requests.filter((r) => r.query.includes("PullRequestSearch")).at(-1)?.variables?.q);
      assert.match(query, new RegExp(`${involvement === "assigned" ? "assignee" : "mentions"}:@me`));
      assert.match(query, /repo:acme\/web/);
    }
  } finally { await h.runtime.dispose(); }
});
