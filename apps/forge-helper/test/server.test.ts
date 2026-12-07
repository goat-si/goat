import assert from "node:assert/strict";
import { once } from "node:events";
import { spawn } from "node:child_process";
import { cpSync, mkdirSync, mkdtempSync, rmSync, symlinkSync } from "node:fs";
import { homedir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { fileURLToPath, pathToFileURL } from "node:url";
import type { PullRequestSummary } from "@goat2/contracts-rs";

import { FakeForgeDriver } from "../src/fake.ts";
import { createFramer } from "../src/framer.ts";
import { MAX_FRAME_LENGTH, type ForgeDriver } from "../src/protocol.ts";
import { createServer, type ServerOptions } from "../src/server.ts";
import { parseFakeOptions } from "../src/validation.ts";
import { listScopeHash } from "../src/list-cursor.ts";

const summary: PullRequestSummary = {
  host: "github.com", repository: "org/repo", number: 7, url: "https://github.com/org/repo/pull/7",
  state: "open", title: "hello\u2028world", headBranch: "feature", baseBranch: "main", isDraft: false,
  updatedAt: null, syncedAt: "2026-11-29T00:00:00Z",
  author: { login: "person", name: "Person", avatarUrl: null },
};
const second: PullRequestSummary = { ...summary, host: "git.example", number: 8, title: "second" };
const key = { cwd: "/work/repo", host: summary.host, repository: summary.repository, number: summary.number };
const init = { protocol: 1, driver: "fake" };

test("repository list returns its scoped page and rejects unknown inputs", async () => {
  const page = { scopeId: "scope", host: summary.host, repository: summary.repository, items: [summary], truncated: false, continues: false };
  const driver = { getPullRequest: async () => summary, listPullRequests: async () => page };
  const h = harness({ makeDriver: () => driver });
  h.request(1, "initialize", init);
  await h.waitFor(1);
  const input = { cwd: key.cwd, host: key.host, repository: key.repository, state: "all", involvement: "all", limit: 20, scopeId: "scope" };
  h.request(2, "pr.list", input);
  assert.deepEqual((await h.waitFor(2)).result, page);
  h.request(3, "pr.list", { ...input, extra: true });
  assert.equal(((await h.waitFor(3)).error as { code: string }).code, "bad_request");
  await h.server.close();
});

test("repository list refuses cursors from other author and draft scopes", async () => {
  const page = { scopeId: "scope", host: summary.host, repository: summary.repository, items: [summary], truncated: false, continues: false };
  const h = harness({ makeDriver: () => ({ getPullRequest: async () => summary, listPullRequests: async () => page }) });
  h.request(1, "initialize", init); await h.waitFor(1);
  const input = { cwd: key.cwd, host: key.host, repository: key.repository, state: "all" as const, involvement: "all" as const, limit: 20, scopeId: "scope", author: "alice", draft: false };
  const cursor = { updatedBefore: "2026-01-01T00:00:00Z", delivered: 1, scopeHash: listScopeHash(input) };
  h.request(2, "pr.list", { ...input, author: "bob", cursor });
  assert.equal(((await h.waitFor(2)).error as { code: string }).code, "bad_request");
  h.request(3, "pr.list", { ...input, draft: true, cursor });
  assert.equal(((await h.waitFor(3)).error as { code: string }).code, "bad_request");
  h.request(4, "pr.list", { ...input, author: "bad--login" });
  assert.equal(((await h.waitFor(4)).error as { code: string }).code, "bad_request");
  await h.server.close();
});

test("repository list rejects unsafe labels and mismatched advanced filter cursors", async () => {
  const page = { scopeId: "scope", host: summary.host, repository: summary.repository, items: [], truncated: false, continues: false };
  const h = harness({ makeDriver: () => ({ getPullRequest: async () => summary, listPullRequests: async () => page }) });
  h.request(1, "initialize", init); await h.waitFor(1);
  const input = { cwd: key.cwd, host: key.host, repository: key.repository, state: "all" as const, involvement: "all" as const, limit: 20, scopeId: "scope", review: "approved" as const, checks: "passing" as const, labels: ["needs review"] };
  const cursor = { updatedBefore: "2026-01-01T00:00:00Z", delivered: 1, scopeHash: listScopeHash(input) };
  h.request(2, "pr.list", { ...input, labels: ["other"], cursor });
  assert.equal(((await h.waitFor(2)).error as { code: string }).code, "bad_request");
  h.request(3, "pr.list", { ...input, labels: ['bug" is:open'] });
  assert.equal(((await h.waitFor(3)).error as { code: string }).code, "bad_request");
  h.request(4, "pr.list", { ...input, labels: ["a".repeat(101)] });
  assert.equal(((await h.waitFor(4)).error as { code: string }).code, "bad_request");
  h.request(5, "pr.list", { ...input, review: "unknown" });
  assert.equal(((await h.waitFor(5)).error as { code: string }).code, "bad_request");
  h.request(6, "pr.list", { ...input, checks: "unknown" });
  assert.equal(((await h.waitFor(6)).error as { code: string }).code, "bad_request");
  h.request(7, "pr.list", { ...input, labels: [] });
  assert.equal(((await h.waitFor(7)).error as { code: string }).code, "bad_request");
  h.request(8, "pr.list", { ...input, labels: Array(11).fill("bug") });
  assert.equal(((await h.waitFor(8)).error as { code: string }).code, "bad_request");
  h.request(9, "pr.list", { ...input, labels: ["bug\u2028is:open"] });
  assert.equal(((await h.waitFor(9)).error as { code: string }).code, "bad_request");
  h.request(10, "pr.list", { ...input, labels: ["bug", "needs review"] });
  assert.deepEqual((await h.waitFor(10)).result, page);
  h.request(11, "pr.list", { ...input, labels: ["bug\\is:open"] });
  assert.equal(((await h.waitFor(11)).error as { code: string }).code, "bad_request");
  await h.server.close();
});

test("repository list accepts only provider-applied requested filter markers", async () => {
  let fields = ["labels"];
  const page = { scopeId: "scope", host: summary.host, repository: summary.repository, items: [], truncated: false, continues: false };
  const h = harness({ makeDriver: () => ({ getPullRequest: async () => summary, listPullRequests: async () => ({ ...page, serverFilteredFields: fields }) }) });
  h.request(1, "initialize", init); await h.waitFor(1);
  const credential = { provider: "github", origin: "https://github.com", account: "alice", sourceFingerprint: "opaque", value: "synthetic" };
  const input = { cwd: key.cwd, host: key.host, repository: key.repository, state: "all", involvement: "all", limit: 20, scopeId: "scope", labels: ["bug"], credential };
  h.request(2, "pr.list", input);
  assert.deepEqual((await h.waitFor(2)).result, { ...page, serverFilteredFields: ["labels"] });
  fields = ["checks"];
  h.request(3, "pr.list", input);
  assert.equal(((await h.waitFor(3)).error as { code: string }).code, "transport");
  fields = ["labels", "labels"];
  h.request(4, "pr.list", input);
  assert.equal(((await h.waitFor(4)).error as { code: string }).code, "transport");
  fields = ["labels"];
  h.request(5, "pr.list", { ...input, credential: { ...credential, provider: "forgejo" } });
  assert.equal(((await h.waitFor(5)).error as { code: string }).code, "transport");
  await h.server.close();
});

test("repository list trims the final encoded frame and advances only over delivered rows", async () => {
  const updatedAt = "2026-11-29T00:00:00Z";
  const items = [7, 8].map((number) => ({ ...summary, number, updatedAt, title: '한"'.repeat(140_000) }));
  const page = { scopeId: "scope", host: summary.host, repository: summary.repository, items, truncated: false, continues: false };
  const h = harness({ makeDriver: () => ({ getPullRequest: async () => summary, listPullRequests: async () => page }) });
  h.request(1, "initialize", init);
  await h.waitFor(1);
  h.request(2, "pr.list", { cwd: key.cwd, host: key.host, repository: key.repository, state: "all", involvement: "all", limit: 20, scopeId: "scope" });
  const frame = await h.waitFor(2);
  assert.ok(Buffer.byteLength(JSON.stringify(frame)) <= MAX_FRAME_LENGTH);
  const result = frame.result as { items: typeof items; continues: boolean; truncated: boolean; nextCursor: { seenAt: number[]; delivered: number } };
  assert.equal(result.items.length, 1);
  assert.equal(result.continues, true);
  assert.equal(result.truncated, true);
  assert.deepEqual(result.nextCursor.seenAt, [7]);
  assert.equal(result.nextCursor.delivered, 1);
  await h.server.close();
});

test("trimmed tied pages retain incoming identities and quota pauses", async () => {
  const updatedAt = "2026-11-29T00:00:00Z";
  const items = [8, 9].map((number) => ({ ...summary, number, updatedAt, title: '한"'.repeat(140_000) }));
  const input = { cwd: key.cwd, host: key.host, repository: key.repository, state: "all" as const, involvement: "all" as const, limit: 20, scopeId: "scope" };
  const cursor = { updatedBefore: updatedAt, delivered: 1, seenAt: [7], resumeAfter: "full-page-position", scopeHash: listScopeHash(input) };
  const credential = { provider: "github", origin: "https://github.com", account: "alice", sourceFingerprint: "opaque", value: "CANARY-private-token" };
  const until = Date.now() + 60_000;
  const h = harness({ makeDriver: () => ({ getPullRequest: async () => summary,
    listPullRequests: async () => ({ scopeId: input.scopeId, host: input.host, repository: input.repository, items, truncated: false, continues: false }),
    pauseUpdates: async () => [{ mechanism: "rate-limit-backoff", until }] }) });
  h.request(1, "initialize", init); await h.waitFor(1);
  h.request(2, "pr.list", { ...input, cursor, credential });
  const frame = await h.waitFor(2);
  assert.ok(Buffer.byteLength(JSON.stringify(frame)) <= MAX_FRAME_LENGTH);
  assert.equal((frame.pauses as unknown[]).length, 1);
  const result = frame.result as { items: typeof items; nextCursor: { seenAt: number[]; delivered: number; resumeAfter?: string } };
  assert.deepEqual(result.items.map((item) => item.number), [8]);
  assert.deepEqual(result.nextCursor.seenAt, [7, 8]);
  assert.equal(result.nextCursor.delivered, 2);
  assert.equal(result.nextCursor.resumeAfter, undefined);
  assert.doesNotMatch(JSON.stringify(frame), /CANARY-private-token/);
  h.request(3, "pr.list", { ...input, query: "different", cursor, credential });
  assert.equal(((await h.waitFor(3)).error as { code: string }).code, "bad_request");
  await h.server.close();
});

test("repository list refuses malformed cursors and leaked credentials in results", async () => {
  let leak = false;
  const credential = { provider: "github", origin: "https://github.com", account: "alice", sourceFingerprint: "opaque", value: "CANARY-private-token" };
  const input = { cwd: key.cwd, host: key.host, repository: key.repository, state: "all", involvement: "all", limit: 20, scopeId: "scope", credential };
  const h = harness({ makeDriver: () => ({ getPullRequest: async () => summary, listPullRequests: async () => ({ scopeId: "scope", host: key.host, repository: key.repository, items: leak ? [{ ...summary, title: credential.value }] : [], truncated: true, continues: true, nextCursor: { scopeHash: "invalid" } }) as never }) });
  h.request(1, "initialize", init); await h.waitFor(1);
  h.request(2, "pr.list", input);
  assert.equal(((await h.waitFor(2)).error as { code: string }).code, "transport");
  leak = true;
  h.request(3, "pr.list", input);
  assert.equal(((await h.waitFor(3)).error as { code: string }).code, "transport");
  assert.doesNotMatch(JSON.stringify(h.lines), /CANARY-private-token/);
  await h.server.close();
});

test("repository list rejects an impossible cursor date before driver dispatch", async () => {
  const input = { cwd: key.cwd, host: key.host, repository: key.repository, state: "all" as const, involvement: "all" as const, limit: 20, scopeId: "scope" };
  let calls = 0;
  const h = harness({ makeDriver: () => ({ getPullRequest: async () => summary, listPullRequests: async () => { calls++; return { scopeId: "scope", host: key.host, repository: key.repository, items: [], truncated: false, continues: false }; } }) });
  h.request(1, "initialize", init); await h.waitFor(1);
  h.request(2, "pr.list", { ...input, cursor: { updatedBefore: "2026-02-30T00:00:00Z", delivered: 1, scopeHash: listScopeHash(input) } });
  assert.equal(((await h.waitFor(2)).error as { code: string }).code, "bad_request");
  assert.equal(calls, 0);
  await h.server.close();
});

test("size-trimmed tied pages deliver each row once across successive reads", async () => {
  const updatedAt = "2026-11-29T00:00:00Z";
  const items = [1, 2, 3, 4].map((number) => ({ ...summary, number, updatedAt, title: '한"'.repeat(140_000) }));
  const input = { cwd: key.cwd, host: key.host, repository: key.repository, state: "all", involvement: "all", limit: 20, scopeId: "scope" };
  const h = harness({ makeDriver: () => ({ getPullRequest: async () => summary, listPullRequests: async (request) => ({ scopeId: "scope", host: key.host, repository: key.repository, items: items.filter((item) => !request.cursor?.seenAt?.includes(item.number)), truncated: false, continues: false }) }) });
  h.request(1, "initialize", init); await h.waitFor(1);
  const delivered: number[] = [];
  let cursor: unknown;
  for (let id = 2; id <= 5; id += 1) {
    h.request(id, "pr.list", { ...input, ...(cursor === undefined ? {} : { cursor }) });
    const frame = await h.waitFor(id);
    assert.ok(Buffer.byteLength(JSON.stringify(frame)) <= MAX_FRAME_LENGTH);
    const page = frame.result as { items: typeof items; nextCursor?: unknown };
    delivered.push(...page.items.map((item) => item.number));
    cursor = page.nextCursor;
  }
  assert.deepEqual(delivered, [1, 2, 3, 4]);
  assert.equal(cursor, undefined);
  await h.server.close();
});

test("an individually oversized list item returns payload_too_large", async () => {
  const page = { scopeId: "scope", host: key.host, repository: key.repository, items: [{ ...summary, updatedAt: "2026-11-29T00:00:00Z", title: "한".repeat(400_000) }], truncated: false, continues: false };
  const h = harness({ makeDriver: () => ({ getPullRequest: async () => summary, listPullRequests: async () => page }) });
  h.request(1, "initialize", init); await h.waitFor(1);
  h.request(2, "pr.list", { cwd: key.cwd, host: key.host, repository: key.repository, state: "all", involvement: "all", limit: 20, scopeId: "scope" });
  assert.equal(((await h.waitFor(2)).error as { code: string }).code, "payload_too_large");
  await h.server.close();
});

function harness(extra: Partial<ServerOptions> = {}) {
  const lines: Array<Record<string, unknown>> = [];
  const diagnostics: string[] = [];
  const exits: number[] = [];
  const server = createServer({
    write: (line, done) => { lines.push(JSON.parse(line) as Record<string, unknown>); done(); },
    diagnostic: (message) => diagnostics.push(message),
    exit: (code) => exits.push(code),
    makeDriver: (name, seed) => name === "fake" ? new FakeForgeDriver(parseFakeOptions(seed)) : undefined,
    ...extra,
  });
  const request = (id: number, method: string, params?: unknown) => server.handleLine(JSON.stringify({ id, method, params }));
  const waitFor = async (id: number) => {
    for (let i = 0; i < 100; i += 1) {
      const found = lines.find((line) => line.id === id);
      if (found !== undefined) return found;
      await new Promise((resolve) => setTimeout(resolve, 2));
    }
    assert.fail(`timed out waiting for ${id}`);
  };
  return { server, request, lines, diagnostics, exits, waitFor };
}

test("initialization, fake records, missing PR, scripted failure and call count", async () => {
  let fake: FakeForgeDriver | undefined;
  const h = harness({ makeDriver: (name, seed) => { if (name !== "fake") return undefined; fake = new FakeForgeDriver(parseFakeOptions(seed)); return fake; } });
  h.request(1, "pr.get", key);
  assert.deepEqual((await h.waitFor(1)).error, { code: "bad_request", message: "Invalid request" });
  h.request(2, "initialize", { ...init, fake: { pullRequests: [summary, second], failures: ["transport"] } });
  assert.deepEqual((await h.waitFor(2)).result, init);
  h.request(3, "pr.get", key);
  assert.deepEqual((await h.waitFor(3)).error, { code: "transport", message: "Forge request failed" });
  h.request(4, "pr.get", key);
  assert.deepEqual((await h.waitFor(4)).result, summary);
  h.request(5, "pr.get", { ...key, host: second.host, number: second.number });
  assert.deepEqual((await h.waitFor(5)).result, second);
  h.request(6, "pr.get", { ...key, number: 99 });
  assert.deepEqual((await h.waitFor(6)).error, { code: "not_found", message: "Pull request not found" });
  assert.equal(fake?.callCount, 4);
  h.request(7, "initialize", init);
  assert.equal(((await h.waitFor(7)).error as { code: string }).code, "bad_request");
  await h.server.close();
});

test("the fake clones records on insertion and return and supports further scripting", async () => {
  const input = structuredClone(summary);
  const fake = new FakeForgeDriver();
  fake.setPullRequest(input);
  input.author!.login = "mutated input";
  const first = await fake.getPullRequest(key);
  first.author!.login = "mutated result";
  assert.equal((await fake.getPullRequest(key)).author?.login, "person");
  fake.queueFailure("transport");
  await assert.rejects(fake.getPullRequest(key), { code: "transport" });
  assert.equal((await fake.getPullRequest(key)).author?.login, "person");
  assert.equal(fake.callCount, 4);
});

test("bad inputs, production selection and exceptions never reflect secrets", async () => {
  const h = harness({ makeDriver: (name, seed) => { if (name !== "fake") return undefined; parseFakeOptions(seed); return { getPullRequest: async () => { throw new Error("secret-upstream-token"); } }; } });
  h.server.handleLine("secret-malformed-token {");
  h.server.handleLine(JSON.stringify({ id: "secret-id", method: "pr.get" }));
  h.server.handleLine(JSON.stringify({ id: 1, method: 42 }));
  h.request(2, "initialize", { protocol: 2, driver: "fake" });
  h.request(3, "initialize", { protocol: 1, driver: "secret-driver" });
  h.request(4, "initialize", { ...init, fake: { failures: ["secret-failure"] } });
  h.request(5, "initialize", init);
  h.request(6, "pr.get", { ...key, number: 0 });
  h.request(7, "secret-method", {});
  h.request(8, "pr.get", key);
  for (const id of [1, 2, 4, 6, 7]) assert.equal(((await h.waitFor(id)).error as { code: string }).code, "bad_request");
  assert.equal(((await h.waitFor(3)).error as { code: string }).code, "unavailable");
  assert.equal(((await h.waitFor(8)).error as { code: string }).code, "transport");
  assert.equal(h.diagnostics.length, 2);
  assert.doesNotMatch(JSON.stringify([h.lines, h.diagnostics]), /secret/);
  await h.server.close();
});

test("concurrent requests complete out of order; shutdown waits and rejects later frames", async () => {
  const resolves = new Map<number, (value: PullRequestSummary) => void>();
  const driver: ForgeDriver = {
    getPullRequest: (request) => new Promise((resolve) => resolves.set(request.number, resolve)),
  };
  let inputStopped = false;
  const h = harness({ makeDriver: () => driver, stopInput: () => { inputStopped = true; } });
  h.request(1, "initialize", init);
  await h.waitFor(1);
  h.request(2, "pr.get", key);
  h.request(3, "pr.get", { ...key, number: 8 });
  assert.equal(resolves.size, 2);
  h.request(4, "shutdown", {});
  h.request(5, "pr.get", key);
  assert.equal(inputStopped, true);
  const expectedSecond = { ...summary, number: 8, title: "second" };
  resolves.get(8)!(expectedSecond);
  assert.deepEqual((await h.waitFor(3)).result, expectedSecond);
  assert.deepEqual((await h.waitFor(5)).error, { code: "bad_request", message: "Invalid request" });
  assert.equal(h.lines.some((line) => line.id === 4), false);
  resolves.get(7)!(summary);
  assert.deepEqual((await h.waitFor(2)).result, summary);
  assert.deepEqual((await h.waitFor(4)).result, {});
  assert.deepEqual(h.lines.map((line) => line.id), [1, 5, 3, 2, 4]);
  assert.deepEqual(h.exits, [0]);
});

test("shutdown deadline answers a stalled request once and ignores its late result", async () => {
  let finish: (value: PullRequestSummary) => void = () => assert.fail("driver was not called");
  const h = harness({
    makeDriver: () => ({ getPullRequest: () => new Promise((resolve) => { finish = resolve; }) }),
    shutdownGraceMs: 5,
  });
  h.request(1, "initialize", init);
  await h.waitFor(1);
  h.request(2, "pr.get", key);
  h.request(3, "shutdown");
  assert.deepEqual((await h.waitFor(2)).error, { code: "transport", message: "Forge request failed" });
  await h.waitFor(3);
  finish(summary);
  await new Promise((resolve) => setImmediate(resolve));
  assert.equal(h.lines.filter((line) => line.id === 2).length, 1);
  assert.deepEqual(h.exits, [0]);
});

test("shutdown waits for each response to flush before exiting", async () => {
  const writes: Array<{ frame: Record<string, unknown>; flush: () => void }> = [];
  const exits: number[] = [];
  const server = createServer({
    write: (line, flush) => { writes.push({ frame: JSON.parse(line) as Record<string, unknown>, flush }); },
    diagnostic: () => assert.fail("unexpected diagnostic"),
    exit: (code) => exits.push(code),
    makeDriver: (name, seed) => name === "fake" ? new FakeForgeDriver(parseFakeOptions(seed)) : undefined,
  });
  server.handleLine(JSON.stringify({ id: 1, method: "initialize", params: { ...init, fake: { pullRequests: [summary] } } }));
  await new Promise((resolve) => setImmediate(resolve));
  writes[0]!.flush();
  server.handleLine(JSON.stringify({ id: 2, method: "pr.get", params: key }));
  server.handleLine(JSON.stringify({ id: 3, method: "shutdown" }));
  await new Promise((resolve) => setImmediate(resolve));
  assert.deepEqual(writes.map((write) => write.frame.id), [1, 2]);
  assert.deepEqual(exits, []);
  writes[1]!.flush();
  await new Promise((resolve) => setImmediate(resolve));
  assert.deepEqual(writes.map((write) => write.frame.id), [1, 2, 3]);
  assert.deepEqual(exits, []);
  writes[2]!.flush();
  await new Promise((resolve) => setImmediate(resolve));
  assert.deepEqual(exits, [0]);
});

test("LF framing handles split input, CR, unicode and bounded oversized frames", async () => {
  const h = harness();
  const framer = createFramer(h.server.handleLine, (message) => h.diagnostics.push(message));
  const encoded = JSON.stringify({ id: 1, method: "initialize", params: { ...init, fake: { pullRequests: [summary] } } });
  framer.feed(Buffer.from(encoded.slice(0, 17)));
  framer.feed(Buffer.from(`${encoded.slice(17)}\r\n${"x".repeat(MAX_FRAME_LENGTH)}x`));
  framer.feed(Buffer.from(`discarded\n${JSON.stringify({ id: 2, method: "pr.get", params: key })}`));
  framer.end();
  assert.deepEqual((await h.waitFor(2)).result, summary);
  assert.deepEqual(h.diagnostics, ["Dropping oversized frame"]);
  await h.server.close();
});

async function runChild(entry: string, input: string) {
  const child = spawn(process.execPath, [fileURLToPath(new URL(entry, import.meta.url))], { stdio: ["pipe", "pipe", "pipe"] });
  let stdout = "";
  let stderr = "";
  child.stdout.setEncoding("utf8").on("data", (chunk: string) => { stdout += chunk; });
  child.stderr.setEncoding("utf8").on("data", (chunk: string) => { stderr += chunk; });
  child.stdin.end(input);
  const [code, signal] = await once(child, "close");
  return { code, signal, stdout, stderr };
}

test("spawned production entry keeps noise off stdout and flushes shutdown", async () => {
  const input = [
    { id: 1, method: "initialize", params: { ...init, fake: { pullRequests: [summary] } } },
    { id: 2, method: "pr.get", params: key },
    { id: 3, method: "shutdown", params: {} },
  ].map((frame) => JSON.stringify(frame)).join("\n") + "\n";
  const child = await runChild("./fixtures/noisy-main.ts", input);
  assert.equal(child.code, 0);
  assert.equal(child.signal, null);
  const lines = child.stdout.trim().split("\n").map((line) => JSON.parse(line) as Record<string, unknown>);
  assert.deepEqual(lines.find((line) => line.id === 1)?.error, { code: "unavailable", message: "Forge driver unavailable" });
  assert.deepEqual(lines.find((line) => line.id === 2)?.error, { code: "bad_request", message: "Invalid request" });
  assert.deepEqual(lines.find((line) => line.id === 3)?.result, {});
  assert.equal(lines.length, 3);
  assert.match(child.stderr, /console noise/);
  assert.match(child.stderr, /stdout noise/);
});

test("stdin close handles the final unterminated frame and exits", async () => {
  const child = await runChild("../src/main.ts", JSON.stringify({ id: 11, method: "initialize", params: init }));
  assert.equal(child.code, 0);
  assert.deepEqual(JSON.parse(child.stdout), { id: 11, error: { code: "unavailable", message: "Forge driver unavailable" } });
  assert.equal(child.stderr, "");
});

test("spawned production entry works from a URL-escaped path", async () => {
  const root = join(homedir(), ".cache", "goat2", "scratch", "forge");
  mkdirSync(root, { recursive: true });
  const directory = mkdtempSync(join(root, "node url # "));
  try {
    cpSync(fileURLToPath(new URL("../src/", import.meta.url)), join(directory, "src"), { recursive: true });
    symlinkSync(fileURLToPath(new URL("../node_modules/", import.meta.url)), join(directory, "node_modules"), "dir");
    const entry = pathToFileURL(join(directory, "src", "main.ts")).href;
    const child = await runChild(entry, JSON.stringify({ id: 11, method: "initialize", params: init }));
    assert.equal(child.code, 0, child.stderr);
    assert.deepEqual(JSON.parse(child.stdout), { id: 11, error: { code: "unavailable", message: "Forge driver unavailable" } });
  } finally {
    rmSync(directory, { recursive: true, force: true });
  }
});

test("pause updates are credential-bound, closed, and never contain a credential value", async () => {
  let calls = 0;
  const restored: unknown[] = [];
  const until = Date.now() + 60_000;
  const h = harness({ makeDriver: () => ({
    getPullRequest: async () => { calls++; return summary; },
    restorePauses: async (_credential, pauses) => { restored.push(pauses); },
    pauseUpdates: async () => [{ mechanism: "primary-quota-reserve", until }],
  }) });
  h.request(1, "initialize", init); await h.waitFor(1);
  const credential = { provider: "github", origin: "https://github.com", account: "alice", sourceFingerprint: "opaque", value: "CANARY-private-token" };
  const pause = { mechanism: "primary-quota-reserve", until };
  h.request(2, "pr.get", { ...key, credential, pauses: [pause] });
  const reply = await h.waitFor(2);
  assert.deepEqual(reply.pauses, [{ identity: { provider: "github", origin: "https://github.com", account: "alice", sourceFingerprint: "opaque" }, ...pause }]);
  assert.deepEqual(restored, [[pause]]);
  assert.doesNotMatch(JSON.stringify(reply), /CANARY-private-token/);
  for (const [id, pauses] of [[3, [pause, pause]], [4, [pause, pause, pause]], [5, [{ ...pause, value: credential.value }]], [6, [{ ...pause, until: -1 }]]] as const) {
    h.request(id, "pr.get", { ...key, credential, pauses });
    assert.equal(((await h.waitFor(id)).error as { code: string }).code, "bad_request");
  }
  assert.equal(calls, 1);
  await h.server.close();
});

test("rate-limit errors have fixed wire text and optional safe retry time", async () => {
  const { ForgeError } = await import("../src/protocol.ts");
  const until = Date.now() + 60_000;
  const h = harness({ makeDriver: () => ({
    getPullRequest: async () => { throw new ForgeError("rate_limited", until); },
  }) });
  h.request(1, "initialize", init); await h.waitFor(1);
  h.request(2, "pr.get", key);
  assert.deepEqual((await h.waitFor(2)).error, { code: "rate_limited", message: "Forge rate limit reached", retryAt: until });
  await h.server.close();
});
