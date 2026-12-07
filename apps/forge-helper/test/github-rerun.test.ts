import assert from "node:assert/strict";
import { test } from "node:test";
import * as Effect from "effect/Effect";
import { failedRunIds, rerunFailedChecks, type RestCall } from "../src/drivers/github-rerun.ts";

const HEAD = "a".repeat(40);
const OTHER = "b".repeat(40);
const run = (id: number, conclusion: string | null, sha = HEAD, status = "completed") => ({ id, head_sha: sha, status, conclusion });

function fakeRest(pages: unknown[][], posts: Record<number, number | "throw403" | "throw"> = {}) {
  const calls: { method?: string | undefined; path: string }[] = [];
  const rest: RestCall = (input) => {
    calls.push({ method: input.method, path: input.path });
    if (input.method === "POST") {
      const id = Number(/runs\/(\d+)\/rerun-failed-jobs$/u.exec(input.path)?.[1]);
      const outcome = posts[id] ?? 201;
      if (outcome === "throw403") return Effect.fail({ _tag: "GitHubApiAuthenticationError", status: 403 });
      if (outcome === "throw") return Effect.fail({ _tag: "GitHubApiRequestError" });
      return Effect.succeed({ status: outcome, headers: {}, body: "", truncated: false, invalidUtf8: false });
    }
    const page = Number(/page=(\d+)$/u.exec(input.path)?.[1]);
    return Effect.succeed({ status: 200, headers: {}, body: JSON.stringify({ workflow_runs: pages[page - 1] ?? [] }), truncated: false, invalidUtf8: false });
  };
  return { rest, calls };
}

const input = { host: "github.com", repository: "owner/repo", headSha: HEAD };

test("only completed, failed runs of exactly this head are re-run", async () => {
  const { rest, calls } = fakeRest([[run(1, "failure"), run(2, "success"), run(3, "timed_out"), run(4, "cancelled"),
    run(5, "startup_failure"), run(6, "failure", OTHER), run(7, null, HEAD, "in_progress"), run(8, "action_required"), run(9, "skipped")]]);
  const outcome = await Effect.runPromise(rerunFailedChecks(rest, input));
  assert.deepEqual(outcome, { rerun: 4, failed: 0, refused: false });
  assert.deepEqual(calls.filter((call) => call.method === "POST").map((call) => call.path), [1, 3, 4, 5].map((id) => "repos/owner/repo/actions/runs/" + id + "/rerun-failed-jobs"));
  assert.equal(calls[0]?.path, "repos/owner/repo/actions/runs?head_sha=" + HEAD + "&status=completed&per_page=100&page=1");
});

test("pages are read until a short page, at most three", async () => {
  const full = (base: number) => Array.from({ length: 100 }, (_, index) => run(base + index, index === 0 ? "failure" : "success"));
  const { rest, calls } = fakeRest([full(1000), full(2000), full(3000), [run(9, "failure")]]);
  const ids = await Effect.runPromise(failedRunIds(rest, input));
  assert.deepEqual(ids, [1000, 2000, 3000]);
  assert.equal(calls.length, 3);
});

test("nothing failed: nothing is posted", async () => {
  const { rest, calls } = fakeRest([[run(1, "success")]]);
  assert.deepEqual(await Effect.runPromise(rerunFailedChecks(rest, input)), { rerun: 0, failed: 0, refused: false });
  assert.equal(calls.length, 1);
});

test("refused and partial re-runs are reported, not claimed", async () => {
  const refused = fakeRest([[run(1, "failure"), run(2, "failure")]], { 1: "throw403", 2: 403 });
  assert.deepEqual(await Effect.runPromise(rerunFailedChecks(refused.rest, input)), { rerun: 0, failed: 2, refused: true });
  const partial = fakeRest([[run(1, "failure"), run(2, "failure")]], { 2: "throw" });
  assert.deepEqual(await Effect.runPromise(rerunFailedChecks(partial.rest, input)), { rerun: 1, failed: 1, refused: false });
});

test("malformed replies and unsafe names fail before any re-run", async () => {
  const bad = fakeRest([[{ id: "1", head_sha: HEAD, status: "completed", conclusion: "failure" }]]);
  await assert.rejects(Effect.runPromise(rerunFailedChecks(bad.rest, input)));
  assert.equal(bad.calls.filter((call) => call.method === "POST").length, 0);
  for (const repository of ["owner/../x", "owner", "owner/repo/extra", "own er/repo"]) {
    const { rest, calls } = fakeRest([[run(1, "failure")]]);
    await assert.rejects(Effect.runPromise(rerunFailedChecks(rest, { ...input, repository })));
    assert.equal(calls.length, 0, repository);
  }
  const { rest, calls } = fakeRest([[run(1, "failure")]]);
  await assert.rejects(Effect.runPromise(rerunFailedChecks(rest, { ...input, headSha: "main" })));
  assert.equal(calls.length, 0);
});
