import { strict as assert } from "node:assert";
import { test } from "node:test";
import * as Effect from "effect/Effect";
import { cancelWorkflowRun } from "../src/drivers/github-cancel-run.ts";
import { parseWriteRequest } from "../src/pr-writes.ts";
import { createServer } from "../src/server.ts";
const target = { number: 42, headBranch: "topic", headRepository: "owner/repo" };
const facts = { head_branch: "topic", head_repository: { full_name: "owner/repo" }, pull_requests: [{ number: 42 }], event: "pull_request" };

test("cancels only a queued run on the requested repository and head, without retry", async () => {
  const calls: Array<{ method?: string; path: string }> = [];
  const rest = (input: { method?: string; path: string }) => {
    calls.push(input);
    return Effect.succeed({ status: input.method === "POST" ? 202 : 200, body: JSON.stringify({ ...facts, id: 1, head_sha: "a".repeat(40), repository: { full_name: "owner/repo" }, status: "queued" }), headers: {}, truncated: false, invalidUtf8: false });
  };
  const result = await Effect.runPromise(cancelWorkflowRun(rest, { host: "github.com", repository: "owner/repo", headSha: "a".repeat(40), runId: 1, target }));
  assert.equal(result, true);
  assert.deepEqual(calls.map(({ method, path }) => [method, path]), [["GET", "repos/owner/repo/actions/runs/1"], ["POST", "repos/owner/repo/actions/runs/1/cancel"]]);
});

test("refuses wrong heads, repositories and completed runs without sending a write", async () => {
  for (const change of [{ head_sha: "b".repeat(40) }, { repository: { full_name: "owner/other" } }, { head_repository: { full_name: "owner/other" } }, { status: "completed" }, { id: 2 }, { pull_requests: [{ number: 43 }] }, { head_branch: "other" }, ...["schedule", "workflow_dispatch", "release"].map((event) => ({ event, pull_requests: [] }))]) {
    let posts = 0;
    const rest = (input: { method?: string; path: string }) => {
      if (input.method === "POST") posts++;
      return Effect.succeed({ status: 200, body: JSON.stringify({ ...facts, id: 1, head_sha: "a".repeat(40), repository: { full_name: "owner/repo" }, status: "queued", ...change }), headers: {}, truncated: false, invalidUtf8: false });
    };
    assert.equal(await Effect.runPromise(cancelWorkflowRun(rest, { host: "github.com", repository: "owner/repo", headSha: "a".repeat(40), runId: 1, target })), false);
    assert.equal(posts, 0);
  }
});

test("admits push and PR events under the same association rules as rerun", async () => {
  for (const event of ["push", "pull_request", "pull_request_target"]) {
    let posts = 0;
    const rest = (input: { method?: string; path: string }) => {
      if (input.method === "POST") posts++;
      return Effect.succeed({ status: input.method === "POST" ? 202 : 200, body: JSON.stringify({ ...facts, id: 1, head_sha: "a".repeat(40), repository: { full_name: "owner/repo" }, status: "queued", event, pull_requests: event === "push" ? [{ number: 43 }] : [] }), headers: {}, truncated: false, invalidUtf8: false });
    };
    assert.equal(await Effect.runPromise(cancelWorkflowRun(rest, { host: "github.com", repository: "owner/repo", headSha: "a".repeat(40), runId: 1, target })), true);
    assert.equal(posts, 1);
  }
});

test("does not retry an uncertain POST", async () => {
  let posts = 0;
  const rest = (input: { method?: string; path: string }) => input.method === "POST"
    ? (posts++, Effect.fail("network failure"))
    : Effect.succeed({ status: 200, body: JSON.stringify({ ...facts, id: 1, head_sha: "a".repeat(40), repository: { full_name: "owner/repo" }, status: "in_progress" }), headers: {}, truncated: false, invalidUtf8: false });
  await assert.rejects(Effect.runPromise(cancelWorkflowRun(rest, { host: "github.com", repository: "owner/repo", headSha: "a".repeat(40), runId: 1, target })));
  assert.equal(posts, 1);
});

test("cancel write requires exactly a head and a safe run ID", () => {
  const base = { cwd: "/repo", host: "github.com", repository: "owner/repo", number: 1, credential: { provider: "github", origin: "https://github.com", account: null, sourceFingerprint: "fixture", value: "fixture-token" } };
  assert.equal(parseWriteRequest("pr.run_action", { ...base, action: "cancel-workflow-run", headSha: "a".repeat(40), runId: 1 }).input.runId, 1);
  for (const extra of [{ runId: 1 }, { headSha: "a".repeat(40) }, { headSha: "a".repeat(40), runId: 0 }, { headSha: "a".repeat(40), runId: 1, mergeMethod: "merge" }]) assert.throws(() => parseWriteRequest("pr.run_action", { ...base, action: "cancel-workflow-run", ...extra }));
});

test("a cancel transport failure is returned as an unknown outcome", async () => {
  const replies: Array<Record<string, unknown>> = [];
  let calls = 0;
  const server = createServer({ makeDriver: () => ({ getPullRequest: async () => { throw Error("unexpected"); }, writePullRequest: async () => { calls++; throw Error("lost response"); } }), write: (line, done) => { replies.push(JSON.parse(line)); done(); }, diagnostic: () => {}, exit: () => {} });
  const tick = () => new Promise<void>((resolve) => setImmediate(resolve));
  server.handleLine(JSON.stringify({ id: 1, method: "initialize", params: { protocol: 1, driver: "fake" } })); await tick();
  server.handleLine(JSON.stringify({ id: 2, method: "pr.run_action", params: { cwd: "/repo", host: "github.com", repository: "owner/repo", number: 1, credential: { provider: "github", origin: "https://github.com", account: null, sourceFingerprint: "fixture", value: "fixture-token" }, action: "cancel-workflow-run", headSha: "a".repeat(40), runId: 1 } })); await tick();
  assert.equal((replies.find((reply) => reply.id === 2)?.error as { code: string }).code, "result_unknown");
  assert.equal(calls, 1);
  await server.close();
});
