import assert from "node:assert/strict";
import { test } from "node:test";
import { createServer } from "../src/server.ts";
import type { ForgeDriver } from "../src/protocol.ts";
import { readCheckLog } from "../src/drivers/github-check-log.ts";

const key = { cwd: "/repo", host: "example.test", repository: "org/repo", number: 7 };
const activity = { comments: [], commentCount: 0, commentsTruncated: false, reviewThreads: [], commits: [] };
const diff = { patch: "diff --git a/a b/a\n", truncated: false, nextCursor: null };
const contents = { oldContents: "before", newContents: "after" };
const tick = () => new Promise<void>((resolve) => setImmediate(resolve));

test("workflow reads validate run IDs and result shape", async () => {
  const replies: Array<Record<string, unknown>> = [];
  const driver = { getPullRequest: async () => { throw Error("unexpected"); }, getPullRequestWorkflowRuns: async () => ({ runs: [], jobs: [], truncated: false }) } as ForgeDriver;
  const server = createServer({ makeDriver: () => driver, write: (line, done) => { replies.push(JSON.parse(line)); done(); }, diagnostic: () => {}, exit: () => {} });
  const send = async (id: number, method: string, params: unknown) => { server.handleLine(JSON.stringify({ id, method, params })); await tick(); return replies.find((r) => r.id === id); };
  await send(1, "initialize", { protocol: 1, driver: "fake" });
  assert.deepEqual((await send(2, "pr.workflow_runs", { ...key, runId: 1 }))?.result, { runs: [], jobs: [], truncated: false });
  assert.equal(((await send(3, "pr.workflow_runs", { ...key, runId: -1 }))?.error as { code: string }).code, "bad_request");
  assert.equal(((await send(4, "pr.workflow_runs", { ...key, extra: true }))?.error as { code: string }).code, "bad_request");
  await server.close();
});

test("viewed files wire preserves dismissed and truncation and rejects malformed state", async () => {
  const replies: Array<Record<string, unknown>> = [];
  let result: unknown = { files: [{ path: "a", state: "viewed" }, { path: "b", state: "dismissed" }], truncated: true };
  const driver = { getPullRequest: async () => { throw Error("unexpected"); }, getPullRequestViewedFiles: async () => result } as ForgeDriver;
  const server = createServer({ makeDriver: () => driver, write: (line, done) => { replies.push(JSON.parse(line)); done(); }, diagnostic: () => {}, exit: () => {} });
  const send = async (id: number, method: string, params: unknown) => { server.handleLine(JSON.stringify({ id, method, params })); await tick(); return replies.find((r) => r.id === id); };
  await send(1, "initialize", { protocol: 1, driver: "fake" });
  assert.deepEqual((await send(2, "pr.viewed_files", key))?.result, result);
  result = { files: [{ path: "a", state: "invalid" }], truncated: false };
  assert.equal(((await send(3, "pr.viewed_files", key))?.error as { code: string }).code, "transport");
  await server.close();
});

test("PR read methods preserve results and reject malformed input", async () => {
  const replies: Array<Record<string, unknown>> = [];
  const driver = { getPullRequest: async () => { throw Error("unexpected"); },
    getPullRequestTimeline: async () => activity,
    getPullRequestDiff: async () => diff,
    getPullRequestDiffFileContents: async () => contents } as ForgeDriver;
  const server = createServer({ makeDriver: () => driver, write: (line, done) => { replies.push(JSON.parse(line)); done(); }, diagnostic: () => {}, exit: () => {} });
  const send = async (id: number, method: string, params: unknown) => { server.handleLine(JSON.stringify({ id, method, params })); await tick(); return replies.find((r) => r.id === id); };
  await send(1, "initialize", { protocol: 1, driver: "fake" });
  assert.deepEqual((await send(2, "pr.timeline", key))?.result, activity);
  assert.deepEqual((await send(3, "pr.diff", { ...key, cursor: "page", commit: "abc", path: "a" }))?.result, diff);
  assert.deepEqual((await send(4, "pr.diff_file_contents", { ...key, changeType: "change", oldPath: "a", newPath: "a" }))?.result, contents);
  assert.equal(((await send(5, "pr.diff", { ...key, path: "x".repeat(4097) }))?.error as { code: string }).code, "bad_request");
  assert.equal(((await send(6, "pr.timeline", { ...key, extra: true }))?.error as { code: string }).code, "bad_request");
  await server.close();
});

test("read results refuse secrets and oversized frames", async () => {
  const replies: Array<Record<string, unknown>> = [];
  let patch = "";
  const driver = { getPullRequest: async () => { throw Error("unexpected"); }, getPullRequestDiff: async () => ({ ...diff, patch }) } as ForgeDriver;
  const server = createServer({ makeDriver: () => driver, write: (line, done) => { replies.push(JSON.parse(line)); done(); }, diagnostic: () => {}, exit: () => {} });
  const send = async (id: number, method: string, params: unknown) => { server.handleLine(JSON.stringify({ id, method, params })); await tick(); return replies.find((r) => r.id === id); };
  await send(1, "initialize", { protocol: 1, driver: "fake" });
  const credential = { provider: "github", origin: "https://example.test", account: null, sourceFingerprint: "fixture", value: "fixture-secret" };
  patch = credential.value;
  assert.equal(((await send(2, "pr.diff", { ...key, credential }))?.error as { code: string }).code, "transport");
  patch = "x".repeat(1_048_576);
  assert.equal(((await send(3, "pr.diff", key))?.error as { code: string }).code, "payload_too_large");
  patch = `diff --git a/a b/a\n+${"x".repeat(600_000)}\ndiff --git a/b b/b\n+${"x".repeat(600_000)}\n`;
  assert.equal(((await send(4, "pr.diff", { ...key, credential, cursor: credential.value }))?.error as { code: string }).code, "transport");
  await server.close();
});

test("all PR reads can be cancelled after driver admission", async () => {
  const replies: Array<Record<string, unknown>> = [];
  let ready: (() => void) | undefined;
  let started = new Promise<void>((resolve) => { ready = resolve; });
  const wait = (_key: unknown, signal: AbortSignal) => new Promise<never>((_resolve, reject) => {
    ready?.();
    signal.addEventListener("abort", () => reject(new Error("aborted")), { once: true });
  });
  const driver = { getPullRequest: async () => { throw Error("unexpected"); }, getPullRequestTimeline: wait, getPullRequestDiff: wait, getPullRequestDiffFileContents: wait } as ForgeDriver;
  const server = createServer({ makeDriver: () => driver, write: (line, done) => { replies.push(JSON.parse(line)); done(); }, diagnostic: () => {}, exit: () => {} });
  const send = (id: number, method: string, params: unknown) => server.handleLine(JSON.stringify({ id, method, params }));
  send(1, "initialize", { protocol: 1, driver: "fake" }); await tick();
  for (const [n, method, params] of [[2, "pr.timeline", key], [4, "pr.diff", key], [6, "pr.diff_file_contents", { ...key, changeType: "change", oldPath: "a", newPath: "a" }]] as const) {
    started = new Promise<void>((resolve) => { ready = resolve; });
    send(n, method, params); await started;
    send(n + 1, "cancel", { targetId: n });
    for (let i = 0; i < 5 && !replies.some((r) => r.id === n + 1); i++) await tick();
    assert.equal((replies.find((r) => r.id === n)?.error as { code: string }).code, "cancelled");
    assert.deepEqual(replies.find((r) => r.id === n + 1)?.result, {});
  }
  await server.close();
});

test("large multi-file diff pages continue at a file boundary", async () => {
  const replies: Array<Record<string, unknown>> = [];
  const part = (name: string) => `diff --git a/${name} b/${name}\n--- a/${name}\n+++ b/${name}\n@@ -1 +1 @@\n+${"x".repeat(600_000)}\n`;
  let patch = part("a") + part("b");
  const seen: unknown[] = [];
  const driver = { getPullRequest: async () => { throw Error("unexpected"); }, getPullRequestDiff: async (input: { cursor?: string }) => { seen.push(input.cursor); return { patch, truncated: false, nextCursor: null }; } } as ForgeDriver;
  const server = createServer({ makeDriver: () => driver, write: (line, done) => { replies.push(JSON.parse(line)); done(); }, diagnostic: () => {}, exit: () => {} });
  const send = async (id: number, method: string, params: unknown) => { server.handleLine(JSON.stringify({ id, method, params })); await tick(); return replies.find((r) => r.id === id); };
  await send(1, "initialize", { protocol: 1, driver: "fake" });
  const first = (await send(2, "pr.diff", key))?.result as { patch: string; nextCursor: string };
  assert.equal(first.patch, part("a")); assert.ok(first.nextCursor);
  const second = (await send(3, "pr.diff", { ...key, cursor: first.nextCursor }))?.result as { patch: string; nextCursor: string | null };
  assert.equal(second.patch, part("b")); assert.equal(second.nextCursor, null);
  assert.deepEqual(seen, [undefined, undefined]);
  const wrongScope = await send(4, "pr.diff", { ...key, number: 8, cursor: first.nextCursor });
  assert.equal((wrongScope?.error as { code: string }).code, "bad_request");
  patch += "changed";
  const changedPage = await send(5, "pr.diff", { ...key, cursor: first.nextCursor });
  assert.equal((changedPage?.error as { code: string }).code, "transport");
  await server.close();
});

test("check log wire validates results, input, credentials and frame size", async () => {
  const replies: Array<Record<string, unknown>> = [];
  let log: unknown = "tail";
  const driver = { getPullRequest: async () => { throw Error("unexpected"); }, getPullRequestCheckLog: async () => ({ log, detail: null }) } as ForgeDriver;
  const server = createServer({ makeDriver: () => driver, write: (line, done) => { replies.push(JSON.parse(line)); done(); }, diagnostic: () => {}, exit: () => {} });
  const send = async (id: number, method: string, params: unknown) => { server.handleLine(JSON.stringify({ id, method, params })); await tick(); return replies.find((r) => r.id === id); };
  await send(1, "initialize", { protocol: 1, driver: "fake" });
  const request = { ...key, checkUrl: "https://example.test/org/repo/actions/runs/1/job/2" };
  assert.deepEqual((await send(2, "pr.check_log", request))?.result, { log: "tail", detail: null });
  assert.equal(((await send(3, "pr.check_log", { ...request, checkUrl: 7 }))?.error as { code: string }).code, "bad_request");
  const credential = { provider: "github", origin: "https://example.test", account: null, sourceFingerprint: "fixture", value: "fixture-secret" };
  log = credential.value;
  assert.equal(((await send(4, "pr.check_log", { ...request, credential }))?.error as { code: string }).code, "transport");
  log = "x".repeat(1_048_576);
  assert.equal(((await send(5, "pr.check_log", request))?.error as { code: string }).code, "payload_too_large");
  await server.close();
});

test("check output wire never exposes signed storage URLs", async () => {
  const replies: Array<Record<string, unknown>> = [];
  const signed = "https://logs.actions.githubusercontent.com/file?sig=private";
  const input = { host: "github.com", repository: "org/repo", checkUrl: "https://github.com/org/repo/actions/runs/1/job/2", headSha: "head" };
  const driver = { getPullRequest: async () => { throw Error("unexpected"); }, getPullRequestCheckLog: async () => readCheckLog({ ...input,
    rest: async (path) => ({ status: 200, body: JSON.stringify(path.endsWith("actions/jobs/2") ? { head_sha: "head", run_id: 1 } : path.includes("annotations?") ? [{ annotation_level: "failure", message: signed }] : { output: { title: signed } }), headers: {} }),
    location: async () => ({ status: 302, location: signed }), storage: async () => new Response(null, { status: 404 }) }) } as ForgeDriver;
  const server = createServer({ makeDriver: () => driver, write: (line, done) => { replies.push(JSON.parse(line)); done(); }, diagnostic: () => {}, exit: () => {} });
  server.handleLine(JSON.stringify({ id: 1, method: "initialize", params: { protocol: 1, driver: "fake" } })); await tick();
  server.handleLine(JSON.stringify({ id: 2, method: "pr.check_log", params: { ...key, host: input.host, repository: input.repository, checkUrl: input.checkUrl } }));
  for (let i = 0; i < 10 && !replies.some((reply) => reply.id === 2); i++) await tick();
  const result = replies.find((reply) => reply.id === 2)?.result as { log: string; detail: null };
  assert.equal(result.detail, null);
  assert.match(result.log, /redacted/);
  assert.doesNotMatch(JSON.stringify(result), /private/);
  await server.close();
});

test("timeline bounds optional review hunks without dropping comments", async () => {
  const replies: Array<Record<string, unknown>> = [];
  const comment = (i: number, size: number) => ({ id: `c${i}`, author: null, body: "comment", createdAt: "2026-01-01T00:00:00Z", url: null, diffHunk: "x".repeat(size), originalStartLine: 1, originalLine: 1 });
  const comments = [comment(0, 9000), ...Array.from({ length: 200 }, (_, i) => comment(i + 1, 8000))];
  let timeline = { ...activity, reviewThreads: [{ id: "t", path: "a", line: 1, side: "right", isResolved: false, isOutdated: false, comments }] };
  const driver = { getPullRequest: async () => { throw Error("unexpected"); }, getPullRequestTimeline: async () => timeline } as unknown as ForgeDriver;
  const server = createServer({ makeDriver: () => driver, write: (line, done) => { replies.push(JSON.parse(line)); done(); }, diagnostic: () => {}, exit: () => {} });
  const send = async (id: number, method: string, params: unknown) => { server.handleLine(JSON.stringify({ id, method, params })); await tick(); return replies.find((r) => r.id === id); };
  await send(1, "initialize", { protocol: 1, driver: "fake" });
  const reply = await send(2, "pr.timeline", key);
  assert.ok(reply?.result, JSON.stringify(reply));
  const result = reply.result as typeof timeline;
  assert.equal(result.reviewThreads[0]?.comments.length, comments.length);
  assert.equal(result.reviewThreads[0]?.comments[0]?.diffHunk, undefined);
  assert.ok(result.reviewThreads[0]!.comments.some((item) => item.diffHunk === undefined));
  assert.ok(result.reviewThreads[0]!.comments.some((item) => item.diffHunk !== undefined));
  assert.ok(Buffer.byteLength(JSON.stringify(reply), "utf8") < 1_048_576);
  timeline = { ...timeline, comments: [{ id: "flat", kind: "issue-comment", author: null, body: "x".repeat(1_043_000), createdAt: "2026-01-01T00:00:00Z", url: null, path: null, reviewState: null }], reviewThreads: [{ ...timeline.reviewThreads[0]!, comments: [comment(1, 8000)] }] } as unknown as typeof timeline;
  const nearLimit = await send(3, "pr.timeline", key);
  assert.ok(nearLimit?.result, JSON.stringify(nearLimit?.error));
  const nearResult = nearLimit.result as { comments: { body: string }[]; reviewThreads: { comments: { diffHunk?: string }[] }[] };
  assert.equal(nearResult.comments[0]?.body.length, 1_043_000);
  assert.equal(nearResult.reviewThreads[0]?.comments[0]?.diffHunk, undefined);
  const credential = { provider: "github", origin: "https://example.test", account: null, sourceFingerprint: "fixture", value: "fixture-secret" };
  timeline = { ...activity, reviewThreads: [{ ...timeline.reviewThreads[0]!, comments: [{ ...comment(1, 9000), diffHunk: "fixture-secret" + "x".repeat(9000) }] }] };
  assert.equal(((await send(4, "pr.timeline", { ...key, credential }))?.error as { code: string }).code, "transport");
  await server.close();
});

test("a refusal recorded before cancellation still reaches host diagnostics", async () => {
  const replies: Array<Record<string, unknown>> = [];
  let ready: (() => void) | undefined;
  const started = new Promise<void>((resolve) => { ready = resolve; });
  const refusal = { sequence: 1, operation: "getIssue", status: 403, resource: "core", hasRetryAfter: false, hasReset: false, kind: "secondary", attempt: 1, until: Date.now() + 60_000 };
  const driver = { getPullRequest: (_key: unknown, signal: AbortSignal) => new Promise<never>((_resolve, reject) => { ready?.(); signal.addEventListener("abort", () => reject(new Error("aborted")), { once: true }); }), refusalReport: async () => [refusal], pauseUpdates: async () => [{ mechanism: "rate-limit-backoff", until: refusal.until }] } as ForgeDriver;
  const server = createServer({ makeDriver: () => driver, write: (line, done) => { replies.push(JSON.parse(line)); done(); }, diagnostic: () => {}, exit: () => {} });
  const send = (id: number, method: string, params: unknown) => server.handleLine(JSON.stringify({ id, method, params }));
  try {
    send(1, "initialize", { protocol: 1, driver: "fake" }); await tick();
    send(2, "pr.get", { ...key, credential: { provider: "github", origin: "https://example.test", account: "alice", sourceFingerprint: "fixture", value: "secret-canary" } }); await started;
    send(3, "cancel", { targetId: 2 });
    for (let i = 0; i < 10 && !replies.some((r) => r.id === 3); i++) await tick();
    const result = replies.find((r) => r.id === 2); assert.deepEqual(result?.refusals, [refusal]); assert.ok(typeof result?.snapshotRevision === "number" && result.snapshotRevision > 0); assert.equal((result?.pauses as Array<{ mechanism: string }>)[0]?.mechanism, "rate-limit-backoff"); assert.ok(!JSON.stringify(result).includes("secret-canary"));
  } finally { await server.close(); }
});

test("a canceled request still reports a refusal if pause snapshot fails", async () => {
  const replies: Array<Record<string, unknown>> = [];
  let ready: (() => void) | undefined;
  const started = new Promise<void>((resolve) => { ready = resolve; });
  const refusal = { sequence: 1, operation: "getIssue", status: 403, resource: "core", hasRetryAfter: false, hasReset: false, kind: "secondary", attempt: 1, until: Date.now() + 60_000 };
  const driver = { getPullRequest: (_key: unknown, signal: AbortSignal) => new Promise<never>((_resolve, reject) => { ready?.(); signal.addEventListener("abort", () => reject(new Error("aborted")), { once: true }); }), refusalReport: async () => [refusal], pauseUpdates: async () => { throw new Error("snapshot failed"); } } as ForgeDriver;
  const server = createServer({ makeDriver: () => driver, write: (line, done) => { replies.push(JSON.parse(line)); done(); }, diagnostic: () => {}, exit: () => {} });
  const send = (id: number, method: string, params: unknown) => server.handleLine(JSON.stringify({ id, method, params }));
  try {
    send(1, "initialize", { protocol: 1, driver: "fake" }); await tick();
    send(2, "pr.get", { ...key, credential: { provider: "github", origin: "https://example.test", account: "alice", sourceFingerprint: "fixture", value: "secret-canary" } }); await started;
    send(3, "cancel", { targetId: 2 });
    for (let i = 0; i < 10 && !replies.some((r) => r.id === 3); i++) await tick();
    assert.deepEqual(replies.find((r) => r.id === 2)?.refusals, [refusal]);
  } finally { await server.close(); }
});

test("pause telemetry never echoes a credential hidden in identity metadata", async () => {
  const replies: Array<Record<string, unknown>> = [];
  const driver = { getPullRequest: async () => { throw new Error("refused"); }, pauseUpdates: async () => [{ mechanism: "rate-limit-backoff", until: Date.now() + 60_000 }] } as ForgeDriver;
  const server = createServer({ makeDriver: () => driver, write: (line, done) => { replies.push(JSON.parse(line)); done(); }, diagnostic: () => {}, exit: () => {} });
  const send = (id: number, method: string, params: unknown) => server.handleLine(JSON.stringify({ id, method, params }));
  try {
    send(1, "initialize", { protocol: 1, driver: "fake" }); await tick();
    send(2, "pr.get", { ...key, credential: { provider: "github", origin: "https://example.test", account: "alice", sourceFingerprint: "secretcanary", value: "secretcanary" } });
    for (let i = 0; i < 10 && !replies.some((r) => r.id === 2); i++) await tick();
    const result = replies.find((r) => r.id === 2); assert.ok(result); assert.ok(!JSON.stringify(result).includes("secretcanary"));
  } finally { await server.close(); }
});
