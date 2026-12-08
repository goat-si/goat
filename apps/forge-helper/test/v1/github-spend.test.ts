import assert from "node:assert/strict";
import { test } from "node:test";
import * as Clock from "effect/Clock";
import * as Effect from "effect/Effect";
import * as Layer from "effect/Layer";
import * as Redacted from "effect/Redacted";
import * as GitHubCredentials from "../../v1/packages/source-control-github/src/server/GitHubCredentials.ts";
import * as GitHubQuota from "../../v1/packages/source-control-github/src/server/GitHubQuota.ts";
import * as GitHubRequestPolicy from "../../v1/packages/source-control-github/src/server/GitHubRequestPolicy.ts";
import { withRateLimitCost } from "../../v1/packages/source-control-github/src/server/gitHubGraphQlClient.ts";
import * as SourceControlRateLimit from "../../v1/packages/source-control-core/src/server/SourceControlRateLimit.ts";
import { makeGitHubAdapter } from "../../src/drivers/github.ts";
import { credential, harness, key, response, signal } from "./github-harness.ts";

const HOUR = 3_600_000;
const T0 = Date.parse("2026-12-08T10:00:00.000Z");

const pr = {
  number: 7, state: "OPEN", mergeable: "MERGEABLE", mergeStateStatus: "CLEAN", isDraft: false, headRefOid: "abc", updatedAt: "2026-12-07T00:00:00Z",
  comments: { totalCount: 3, nodes: [] }, reviews: { totalCount: 2, nodes: [] }, reviewThreads: { totalCount: 1 },
  mergeQueueRemovals: { filteredCount: 0 }, commits: { nodes: [{ commit: { statusCheckRollup: null } }] },
};
const items = [{ repository: "acme/web", number: 7 }];
type Op = { operation: string; calls: number; graphqlCalls: number; graphqlPoints: number; estimatedCalls: number; estimatedPoints: number; restCalls: number; notModified: number; refused: number; held: number; unanswered: number; routes: Array<{ route: string; calls: number; notModified: number }> };
type Report = { windows: Array<{ startMs: number; operations: Op[] }> };
const current = (report: Report) => report.windows.at(-1)?.operations ?? [];
const op = (report: Report, name: string) => current(report).find((entry) => entry.operation === name);

test("GraphQL spend is counted per operation from GitHub's rateLimit.cost", async () => {
  const h = harness((request) => {
    assert.match(request.query, /goatRateLimit:rateLimit\{cost\}/u);
    return { body: { data: { goatRateLimit: { cost: 3 }, p0: { nameWithOwner: "acme/web", pullRequest: pr } } } };
  });
  try {
    const adapter = await makeGitHubAdapter(h.runtime);
    for (let index = 0; index < 2; index++) {
      const result = await adapter.writePullRequest!("pr.watch_fingerprints", key, { items }, credential("synthetic-spend"), signal()) as { fingerprints: unknown[] };
      assert.ok(result.fingerprints[0], "the injected field never reaches the decoder");
    }
    const report = await adapter.spendReport!(credential("synthetic-spend"), signal()) as Report;
    const batch = op(report, "watchFingerprintBatch");
    assert.equal(batch?.calls, 2);
    assert.equal(batch?.graphqlCalls, 2);
    assert.equal(batch?.graphqlPoints, 6);
    assert.equal(batch?.estimatedCalls, 0);
    assert.ok(!JSON.stringify(report).includes("synthetic-spend"));
  } finally { await h.runtime.dispose(); }
});

test("a REST 304 costs nothing and routes are bounded templates without ids or query strings", async () => {
  const head = "a".repeat(40);
  const h = harness((request) => {
    if (request.url.includes("/actions/runs?")) return request.ifNoneMatch ? { status: 304 } : { headers: { etag: '"runs"' }, body: { total_count: 0, workflow_runs: [] } };
    return response(request, "Pull request 7", { state: "OPEN", headRefOid: head });
  });
  try {
    const adapter = await makeGitHubAdapter(h.runtime);
    await adapter.getPullRequestWorkflowRuns!(key, credential("one", "alice"), signal());
    await adapter.getPullRequestWorkflowRuns!(key, credential("one", "alice"), signal());
    const report = await adapter.spendReport!(credential("one", "alice"), signal()) as Report;
    const rest = current(report).filter((entry) => entry.restCalls + entry.notModified > 0);
    // Each read asks two run pages (unfinished and all): the first read pays, the second revalidates.
    assert.deepEqual(rest.map((entry) => [entry.operation, entry.restCalls, entry.notModified]).sort(), [["listUnfinishedWorkflowRuns", 1, 1], ["readWorkflowRuns", 1, 1]]);
    const routes = new Set(rest.flatMap((entry) => entry.routes.map((route) => route.route)));
    assert.deepEqual([...routes], ["GET /repos/{owner}/{repo}/actions/runs"]);
    // The fake GraphQL answer names no cost: the detail read is an estimate, never zero.
    assert.equal(op(report, "getPullRequestDetail")?.estimatedPoints, 2);
    const text = JSON.stringify(report);
    for (const leak of ["acme", "web", "per_page", head, "?"]) assert.ok(!text.includes(leak), leak);
  } finally { await h.runtime.dispose(); }
});

test("spend is kept per credential", async () => {
  const h = harness(() => ({ body: { data: { goatRateLimit: { cost: 1 }, p0: { nameWithOwner: "acme/web", pullRequest: pr } } } }));
  try {
    const adapter = await makeGitHubAdapter(h.runtime);
    await adapter.writePullRequest!("pr.watch_fingerprints", key, { items }, credential("token-a", "alice"), signal());
    const bob = await adapter.spendReport!(credential("token-b", "bob"), signal()) as Report;
    assert.deepEqual(current(bob), []);
    const alice = await adapter.spendReport!(credential("token-a", "alice"), signal()) as Report;
    assert.equal(op(alice, "watchFingerprintBatch")?.graphqlPoints, 1);
  } finally { await h.runtime.dispose(); }
});

const credentials = Layer.succeed(GitHubCredentials.GitHubCredentials, GitHubCredentials.GitHubCredentials.of({
  get: (host: string) => Effect.succeed({ host, token: Redacted.make("policy-token"), source: "gh" as const, fingerprint: "fp" }),
  invalidate: () => Effect.void,
} as never));
const policyLayer = GitHubRequestPolicy.layer.pipe(Layer.provide(credentials), Layer.provideMerge(GitHubQuota.layer), Layer.provideMerge(SourceControlRateLimit.layer));
function fixedClock(now: { value: number }): Clock.Clock {
  return {
    currentTimeMillisUnsafe: () => now.value, currentTimeMillis: Effect.sync(() => now.value),
    monotonicTimeNanosUnsafe: () => BigInt(now.value) * 1_000_000n, monotonicTimeNanos: Effect.sync(() => BigInt(now.value) * 1_000_000n),
    currentTimeNanosUnsafe: () => BigInt(now.value) * 1_000_000n, currentTimeNanos: Effect.sync(() => BigInt(now.value) * 1_000_000n),
    sleep: () => Effect.void,
  };
}
const runPolicy = <A, E>(now: { value: number }, body: (policy: GitHubRequestPolicy.GitHubRequestPolicy["Service"]) => Effect.Effect<A, E>) =>
  Effect.runPromise(Effect.gen(function* () { return yield* body(yield* GitHubRequestPolicy.GitHubRequestPolicy); }).pipe(
    Effect.provideService(SourceControlRateLimit.CredentialScope, "scope-a"),
    Effect.provide(policyLayer),
    Effect.provideService(Clock.Clock, fixedClock(now)),
  ));
const spendOf = (policy: GitHubRequestPolicy.GitHubRequestPolicy["Service"]) => Effect.map(policy.spend("github.com"), (windows) => ({ windows }) as unknown as Report);
const ok = (graphqlCost?: number) => () => Effect.succeed({ _tag: "Ok" as const, value: 1, status: 200, headers: {}, ...(graphqlCost === undefined ? {} : { graphqlCost }) });
const graphql = (operation: string) => ({ host: "github.com", operation, resource: "graphql", allowReserve: true });

test("operations beyond the bound share one other bucket", async () => {
  const report = await runPolicy({ value: T0 }, (policy) => Effect.gen(function* () {
    for (let index = 0; index < 70; index++) yield* policy.request(graphql(`op${index}`), ok(1));
    return yield* spendOf(policy);
  }));
  const ops = current(report);
  assert.equal(ops.length, 65);
  assert.equal(op(report, "other")?.graphqlPoints, 6);
  assert.equal(ops.reduce((sum, entry) => sum + entry.calls, 0), 70);
});

test("a GraphQL answer without a cost is an estimate, refusals and held requests are counted", async () => {
  const now = { value: T0 };
  const report = await runPolicy(now, (policy) => Effect.gen(function* () {
    yield* policy.request(graphql("mutate"), ok());
    const reset = String(Math.floor((T0 + HOUR) / 1000));
    yield* Effect.exit(policy.request(graphql("watch"), () => Effect.succeed({ _tag: "RateLimited" as const, status: 403, headers: { "x-ratelimit-remaining": "0", "x-ratelimit-reset": reset, "x-ratelimit-resource": "graphql" }, limitKind: "primary" as const })));
    yield* Effect.exit(policy.request({ ...graphql("watch"), allowReserve: false }, ok(1)));
    return yield* spendOf(policy);
  }));
  assert.equal(op(report, "mutate")?.estimatedCalls, 1);
  assert.equal(op(report, "mutate")?.estimatedPoints, 1);
  assert.equal(op(report, "mutate")?.graphqlPoints, 0);
  assert.equal(op(report, "watch")?.refused, 1);
  assert.equal(op(report, "watch")?.held, 1);
  assert.equal(op(report, "watch")?.graphqlPoints, 0);
});

test("spend keeps the current and the previous hour only", async () => {
  const now = { value: T0 + 5 * 60_000 };
  const report = await runPolicy(now, (policy) => Effect.gen(function* () {
    yield* policy.request(graphql("first"), ok(2));
    now.value += HOUR;
    yield* policy.request(graphql("second"), ok(3));
    const two = yield* spendOf(policy);
    now.value += 2 * HOUR;
    const later = yield* spendOf(policy);
    return { two, later };
  }));
  const { two, later } = report;
  assert.deepEqual(two.windows.map((window) => window.startMs), [T0, T0 + HOUR]);
  assert.equal(two.windows[0]!.operations[0]!.operation, "first");
  assert.equal(two.windows[1]!.operations[0]!.graphqlPoints, 3);
  assert.deepEqual(later.windows, []);
});

test("rateLimit{cost} is added to query operations only", () => {
  assert.equal(withRateLimitCost("query A($a:String!){repository(owner:$a){id}}"), "query A($a:String!){goatRateLimit:rateLimit{cost} repository(owner:$a){id}}");
  assert.equal(withRateLimitCost("{viewer{login}}"), "{goatRateLimit:rateLimit{cost} viewer{login}}");
  assert.equal(withRateLimitCost('query B($q:String="a{b"){search(query:$q){issueCount}}'), 'query B($q:String="a{b"){goatRateLimit:rateLimit{cost} search(query:$q){issueCount}}');
  assert.equal(withRateLimitCost("mutation M{addComment(input:{}){clientMutationId}}"), undefined);
  assert.equal(withRateLimitCost("query C{goatRateLimit:rateLimit{cost}}"), undefined);
});

test("REST routes are templates from a fixed vocabulary", () => {
  const route = GitHubRequestPolicy.restRouteTemplate;
  assert.equal(route("GET", "/repos/acme/web/pulls/7/files"), "GET /repos/{owner}/{repo}/pulls/{n}/files");
  assert.equal(route("GET", "/api/v3/repos/acme/web/commits/" + "b".repeat(40) + "/check-runs"), "GET /repos/{owner}/{repo}/commits/{sha}/check-runs");
  assert.equal(route("GET", "/repos/acme/web/contents/src/secret/file.ts"), "GET /repos/{owner}/{repo}/contents/{path}");
  assert.equal(route("GET", "/repos/acme/web/git/ref/heads/feature/x"), "GET /repos/{owner}/{repo}/git/ref/{ref}");
  assert.equal(route("POST", "/repos/acme/web/issues/9/comments"), "POST /repos/{owner}/{repo}/issues/{n}/comments");
  assert.equal(route("GET", "/user"), "GET /user");
  assert.equal(route("GET", "/repos/acme/web/compare/main...feature"), "GET /repos/{owner}/{repo}/compare/{range}");
  assert.equal(route("GET", "/repos/acme/web/weird-private-word/7"), "GET /repos/{owner}/{repo}/{}/{n}");
});

