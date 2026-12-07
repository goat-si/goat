import { test } from "node:test";
import assert from "node:assert/strict";
import { makeProviderRuntime } from "../../src/drivers/runtime.ts";
import { makeAzureDevOpsAdapter } from "../../src/drivers/azure-devops.ts";
import { resetAzureDevOpsApiVersions } from "../../src/drivers/azure-devops-rest.ts";
import { WritePreconditionError, isWriteResult } from "../../src/pr-writes.ts";

// A fake Azure DevOps Services organization for writes. Nothing here reaches a real forge.
const origin = "https://dev.azure.com";
const host = "dev.azure.com";
const repository = "org/proj/_git/repo";
const head = "a".repeat(40);
const userId = "11111111-2222-4333-8444-555555555555";
const credential = { provider: "azure-devops", origin, account: "alice@example.com", sourceFingerprint: "fp", value: "synthetic-pat" };
const key = { cwd: "/", host, repository, number: 7 };
const prefix = "/org/proj/_apis/git/repositories/repo/pullRequests/7";
const json = (body: unknown, status = 200) => new Response(JSON.stringify(body), { status, headers: { "content-type": "application/json" } });
const pullRequest = (extra: Record<string, unknown> = {}) => ({
  pullRequestId: 7, title: "Change", description: "Body", status: "active", isDraft: false, mergeStatus: "succeeded",
  createdBy: { uniqueName: "bob@example.com" }, reviewers: [], sourceRefName: "refs/heads/feature", targetRefName: "refs/heads/main",
  creationDate: "2026-12-01T00:00:00Z", repository: { id: "r", name: "repo", project: { id: "99999999-8888-4777-8666-555555555555", name: "proj" } },
  _links: { web: { href: "https://dev.azure.com/org/proj/_git/repo/pullrequest/7" } }, lastMergeSourceCommit: { commitId: head }, ...extra,
});

type Call = { method: string; path: string; body: unknown; redirect: RequestRedirect | undefined };
function fake(answer: (method: string, path: string) => Response | undefined = () => undefined) {
  const calls: Call[] = [];
  const fetcher: typeof fetch = async (input, init = {}) => {
    const url = new URL(String(input));
    const method = init.method ?? "GET";
    calls.push({ method, path: url.pathname, body: typeof init.body === "string" ? JSON.parse(init.body) : null, redirect: init.redirect });
    const custom = answer(method, url.pathname);
    if (custom) return custom;
    if (url.pathname === "/org/_apis/connectionData") return json({ authenticatedUser: { id: userId, properties: { Account: { $value: "alice@example.com" } } } });
    if (method === "GET" && url.pathname === prefix) return json(pullRequest());
    if (method === "GET" && url.pathname === `${prefix}/iterations`) return json({ value: [{ id: 1, sourceRefCommit: { commitId: head }, commonRefCommit: { commitId: "b".repeat(40) } }] });
    if (method === "GET" && url.pathname.endsWith("/changes")) return json({ changeEntries: [] });
    if (method === "GET" && url.pathname.endsWith("/labels")) return json({ value: [] });
    if (method === "GET" && url.pathname.endsWith("/policy/evaluations")) return json({ value: [] });
    if (method !== "GET") return json({});
    return new Response("", { status: 404 });
  };
  const writes = () => calls.filter((call) => call.method !== "GET");
  return { calls, writes, fetcher };
}

async function withAdapter<T>(fetcher: typeof fetch, run: (adapter: Awaited<ReturnType<typeof makeAzureDevOpsAdapter>>) => Promise<T>): Promise<T> {
  resetAzureDevOpsApiVersions();
  const runtime = makeProviderRuntime({ get: () => ({ sourceControlHosts: {} }) as never });
  try { return await run(await makeAzureDevOpsAdapter(runtime, { fetcher })); }
  finally { await runtime.dispose(); }
}
const signal = () => new AbortController().signal;
const refused = (error: unknown) => error instanceof WritePreconditionError;
const code = (expected: string) => (error: { code?: string }) => error.code === expected;

test("capabilities, routing identity and merge hold answer in the host's write shapes", async () => {
  const { fetcher, writes } = fake();
  await withAdapter(fetcher, async (adapter) => {
    const capabilities = await adapter.writePullRequest!("pr.capabilities", key, {}, credential, signal()) as Record<string, any>;
    assert.ok(isWriteResult("pr.capabilities", capabilities), JSON.stringify(capabilities));
    assert.equal(capabilities.accountId, userId);
    assert.deepEqual(capabilities.capabilities.expectedHeadMergeMethods, ["merge", "squash"]);
    assert.deepEqual(capabilities.viewerPermissions.verdicts, ["comment", "approve", "request-changes"]);
    const identity = await adapter.writePullRequest!("pr.routing_identity", key, {}, credential, signal());
    assert.ok(isWriteResult("pr.routing_identity", identity));
    assert.deepEqual(identity, { accountId: userId, viewer: "alice@example.com" });
    assert.deepEqual(await adapter.writePullRequest!("pr.merge_hold", key, {}, credential, signal()), { reason: null });
  });
  assert.equal(writes().length, 0);
});

test("merge completes with the exact source commit the viewer saw, and refuses a moved or closed head", async () => {
  let pr = pullRequest();
  let latest = head;
  const { fetcher, writes } = fake((method, path) => method === "GET" && path === prefix ? json(pr)
    : method === "GET" && path === `${prefix}/iterations` ? json({ value: [{ id: 2, sourceRefCommit: { commitId: latest } }, { id: 1, sourceRefCommit: { commitId: "b".repeat(40) } }] }) : undefined);
  await withAdapter(fetcher, async (adapter) => {
    // A prefix could name a commit pushed later: only the full commit is accepted.
    await assert.rejects(adapter.writePullRequest!("pr.run_action", key, { action: "merge", mergeMethod: "squash", headSha: head.slice(0, 12) }, credential, signal()), refused);
    await adapter.writePullRequest!("pr.run_action", key, { action: "merge", mergeMethod: "squash", headSha: head }, credential, signal());
    assert.deepEqual(writes().map((call) => [call.method, call.path, call.body, call.redirect]), [
      ["PATCH", prefix, { status: "completed", lastMergeSourceCommit: { commitId: head }, completionOptions: { mergeStrategy: "squash" } }, "manual"],
    ]);
    await adapter.writePullRequest!("pr.run_action", key, { action: "merge", mergeMethod: "merge", headSha: head }, credential, signal());
    assert.deepEqual((writes()[1]?.body as { completionOptions: unknown }).completionOptions, { mergeStrategy: "noFastForward" });
    pr = pullRequest({ lastMergeSourceCommit: { commitId: "c".repeat(40) } });
    await assert.rejects(adapter.writePullRequest!("pr.run_action", key, { action: "merge", mergeMethod: "squash", headSha: head }, credential, signal()), refused);
    // A push Azure has not merged yet: lastMergeSourceCommit lags, the latest iteration does not.
    pr = pullRequest();
    latest = "d".repeat(40);
    await assert.rejects(adapter.writePullRequest!("pr.run_action", key, { action: "merge", mergeMethod: "squash", headSha: head }, credential, signal()), refused);
    latest = head;
    pr = pullRequest({ status: "abandoned" });
    await assert.rejects(adapter.writePullRequest!("pr.run_action", key, { action: "merge", mergeMethod: "squash", headSha: head }, credential, signal()), refused);
    pr = pullRequest();
    await assert.rejects(adapter.writePullRequest!("pr.run_action", key, { action: "merge", mergeMethod: "squash" }, credential, signal()), refused);
    await assert.rejects(adapter.writePullRequest!("pr.run_action", key, { action: "merge", mergeMethod: "rebase", headSha: head }, credential, signal()), refused);
  });
  assert.equal(writes().length, 2, "no refused merge sent a write");
});

test("a write is never replayed: a redirect or a refused API version ends it after one request", async () => {
  for (const response of [
    () => new Response("", { status: 307, headers: { location: "/elsewhere" } }),
    () => json({ typeKey: "VssVersionOutOfRangeException" }, 400),
  ]) {
    const { fetcher, writes } = fake((method) => method === "PATCH" ? response() : undefined);
    await withAdapter(fetcher, async (adapter) => {
      await assert.rejects(adapter.writePullRequest!("pr.run_action", key, { action: "close" }, credential, signal()), (e: { code?: string }) => e.code === "unavailable" || e.code === "transport");
    });
    assert.equal(writes().length, 1);
  }
});

test("comments, reviews, state changes and edits send one repository-scoped write each", async () => {
  const { fetcher, writes } = fake();
  await withAdapter(fetcher, async (adapter) => {
    await adapter.writePullRequest!("pr.comment", key, { body: "Looks good" }, credential, signal());
    await adapter.writePullRequest!("pr.submit_review", key, { verdict: "approve", body: "", comments: [], expectedHeadSha: head }, credential, signal());
    await adapter.writePullRequest!("pr.submit_review", key, { verdict: "request-changes", body: "", comments: [] }, credential, signal());
    await adapter.writePullRequest!("pr.submit_review", key, { verdict: "comment", body: "Note", comments: [] }, credential, signal());
    for (const action of ["close", "reopen", "ready", "draft"]) await adapter.writePullRequest!("pr.run_action", key, { action }, credential, signal());
    await adapter.writePullRequest!("pr.update", key, { title: "New title", body: "New body" }, credential, signal());
  });
  const thread = (content: string) => ({ comments: [{ parentCommentId: 0, content, commentType: 1 }], status: "active" });
  assert.deepEqual(writes().map((call) => [call.method, call.path.replace(prefix, ""), call.body]), [
    ["POST", "/threads", thread("Looks good")],
    ["PUT", `/reviewers/${userId}`, { vote: 10 }],
    ["PUT", `/reviewers/${userId}`, { vote: -5 }],
    ["POST", "/threads", thread("Note")],
    ["PATCH", "", { status: "abandoned" }],
    ["PATCH", "", { status: "active" }],
    ["PATCH", "", { isDraft: false }],
    ["PATCH", "", { isDraft: true }],
    ["PATCH", "", { title: "New title", description: "New body" }],
  ]);
});

test("unsupported writes, half reviews and stale reviews are refused before anything is sent", async () => {
  let latest = head;
  const { fetcher, writes } = fake((method, path) => method === "GET" && path === `${prefix}/iterations` ? json({ value: [{ id: 1, sourceRefCommit: { commitId: latest } }] }) : undefined);
  await withAdapter(fetcher, async (adapter) => {
    // A vote with a message would be two writes; a refused second one would leave half a review.
    await assert.rejects(adapter.writePullRequest!("pr.submit_review", key, { verdict: "approve", body: "ok", comments: [] }, credential, signal()), refused);
    await assert.rejects(adapter.writePullRequest!("pr.submit_review", key, { verdict: "comment", body: " ", comments: [] }, credential, signal()), refused);
    await assert.rejects(adapter.writePullRequest!("pr.submit_review", key, { verdict: "approve", body: "", comments: [], expectedHeadSha: head.slice(0, 12) }, credential, signal()), refused);
    latest = "d".repeat(40);
    await assert.rejects(adapter.writePullRequest!("pr.submit_review", key, { verdict: "approve", body: "", comments: [], expectedHeadSha: head }, credential, signal()), refused);
    await assert.rejects(adapter.writePullRequest!("pr.submit_review", key, { verdict: "comment", body: "x", comments: [{ path: "a", position: { kind: "added", newLine: 1 }, body: "y" }] }, credential, signal()), refused);
    for (const action of ["delete-branch", "update-branch", "enable-auto-merge", "revert"]) {
      await assert.rejects(adapter.writePullRequest!("pr.run_action", key, { action }, credential, signal()), code("unavailable"));
    }
    for (const method of ["pr.reply_thread", "pr.set_thread_resolution", "pr.set_reaction", "pr.request_reviewers", "pr.set_labels", "pr.update_comment"] as const) {
      await assert.rejects(adapter.writePullRequest!(method, key, {}, credential, signal()), code("unavailable"));
    }
    await assert.rejects(adapter.writePullRequest!("pr.comment", { ...key, host: "evil.example" }, { body: "x" }, credential, signal()), code("unavailable"));
  });
  assert.equal(writes().length, 0);
});
