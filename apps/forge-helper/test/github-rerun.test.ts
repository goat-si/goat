import assert from "node:assert/strict";
import { test } from "node:test";
import * as Effect from "effect/Effect";
import { failedCheckRunIds, rerunFailedChecks, RUN_LIMIT, type RestCall } from "../src/drivers/github-rerun.ts";
import { parseWriteRequest } from "../src/pr-writes.ts";

const HEAD = "a".repeat(40);
const OTHER = "b".repeat(40);
const job = (run: number, status = "failure", host = "github.com", repo = "owner/repo") =>
  ({ status, url: "https://" + host + "/" + repo + "/actions/runs/" + run + "/job/" + (run * 10) });

type Run = { head_sha: string; status: string; conclusion: string | null; event?: string; head_branch?: string | null; head_repository?: { full_name: string } | null; pull_requests?: { number: number }[] };
function fakeRest(runs: Record<number, Run>, posts: Record<number, number | "throw403" | "throw"> = {}) {
  const calls: { method?: string | undefined; path: string }[] = [];
  const rest: RestCall = (input) => {
    calls.push({ method: input.method, path: input.path });
    const id = Number(/runs\/(\d+)/u.exec(input.path)?.[1]);
    if (input.method === "POST") {
      const outcome = posts[id] ?? 201;
      if (outcome === "throw403") return Effect.fail({ _tag: "GitHubApiAuthenticationError", status: 403 });
      if (outcome === "throw") return Effect.fail({ _tag: "GitHubApiRequestError" });
      return Effect.succeed({ status: outcome, headers: {}, body: "", truncated: false, invalidUtf8: false });
    }
    return Effect.succeed({ status: 200, headers: {}, body: JSON.stringify({ id, event: "pull_request", head_branch: "feature", head_repository: { full_name: "owner/repo" }, pull_requests: [{ number: 7 }], ...runs[id] }), truncated: false, invalidUtf8: false });
  };
  return { rest, calls };
}
const posts = (calls: { method?: string | undefined; path: string }[]) => calls.filter((call) => call.method === "POST").map((call) => call.path);
const target = { number: 7, headBranch: "feature", headRepository: "owner/repo" };
const input = (runIds: number[]) => ({ host: "github.com", repository: "owner/repo", headSha: HEAD, runIds, target });

test("only the pull request's own failed Actions checks of this host and repository are candidates", () => {
  const { ids, truncated } = failedCheckRunIds([
    job(1), job(1), job(2, "cancelled"), job(3, "success"), job(4, "pending"),
    job(5, "failure", "evil.example"), job(6, "failure", "github.com", "owner/other"), job(7, "failure", "github.com", "Owner/Repo"),
    { status: "failure", url: "https://github.com/owner/repo/runs/8" }, { status: "failure", url: null },
    { status: "failure", url: "http://github.com/owner/repo/actions/runs/9" },
    { status: "failure", url: "https://user@github.com/owner/repo/actions/runs/10" },
  ], "github.com", "owner/repo");
  assert.deepEqual(ids, [1, 2, 7]);
  assert.equal(truncated, false);
  const many = failedCheckRunIds(Array.from({ length: RUN_LIMIT + 5 }, (_, index) => job(index + 1)), "github.com", "owner/repo");
  assert.equal(many.ids.length, RUN_LIMIT);
  assert.equal(many.truncated, true);
});

test("each run is read again and re-run only while it is on the head, completed and failed", async () => {
  const { rest, calls } = fakeRest({
    1: { head_sha: HEAD, status: "completed", conclusion: "failure" },
    2: { head_sha: HEAD, status: "completed", conclusion: "timed_out" },
    3: { head_sha: OTHER, status: "completed", conclusion: "failure" },
    4: { head_sha: HEAD, status: "in_progress", conclusion: null },
    5: { head_sha: HEAD, status: "completed", conclusion: "success" },
  });
  const outcome = await Effect.runPromise(rerunFailedChecks(rest, input([1, 2, 3, 4, 5])));
  assert.deepEqual(outcome, { rerun: 2, failed: 0, skipped: 3, refused: false });
  assert.deepEqual(posts(calls), ["repos/owner/repo/actions/runs/1/rerun-failed-jobs", "repos/owner/repo/actions/runs/2/rerun-failed-jobs"]);
});

test("refused and partial re-runs are reported, not claimed", async () => {
  const failed = { 1: { head_sha: HEAD, status: "completed", conclusion: "failure" }, 2: { head_sha: HEAD, status: "completed", conclusion: "failure" } };
  const refused = fakeRest(failed, { 1: "throw403", 2: 403 });
  assert.deepEqual(await Effect.runPromise(rerunFailedChecks(refused.rest, input([1, 2]))), { rerun: 0, failed: 2, skipped: 0, refused: true });
  const partial = fakeRest(failed, { 2: "throw" });
  assert.deepEqual(await Effect.runPromise(rerunFailedChecks(partial.rest, input([1, 2]))), { rerun: 1, failed: 1, skipped: 0, refused: false });
});

test("malformed replies and unsafe names post nothing", async () => {
  const bad = fakeRest({ 1: { head_sha: 7 as unknown as string, status: "completed", conclusion: "failure" } });
  await assert.rejects(Effect.runPromise(rerunFailedChecks(bad.rest, input([1]))));
  assert.deepEqual(posts(bad.calls), []);
  for (const repository of ["owner/../x", "owner", "owner/repo/extra", "own er/repo"]) {
    const { rest, calls } = fakeRest({ 1: { head_sha: HEAD, status: "completed", conclusion: "failure" } });
    await assert.rejects(Effect.runPromise(rerunFailedChecks(rest, { ...input([1]), repository })));
    assert.equal(calls.length, 0, repository);
  }
  const { rest, calls } = fakeRest({ 1: { head_sha: HEAD, status: "completed", conclusion: "failure" } });
  await assert.rejects(Effect.runPromise(rerunFailedChecks(rest, { ...input([1]), headSha: "main" })));
  assert.equal(calls.length, 0);
});

test("the write request requires the head the viewer saw and nothing else", () => {
  const key = { cwd: "/repo", host: "github.com", repository: "owner/repo", number: 7,
    credential: { provider: "github", origin: "https://github.com", account: null, sourceFingerprint: "fixture", value: "fixture-secret" } };
  assert.equal(parseWriteRequest("pr.run_action", { ...key, action: "rerun-failed-checks", headSha: HEAD }).input.headSha, HEAD);
  for (const extra of [{}, { headSha: "" }, { headSha: HEAD, mergeMethod: "merge" }, { headSha: HEAD, stackNumber: 2 }]) {
    assert.throws(() => parseWriteRequest("pr.run_action", { ...key, action: "rerun-failed-checks", ...extra }), { code: "bad_request" }, JSON.stringify(extra));
  }
});

test("a run on the same commit that is not this pull request's is never re-run", async () => {
  const failed = { head_sha: HEAD, status: "completed", conclusion: "failure" };
  const { rest, calls } = fakeRest({
    1: { ...failed, pull_requests: [{ number: 8 }] },
    2: { ...failed, event: "schedule", pull_requests: [] },
    3: { ...failed, event: "push", head_branch: "main", pull_requests: [] },
    4: { ...failed, event: "push", pull_requests: [] },
    5: { ...failed, head_repository: { full_name: "someone/repo" }, pull_requests: [] },
    6: { ...failed, pull_requests: [] },
    7: { ...failed, head_repository: { full_name: "someone/repo" } },
    8: { ...failed, head_branch: null },
  });
  const outcome = await Effect.runPromise(rerunFailedChecks(rest, input([1, 2, 3, 4, 5, 6, 7, 8])));
  assert.deepEqual(outcome, { rerun: 2, failed: 0, skipped: 6, refused: false });
  assert.deepEqual(posts(calls), ["repos/owner/repo/actions/runs/4/rerun-failed-jobs", "repos/owner/repo/actions/runs/6/rerun-failed-jobs"]);
  const fork = fakeRest({ 1: { ...failed, head_repository: { full_name: "fork/repo" }, pull_requests: [] } });
  const forked = await Effect.runPromise(rerunFailedChecks(fork.rest, { ...input([1]), target: { ...target, headRepository: "Fork/Repo" } }));
  assert.equal(forked.rerun, 1);
});
