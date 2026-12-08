import { strict as assert } from "node:assert";
import { test } from "node:test";
import * as Effect from "effect/Effect";
import { readDeployments, reviewDeployment } from "../src/drivers/github-deployments.ts";
import { isDeployments } from "../src/pr-reads.ts";
import { parseWriteRequest } from "../src/pr-writes.ts";
import { createServer } from "../src/server.ts";

const headSha = "a".repeat(40);
const target = { number: 42, headBranch: "topic", headRepository: "owner/repo" };
const base = { host: "github.com", repository: "owner/repo", headSha, target };
const run = { id: 7, head_sha: headSha, repository: { full_name: "owner/repo" }, head_repository: { full_name: "owner/repo" }, head_branch: "topic", event: "pull_request", pull_requests: [{ number: 42 }], status: "waiting" };
const confirmedHead = () => Effect.succeed(true);
const pending = [{ environment: { id: 4, name: "production" }, current_user_can_approve: true }];
const response = (body: unknown, status = 200) => ({ status, body: JSON.stringify(body), headers: {}, truncated: false, invalidUtf8: false });

test("reads bounded head deployments, latest status and waiting reviews", async () => {
  const rest = (input: { path: string }) => Effect.succeed(response(input.path.includes("/deployments?") ? [{ id: 1, sha: headSha, environment: "production" }] : input.path.includes("/statuses?") ? [{ state: "success", environment_url: "https://example.test/" }] : input.path.includes("pending_deployments") ? pending : { total_count: 1, workflow_runs: [run] }));
  const page = await Effect.runPromise(readDeployments(rest, base));
  assert.deepEqual(page, { headSha, deployments: [{ id: 1, environment: "production", state: "success", environmentUrl: "https://example.test/" }], pendingReviews: [{ runId: 7, environments: [{ id: 4, name: "production" }], canApprove: true }], truncated: false });
});

test("review revalidates run and reviewer and makes a single guarded POST", async () => {
  const calls: Array<{ method?: string; path: string; body?: unknown }> = [];
  const rest = (input: { method?: string; path: string; body?: unknown }) => {
    calls.push(input);
    return Effect.succeed(response(input.method === "POST" ? [{ id: 1, sha: headSha }] : input.path.endsWith("pending_deployments") ? pending : run));
  };
  assert.equal(await Effect.runPromise(reviewDeployment(rest, { ...base, runId: 7, environmentIds: [4], state: "approved", comment: "ship" }, confirmedHead)), true);
  assert.deepEqual(calls.map((call) => call.method), ["GET", "GET", "POST"]);
  assert.deepEqual(calls[2]?.body, { environment_ids: [4], state: "approved", comment: "ship" });
});

test("refuses wrong head, repository, event and non-reviewer without POST", async () => {
  for (const change of [{ head_sha: "b".repeat(40) }, { repository: { full_name: "owner/other" } }, { head_repository: { full_name: "owner/other" } }, { event: "schedule" }, { event: "workflow_dispatch" }, { head_branch: "other" }, { pull_requests: [{ number: 43 }] }, { status: "completed" }]) {
    let posts = 0;
    const rest = (input: { method?: string }) => { if (input.method === "POST") posts++; return Effect.succeed(response({ ...run, ...change })); };
    assert.equal(await Effect.runPromise(reviewDeployment(rest, { ...base, runId: 7, environmentIds: [4], state: "rejected", comment: "" }, confirmedHead)), false);
    assert.equal(posts, 0);
  }
  let posts = 0;
  const rest = (input: { method?: string; path: string }) => { if (input.method === "POST") posts++; return Effect.succeed(response(input.path.endsWith("pending_deployments") ? [{ ...pending[0], current_user_can_approve: false }] : run)); };
  assert.equal(await Effect.runPromise(reviewDeployment(rest, { ...base, runId: 7, environmentIds: [4], state: "approved", comment: "" }, confirmedHead)), false);
  assert.equal(posts, 0);
});

test("a failed eligibility read refuses before dispatch", async () => {
  for (const failureAt of ["run", "pending"]) {
    let posts = 0;
    const rest = (input: { method?: string; path: string }) => {
      if (input.method === "POST") { posts++; return Effect.succeed(response([])); }
      if (failureAt === "run" || input.path.endsWith("pending_deployments")) return Effect.fail("read failed");
      return Effect.succeed(response(run));
    };
    assert.equal(await Effect.runPromise(reviewDeployment(rest, { ...base, runId: 7, environmentIds: [4], state: "approved", comment: "" }, confirmedHead)), false);
    assert.equal(posts, 0);
  }
});

test("a PR head that moves after eligibility is rechecked before the POST", async () => {
  let posts = 0;
  const rest = (input: { method?: string; path: string }) => { if (input.method === "POST") posts++; return Effect.succeed(response(input.path.endsWith("pending_deployments") ? pending : run)); };
  assert.equal(await Effect.runPromise(reviewDeployment(rest, { ...base, runId: 7, environmentIds: [4], state: "approved", comment: "" }, () => Effect.succeed(false))), false);
  assert.equal(posts, 0);
});

test("duplicate pending environments never authorize a review", async () => {
  let posts = 0;
  const duplicate = [pending[0], { ...pending[0], current_user_can_approve: false }];
  const rest = (input: { method?: string; path: string }) => { if (input.method === "POST") posts++; return Effect.succeed(response(input.path.endsWith("pending_deployments") ? duplicate : run)); };
  assert.equal(await Effect.runPromise(reviewDeployment(rest, { ...base, runId: 7, environmentIds: [4], state: "approved", comment: "" }, confirmedHead)), false);
  assert.equal(posts, 0);
});

test("refuses an environment that is not among the viewer's pending reviews", async () => {
  let posts = 0;
  const rest = (input: { method?: string; path: string }) => { if (input.method === "POST") posts++; return Effect.succeed(response(input.path.endsWith("pending_deployments") ? pending : run)); };
  assert.equal(await Effect.runPromise(reviewDeployment(rest, { ...base, runId: 7, environmentIds: [5], state: "approved", comment: "" }, confirmedHead)), false);
  assert.equal(posts, 0);
});

test("does not retry an ambiguous deployment review POST", async () => {
  let posts = 0;
  const rest = (input: { method?: string; path: string }) => input.method === "POST" ? (posts++, Effect.fail("lost response")) : Effect.succeed(response(input.path.endsWith("pending_deployments") ? pending : run));
  await assert.rejects(Effect.runPromise(reviewDeployment(rest, { ...base, runId: 7, environmentIds: [4], state: "approved", comment: "" }, confirmedHead)));
  assert.equal(posts, 1);
});

test("a malformed successful POST remains an unknown outcome", async () => {
  let posts = 0;
  const rest = (input: { method?: string; path: string }) => { if (input.method === "POST") { posts++; return Effect.succeed(response({ unexpected: true })); } return Effect.succeed(response(input.path.endsWith("pending_deployments") ? pending : run)); };
  await assert.rejects(Effect.runPromise(reviewDeployment(rest, { ...base, runId: 7, environmentIds: [4], state: "approved", comment: "" }, confirmedHead)));
  assert.equal(posts, 1);
});

test("bounds deployment pages and strips insecure environment links", async () => {
  const entries = Array.from({ length: 31 }, (_, index) => ({ id: index + 1, sha: headSha, environment: `preview-${index}` }));
  const rest = (input: { path: string }) => Effect.succeed(response(input.path.includes("/deployments?") ? entries : input.path.includes("/statuses?") ? [{ state: "pending", environment_url: "http://example.test/" }] : { total_count: 0, workflow_runs: [] }));
  const result = await Effect.runPromise(readDeployments(rest, base));
  assert.equal(result.truncated, true);
  assert.equal(result.deployments.length, 30);
  assert.ok(result.deployments.every((entry) => entry.environmentUrl === null));
  assert.equal(isDeployments(result), true);
  assert.equal(isDeployments({ ...result, deployments: [{ ...result.deployments[0], environmentUrl: "https://user:secret@example.test/" }] }), false);
  assert.equal(isDeployments({ ...result, deployments: [result.deployments[0], result.deployments[0]] }), false);
  assert.equal(isDeployments({ ...result, pendingReviews: [{ runId: 7, environments: [{ id: 4, name: "production" }, { id: 4, name: "production" }], canApprove: true }] }), false);
});

test("reports truncation when a waiting run has more than 30 pending environments", async () => {
  const environments = Array.from({ length: 31 }, (_, index) => ({ environment: { id: index + 1, name: `env-${index}` }, current_user_can_approve: true }));
  const rest = (input: { path: string }) => Effect.succeed(response(input.path.includes("/deployments?") ? [] : input.path.endsWith("pending_deployments") ? environments : { total_count: 1, workflow_runs: [run] }));
  const result = await Effect.runPromise(readDeployments(rest, base));
  assert.equal(result.pendingReviews.length, 0);
  assert.equal(result.truncated, true);
});

test("preserves head deployments but marks reviews incomplete without head repository metadata", async () => {
  const rest = (input: { path: string }) => Effect.succeed(response(input.path.includes("/deployments?") ? [{ id: 1, sha: headSha, environment: "preview" }] : input.path.includes("/statuses?") ? [] : { total_count: 1, workflow_runs: [run] }));
  const result = await Effect.runPromise(readDeployments(rest, { ...base, target: null }));
  assert.equal(result.deployments.length, 1);
  assert.deepEqual(result.pendingReviews, []);
  assert.equal(result.truncated, true);
});

test("marks a skipped unassociated waiting run as incomplete", async () => {
  const rest = (input: { path: string }) => Effect.succeed(response(input.path.includes("/deployments?") ? [] : { total_count: 1, workflow_runs: [{ ...run, head_repository: null }] }));
  const result = await Effect.runPromise(readDeployments(rest, base));
  assert.deepEqual(result.pendingReviews, []);
  assert.equal(result.truncated, true);
});

test("rejects inconsistent waiting-run counts instead of presenting complete data", async () => {
  const rest = (input: { path: string }) => Effect.succeed(response(input.path.includes("/deployments?") ? [] : { total_count: 0, workflow_runs: [run] }));
  await assert.rejects(Effect.runPromise(readDeployments(rest, base)));
});

test("rejects duplicate deployments and marks duplicate runs incomplete", async () => {
  const deployment = { id: 1, sha: headSha, environment: "preview" };
  const duplicateDeployments = (input: { path: string }) => Effect.succeed(response(input.path.includes("/deployments?") ? [deployment, deployment] : []));
  await assert.rejects(Effect.runPromise(readDeployments(duplicateDeployments, base)));
  const duplicateRuns = (input: { path: string }) => Effect.succeed(response(input.path.includes("/deployments?") ? [] : input.path.endsWith("pending_deployments") ? pending : { total_count: 2, workflow_runs: [run, run] }));
  const result = await Effect.runPromise(readDeployments(duplicateRuns, base));
  assert.equal(result.pendingReviews.length, 1);
  assert.equal(result.truncated, true);
});

test("review action requires a head, unique environment ids, and bounded comment", () => {
  const params = { cwd: "/repo", host: "github.com", repository: "owner/repo", number: 42, credential: { provider: "github", origin: "https://github.com", account: null, sourceFingerprint: "fixture", value: "fixture-token" } };
  assert.equal(parseWriteRequest("pr.run_action", { ...params, action: "approve-deployment", headSha, runId: 7, environmentIds: [4], message: "" }).input.runId, 7);
  for (const bad of [{ runId: 7, environmentIds: [4] }, { headSha, runId: 7, environmentIds: [] }, { headSha, runId: 7, environmentIds: [4, 4] }, { headSha, runId: 7, environmentIds: [4], message: "x".repeat(1025) }, { headSha, runId: 7, environmentIds: [4], mergeMethod: "merge" }]) assert.throws(() => parseWriteRequest("pr.run_action", { ...params, action: "approve-deployment", ...bad }));
  assert.throws(() => parseWriteRequest("pr.run_action", { ...params, action: "approve-deployment", headSha, runId: 7, environmentIds: [4], workflowId: 2, workflowInputs: {} }));
  assert.throws(() => parseWriteRequest("pr.run_action", { ...params, action: "dispatch-workflow", headSha, workflowId: 2, workflowInputs: {}, environmentIds: [4] }));
});

test("helper deployment read exposes only validated bounded data", async () => {
  const replies: Array<Record<string, unknown>> = [];
  let unsafe = false;
  const server = createServer({ makeDriver: () => ({ getPullRequest: async () => { throw Error("unexpected"); }, getPullRequestDeployments: async () => ({ headSha, deployments: [{ id: 1, environment: "preview", state: "success", environmentUrl: unsafe ? "http://example.test/" : "https://example.test/" }], pendingReviews: [], truncated: false }) }), write: (line, done) => { replies.push(JSON.parse(line)); done(); }, diagnostic: () => {}, exit: () => {} });
  const tick = () => new Promise<void>((resolve) => setImmediate(resolve));
  server.handleLine(JSON.stringify({ id: 1, method: "initialize", params: { protocol: 1, driver: "fake" } })); await tick();
  const params = { cwd: "/repo", host: "github.com", repository: "owner/repo", number: 42, credential: { provider: "github", origin: "https://github.com", account: null, sourceFingerprint: "fixture", value: "fixture-token" } };
  server.handleLine(JSON.stringify({ id: 2, method: "pr.deployments", params })); await tick();
  assert.equal((replies.find((reply) => reply.id === 2)?.result as { headSha: string }).headSha, headSha);
  unsafe = true;
  server.handleLine(JSON.stringify({ id: 3, method: "pr.deployments", params })); await tick();
  assert.equal((replies.find((reply) => reply.id === 3)?.error as { code: string }).code, "transport");
  await server.close();
});

test("helper reports an ambiguous review response as unknown without replay", async () => {
  const replies: Array<Record<string, unknown>> = [];
  let writes = 0;
  const server = createServer({ makeDriver: () => ({ getPullRequest: async () => { throw Error("unexpected"); }, writePullRequest: async () => { writes++; throw Error("lost response"); } }), write: (line, done) => { replies.push(JSON.parse(line)); done(); }, diagnostic: () => {}, exit: () => {} });
  const tick = () => new Promise<void>((resolve) => setImmediate(resolve));
  server.handleLine(JSON.stringify({ id: 1, method: "initialize", params: { protocol: 1, driver: "fake" } })); await tick();
  server.handleLine(JSON.stringify({ id: 2, method: "pr.run_action", params: { cwd: "/repo", host: "github.com", repository: "owner/repo", number: 42, credential: { provider: "github", origin: "https://github.com", account: null, sourceFingerprint: "fixture", value: "fixture-token" }, action: "approve-deployment", headSha, runId: 7, environmentIds: [4] } })); await tick();
  assert.equal((replies.find((reply) => reply.id === 2)?.error as { code: string }).code, "result_unknown");
  assert.equal(writes, 1);
  await server.close();
});
