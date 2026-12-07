import { test } from "node:test";
import assert from "node:assert/strict";
import { makeProviderRuntime } from "../../src/drivers/runtime.ts";
import { makeAzureDevOpsAdapter } from "../../src/drivers/azure-devops.ts";
import { azureDevOpsRepoRefForKey, isAzureDevOpsPullRequestLink } from "../../src/drivers/azure-devops-ref.ts";
import { AzureRestError, azureAuthorization, azureRequest, resetAzureDevOpsApiVersions } from "../../src/drivers/azure-devops-rest.ts";
import { parseConnectionData } from "../../src/drivers/azure-devops-pr-rest.ts";
import { parsePullRequestListRequest } from "../../src/validation.ts";

// A fake Azure DevOps Services organization. Nothing here reaches a real forge.
const origin = "https://dev.azure.com";
const host = "dev.azure.com";
const repository = "org/proj/_git/repo";
const head = "a".repeat(40);
const base = "b".repeat(40);
const userId = "11111111-2222-4333-8444-555555555555";
const projectId = "99999999-8888-4777-8666-555555555555";
const pat = "synthetic-pat-value";
const credential = (value = pat, extra: Record<string, unknown> = {}) => ({ provider: "azure-devops", origin, account: "alice@example.com", sourceFingerprint: `fp-${value}`, value, ...extra });
const key = { cwd: "/", host, repository, number: 7 };
const json = (body: unknown, status = 200, headers: Record<string, string> = {}) =>
  new Response(JSON.stringify(body), { status, headers: { "content-type": "application/json; charset=utf-8", ...headers } });

const pullRequest = (number = 7, extra: Record<string, unknown> = {}) => ({
  pullRequestId: number, title: `Change ${number}`, description: "Body", status: "active", isDraft: false,
  mergeStatus: "succeeded", createdBy: { displayName: "Bob", uniqueName: "bob@example.com" },
  reviewers: [{ displayName: "Alice", uniqueName: "alice@example.com", vote: 0 }],
  sourceRefName: "refs/heads/feature", targetRefName: "refs/heads/main", creationDate: "2026-12-01T00:00:00Z",
  url: `https://dev.azure.com/org/${projectId}/_apis/git/repositories/r-id/pullRequests/${number}`,
  repository: { id: "r-id", name: "repo", project: { id: projectId, name: "proj" } },
  _links: { web: { href: `https://dev.azure.com/org/proj/_git/repo/pullrequest/${number}` } },
  lastMergeSourceCommit: { commitId: head }, ...extra,
});

type Seen = { method: string; url: URL; auth: string | null; redirect: RequestRedirect | undefined; accept: string | null };
function fakeAzure(overrides: (url: URL, init: RequestInit) => Response | undefined = () => undefined) {
  const seen: Seen[] = [];
  const fetcher: typeof fetch = async (input, init = {}) => {
    const url = new URL(String(input));
    const headers = new Headers(init.headers);
    seen.push({ method: init.method ?? "GET", url, auth: headers.get("authorization"), redirect: init.redirect, accept: headers.get("accept") });
    const custom = overrides(url, init);
    if (custom) return custom;
    const path = url.pathname;
    if (path === "/org/_apis/connectionData") return json({ authenticatedUser: { id: userId, descriptor: "Microsoft.IdentityModel.Claims.ClaimsIdentity;x", providerDisplayName: "Alice", properties: { Account: { $type: "System.String", $value: "alice@example.com" } } } });
    const prefix = "/org/proj/_apis/git/repositories/repo";
    if (path === `${prefix}/pullrequests`) return json({ count: 2, value: [pullRequest(8), pullRequest(7)] });
    if (path === `${prefix}/pullRequests/7`) return json(pullRequest(7));
    if (path === `${prefix}/pullRequests/7/iterations`) return json({ value: [{ id: 1, sourceRefCommit: { commitId: head }, commonRefCommit: { commitId: base } }] });
    if (path === `${prefix}/pullRequests/7/iterations/1/changes`) return json({ changeEntries: [{ changeType: "edit", item: { path: "/a.txt", objectId: "c".repeat(40), originalObjectId: "d".repeat(40), gitObjectType: "blob" } }] });
    if (path === `${prefix}/pullRequests/7/labels`) return json({ value: [{ name: "bug" }] });
    if (path === `${prefix}/pullRequests/7/threads`) return json({ value: [{ id: 3, comments: [{ id: 1, content: "Looks good", author: { uniqueName: "carol@example.com" }, publishedDate: "2026-12-02T00:00:00Z", commentType: "text" }] }] });
    if (path === `${prefix}/blobs`) return new Response("", { status: 404 });
    if (path === `${prefix}/items`) return json({ content: url.searchParams.get("versionDescriptor.version") === head ? "new\n" : "old\n", contentMetadata: { isBinary: false } });
    if (path === "/org/proj/_apis/policy/evaluations") return json({ value: [{ status: "approved", context: { buildId: 5, buildDefinitionName: "CI" }, configuration: { url: `https://dev.azure.com/org/${projectId}/_apis/policy/configurations/1`, isBlocking: true, isEnabled: true, type: { id: "0609b952-1397-4640-95ec-e00a01b2c241", displayName: "Build" }, settings: { displayName: "CI build" } } }] });
    return new Response("", { status: 404 });
  };
  return { seen, fetcher };
}

async function withAdapter<T>(fetcher: typeof fetch, run: (adapter: Awaited<ReturnType<typeof makeAzureDevOpsAdapter>>) => Promise<T>): Promise<T> {
  resetAzureDevOpsApiVersions();
  const runtime = makeProviderRuntime({ get: () => ({ sourceControlHosts: {} }) as never });
  try { return await run(await makeAzureDevOpsAdapter(runtime, { fetcher })); }
  finally { await runtime.dispose(); }
}
const signal = () => new AbortController().signal;

test("repository keys follow v1's spelling for every Azure remote form", () => {
  const cloud = azureDevOpsRepoRefForKey(origin, host, "org/proj/_git/repo");
  assert.deepEqual(cloud && { api: cloud.apiBaseUrl, org: cloud.organizationUrl, project: cloud.project, repository: cloud.repository },
    { api: "https://dev.azure.com/org/proj", org: "https://dev.azure.com/org", project: "proj", repository: "repo" });
  assert.equal(azureDevOpsRepoRefForKey(origin, host, "org/proj/_git/repo.git")?.repository, "repo");
  assert.equal(azureDevOpsRepoRefForKey(origin, host, "org/_git/repo")?.project, "repo");
  const legacy = azureDevOpsRepoRefForKey("https://org.visualstudio.com", "org.visualstudio.com", "defaultcollection/proj/_git/repo");
  assert.equal(legacy?.apiBaseUrl, "https://org.visualstudio.com/defaultcollection/proj");
  assert.equal(legacy?.organizationUrl, "https://org.visualstudio.com");
  const server = azureDevOpsRepoRefForKey("http://ado.example.test:8080", "ado.example.test:8080", "tfs/coll/proj/_git/repo");
  assert.equal(server?.organizationUrl, "http://ado.example.test:8080/tfs/coll");
  for (const bad of ["org/proj/repo", "org/../_git/repo", "a/b/proj/_git/repo", "org/proj/_git/repo/x"]) assert.equal(azureDevOpsRepoRefForKey(origin, host, bad), null, bad);
  assert.equal(azureDevOpsRepoRefForKey(origin, "other.example", repository), null);
  assert.equal(azureDevOpsRepoRefForKey("http://dev.azure.com", host, repository), null);
  // Links compare in v1's canonical spelling: a visualstudio.com org may answer with dev.azure.com links.
  assert.ok(isAzureDevOpsPullRequestLink(legacy!, "https://dev.azure.com/org/proj/_git/repo/pullrequest/7", 7));
  assert.ok(!isAzureDevOpsPullRequestLink(cloud!, "https://dev.azure.com/org/proj/_git/other/pullrequest/7", 7));
  assert.ok(!isAzureDevOpsPullRequestLink(cloud!, "https://dev.azure.com/org/proj/_git/repo/pullrequest/8", 7));
});

test("list requests accept Azure repository keys and still refuse malformed ones", () => {
  const request = { cwd: "/", host, repository, scopeId: "s", state: "open", involvement: "all", limit: 10 };
  assert.equal(parsePullRequestListRequest(request).key.repository, repository);
  assert.equal(parsePullRequestListRequest({ ...request, repository: "owner/name" }).key.repository, "owner/name");
  for (const bad of ["a/b/c", "a/../_git/c", "a//_git/c", "a/b/c/d/e/_git/f"]) assert.throws(() => parsePullRequestListRequest({ ...request, repository: bad }), bad);
});

test("tokens choose their scheme by shape and never leave the snapshot origin or route family", async () => {
  assert.equal(azureAuthorization(pat), `Basic ${Buffer.from(`:${pat}`).toString("base64")}`);
  assert.equal(azureAuthorization("eyJhbGciOi.eyJzdWIiOi.c2ln"), "Bearer eyJhbGciOi.eyJzdWIiOi.c2ln");
  const ref = azureDevOpsRepoRefForKey(origin, host, repository)!;
  const { fetcher, seen } = fakeAzure();
  for (const path of ["/_apis/../../other/_apis/x", "/other", "/_apis/x?y=1", "/_apis/%2e%2e/x"]) {
    await assert.rejects(azureRequest(ref, { origin, value: pat }, { kind: "project", path }, {}, signal(), fetcher), (e: unknown) => e instanceof AzureRestError);
  }
  await assert.rejects(azureRequest(ref, { origin: "https://evil.example", value: pat }, { kind: "connectionData" }, {}, signal(), fetcher));
  assert.equal(seen.length, 0);
  await azureRequest(ref, { origin, value: pat }, { kind: "connectionData" }, {}, signal(), fetcher);
  assert.equal(seen[0]?.url.href, "https://dev.azure.com/org/_apis/connectionData?api-version=7.1");
  assert.equal(seen[0]?.redirect, "manual");
});

test("sign-in answers, redirects and wrong media types are refusals, never followed", async () => {
  const ref = azureDevOpsRepoRefForKey(origin, host, repository)!;
  const cases: Array<[Response, string]> = [
    [new Response("", { status: 302, headers: { location: "https://login.example/" } }), "unauthenticated"],
    [new Response("<html>", { status: 203, headers: { "content-type": "text/html" } }), "unauthenticated"],
    [new Response("<html>", { status: 200, headers: { "content-type": "text/html" } }), "unauthenticated"],
    [new Response("", { status: 401 }), "unauthenticated"],
    [new Response("", { status: 403 }), "forbidden"],
    [new Response("", { status: 404 }), "not_found"],
    [new Response("", { status: 429, headers: { "retry-after": "30" } }), "rate_limited"],
    [new Response("PK", { status: 200, headers: { "content-type": "application/zip" } }), "transport"],
  ];
  for (const [response, code] of cases) {
    let calls = 0;
    const fetcher: typeof fetch = async () => { calls++; return response; };
    await assert.rejects(azureRequest(ref, { origin, value: pat }, { kind: "project", path: "/_apis/git/repositories/repo" }, {}, signal(), fetcher),
      (e: unknown) => e instanceof AzureRestError && e.code === code && !String(e.message).includes(pat), code);
    assert.equal(calls, 1);
  }
  const zipFetcher: typeof fetch = async () => new Response(new Uint8Array([1, 2]), { status: 200, headers: { "content-type": "application/zip" } });
  const bytes = await azureRequest(ref, { origin, value: pat }, { kind: "project", path: "/_apis/git/repositories/repo/blobs" }, { method: "POST", accept: "zip", body: "[]" }, signal(), zipFetcher);
  assert.deepEqual([...bytes], [1, 2]);
});

test("an older server negotiates the API version down once per origin", async () => {
  resetAzureDevOpsApiVersions();
  const ref = azureDevOpsRepoRefForKey("https://ado.example.test", "ado.example.test", "coll/proj/_git/repo")!;
  const versions: string[] = [];
  const fetcher: typeof fetch = async (input) => {
    const version = new URL(String(input)).searchParams.get("api-version")!;
    versions.push(version);
    return version.startsWith("7.1") ? json({ typeKey: "VssVersionOutOfRangeException" }, 400) : json({ value: [] });
  };
  await azureRequest(ref, { origin: "https://ado.example.test", value: pat }, { kind: "project", path: "/_apis/git/repositories/repo/pullrequests" }, {}, signal(), fetcher);
  await azureRequest(ref, { origin: "https://ado.example.test", value: pat }, { kind: "project", path: "/_apis/git/repositories/repo/pullrequests" }, {}, signal(), fetcher);
  assert.deepEqual(versions, ["7.1", "6.1", "6.1"]);
});

test("connectionData must name a real identity", () => {
  assert.deepEqual(parseConnectionData({ authenticatedUser: { id: userId, properties: { Account: { $value: "alice@example.com" } } } }), { id: userId, login: "alice@example.com" });
  assert.equal(parseConnectionData({ authenticatedUser: { id: "aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa" } }), null);
  assert.equal(parseConnectionData({ authenticatedUser: { id: userId, descriptor: "System:PublicAccess;aaaa" } }), null);
  assert.equal(parseConnectionData({ authenticatedUser: { id: "not-a-guid" } }), null);
  assert.equal(parseConnectionData({}), null);
});

test("summary, detail with policy checks, list and timeline read through the pinned provider with only the snapshot", async () => {
  const { fetcher, seen } = fakeAzure();
  await withAdapter(fetcher, async (adapter) => {
    const summary = await adapter.getPullRequest(key, credential(), signal());
    assert.equal(summary.title, "Change 7");
    assert.equal(summary.url, "https://dev.azure.com/org/proj/_git/repo/pullrequest/7");
    assert.equal(summary.checksState, "passing");
    const detail = await adapter.getPullRequestDetail(key, credential(), signal());
    assert.equal(detail.headSha, head);
    assert.deepEqual(detail.checks?.map((check) => [check.name, check.status, check.required]), [["CI build", "success", true]]);
    assert.equal(detail.summary.changedFiles, 1);
    const list = await adapter.listPullRequests!({ cwd: "/", host, repository, scopeId: "s", state: "open", involvement: "authored", limit: 1 }, credential(), signal());
    assert.deepEqual(list.items.map((item) => item.number), [8]);
    assert.ok(list.truncated && list.nextCursor);
    const timeline = await adapter.getPullRequestTimeline!(key, credential(), signal());
    assert.deepEqual(timeline.comments.map((comment) => comment.body), ["Looks good"]);
    const diff = await adapter.getPullRequestDiff!({ ...key }, credential(), signal());
    assert.match(diff.patch, /-old\n\+new/);
  });
  const listCall = seen.find((call) => call.url.pathname.endsWith("/pullrequests"))!;
  assert.equal(listCall.url.searchParams.get("searchCriteria.creatorId"), userId);
  assert.equal(listCall.url.searchParams.get("searchCriteria.status"), "active");
  assert.equal(listCall.url.searchParams.get("$top"), "2");
  const policy = seen.find((call) => call.url.pathname.endsWith("/policy/evaluations"))!;
  assert.equal(policy.url.searchParams.get("artifactId"), `vstfs:///CodeReview/CodeReviewId/${projectId}/7`);
  assert.equal(policy.url.searchParams.get("api-version"), "7.1-preview");
  assert.ok(seen.every((call) => call.url.origin === origin && call.redirect === "manual"));
  assert.ok(seen.every((call) => call.auth === `Basic ${Buffer.from(`:${pat}`).toString("base64")}`));
});

test("Azure list carries labels without a color", async () => {
  const { fetcher } = fakeAzure((url) => url.pathname.endsWith("/pullrequests")
    ? json({ count: 1, value: [pullRequest(7, { labels: [{ name: "release" }] })] }) : undefined);
  await withAdapter(fetcher, async (adapter) => {
    const page = await adapter.listPullRequests!({ cwd: "/", host, repository, scopeId: "s", state: "open", involvement: "all", limit: 20 }, credential(), signal());
    assert.deepEqual(page.items[0]?.labels, [{ name: "release", color: null }]);
  });
});

test("the adapter refuses foreign snapshots, hosts, repositories and links before or after reading", async () => {
  const { fetcher, seen } = fakeAzure((url) => url.pathname.endsWith("/pullRequests/9") ? json(pullRequest(9, { _links: { web: { href: "https://dev.azure.com/org/proj/_git/other/pullrequest/9" } } })) : undefined);
  await withAdapter(fetcher, async (adapter) => {
    const code = (expected: string) => (error: { code?: string }) => error.code === expected;
    await assert.rejects(adapter.getPullRequest(key, { ...credential(), provider: "github" }, signal()), code("unavailable"));
    await assert.rejects(adapter.getPullRequest({ ...key, host: "evil.example" }, credential(), signal()), code("unavailable"));
    await assert.rejects(adapter.getPullRequest({ ...key, repository: "org/proj/repo" }, credential(), signal()), code("unavailable"));
    assert.equal(seen.length, 0);
    await assert.rejects(adapter.getPullRequest({ ...key, number: 9 }, credential(), signal()), code("transport"));
    await assert.rejects(adapter.listPullRequests!({ cwd: "/", host, repository, scopeId: "s", query: "x", state: "open", involvement: "all", limit: 5 }, credential(), signal()), code("unavailable"));
  });
});

test("an Entra ID token from az login goes as a bearer token; rejections and rate limits map to fixed codes", async () => {
  const jwt = "eyJ0eXAiOiJKV1QifQ.eyJ1cG4iOiJhIn0.c2lnbmF0dXJl";
  let mode: "ok" | "signin" | "limited" | "gone" = "ok";
  const { fetcher, seen } = fakeAzure(() => mode === "signin" ? new Response("<html>", { status: 203, headers: { "content-type": "text/html" } })
    : mode === "limited" ? new Response("", { status: 429, headers: { "retry-after": "60" } })
    : mode === "gone" ? new Response("", { status: 404 }) : undefined);
  await withAdapter(fetcher, async (adapter) => {
    await adapter.getPullRequestDetail(key, credential(jwt), signal());
    assert.ok(seen.every((call) => call.auth === `Bearer ${jwt}`));
    mode = "signin";
    await assert.rejects(adapter.getPullRequest(key, credential(jwt, { sourceFingerprint: "other" }), signal()), (e: { code?: string }) => e.code === "unavailable");
    mode = "limited";
    // discipline-allow: test-wall-clock retryAt is 60 s past the response; no deadline or sleep depends on it
    await assert.rejects(adapter.getPullRequest(key, credential(jwt, { sourceFingerprint: "third" }), signal()), (e: { code?: string; retryAt?: number }) => e.code === "rate_limited" && (e.retryAt ?? 0) > Date.now());
    mode = "gone";
    await assert.rejects(adapter.getPullRequest(key, credential(jwt, { sourceFingerprint: "fourth" }), signal()), (e: { code?: string }) => e.code === "not_found");
  });
});

test("provider caches never answer one credential with another credential's read", async () => {
  let allowed = pat;
  const { fetcher, seen } = fakeAzure((_url, init) => new Headers(init.headers).get("authorization")?.includes(Buffer.from(`:${allowed}`).toString("base64")) ? undefined : new Response("", { status: 401 }));
  await withAdapter(fetcher, async (adapter) => {
    await adapter.getPullRequestDiff!({ ...key }, credential(), signal());
    const before = seen.length;
    allowed = "nobody";
    await assert.rejects(adapter.getPullRequestDiff!({ ...key }, credential("second-pat"), signal()), (e: { code?: string }) => e.code === "unavailable");
    // Its own provider instance: the PR location is read again instead of coming from the first credential's cache.
    assert.ok(seen[before]?.url.pathname.endsWith("/pullRequests/7"), "the second credential made its own location read");
  });
});

test("a cancelled read stops and reports cancelled", async () => {
  const controller = new AbortController();
  const fetcher: typeof fetch = (_input, init) => new Promise((_resolve, reject) => {
    init?.signal?.addEventListener("abort", () => reject(new Error("aborted")), { once: true });
    controller.abort();
  });
  await withAdapter(fetcher, async (adapter) => {
    await assert.rejects(adapter.getPullRequest(key, credential(), controller.signal), (e: { code?: string }) => e.code === "cancelled");
  });
});

test("status names the snapshot's host and account without a network read", async () => {
  const { fetcher, seen } = fakeAzure();
  await withAdapter(fetcher, async (adapter) => {
    const status = await adapter.status({ credential: credential() as never }, signal());
    assert.deepEqual([status.status, status.auth.host, status.auth.account], ["available", host, "alice@example.com"]);
    assert.equal((await adapter.status({}, signal())).auth.status, "unauthenticated");
  });
  assert.equal(seen.length, 0);
});

