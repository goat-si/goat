import assert from "node:assert/strict";
import { test } from "node:test";
import * as Effect from "effect/Effect";
import * as GitHubQuota from "../../../../packages/v1/source-control-github/src/server/GitHubQuota.ts";
import * as SourceControlRateLimit from "../../../../packages/v1/source-control-core/src/server/SourceControlRateLimit.ts";
import { makeGitHubAdapter } from "../../src/drivers/github.ts";
import { credential, harness, key, signal } from "./github-harness.ts";

const run = <A, E>(effect: Effect.Effect<A, E, GitHubQuota.GitHubQuota>) =>
  Effect.runPromise(effect.pipe(Effect.provideService(SourceControlRateLimit.CredentialScope, "scope-a"), Effect.provide(GitHubQuota.layer)));
const headers = (resource: string, remaining: number, resetAtMs: number) => ({
  "x-ratelimit-resource": resource, "x-ratelimit-limit": "5000", "x-ratelimit-remaining": String(remaining), "x-ratelimit-reset": String(Math.floor(resetAtMs / 1000)),
});

test("a restored reserve gives way to the real balance GitHub reports", async () => {
  const until = Date.now() + 3_600_000;
  await run(Effect.gen(function* () {
    const quota = yield* GitHubQuota.GitHubQuota;
    yield* quota.restore("github.com", until);
    assert.equal((yield* Effect.exit(quota.admit("github.com", "graphql", { allowReserve: false })))._tag, "Failure");
    // The restored pause covered both resources until the latest reset; GraphQL's own window
    // resets sooner and has plenty left.
    yield* quota.observe("github.com", headers("graphql", 4948, Date.now() + 600_000));
    assert.equal((yield* Effect.exit(quota.admit("github.com", "graphql", { allowReserve: false })))._tag, "Success");
    // A real reserve still refuses background reads until its reset.
    yield* quota.observe("github.com", headers("core", 100, Date.now() + 600_000));
    assert.equal((yield* Effect.exit(quota.admit("github.com", "core", { allowReserve: false })))._tag, "Failure");
    assert.equal((yield* Effect.exit(quota.admit("github.com", "core", { allowReserve: true })))._tag, "Success");
  }));
});

const pr = {
  number: 7, state: "OPEN", mergeable: "MERGEABLE", mergeStateStatus: "CLEAN", isDraft: false, headRefOid: "abc", updatedAt: "2026-12-07T00:00:00Z",
  comments: { totalCount: 0, nodes: [] }, reviews: { totalCount: 0, nodes: [] }, reviewThreads: { totalCount: 0 },
  mergeQueueRemovals: { filteredCount: 0 }, commits: { nodes: [{ commit: { statusCheckRollup: null } }] },
};
const items = [{ repository: "acme/web", number: 7 }];
const limits = (graphql: number, reset: number) => ({ body: { resources: { core: { limit: 5000, remaining: 2849, used: 2151, reset }, graphql: { limit: 5000, remaining: graphql, used: 5000 - graphql, reset } } } });

test("a restored reserve is checked against GitHub's free rate_limit answer before refusing", async () => {
  const reset = Math.floor(Date.now() / 1000) + 3600;
  let graphql = 4948;
  const h = harness((request) => new URL(request.url).pathname.endsWith("/rate_limit")
    ? limits(graphql, reset)
    : { body: { data: { p0: { nameWithOwner: "acme/web", pullRequest: pr } } } });
  try {
    const adapter = await makeGitHubAdapter(h.runtime);
    const owner = credential("synthetic-probe");
    await adapter.restorePauses(owner, [{ mechanism: "primary-quota-reserve", until: reset * 1000 }], signal());
    const result = await adapter.writePullRequest!("pr.watch_fingerprints", key, { items }, owner, signal()) as { fingerprints: unknown[] };
    assert.ok(result.fingerprints[0]);
    assert.deepEqual(h.requests.map((r) => new URL(r.url).pathname), ["/rate_limit", "/graphql"]);
    assert.ok(h.requests.every((r) => r.authorization === "Bearer synthetic-probe"));
    assert.deepEqual(await adapter.pauseUpdates(owner, signal()), [], "nothing is paused once GitHub shows quota");
    // A real reserve keeps refusing background reads, and GitHub is asked at most once a minute.
    graphql = 100;
    const other = credential("synthetic-low", "low");
    await adapter.restorePauses(other, [{ mechanism: "primary-quota-reserve", until: reset * 1000 }], signal());
    for (let attempt = 0; attempt < 2; attempt++) {
      await assert.rejects(adapter.writePullRequest!("pr.watch_fingerprints", key, { items }, other, signal()), (error: any) => error.code === "rate_limited");
    }
    assert.deepEqual(h.requests.slice(2).map((r) => new URL(r.url).pathname), ["/rate_limit"]);
  } finally { await h.runtime.dispose(); }
});

test("a restore never replaces a balance this helper saw on GitHub", async () => {
  await run(Effect.gen(function* () {
    const quota = yield* GitHubQuota.GitHubQuota;
    yield* quota.observe("github.com", headers("graphql", 4948, Date.now() + 600_000));
    yield* quota.restore("github.com", Date.now() + 3_600_000);
    assert.equal((yield* Effect.exit(quota.admit("github.com", "graphql", { allowReserve: false })))._tag, "Success");
    // The bucket it never saw takes the restored reserve.
    assert.equal((yield* Effect.exit(quota.admit("github.com", "core", { allowReserve: false })))._tag, "Failure");
  }));
});

test("a GraphQL primary refusal does not pause a core issue read", async () => {
  const reset = Math.floor(Date.now() / 1000) + 3600;
  const h = harness((request) => request.url.endsWith("/graphql")
    ? { status: 403, headers: { "x-ratelimit-resource": "graphql", "x-ratelimit-limit": "5000", "x-ratelimit-remaining": "0", "x-ratelimit-reset": String(reset) }, body: { message: "API rate limit exceeded" } }
    : { body: { number: 7, html_url: "https://github.com/acme/web/issues/7", title: "Issue", state: "open", state_reason: null, body: "", comments: 0, user: null, labels: [], assignees: [] } });
  try {
    const adapter = await makeGitHubAdapter(h.runtime); const owner = credential("canary-rl");
    await assert.rejects(adapter.writePullRequest!("pr.watch_fingerprints", key, { items }, owner, signal()));
    const issue = await adapter.getIssue!(key, owner, signal());
    assert.equal(issue.number, 7); assert.equal(h.requests.length, 2);
    const pauses = await adapter.pauseUpdates(owner, signal());
    assert.deepEqual(pauses, [{ mechanism: "reserve-graphql", until: reset * 1000 }, { mechanism: "primary-graphql", until: reset * 1000 }]);
    const restarted = harness(() => ({ body: { number: 7, html_url: "https://github.com/acme/web/issues/7", title: "Issue", state: "open", state_reason: null, body: "", comments: 0, user: null, labels: [], assignees: [] } }));
    try {
      const fresh = await makeGitHubAdapter(restarted.runtime); await fresh.restorePauses(owner, pauses, signal());
      assert.equal((await fresh.getIssue!(key, owner, signal())).number, 7);
      await assert.rejects(fresh.writePullRequest!("pr.watch_fingerprints", key, { items }, owner, signal()), (error: any) => error.code === "rate_limited");
      assert.deepEqual(restarted.requests.map((request) => new URL(request.url).pathname), ["/repos/acme/web/issues/7", "/rate_limit"]);
    } finally { await restarted.runtime.dispose(); }
  } finally { await h.runtime.dispose(); }
});

test("a search primary refusal does not pause GraphQL reads", async () => {
  const reset = Math.floor(Date.now() / 1000) + 3600;
  const h = harness((request) => request.url.includes("/search/issues")
    ? { status: 403, headers: { "x-ratelimit-resource": "search", "x-ratelimit-remaining": "0", "x-ratelimit-reset": String(reset) }, body: { message: "API rate limit exceeded" } }
    : { body: { data: { p0: { nameWithOwner: "acme/web", pullRequest: pr } } } });
  try {
    const adapter = await makeGitHubAdapter(h.runtime); const owner = credential("canary-search");
    await assert.rejects(adapter.searchIssues!({ ...key, state: "open", query: "bug", labels: [], assignedToMe: false, page: 1 }, owner, signal()));
    const result = await adapter.writePullRequest!("pr.watch_fingerprints", key, { items }, owner, signal()) as { fingerprints: unknown[] };
    assert.ok(result.fingerprints[0]); assert.equal(h.requests.length, 2);
  } finally { await h.runtime.dispose(); }
});

test("secondary 403 without Retry-After pauses for at least a minute and records safe refusal metadata", async () => {
  const reset = Math.floor(Date.now() / 1000) + 3600;
  const h = harness(() => ({ status: 403, headers: { "x-ratelimit-resource": "core", "x-ratelimit-remaining": "4250", "x-ratelimit-reset": String(reset) }, body: { message: "You have exceeded a secondary rate limit." } }));
  try {
    const adapter = await makeGitHubAdapter(h.runtime); const owner = credential("canary-secondary-token"); const start = Date.now();
    await assert.rejects(adapter.getIssue!(key, owner, signal()), (error: any) => error.code === "rate_limited" && error.retryAt >= start + 60_000 && error.retryAt < reset * 1000);
    const diagnostic = await adapter.refusalReport(owner, signal());
    assert.deepEqual(diagnostic.map(({ operation, status, resource, hasRetryAfter, hasReset, kind, attempt }) => ({ operation, status, resource, hasRetryAfter, hasReset, kind, attempt })), [{ operation: "getIssue", status: 403, resource: "core", hasRetryAfter: false, hasReset: true, kind: "secondary", attempt: 1 }]);
    assert.ok(!JSON.stringify(diagnostic).includes("canary-secondary-token"));
  } finally { await h.runtime.dispose(); }
});

test("secondary backoff escalates and decays after a quiet period", async (t) => {
  t.mock.timers.enable({ apis: ["Date"], now: 1_000 });
  const { SourceControlProviderKind } = await import("@goat/contracts");
  const source = { provider: SourceControlProviderKind.make("github"), host: "github.com" };
  await Effect.runPromise(Effect.gen(function* () {
    const policy = yield* SourceControlRateLimit.SourceControlRateLimit;
    const first = yield* policy.recordRateLimit({ ...source, lease: yield* policy.check(source), minimumCooldownMs: 60_000, decayIntervalMs: 900_000 });
    assert.equal(first.attempt, 1); assert.equal(first.retryAt, 61_000);
    t.mock.timers.tick(61_000);
    const second = yield* policy.recordRateLimit({ ...source, lease: yield* policy.check(source), minimumCooldownMs: 60_000, decayIntervalMs: 900_000 });
    assert.equal(second.attempt, 2);
    t.mock.timers.tick(3_600_000);
    const afterQuiet = yield* policy.recordRateLimit({ ...source, lease: yield* policy.check(source), minimumCooldownMs: 60_000, decayIntervalMs: 900_000 });
    assert.equal(afterQuiet.attempt, 1);
    let attempt = afterQuiet.attempt;
    for (let n = 0; n < 12; n++) {
      const lease = yield* policy.check(source, { allowPaused: true });
      attempt = (yield* policy.recordRateLimit({ ...source, lease, minimumCooldownMs: 60_000, decayIntervalMs: 900_000 })).attempt;
    }
    assert.equal(attempt, 6);
    t.mock.timers.tick(1_800_000);
    const decayed = yield* policy.recordRateLimit({ ...source, lease: yield* policy.check(source), minimumCooldownMs: 60_000, decayIntervalMs: 900_000 });
    assert.ok(decayed.attempt < 6);
  }).pipe(Effect.provide(SourceControlRateLimit.layer)));
});

test("quota snapshots keep search and code-search separate", async () => {
  await run(Effect.gen(function* () {
    const quota = yield* GitHubQuota.GitHubQuota;
    const until = Date.now() + 600_000;
    yield* quota.observe("github.com", headers("search", 0, until));
    yield* quota.observe("github.com", headers("code_search", 4, until));
    const entries = yield* quota.snapshot("github.com");
    assert.deepEqual(entries.map((entry) => [entry.resource, entry.remaining]), [["code_search", 4], ["search", 0]]);
    assert.equal((yield* Effect.exit(quota.admit("github.com", "graphql")))._tag, "Success");
  }));
});

test("an untrusted resource header never reaches refusal diagnostics", async () => {
  const token = "syntheticSensitiveToken";
  const h = harness(() => ({ status: 403, headers: { "x-ratelimit-resource": token }, body: { message: "rate limit exceeded" } }));
  try {
    const adapter = await makeGitHubAdapter(h.runtime); const owner = credential(token);
    await assert.rejects(adapter.getIssue!(key, owner, signal()));
    const report = await adapter.refusalReport(owner, signal());
    assert.equal(report[0]?.resource, "unknown"); assert.equal(report[0]?.kind, "secondary"); assert.equal(report[0]?.status, 403); assert.ok(!JSON.stringify(report).includes(token));
  } finally { await h.runtime.dispose(); }
});

test("a primary resource mismatch blocks the request route and survives restart", async () => {
  const reset = Math.floor(Date.now() / 1000) + 600;
  const first = harness(() => ({ status: 403, headers: { "x-ratelimit-resource": "core", "x-ratelimit-remaining": "0", "x-ratelimit-reset": String(reset) }, body: { message: "API rate limit exceeded" } }));
  const second = harness(() => ({ body: { data: { p0: { nameWithOwner: "acme/web", pullRequest: pr } } } }));
  try {
    const owner = credential("mismatch-fixture"); const old = await makeGitHubAdapter(first.runtime);
    await assert.rejects(old.writePullRequest!("pr.watch_fingerprints", key, { items }, owner, signal()));
    await assert.rejects(old.writePullRequest!("pr.watch_fingerprints", key, { items }, owner, signal()));
    assert.equal(first.requests.length, 1, "the same route must be paused");
    const pauses = await old.pauseUpdates(owner, signal());
    assert.deepEqual(pauses.map((p) => p.mechanism).sort(), ["primary-core", "primary-graphql"]);
    const fresh = await makeGitHubAdapter(second.runtime); await fresh.restorePauses(owner, pauses, signal());
    await assert.rejects(fresh.writePullRequest!("pr.watch_fingerprints", key, { items }, owner, signal()));
    assert.equal(second.requests.length, 0, "a restarted helper must retain the route pause");
  } finally { await first.runtime.dispose(); await second.runtime.dispose(); }
});

test("GraphQL RATE_LIMITED with no quota headers pauses GraphQL rather than core", async () => {
  const h = harness((request) => request.url.endsWith("/graphql")
    ? { body: { data: null, errors: [{ type: "RATE_LIMITED", message: "API rate limit exceeded" }] } }
    : { body: { number: 7, html_url: "https://github.com/acme/web/issues/7", title: "Issue", state: "open", state_reason: null, body: "", comments: 0, user: null, labels: [], assignees: [] } });
  try {
    const adapter = await makeGitHubAdapter(h.runtime); const owner = credential("graphql-fixture");
    await assert.rejects(adapter.writePullRequest!("pr.watch_fingerprints", key, { items }, owner, signal()));
    assert.equal((await adapter.getIssue!(key, owner, signal())).number, 7);
    assert.deepEqual((await adapter.refusalReport(owner, signal())).map((event) => event.kind), ["primary"]);
  } finally { await h.runtime.dispose(); }
});

test("ambiguous rate-limit text remains secondary, but explicit secondary text wins over a GraphQL type", async () => {
  const { rateLimitKind } = await import("../../../../packages/v1/source-control-github/src/server/GitHubRequestPolicy.ts");
  assert.equal(rateLimitKind({ headers: {}, graphqlErrors: [{ message: "rate limit" }] }), "secondary");
  assert.equal(rateLimitKind({ headers: {}, graphqlErrors: [{ message: "API rate limit already exceeded" }] }), "primary");
  assert.equal(rateLimitKind({ headers: { "x-ratelimit-remaining": "0" }, body: "secondary rate limit", graphqlErrors: [{ type: "RATE_LIMITED" }] }), "secondary");
});
