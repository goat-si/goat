import assert from "node:assert/strict";
import { test } from "node:test";
import { createServer } from "../src/server.ts";
const issue = { host: "github.com", repository: "acme/web", number: 7, url: "https://github.com/acme/web/issues/7", title: "Example", state: "open" as const, stateReason: null, body: "Hello", commentCount: 0, author: null, labels: [], assignees: [] };
test("issue.get validates identity and closed response before returning it", async () => {
  const replies: Array<Record<string, unknown>> = []; let current: unknown = issue;
  const server = createServer({ makeDriver: () => ({ getPullRequest: async () => { throw Error("unexpected"); }, getIssue: async () => current as typeof issue }), write: (line, done) => { replies.push(JSON.parse(line)); done(); }, diagnostic: () => {}, exit: () => {} });
  const tick = () => new Promise<void>((resolve) => setImmediate(resolve));
  server.handleLine(JSON.stringify({ id: 1, method: "initialize", params: { protocol: 1, driver: "fake" } })); await tick();
  const params = { cwd: "/repo", host: "github.com", repository: "acme/web", number: 7, credential: { provider: "github", origin: "https://github.com", account: null, sourceFingerprint: "fixture", value: "fixture-token" } };
  server.handleLine(JSON.stringify({ id: 2, method: "issue.get", params })); await tick();
  assert.deepEqual(replies.find((v) => v.id === 2)?.result, issue);
  current = { ...issue, url: "https://evil.example/acme/web/issues/7" };
  server.handleLine(JSON.stringify({ id: 3, method: "issue.get", params })); await tick();
  assert.equal((replies.find((v) => v.id === 3)?.error as { code: string }).code, "transport");
  await server.close();
});

test("issue pages reject invalid input and foreign response identities", async () => {
  const replies: Array<Record<string, unknown>> = [];
  const { body: _body, ...issueRow } = issue;
  const server = createServer({ makeDriver: () => ({ getPullRequest: async () => { throw Error("unexpected"); }, getIssueComments: async () => ({ items: [{ id: 1, url: "https://evil.example/acme/web/issues/7#issuecomment-1", body: "oops", createdAt: "2026-12-01T00:00:00Z", author: null }], hasOlder: true, page: 2 }), searchIssues: async () => ({ items: [{ ...issueRow, repository: "other/repo", updatedAt: "2026-12-01T00:00:00Z" }], hasMore: false, incomplete: false }) }), write: (line, done) => { replies.push(JSON.parse(line)); done(); }, diagnostic: () => {}, exit: () => {} });
  const tick = () => new Promise<void>((resolve) => setImmediate(resolve));
  server.handleLine(JSON.stringify({ id: 1, method: "initialize", params: { protocol: 1, driver: "fake" } })); await tick();
  const base = { cwd: "/repo", host: "github.com", repository: "acme/web", number: 7, credential: { provider: "github", origin: "https://github.com", account: null, sourceFingerprint: "fixture", value: "fixture-token" } };
  server.handleLine(JSON.stringify({ id: 2, method: "issue.comments", params: { ...base, page: 2 } }));
  server.handleLine(JSON.stringify({ id: 3, method: "issue.search", params: { ...base, page: 1, state: "open", query: "cache", labels: [], assignedToMe: false } }));
  server.handleLine(JSON.stringify({ id: 4, method: "issue.search", params: { ...base, page: 1, state: "open", query: "cache\u0000", labels: [], assignedToMe: false } }));
  await tick(); await tick();
  for (const id of [2, 3]) assert.equal((replies.find((v) => v.id === id)?.error as { code: string }).code, "transport");
  assert.equal((replies.find((v) => v.id === 4)?.error as { code: string }).code, "bad_request");
  await server.close();
});

test("issue re-check accepts only a bounded account-pinned viewer search", async () => {
  const replies: Array<Record<string, unknown>> = []; const requests: unknown[] = [];
  const { body: _body, ...issueRow } = issue;
  const server = createServer({ makeDriver: () => ({ getPullRequest: async () => { throw Error("unexpected"); }, searchIssues: async (input) => { requests.push(input); return { items: [{ ...issueRow, state: "closed" as const, updatedAt: "2026-12-08T12:01:00Z" }], hasMore: false, incomplete: false }; } }), write: (line, done) => { replies.push(JSON.parse(line)); done(); }, diagnostic: () => {}, exit: () => {} });
  const tick = () => new Promise<void>((resolve) => setImmediate(resolve));
  server.handleLine(JSON.stringify({ id: 1, method: "initialize", params: { protocol: 1, driver: "fake" } })); await tick();
  const params = { cwd: "/repo", host: "github.com", repository: "acme/web", number: 7, credential: { provider: "github", origin: "https://github.com", account: null, sourceFingerprint: "fixture", value: "fixture-token" }, page: 1, state: "open", query: "", labels: [], assignedToMe: false, createdSince: "2026-12-08T12:00:00Z", expectedAccountId: "viewer-1" };
  server.handleLine(JSON.stringify({ id: 2, method: "issue.search", params }));
  server.handleLine(JSON.stringify({ id: 3, method: "issue.search", params: { ...params, createdSince: "2026-12-08T12:00:00Z repo:evil/repo" } }));
  server.handleLine(JSON.stringify({ id: 4, method: "issue.search", params: { ...params, page: 2 } }));
  server.handleLine(JSON.stringify({ id: 5, method: "issue.search", params: { ...params, expectedAccountId: "" } }));
  await tick(); await tick();
  assert.equal((replies.find((reply) => reply.id === 2)?.result as { items: Array<{ state: string }> }).items[0]?.state, "closed");
  for (const id of [3, 4, 5]) assert.equal((replies.find((reply) => reply.id === id)?.error as { code: string }).code, "bad_request");
  assert.equal(requests.length, 1);
  await server.close();
});
