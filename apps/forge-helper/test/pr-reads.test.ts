import assert from "node:assert/strict";
import { test } from "node:test";
import { createServer } from "../src/server.ts";
import type { ForgeDriver } from "../src/protocol.ts";

const key = { cwd: "/repo", host: "example.test", repository: "org/repo", number: 7 };
const activity = { comments: [], commentCount: 0, commentsTruncated: false, reviewThreads: [], commits: [] };
const diff = { patch: "diff --git a/a b/a\n", truncated: false, nextCursor: null };
const contents = { oldContents: "before", newContents: "after" };
const tick = () => new Promise<void>((resolve) => setImmediate(resolve));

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
