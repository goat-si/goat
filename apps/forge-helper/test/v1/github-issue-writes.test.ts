import { strict as assert } from "node:assert";
import { test } from "node:test";
import { makeGitHubAdapter } from "../../src/drivers/github.ts";
import { credential, harness, key, signal } from "./github-harness.ts";

const caps = { viewerCanCreateIssues: true, viewerPermission: "WRITE", issue: { viewerCanUpdate: true, viewerCanUpdateMetadata: true, viewerCanClose: true, viewerCanReopen: true } };

test("the real GitHub adapter creates an issue once under the pinned non-replay context", async () => {
  const h = harness((request) => {
    if (request.query.includes("IssueWritePermissions")) return { body: { data: { repository: caps, viewer: { id: "viewer-1" } } } };
    if (request.method === "POST" && request.url.endsWith("/repos/acme/web/issues")) return { status: 201, body: { number: 8, html_url: "https://github.com/acme/web/issues/8", labels: [{ name: "bug" }], assignees: [{ login: "alice" }] } };
    throw new Error("unexpected request");
  });
  try {
    const adapter = await makeGitHubAdapter(h.runtime);
    const value = await adapter.writePullRequest!("issue.create", key, { title: "Bug", body: "Details", labels: ["bug"], assignees: ["alice"] }, credential("fixture"), signal());
    assert.deepEqual(value, { number: 8, url: "https://github.com/acme/web/issues/8" });
    const writes = h.requests.filter((request) => request.method === "POST" && !request.url.endsWith("/graphql"));
    assert.equal(writes.length, 1);
    assert.deepEqual(writes[0]?.body, { title: "Bug", body: "Details", labels: ["bug"], assignees: ["alice"] });
    assert.equal(h.noReplay.at(-1), true);
  } finally { await h.runtime.dispose(); }
});

test("the real adapter refuses an unpermitted issue comment before posting", async () => {
  const h = harness((request) => {
    if (request.query.includes("IssueWritePermissions")) return { body: { data: { repository: { ...caps, viewerPermission: "READ", issue: { ...caps.issue, viewerCanUpdate: false, viewerCanUpdateMetadata: false } }, viewer: { id: "viewer-1" } } } };
    throw new Error("unexpected request");
  });
  try {
    const adapter = await makeGitHubAdapter(h.runtime);
    await assert.rejects(adapter.writePullRequest!("issue.comment", key, { body: "hello" }, credential("fixture"), signal()));
    assert.equal(h.requests.filter((request) => !request.url.endsWith("/graphql")).length, 0);
  } finally { await h.runtime.dispose(); }
});

test("a GitHub App with no viewer role can create but cannot infer comment permission", async () => {
  const h = harness((request) => {
    if (request.query.includes("IssueWritePermissions")) return { body: { data: { repository: { ...caps, viewerPermission: null }, viewer: { id: "viewer-1" } } } };
    if (request.method === "POST" && request.url.endsWith("/repos/acme/web/issues")) return { status: 201, body: { number: 8, html_url: "https://github.com/acme/web/issues/8" } };
    throw new Error("unexpected request");
  });
  try {
    const adapter = await makeGitHubAdapter(h.runtime);
    assert.deepEqual(await adapter.writePullRequest!("issue.create", key, { title: "Bug", body: "Details" }, credential("fixture"), signal()), { number: 8, url: "https://github.com/acme/web/issues/8" });
    await assert.rejects(adapter.writePullRequest!("issue.comment", key, { body: "hello" }, credential("fixture"), signal()));
    assert.equal(h.requests.filter((request) => request.method === "POST" && !request.url.endsWith("/graphql")).length, 1);
  } finally { await h.runtime.dispose(); }
});

test("the real adapter refuses before writing when permissions cannot be read", async () => {
  const h = harness((request) => {
    if (request.query.includes("IssueWritePermissions")) return { status: 403, body: {} };
    throw new Error("unexpected request");
  });
  try {
    const adapter = await makeGitHubAdapter(h.runtime);
    await assert.rejects(adapter.writePullRequest!("issue.comment", key, { body: "hello" }, credential("fixture"), signal()));
    assert.equal(h.requests.filter((request) => !request.url.endsWith("/graphql")).length, 0);
  } finally { await h.runtime.dispose(); }
});

test("a failed issue comment response is unknown and never replayed by the real adapter", async () => {
  const h = harness((request) => {
    if (request.query.includes("IssueWritePermissions")) return { body: { data: { repository: caps, viewer: { id: "viewer-1" } } } };
    if (request.method === "GET" && request.url.endsWith("/repos/acme/web/issues/7")) return { body: { number: 7 } };
    if (request.method === "POST" && request.url.endsWith("/repos/acme/web/issues/7/comments")) return { status: 503, body: {} };
    throw new Error("unexpected request");
  });
  try {
    const adapter = await makeGitHubAdapter(h.runtime);
    await assert.rejects(adapter.writePullRequest!("issue.comment", key, { body: "hello" }, credential("fixture"), signal()));
    assert.equal(h.requests.filter((request) => request.method === "POST" && request.url.endsWith("/comments")).length, 1);
    assert.equal(h.noReplay.at(-1), true);
  } finally { await h.runtime.dispose(); }
});

test("the real adapter sends a single guarded issue state or edit PATCH", async () => {
  for (const [method, input, returned] of [
    ["issue.state", { state: "closed", stateReason: "not_planned" }, { number: 7, state: "closed", state_reason: "not_planned" }],
    ["issue.state", { state: "open", stateReason: "reopened" }, { number: 7, state: "open", state_reason: "reopened" }],
    ["issue.update", { title: "Updated", body: "Details" }, { number: 7, title: "Updated", body: "Details" }],
  ] as const) {
    const h = harness((request) => {
      if (request.query.includes("IssueWritePermissions")) return { body: { data: { repository: caps, viewer: { id: "viewer-1" } } } };
      if (request.method === "GET" && request.url.endsWith("/repos/acme/web/issues/7")) return { body: { number: 7 } };
      if (request.method === "PATCH" && request.url.endsWith("/repos/acme/web/issues/7")) return { body: returned };
      throw new Error("unexpected request");
    });
    try {
      const adapter = await makeGitHubAdapter(h.runtime);
      assert.deepEqual(await adapter.writePullRequest!(method, key, input, credential("fixture"), signal()), {});
      assert.equal(h.requests.filter((request) => request.method === "PATCH").length, 1);
      assert.equal(h.noReplay.at(-1), true);
    } finally { await h.runtime.dispose(); }
  }
});
