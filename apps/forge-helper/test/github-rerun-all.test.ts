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
    return Effect.succeed({ status: 200, headers: {}, body: JSON.stringify({ id, repository: { full_name: "owner/repo" }, head_sha: headSha, status: "completed", conclusion: "success", event: id === 2 ? "schedule" : "pull_request", head_branch: "topic", head_repository: { full_name: "owner/repo" }, pull_requests: [{ number: 7 }] }), truncated: false, invalidUtf8: false });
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
    return Effect.succeed({ status: 200, headers: {}, body: JSON.stringify({ id: 1, repository: { full_name: "owner/repo" }, head_sha: headSha, status: "completed", conclusion: "success", event: "push", head_branch: "topic", head_repository: { full_name: "owner/repo" }, pull_requests: [] }), truncated: false, invalidUtf8: false });
  };
  const outcome = await Effect.runPromise(rerunAllChecks(rest, { host: "github.com", repository: "owner/repo", headSha, runIds: [1, 2], target: { number: 7, headBranch: "topic", headRepository: "owner/repo" } }));
  assert.deepEqual(outcome, { rerun: 1, failed: 1, skipped: 0, refused: false });
  assert.equal(calls.filter((call) => call.endsWith("/2")).length, 1);
});

test("rejects stale, foreign and active runs before posting", async () => {
  const headSha = "a".repeat(40), target = { number: 7, headBranch: "topic", headRepository: "owner/repo" };
  for (const changes of [{ head_sha: "b".repeat(40) }, { head_branch: "foreign" }, { head_repository: { full_name: "other/repo" } }, { repository: { full_name: "other/repo" } }, { id: 999 }, { status: "in_progress" }, { event: "schedule" }]) {
    const calls: string[] = [];
    const rest = (input: { method?: string; path: string }) => { calls.push(input.method ?? "GET"); return Effect.succeed({ status: 200, headers: {}, body: JSON.stringify({ id: 1, repository: { full_name: "owner/repo" }, head_sha: headSha, status: "completed", conclusion: "success", event: "push", head_branch: "topic", head_repository: { full_name: "owner/repo" }, pull_requests: [], ...changes }), truncated: false, invalidUtf8: false }); };
    const result = await Effect.runPromise(rerunAllChecks(rest, { host: "github.com", repository: "owner/repo", headSha, runIds: [1], target }));
    assert.equal(result.skipped, 1); assert.ok(!calls.includes("POST"));
  }
});
test("permission-denied reads never post and ambiguous POST is marked unknown", async () => {
  const headSha = "a".repeat(40), target = { number: 7, headBranch: "topic", headRepository: "owner/repo" };
  const calls: string[] = [];
  const denied = (input: { method?: string }) => { calls.push(input.method ?? "GET"); return Effect.succeed({ status: 403, headers: {}, body: "{}", truncated: false, invalidUtf8: false }); };
  await assert.rejects(Effect.runPromise(rerunAllChecks(denied, { host: "github.com", repository: "owner/repo", headSha, runIds: [1], target })));
  assert.ok(!calls.includes("POST"));
  calls.length = 0;
  const ambiguous = (input: { method?: string }) => { calls.push(input.method ?? "GET"); return input.method === "POST" ? Effect.fail(new Error("lost reply")) : Effect.succeed({ status: 200, headers: {}, body: JSON.stringify({ id: 1, repository: { full_name: "owner/repo" }, head_sha: headSha, status: "completed", conclusion: "success", event: "push", head_branch: "topic", head_repository: { full_name: "owner/repo" }, pull_requests: [] }), truncated: false, invalidUtf8: false }); };
  const outcome = await Effect.runPromise(rerunAllChecks(ambiguous, { host: "github.com", repository: "owner/repo", headSha, runIds: [1, 2], target }));
  assert.equal(outcome.unknown, true); assert.equal(calls.filter((method) => method === "POST").length, 1);
  assert.deepEqual(calls, ["GET", "POST"]);
});

test("invalid UTF-8 in a run read is rejected before posting", async () => {
  const headSha = "a".repeat(40), calls: string[] = [];
  const rest = (input: { method?: string }) => { calls.push(input.method ?? "GET"); return Effect.succeed({ status: 200, headers: {}, body: JSON.stringify({ id: 1, repository: { full_name: "owner/repo" }, head_sha: headSha, status: "completed", conclusion: "success", event: "push", head_branch: "topic", head_repository: { full_name: "owner/repo" }, pull_requests: [] }), truncated: false, invalidUtf8: true }); };
  await assert.rejects(Effect.runPromise(rerunAllChecks(rest, { host: "github.com", repository: "owner/repo", headSha, runIds: [1], target: { number: 7, headBranch: "topic", headRepository: "owner/repo" } })));
  assert.deepEqual(calls, ["GET"]);
});

test("reports accepted runs before an ambiguous POST without issuing later writes", async () => {
  const headSha = "a".repeat(40), calls: string[] = [];
  const rest = (input: { method?: string; path: string }) => {
    calls.push(`${input.method} ${input.path}`);
    const id = Number(/runs\/(\d+)/u.exec(input.path)?.[1]);
    if (input.method === "POST" && id === 2) return Effect.fail(new Error("lost reply"));
    return Effect.succeed({ status: 200, headers: {}, body: JSON.stringify({ id, repository: { full_name: "owner/repo" }, head_sha: headSha, status: "completed", conclusion: "success", event: "push", head_branch: "topic", head_repository: { full_name: "owner/repo" }, pull_requests: [] }), truncated: false, invalidUtf8: false });
  };
  const outcome = await Effect.runPromise(rerunAllChecks(rest, { host: "github.com", repository: "owner/repo", headSha, runIds: [1, 2, 3], target: { number: 7, headBranch: "topic", headRepository: "owner/repo" } }));
  assert.equal(outcome.rerun, 1); assert.equal(outcome.unknown, true);
  assert.deepEqual(calls.map((call) => call.split(" ")[0]), ["GET", "POST", "GET", "POST"]);
});
