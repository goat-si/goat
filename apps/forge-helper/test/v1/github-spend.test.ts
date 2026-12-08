import assert from "node:assert/strict";
import { readdirSync, readFileSync } from "node:fs";
import { test } from "node:test";
import { Kind, parse, print, visit, type OperationDefinitionNode } from "graphql";
import * as Clock from "effect/Clock";
import * as Effect from "effect/Effect";
import * as Layer from "effect/Layer";
import * as Redacted from "effect/Redacted";
import * as GitHubCredentials from "../../../../packages/v1/source-control-github/src/server/GitHubCredentials.ts";
import * as GitHubQuota from "../../../../packages/v1/source-control-github/src/server/GitHubQuota.ts";
import * as GitHubRequestPolicy from "../../../../packages/v1/source-control-github/src/server/GitHubRequestPolicy.ts";
import { takeRateLimitCost, withRateLimitCost } from "../../../../packages/v1/source-control-github/src/server/gitHubGraphQlClient.ts";
import * as SourceControlRateLimit from "../../../../packages/v1/source-control-core/src/server/SourceControlRateLimit.ts";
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

/** The alias is the first root field of the selected operation, and removing it gives back the original document. */
function assertInstrumented(original: string, operationName?: string): void {
  const costed = withRateLimitCost(original, operationName);
  assert.ok(costed !== undefined, original);
  const document = parse(costed);
  const operations = document.definitions.filter((definition): definition is OperationDefinitionNode => definition.kind === Kind.OPERATION_DEFINITION);
  const selected = operationName ? operations.find((operation) => operation.name?.value === operationName) : operations[0];
  const first = selected?.selectionSet.selections[0];
  assert.ok(first?.kind === Kind.FIELD && first.alias?.value === "goatRateLimit" && first.name.value === "rateLimit", costed);
  const stripped = visit(document, { Field: (node) => (node.alias?.value === "goatRateLimit" ? null : undefined) });
  assert.equal(print(stripped), print(parse(original)), "exactly one field was added");
}

test("rateLimit{cost} skips comments, strings and other definitions to find the selected query", () => {
  // A brace or parenthesis in a comment is not syntax.
  assertInstrumented("query Q # {\n {viewer{login}}");
  assertInstrumented("query Q # (\n {viewer{login}}");
  assertInstrumented("# leading } ) comment\nquery Q($a: Int # )\n) { viewer { login } }");
  assertInstrumented('query S($q: String = """ { ( # " """) { search(query: $q, type: ISSUE, first: 1) { issueCount } }');
  assertInstrumented('query T($q: String = "\\" {") { search(query: $q, type: ISSUE, first: 1) { issueCount } }');
  // Object values in arguments and directives on the operation.
  assertInstrumented("query D($x: Boolean = true) @live(if: {a: [1, {b: 2}]}) { viewer { login } }");
  // A fragment before the operation.
  assertInstrumented("fragment F on Repository { id name }\nquery Q { repository(owner: \"a\", name: \"b\") { ...F } }");
  // Several operations: only the one operationName selects.
  const two = "query A { viewer { login } }\nquery B { viewer { id } }";
  assertInstrumented(two, "B");
  assertInstrumented(two, "A");
  assert.ok(!withRateLimitCost(two, "B")!.startsWith("query A { goatRateLimit"));
  assert.equal(withRateLimitCost(two), undefined, "two operations and no operationName: GitHub would refuse it, leave it alone");
  assert.equal(withRateLimitCost(two, "C"), undefined);
  // A selected mutation is left alone: GitHub's Mutation type has no rateLimit field.
  assert.equal(withRateLimitCost("query A { viewer { login } }\nmutation B { addStar(input: {starrableId: \"x\"}) { clientMutationId } }", "B"), undefined);
  assert.equal(withRateLimitCost("subscription S { x }"), undefined);
  // Anything the tokenizer cannot read is sent unchanged (and counted as an estimate).
  for (const broken of ['query Q($a: String = "unterminated) { viewer { login } }', "query Q { viewer { login }", "query Q", "query Q } {", "query Q { viewer { login } } }", "query Q { a } ~", 'query Q($q: String = """open) { a }', "type Query { a: Int }"]) {
    assert.equal(withRateLimitCost(broken), undefined, broken);
  }
  // The alias anywhere already (even as an ordinary field) means the caller asked for it.
  assert.equal(withRateLimitCost("query Q { viewer { goatRateLimit: login } }"), undefined);
  // A name inside a comment or a string is not the alias.
  assertInstrumented('query Q($q: String = "goatRateLimit") { # goatRateLimit\n viewer { login } }');
});

test("every GraphQL document the helper sends is instrumented when it is a query and left alone otherwise", async () => {
  const roots = [new URL("../../../../packages/v1/source-control-github/src/server/", import.meta.url), new URL("../../src/drivers/", import.meta.url)];
  const seen = new Map<string, { kind: string; name: string; document: string }>();
  for (const root of roots) {
    for (const file of readdirSync(root)) {
      if (!/\.ts$/u.test(file) || /\.(?:test|testkit)\.ts$/u.test(file)) continue;
      const source = readFileSync(new URL(file, root), "utf8");
      if (!source.includes("GraphQL.query(") && !source.includes("GraphQL.mutation(")) continue;
      const module = await import(new URL(file, root).href) as Record<string, unknown>;
      for (const value of Object.values(module)) {
        const candidate = value as { kind?: unknown; name?: unknown; document?: unknown } | null;
        if (typeof candidate === "object" && candidate !== null && typeof candidate.document === "string" && typeof candidate.name === "string" && (candidate.kind === "query" || candidate.kind === "mutation")) {
          seen.set(candidate.document, { kind: candidate.kind, name: candidate.name, document: candidate.document });
        }
      }
    }
  }
  const all = [...seen.values()];
  assert.ok(all.filter((operation) => operation.kind === "query").length >= 20, String(all.length));
  assert.ok(all.some((operation) => operation.kind === "mutation"));
  for (const operation of all) {
    if (operation.kind === "query") assertInstrumented(operation.document, operation.name);
    else assert.equal(withRateLimitCost(operation.document, operation.name), undefined, operation.name);
  }
});

test("the answer without the cost field is byte for byte the answer to the original query", async () => {
  const data = { p0: { nameWithOwner: "acme/web", pullRequest: pr }, viewer: { login: "x", goatRateLimitNot: 1 } };
  const costedAnswer = JSON.stringify({ data: { goatRateLimit: { cost: 4 }, ...data } });
  const taken = takeRateLimitCost((JSON.parse(costedAnswer) as { data: unknown }).data);
  assert.equal(taken.cost, 4);
  assert.equal(JSON.stringify(taken.data), JSON.stringify(data));
  // Through the adapter: the decoded watch result is the same whether GitHub named a cost or not.
  const results: string[] = [];
  for (const withCost of [true, false]) {
    const h = harness(() => ({ body: { data: withCost ? { goatRateLimit: { cost: 1 }, p0: { nameWithOwner: "acme/web", pullRequest: pr } } : { p0: { nameWithOwner: "acme/web", pullRequest: pr } } } }));
    try {
      const adapter = await makeGitHubAdapter(h.runtime);
      results.push(JSON.stringify(await adapter.writePullRequest!("pr.watch_fingerprints", key, { items }, credential("synthetic-identical"), signal())));
    } finally { await h.runtime.dispose(); }
  }
  assert.equal(results[0], results[1]);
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

