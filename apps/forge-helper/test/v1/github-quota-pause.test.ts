import assert from "node:assert/strict";
import { test } from "node:test";
import * as Effect from "effect/Effect";
import * as GitHubQuota from "../../v1/packages/source-control-github/src/server/GitHubQuota.ts";
import * as SourceControlRateLimit from "../../v1/packages/source-control-core/src/server/SourceControlRateLimit.ts";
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
