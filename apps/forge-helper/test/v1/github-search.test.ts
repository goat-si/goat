import assert from "node:assert/strict";
import { test } from "node:test";
import * as NodeCrypto from "@effect/platform-node/NodeCrypto";
import * as NodeFileSystem from "@effect/platform-node/NodeFileSystem";
import * as Effect from "effect/Effect";
import * as Exit from "effect/Exit";
import * as Layer from "effect/Layer";
import * as ManagedRuntime from "effect/ManagedRuntime";
import * as Scope from "effect/Scope";
import { HttpClient, HttpClientResponse } from "effect/http";
import { SourceControlHost } from "../../../../packages/v1/source-control-core/src/server/SourceControlHost.ts";
import * as SourceControlRateLimit from "../../../../packages/v1/source-control-core/src/server/SourceControlRateLimit.ts";
import { rowDefaults } from "../../../../packages/v1/source-control-github/src/server/gitHubPullRequestTestFixtures.ts";
import { makeGitHubAdapter } from "../../src/drivers/github.ts";
import {
  SearchCoverageCache, crossRepositorySearchQuery, isSearchResultFor, parsePullRequestSearchRequest, searchCursorAt, searchScopeHash,
  type PullRequestSearchKey,
} from "../../src/drivers/github-search.ts";
import { HostRequestContext, makeHost } from "../../src/host/index.ts";
import type { CredentialSnapshot } from "../../src/protocol.ts";
import type { ProviderRuntime } from "../../src/drivers/runtime.ts";

// Every answer below comes from a fake HTTP client: no request reaches a real forge.
type Incoming = { url: string; authorization: string | undefined; q: string | undefined; first: number | undefined };
type Reply = { status?: number; headers?: Record<string, string>; body?: unknown };
function harness(answer: (request: Incoming) => Reply) {
  const requests: Incoming[] = [];
  const client = HttpClient.make((request, url) => {
    const body = request.body._tag === "Uint8Array" ? new TextDecoder().decode(request.body.body) : "";
    const variables = body ? (JSON.parse(body).variables ?? {}) : {};
    const incoming = { url: url.href, authorization: request.headers.authorization, q: variables.q, first: variables.first };
    requests.push(incoming);
    const reply = answer(incoming);
    return Effect.succeed(HttpClientResponse.fromWeb(request, new Response(JSON.stringify(reply.body ?? {}), {
      status: reply.status ?? 200, headers: { "content-type": "application/json", ...reply.headers },
    })));
  });
  // Settings and process answers are partial fixtures; only the fields the GitHub driver reads are set.
  const settings = { sourceControlHosts: {} } as unknown as Parameters<typeof makeHost>[0] extends { get(): infer S } ? S : never;
  const baseHost = makeHost({ get: () => settings });
  const process = { run: (input: { command: string; args: ReadonlyArray<string> }) => {
    if (input.command === "gh" && input.args.join(" ") === "config get http_unix_socket") return Effect.succeed({ stdout: "" });
    throw new Error("Unexpected process");
  } } as unknown as typeof baseHost.process;
  const host = SourceControlHost.of({ ...baseHost, process });
  const layers = Layer.mergeAll(Layer.succeed(SourceControlHost, host), Layer.succeed(HttpClient.HttpClient, client),
    SourceControlRateLimit.layer, NodeFileSystem.layer, NodeCrypto.layerDigest);
  const managed = ManagedRuntime.make(layers);
  const scope = Scope.makeUnsafe();
  const runtime: ProviderRuntime = {
    build: (effect) => managed.runPromise(Scope.provide(scope)(effect)),
    run: (effect, { signal, credential }) => managed.runPromise(Effect.provideService(effect, HostRequestContext, credential ? { credential } : {}), { signal }),
    dispose: async () => { await managed.runPromise(Scope.close(scope, Exit.void)); await managed.dispose(); },
  };
  return { runtime, requests };
}

const credential = (value: string): CredentialSnapshot => ({ provider: "github", origin: "https://github.com", account: "account", sourceFingerprint: "fp", value });
const signal = () => new AbortController().signal;
const row = (repository: string, number: number, updatedAt: string) => ({
  ...rowDefaults, number, title: `PR ${number}`, url: `https://github.com/${repository}/pull/${number}`,
  headRefName: "feature", baseRefName: "main", mergeable: "MERGEABLE", additions: 3, deletions: 1,
  createdAt: "2026-07-01T00:00:00Z", updatedAt, repository: { nameWithOwner: repository },
});
const page = (nodes: unknown[], hasNextPage = false) => ({ body: { data: { search: { pageInfo: { hasNextPage, endCursor: hasNextPage ? "next" : null }, nodes } } } });
const viewer = { body: { id: 7, login: "fixture-viewer" } };
const baseKey: PullRequestSearchKey = { cwd: "/synthetic", host: "github.com", scopeId: "scope", relation: "involved", state: "open", limit: 2 };

test("the query keeps every user value out of qualifier position", () => {
  const q = crossRepositorySearchQuery({ relation: "review-requested", state: "closed", viewer: "octo-cat",
    repositories: ["acme/web", "acme/api"], organizations: ["tools"], query: 'fix" repo:evil/x \\', updatedBefore: "2026-07-02T00:00:00Z" });
  assert.equal(q, 'is:pr is:closed is:unmerged review-requested:octo-cat "fix\\" repo:evil/x \\\\" updated:<=2026-07-02T00:00:00Z sort:updated-desc repo:acme/web repo:acme/api org:tools');
  for (const [relation, qualifier] of [["involved", "involves"], ["authored", "author"], ["assigned", "assignee"]] as const) {
    assert.ok(crossRepositorySearchQuery({ relation, state: "all", viewer: "bot[bot]" }).includes(`${qualifier}:bot[bot]`));
  }
  assert.equal(crossRepositorySearchQuery({ relation: "all", state: "merged", viewer: "", organizations: ["acme"] }), "is:pr is:merged sort:updated-desc org:acme");
  const refused: Parameters<typeof crossRepositorySearchQuery>[0][] = [
    { relation: "all", state: "open", viewer: "" },
    { relation: "involved", state: "open", viewer: "x", repositories: ["acme/web repo:evil/x"] },
    { relation: "involved", state: "open", viewer: "x", organizations: ["acme org:evil"] },
    { relation: "involved", state: "open", viewer: "x involves:other" },
  ];
  for (const input of refused) assert.throws(() => crossRepositorySearchQuery(input), { code: "bad_request" });
});

test("a search reads the viewer once, sends one bounded page with the admitted credential and returns a cursor", async () => {
  const h = harness((request) => {
    if (request.url === "https://api.github.com/user") return viewer;
    assert.equal(request.url, "https://api.github.com/graphql");
    return page([row("acme/web", 1, "2026-07-03T00:00:00Z"), row("other/lib", 9, "2026-07-02T00:00:00Z"), row("acme/web", 2, "2026-07-01T00:00:00Z")]);
  });
  try {
    const adapter = await makeGitHubAdapter(h.runtime);
    const result = await adapter.searchPullRequests!(baseKey, credential("synthetic-search"), signal());
    assert.equal(result.query, "is:pr is:open involves:fixture-viewer sort:updated-desc");
    assert.deepEqual(result.items.map((item) => [item.repository, item.number, item.host]), [["acme/web", 1, "github.com"], ["other/lib", 9, "github.com"]]);
    assert.equal(result.items[0]!.additions, 3);
    assert.equal(result.truncated, true);
    assert.deepEqual(result.nextCursor, { updatedBefore: "2026-07-02T00:00:00Z", seenAt: [{ repository: "other/lib", number: 9 }], scopeHash: searchScopeHash(baseKey) });
    assert.equal(h.requests.filter((request) => request.q !== undefined).length, 1);
    assert.equal(h.requests.find((request) => request.q !== undefined)!.first, 3);
    assert.ok(h.requests.every((request) => request.authorization === "Bearer synthetic-search"));
    assert.ok(isSearchResultFor(baseKey, JSON.parse(JSON.stringify(result))));
    // The routing identity is cached per credential: a second page does not read /user again.
    const next = await adapter.searchPullRequests!({ ...baseKey, cursor: result.nextCursor! }, credential("synthetic-search"), signal());
    assert.equal(h.requests.filter((request) => request.url.endsWith("/user")).length, 1);
    const second = h.requests.at(-1)!;
    assert.ok(second.q!.includes("updated:<=2026-07-02T00:00:00Z"));
    assert.equal(second.first, 4, "reads past the rows already delivered at the boundary");
    assert.deepEqual(next.items.map((item) => item.number), [1, 2], "the delivered boundary row is not repeated");
  } finally { await h.runtime.dispose(); }
});

test("silent repositories are probed once, cached per credential and reported unresolved", async () => {
  const h = harness((request) => {
    if (request.url.endsWith("/user")) return viewer;
    if (request.q === "is:pr sort:updated-desc repo:acme/renamed") return page([]);
    if (request.q === "is:pr sort:updated-desc repo:acme/quiet") return page([row("acme/quiet", 4, "2026-01-01T00:00:00Z")]);
    return page([row("acme/web", 1, "2026-07-03T00:00:00Z")]);
  });
  try {
    const adapter = await makeGitHubAdapter(h.runtime);
    const key = { ...baseKey, relation: "all" as const, repositories: ["acme/web", "acme/quiet", "acme/renamed"], limit: 5 };
    const first = await adapter.searchPullRequests!(key, credential("synthetic-a"), signal());
    assert.deepEqual(first.unresolved, ["acme/renamed"]);
    assert.equal(h.requests.filter((request) => request.url.endsWith("/user")).length, 0, "relation all needs no viewer");
    const probes = () => h.requests.filter((request) => request.first === 1).map((request) => request.q);
    assert.deepEqual(probes().sort(), ["is:pr sort:updated-desc repo:acme/quiet", "is:pr sort:updated-desc repo:acme/renamed"]);
    await adapter.searchPullRequests!(key, credential("synthetic-a"), signal());
    assert.deepEqual(probes().sort(), ["is:pr sort:updated-desc repo:acme/quiet", "is:pr sort:updated-desc repo:acme/renamed", "is:pr sort:updated-desc repo:acme/renamed"],
      "a covered repository is cached; an uncovered one is asked again");
    await adapter.searchPullRequests!(key, credential("synthetic-b"), signal());
    assert.equal(probes().filter((q) => q?.endsWith("acme/quiet")).length, 2, "coverage is scoped to the credential");
  } finally { await h.runtime.dispose(); }
});

test("rate limits keep their retry time and authentication failures stay distinct", async () => {
  for (const [reply, code] of [[{ status: 429, headers: { "retry-after": "120" }, body: { message: "synthetic-secret" } }, "rate_limited"],
    [{ status: 401, body: { message: "synthetic-secret" } }, "unauthenticated"], [{ status: 403, body: { message: "synthetic-secret" } }, "forbidden"]] as const) {
    const h = harness((request) => request.url.endsWith("/user") ? viewer : reply);
    // discipline-allow: test-wall-clock compares a provider deadline against the test start, with no child or timer
    const started = Date.now();
    try {
      const adapter = await makeGitHubAdapter(h.runtime);
      await assert.rejects(adapter.searchPullRequests!(baseKey, credential("synthetic-secret"), signal()), (error: any) => {
        assert.equal(error.code, code);
        // retry-after: 120 means a deadline two minutes out; any positive offset from the start proves it was kept.
        if (code === "rate_limited") assert.ok(typeof error.retryAt === "number" && error.retryAt > started);
        assert.ok(!String(error.message).includes("synthetic-secret"));
        return true;
      });
    } finally { await h.runtime.dispose(); }
  }
});

test("a row whose URL names another pull request fails closed", async () => {
  const h = harness((request) => request.url.endsWith("/user") ? viewer
    : page([{ ...row("acme/web", 1, "2026-07-03T00:00:00Z"), url: "https://github.com/evil/web/pull/1" }]));
  try {
    const adapter = await makeGitHubAdapter(h.runtime);
    await assert.rejects(adapter.searchPullRequests!(baseKey, credential("synthetic"), signal()), { code: "transport" });
  } finally { await h.runtime.dispose(); }
});

test("more tied rows than a cursor can carry are refused instead of skipped", () => {
  const items = Array.from({ length: 129 }, (_, index) => ({ repository: "acme/web", number: index + 1, updatedAt: "2026-07-01T00:00:00Z" }));
  assert.throws(() => searchCursorAt(baseKey, items as never), { code: "payload_too_large" });
  assert.equal(searchCursorAt(baseKey, items.slice(0, 128) as never).seenAt.length, 128);
});

test("pr.search params are closed and a cursor is bound to its search", () => {
  const valid = { cwd: "/w", host: "github.com", scopeId: "s", relation: "authored", state: "open", limit: 10, organizations: ["acme"] };
  assert.equal(parsePullRequestSearchRequest(valid).key.relation, "authored");
  const cursor = { updatedBefore: "2026-07-01T00:00:00Z", seenAt: [], scopeHash: searchScopeHash({ ...valid, relation: "authored", state: "open" }) };
  assert.ok(parsePullRequestSearchRequest({ ...valid, cursor }).key.cursor);
  for (const bad of [{ ...valid, extra: 1 }, { ...valid, relation: "all", organizations: undefined }, { ...valid, repositories: [] },
    { ...valid, repositories: ["a/b c"] }, { ...valid, organizations: Array(11).fill("a") }, { ...valid, limit: 51 }, { ...valid, query: " padded " },
    { ...valid, cursor: { ...cursor, scopeHash: "0".repeat(64) } }, { ...valid, state: "open", cursor: { ...cursor, seenAt: [{ repository: "x", number: 1 }] } }]) {
    const params = JSON.parse(JSON.stringify(bad));
    assert.throws(() => parsePullRequestSearchRequest(params), { code: "bad_request" });
  }
  assert.ok(!isSearchResultFor({ ...baseKey }, { scopeId: "scope", host: "github.com", query: "", items: [], truncated: false, unresolved: ["acme/other"] }));
  assert.ok(!isSearchResultFor({ ...baseKey }, { scopeId: "scope", host: "evil.example", query: "", items: [], truncated: false }));
});

test("the coverage cache is bounded and expires", () => {
  let now = 0;
  const cache = new SearchCoverageCache(() => now);
  for (let index = 0; index < 4_100; index += 1) cache.set("s", "github.com", `a/r${index}`);
  assert.equal(cache.size, 4_096);
  assert.equal(cache.has("s", "github.com", "a/r0"), false);
  assert.equal(cache.has("s", "GitHub.com", "A/R4099"), true);
  now = 60 * 60_000;
  assert.equal(cache.has("s", "github.com", "a/r4099"), false);
});

test("the scope hash matches the Rust host's (helper_pr_search.rs)", () => {
  assert.equal(searchScopeHash({ scopeId: "scope-1", relation: "review-requested", state: "open", repositories: ["Acme/Web", "acme/api"],
    organizations: ["Tools"], query: ' fix "login" ü ' }), "bd5266103b9cc933121202a83c88917acbe4639b3253305a38d1e715e1e02bd0");
});
