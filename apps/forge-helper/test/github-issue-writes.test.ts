import { strict as assert } from "node:assert";
import { test } from "node:test";
import * as Effect from "effect/Effect";
import { writeGitHubIssue } from "../src/drivers/github-issue-writes.ts";
import { parseIssueCapabilities, parseIssueCandidates } from "../src/drivers/github-issue-validation.ts";
import { isMutationMethod, parseWriteRequest } from "../src/pr-writes.ts";

const context = { host: "github.com", repository: "owner/repo" };
const response = (value: unknown, status = 200) => ({ status, body: JSON.stringify(value), headers: {}, truncated: false, invalidUtf8: false });
const permission = () => Effect.succeed(true);

test("issue helper methods are closed, GitHub-only and bounded", () => {
  const base = { cwd: "/repo", host: "github.com", repository: "owner/repo", number: 12, credential: { provider: "github", origin: "https://github.com", account: null, sourceFingerprint: "fixture", value: "fixture" } };
  assert.equal(parseWriteRequest("issue.comment", { ...base, body: "hello" }).input.body, "hello");
  assert.throws(() => parseWriteRequest("issue.comment", { ...base, body: "hello", extra: true }));
  assert.throws(() => parseWriteRequest("issue.comment", { ...base, body: " ".repeat(2) }));
  assert.throws(() => parseWriteRequest("issue.comment", { ...base, body: "x".repeat(65537) }));
  assert.throws(() => parseWriteRequest("issue.create", { ...base, title: " ", body: "" }));
  assert.throws(() => parseWriteRequest("issue.state", { ...base, state: "open", stateReason: "not_planned" }));
  assert.throws(() => parseWriteRequest("issue.comment", { ...base, credential: { ...base.credential, provider: "gitlab" }, body: "hello" }));
  assert.equal(isMutationMethod("issue.capabilities"), false);
  assert.equal(isMutationMethod("issue.candidates"), false);
  assert.equal(isMutationMethod("issue.comment"), true);
});

test("issue permissions and candidate pages fail closed when malformed", () => {
  const repository = { viewerCanCreateIssues: true, viewerPermission: "WRITE", issue: { viewerCanUpdate: true, viewerCanUpdateMetadata: true, viewerCanClose: true, viewerCanReopen: false } };
  const viewer = { id: "viewer-1" };
  assert.deepEqual(parseIssueCapabilities({ repository, viewer }), { accountId: "viewer-1", create: true, comment: true, update: true, close: true, reopen: false, metadata: true });
  assert.deepEqual(parseIssueCapabilities({ repository: { ...repository, viewerPermission: "READ", viewerCanCreateIssues: false, issue: { ...repository.issue, viewerCanUpdate: false, viewerCanUpdateMetadata: false } }, viewer }), { accountId: "viewer-1", create: false, comment: false, update: false, close: true, reopen: false, metadata: false });
  assert.throws(() => parseIssueCapabilities({ repository: { ...repository, issue: {} }, viewer }));
  assert.throws(() => parseIssueCapabilities({ repository: { ...repository, viewerPermission: "FUTURE_ROLE" }, viewer }));
  assert.throws(() => parseIssueCapabilities({ repository, viewer: null }));
  const page = { nodes: [{ name: "bug" }], pageInfo: { hasNextPage: false } };
  const users = { nodes: [{ login: "alice" }], pageInfo: { hasNextPage: true } };
  assert.deepEqual(parseIssueCandidates({ repository: { labels: page, assignableUsers: users } }), { labels: ["bug"], assignees: ["alice"], truncated: true });
  assert.throws(() => parseIssueCandidates({ repository: { labels: { ...page, nodes: [{ name: "bug" }, { name: "BUG" }] }, assignableUsers: users } }));
});

test("GitHub App permissions admit scoped operations without inventing a repository role", () => {
  const viewer = { id: "app-viewer" };
  const repository = { viewerCanCreateIssues: true, viewerPermission: null, issue: { viewerCanUpdate: true, viewerCanUpdateMetadata: true, viewerCanClose: true, viewerCanReopen: false } };
  assert.deepEqual(parseIssueCapabilities({ repository, viewer }), { accountId: "app-viewer", create: true, comment: false, update: true, close: true, reopen: false, metadata: true });
  assert.deepEqual(parseIssueCapabilities({ repository: { ...repository, viewerCanCreateIssues: false, issue: { viewerCanUpdate: false, viewerCanUpdateMetadata: null, viewerCanClose: false, viewerCanReopen: false } }, viewer }), { accountId: "app-viewer", create: false, comment: false, update: false, close: false, reopen: false, metadata: false });
});

test("creates an issue once with bounded requested metadata", async () => {
  const calls: Array<{ method?: string; path: string; body?: unknown }> = [];
  const rest = (input: { method?: string; path: string; body?: unknown }) => {
    calls.push(input);
    return Effect.succeed(response({ number: 12, html_url: "https://github.com/owner/repo/issues/12", labels: [{ name: "bug" }], assignees: [{ login: "alice" }] }, 201));
  };
  assert.deepEqual(await Effect.runPromise(writeGitHubIssue(rest, context, { kind: "create", title: "A bug", body: "details", labels: ["bug"], assignees: ["alice"] }, permission)), { number: 12, url: "https://github.com/owner/repo/issues/12" });
  assert.deepEqual(calls, [{ host: "github.com", operation: "issueCreate", method: "POST", path: "repos/owner/repo/issues", body: { title: "A bug", body: "details", labels: ["bug"], assignees: ["alice"] } }]);
});

test("comments and closes only a verified issue", async () => {
  for (const input of [{ kind: "comment" as const, number: 12, body: "hello" }, { kind: "state" as const, number: 12, state: "closed" as const, stateReason: "not_planned" as const }]) {
    const calls: Array<{ method?: string; path: string }> = [];
    const rest = (request: { method?: string; path: string }) => {
      calls.push(request);
      return Effect.succeed(response(request.method === "GET" ? { number: 12 } : input.kind === "comment" ? { id: 22 } : { number: 12, state: "closed", state_reason: "not_planned" }, request.method === "POST" ? 201 : 200));
    };
    await Effect.runPromise(writeGitHubIssue(rest, context, input, permission));
    assert.equal(calls.length, 2);
    assert.equal(calls[0]?.method, "GET");
    assert.equal(calls[1]?.method, input.kind === "comment" ? "POST" : "PATCH");
  }
});

test("accepts a GitHub comment id above the signed 32-bit range", async () => {
  const rest = (request: { method?: string }) => Effect.succeed(response(request.method === "GET" ? { number: 12 } : { id: 3_000_000_001 }, request.method === "GET" ? 200 : 201));
  assert.deepEqual(await Effect.runPromise(writeGitHubIssue(rest, context, { kind: "comment", number: 12, body: "hello" }, permission)), {});
});

test("refuses denied permissions, malformed input and pull requests before writes", async () => {
  let writes = 0;
  const rest = (request: { method?: string }) => {
    if (request.method !== "GET") writes++;
    return Effect.succeed(response({ number: 12, pull_request: {} }));
  };
  const action = { kind: "comment" as const, number: 12, body: "hello" };
  await assert.rejects(Effect.runPromise(writeGitHubIssue(rest, context, action, () => Effect.succeed(false))));
  await assert.rejects(Effect.runPromise(writeGitHubIssue(rest, context, action, permission)));
  await assert.rejects(Effect.runPromise(writeGitHubIssue(rest, { ...context, repository: "../else" }, action, permission)));
  await assert.rejects(Effect.runPromise(writeGitHubIssue(rest, context, { ...action, body: "" }, permission)));
  assert.equal(writes, 0);
});

test("ambiguous mutation response is unknown and is never replayed", async () => {
  let writes = 0;
  const rest = (request: { method?: string }) => request.method === "GET" ? Effect.succeed(response({ number: 12 })) : (writes++, Effect.fail("connection lost"));
  await assert.rejects(Effect.runPromise(writeGitHubIssue(rest, context, { kind: "comment", number: 12, body: "hello" }, permission)), /unknown/);
  assert.equal(writes, 1);
});

test("does not claim an edit or metadata was applied when GitHub returns different values", async () => {
  for (const input of [{ kind: "update" as const, number: 12, title: "new" }, { kind: "update" as const, number: 12, labels: ["bug"] }]) {
    let writes = 0;
    const rest = (request: { method?: string }) => {
      if (request.method === "GET") return Effect.succeed(response({ number: 12 }));
      writes++;
      return Effect.succeed(response({ number: 12, title: "old", labels: [] }));
    };
    await assert.rejects(Effect.runPromise(writeGitHubIssue(rest, context, input, permission)), /unknown/);
    assert.equal(writes, 1);
  }
});

test("accepts GitHub's null body when an issue description is cleared", async () => {
  const rest = (request: { method?: string }) => Effect.succeed(response(request.method === "GET" ? { number: 12 } : { number: 12, body: null }));
  assert.deepEqual(await Effect.runPromise(writeGitHubIssue(rest, context, { kind: "update", number: 12, body: "" }, permission)), {});
});
