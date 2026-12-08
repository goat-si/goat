import assert from "node:assert/strict";
import { test } from "node:test";
import { createServer } from "../src/server.ts";
import type { ForgeDriver } from "../src/protocol.ts";

const key = { cwd: "/repo", host: "github.com", repository: "owner/repo", number: 7 };
const credential = { provider: "github", origin: "https://github.com", account: "alice", sourceFingerprint: "fixture", value: "fixture-secret" };
const summary = { host: "github.com", repository: "owner/repo", number: 7, url: "https://github.com/owner/repo/pull/7", state: "open", title: "t", headBranch: "h", baseBranch: "goat2", isDraft: false, updatedAt: null, syncedAt: "2026-12-08T00:00:00.000Z" };
const window = (operations: unknown[]) => ({ startMs: 1_796_734_800_000, operations });
const operation = (extra: Record<string, unknown> = {}) => ({
  operation: "watchFingerprintBatch", calls: 3, graphqlCalls: 2, graphqlPoints: 6, estimatedCalls: 1, estimatedPoints: 1,
  restCalls: 0, notModified: 0, refused: 0, held: 0, unanswered: 0, routes: [], ...extra,
});

async function serve(driver: Record<string, unknown>) {
  const replies: Array<Record<string, unknown>> = [];
  const server = createServer({ makeDriver: () => ({ getPullRequest: async () => summary, ...driver }) as ForgeDriver, write: (line, done) => { replies.push(JSON.parse(line)); done(); }, diagnostic: () => {}, exit: () => {} });
  const send = async (id: number, method: string, params: unknown) => {
    server.handleLine(JSON.stringify({ id, method, params }));
    for (let i = 0; i < 50 && !replies.some((r) => r.id === id); i++) await new Promise((resolve) => setImmediate(resolve));
    return replies.find((frame) => frame.id === id)!;
  };
  await send(1, "initialize", { protocol: 1, driver: "fixture" });
  return { send, close: () => server.close() };
}

test("quota.spend answers the admitted credential's validated spend", async () => {
  const seen: unknown[] = [];
  const report = { windows: [window([operation({ restCalls: 2, notModified: 1, routes: [{ route: "GET /repos/{owner}/{repo}/actions/runs", calls: 2, notModified: 1 }] })])] };
  const restored: unknown[] = [];
  const helper = await serve({ spendReport: async (held: { account: string }) => { seen.push(held.account); return report; }, restorePauses: async (_held: unknown, pauses: unknown[]) => { restored.push(...pauses); } });
  const reply = await helper.send(2, "quota.spend", { credential });
  assert.deepEqual(reply.result, report);
  assert.deepEqual(seen, ["alice"]);
  assert.doesNotMatch(JSON.stringify(reply), /fixture-secret/);
  const until = Date.now() + 600_000;
  const restoredReply = await helper.send(3, "quota.spend", { credential, pauses: [{ mechanism: "rate-limit-backoff", until }] });
  assert.deepEqual(restoredReply.result, report, "the host's stored pauses ride along on a first request");
  assert.deepEqual(restored, [{ mechanism: "rate-limit-backoff", until }]);
  await helper.close();
});

test("quota.spend refuses bad params, a driver without spend and a report carrying raw paths", async () => {
  const leaky = { windows: [window([operation({ routes: [{ route: "GET /repos/acme/web/pulls/7?per_page=30", calls: 1, notModified: 0 }] })])] };
  const helper = await serve({ spendReport: async () => leaky });
  assert.equal((await helper.send(2, "quota.spend", {}) as { error: { code: string } }).error.code, "bad_request");
  assert.equal((await helper.send(3, "quota.spend", { credential, host: "github.com" }) as { error: { code: string } }).error.code, "bad_request");
  assert.equal((await helper.send(4, "quota.spend", { credential }) as { error: { code: string } }).error.code, "transport");
  await helper.close();
  const old = await serve({});
  assert.equal((await old.send(2, "quota.spend", { credential }) as { error: { code: string } }).error.code, "unavailable");
  await old.close();
  for (const bad of [
    { windows: [window([operation()]), window([operation()])] },
    { windows: [window([operation({ graphqlPoints: -1 })])] },
    { windows: [window([operation({ operation: "https://evil" })])] },
    { windows: [window([operation(), operation()])] },
    { windows: [window([operation({ token: "x" })])] },
  ]) {
    const helper = await serve({ spendReport: async () => bad });
    assert.equal((await helper.send(2, "quota.spend", { credential }) as { error: { code: string } }).error.code, "transport", JSON.stringify(bad));
    await helper.close();
  }
});

test("a reply to an older host's request keeps its closed envelope", async () => {
  const helper = await serve({ spendReport: async () => ({ windows: [] }), pauseUpdates: async () => [] });
  const reply = await helper.send(2, "pr.get", { ...key, credential });
  for (const field of Object.keys(reply)) assert.ok(["id", "result", "pauses", "quota", "refusals", "snapshotRevision"].includes(field), field);
  await helper.close();
});

