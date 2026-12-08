import assert from "node:assert/strict";
import { test } from "node:test";
import { createServer } from "../src/server.ts";

const key = { cwd: "/repo", host: "github.com", repository: "owner/repo", number: 7 };
const credential = { provider: "github", origin: "https://github.com", account: null, sourceFingerprint: "fixture", value: "fixture-secret" };

test("watch batch wire is a bounded credential-scoped read", async () => {
  const replies: Array<Record<string, unknown>> = [];
  let calls = 0;
  const server = createServer({ makeDriver: () => ({ getPullRequest: async () => { throw new Error("unexpected"); },
    writePullRequest: async (method, _key, input, _signal, context) => { calls++; assert.equal(method, "pr.watch_fingerprints"); assert.equal(context.credential?.value, credential.value); assert.equal((input.items as unknown[]).length, 2); return { fingerprints: [{ status: "a".repeat(64), remarks: "b".repeat(64), updated: "c".repeat(64) }, null] }; } }),
    write: (line, done) => { replies.push(JSON.parse(line)); done(); }, diagnostic: () => {}, exit: () => {} });
  const send = async (id: number, method: string, params: unknown) => { server.handleLine(JSON.stringify({ id, method, params })); await new Promise((resolve) => setImmediate(resolve)); };
  await send(1, "initialize", { protocol: 1, driver: "fixture" });
  await send(2, "pr.watch_fingerprints", { ...key, credential, items: [{ repository: "owner/repo", number: 7 }, { repository: "owner/two", number: 8 }] });
  assert.deepEqual(replies.find((frame) => frame.id === 2)?.result, { fingerprints: [{ status: "a".repeat(64), remarks: "b".repeat(64), updated: "c".repeat(64) }, null] });
  await send(3, "pr.watch_fingerprints", { ...key, credential, items: Array(11).fill({ repository: "owner/repo", number: 7 }) });
  assert.equal((replies.find((frame) => frame.id === 3)?.error as { code: string }).code, "bad_request");
  assert.equal(calls, 1);
  await server.close();
});
