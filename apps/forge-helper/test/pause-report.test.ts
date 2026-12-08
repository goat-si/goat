import assert from "node:assert/strict";
import { test } from "node:test";
import { createServer } from "../src/server.ts";

const key = { cwd: "/repo", host: "github.com", repository: "owner/repo", number: 7 };
const credential = { provider: "github", origin: "https://github.com", account: "alice", sourceFingerprint: "fixture", value: "fixture-secret" };
const summary = { host: "github.com", repository: "owner/repo", number: 7, url: "https://github.com/owner/repo/pull/7", state: "open", title: "t", headBranch: "h", baseBranch: "goat2", isDraft: false, updatedAt: null, syncedAt: "2026-12-08T00:00:00.000Z" };

test("every credentialed answer reports the helper's current pauses and quota", async () => {
  const replies: Array<Record<string, unknown>> = [];
  const resetAtMs = Date.now() + 600_000;
  const server = createServer({ makeDriver: () => ({
    getPullRequest: async () => summary,
    pauseUpdates: async () => [],
    quotaReport: async () => [{ resource: "graphql", limit: 5000, remaining: 4948, resetAtMs, restored: false }],
  }), write: (line, done) => { replies.push(JSON.parse(line)); done(); }, diagnostic: () => {}, exit: () => {} });
  const send = async (id: number, method: string, params: unknown) => { server.handleLine(JSON.stringify({ id, method, params })); for (let i = 0; i < 20 && !replies.some((r) => r.id === id); i++) await new Promise((resolve) => setImmediate(resolve)); };
  await send(1, "initialize", { protocol: 1, driver: "fixture" });
  await send(2, "pr.get", { ...key, credential });
  const reply = replies.find((frame) => frame.id === 2)!;
  assert.deepEqual(reply.pauses, [], "an empty report lifts pauses the host still holds");
  assert.deepEqual(reply.quota, [{ resource: "graphql", limit: 5000, remaining: 4948, resetAtMs, restored: false }]);
  assert.doesNotMatch(JSON.stringify(reply), /fixture-secret/);
  await server.close();
});
