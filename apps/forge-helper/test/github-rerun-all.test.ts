import assert from "node:assert/strict";
import { test } from "node:test";
import * as Effect from "effect/Effect";
import { allCheckRunIds, rerunAllChecks } from "../src/drivers/github-rerun-all.ts";

test("reruns completed runs on the shown PR head only", async () => {
  const headSha = "a".repeat(40);
  const calls: string[] = [];
  const rest = (input: { method?: string; path: string }) => {
    calls.push(`${input.method} ${input.path}`);
    const id = Number(/runs\/(\d+)/u.exec(input.path)?.[1]);
    return Effect.succeed({ status: 200, headers: {}, body: JSON.stringify({ head_sha: headSha, status: "completed", conclusion: "success", event: id === 2 ? "schedule" : "pull_request", head_branch: "topic", head_repository: { full_name: "owner/repo" }, pull_requests: [{ number: 7 }] }), truncated: false, invalidUtf8: false });
  };
  const checks = [1, 2].map((id) => ({ status: "success", url: `https://github.com/owner/repo/actions/runs/${id}` }));
  const candidates = allCheckRunIds(checks, "github.com", "owner/repo");
  assert.deepEqual(candidates.ids, [1, 2]);
  const result = await Effect.runPromise(rerunAllChecks(rest, { host: "github.com", repository: "owner/repo", headSha, runIds: candidates.ids, target: { number: 7, headBranch: "topic", headRepository: "owner/repo" } }));
  assert.equal(result.rerun, 1);
  assert.deepEqual(calls.filter((call) => call.startsWith("POST")), ["POST repos/owner/repo/actions/runs/1/rerun"]);
});

test("a read error after an accepted rerun reports a partial result without retrying", async () => {
  const headSha = "a".repeat(40);
  const calls: string[] = [];
  const rest = (input: { method?: string; path: string }) => {
    calls.push(`${input.method} ${input.path}`);
    if (input.path.endsWith("/2")) return Effect.fail("network error");
    return Effect.succeed({ status: 200, headers: {}, body: JSON.stringify({ head_sha: headSha, status: "completed", conclusion: "success", event: "push", head_branch: "topic", head_repository: { full_name: "owner/repo" }, pull_requests: [] }), truncated: false, invalidUtf8: false });
  };
  const outcome = await Effect.runPromise(rerunAllChecks(rest, { host: "github.com", repository: "owner/repo", headSha, runIds: [1, 2], target: { number: 7, headBranch: "topic", headRepository: "owner/repo" } }));
  assert.deepEqual(outcome, { rerun: 1, failed: 1, skipped: 0, refused: false });
  assert.equal(calls.filter((call) => call.endsWith("/2")).length, 1);
});
