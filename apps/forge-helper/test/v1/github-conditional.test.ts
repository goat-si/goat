import assert from "node:assert/strict";
import { test } from "node:test";
import { makeGitHubAdapter } from "../../src/drivers/github.ts";
import { credential, harness, key, response, signal } from "./github-harness.ts";

const head = "a".repeat(40);
test("workflow refresh uses conditional REST per credential and invalidates on writes", async () => {
  const h = harness((request) => {
    if (request.method === "PATCH") return { body: { number: 7, base: { ref: "release" } } };
    if (request.url.includes("/actions/runs?")) return request.ifNoneMatch ? { status: 304 } : { headers: { etag: '"runs"' }, body: { total_count: 0, workflow_runs: [] } };
    return response(request, "Pull request 7", { state: "OPEN", headRefOid: head });
  });
  try {
    const adapter = await makeGitHubAdapter(h.runtime);
    const read = (token = "one", account = "alice") => adapter.getPullRequestWorkflowRuns!(key, credential(token, account), signal());
    const calls = () => h.requests.filter((r) => r.method === "GET" && r.url.includes("/actions/runs?") && r.url.includes("per_page=30")).map((r) => r.ifNoneMatch);
    const first = await read(); assert.deepEqual(calls(), [undefined]);
    h.requests.length = 0;
    assert.deepEqual(await read(), first); assert.deepEqual(calls(), ['"runs"']);
    h.requests.length = 0;
    await read("two"); await read("one", "bob"); assert.deepEqual(calls(), [undefined, undefined]);
    await adapter.writePullRequest!("pr.update", key, { baseRefName: "release" }, credential("one", "alice"), signal());
    h.requests.length = 0;
    await read(); assert.deepEqual(calls(), [undefined]);
  } finally { await h.runtime.dispose(); }
});

test("detail workflow cache is invalidated by a PR mutation", async () => {
  const h = harness((request) => {
    if (request.method === "PATCH") return { body: { number: 7, base: { ref: "release" } } };
    if (request.url.includes("/actions/runs?")) return request.ifNoneMatch ? { status: 304 } : { headers: { etag: '"detail"' }, body: { total_count: 0, workflow_runs: [] } };
    return response(request, "Pull request 7", { state: "OPEN", headRefOid: head });
  });
  try {
    const adapter = await makeGitHubAdapter(h.runtime);
    const read = () => adapter.getPullRequestWorkflowRuns!(key, credential("one", "alice"), signal());
    await read(); await read();
    await adapter.writePullRequest!("pr.update", key, { baseRefName: "release" }, credential("one", "alice"), signal());
    h.requests.length = 0;
    await read();
    const detail = h.requests.filter((r) => r.url.includes("/actions/runs?") && r.url.includes("per_page=100"));
    assert.equal(detail.length, 1); assert.equal(detail[0]?.ifNoneMatch, undefined);
  } finally { await h.runtime.dispose(); }
});

for (const status of [404, 500, 302]) {
  test(`HTTP ${status} is never cached`, async () => {
    let failed = false;
    const h = harness((request) => {
      if (request.url.includes("/actions/runs?") && request.url.includes("per_page=30")) {
        if (!failed) { failed = true; return { status, headers: { etag: '"error"', location: "https://github.com/redirect" } }; }
        return { headers: { etag: '"ok"' }, body: { total_count: 0, workflow_runs: [] } };
      }
      if (request.url.includes("/actions/runs?")) return { body: { total_count: 0, workflow_runs: [] } };
      return response(request, "Pull request 7", { state: "OPEN", headRefOid: head });
    });
    try {
      const adapter = await makeGitHubAdapter(h.runtime);
      const read = () => adapter.getPullRequestWorkflowRuns!(key, credential("one"), signal());
      await assert.rejects(read()); await read();
      const calls = h.requests.filter((r) => r.url.includes("/actions/runs?") && r.url.includes("per_page=30"));
      assert.deepEqual(calls.map((r) => r.ifNoneMatch), [undefined, undefined]);
    } finally { await h.runtime.dispose(); }
  });
}

test("watch activity revalidates each check-run page", async () => {
  const { readFileSync } = await import("node:fs");
  const { coreResponse } = await import("../../../../packages/v1/source-control-github/src/server/gitHubPullRequestTestFixtures.ts");
  const activity = JSON.parse(readFileSync(new URL("../fixtures/pr-watch/github-activity.json", import.meta.url), "utf8"));
  const threads = JSON.parse(readFileSync(new URL("../fixtures/pr-watch/github-review-threads.json", import.meta.url), "utf8"));
  for (const thread of threads.data.repository.pullRequest.reviewThreads.nodes) for (const comment of thread.comments.nodes) Object.assign(comment, { diffHunk: "", originalStartLine: null, originalLine: null });
  const watchKey = { ...key, repository: "storytold/deckcraft", number: 2582 };
  const h = harness((request) => {
    if (request.url.endsWith("/user")) return { body: { id: 123, login: "fixture-viewer" } };
    if (request.url.includes("/check-runs?")) return request.ifNoneMatch ? { status: 304 } : { headers: { etag: '"checks"' }, body: { check_runs: [] } };
    if (request.query.includes("PullRequestActivity")) return { body: activity };
    if (request.query.includes("ReviewThreads")) return { body: threads };
    if (request.query.includes("PullRequestCore")) return { body: coreResponse({ number: 2582, url: "https://github.com/storytold/deckcraft/pull/2582", state: "CLOSED", headRefOid: head }) };
    throw new Error("unexpected request");
  });
  try {
    const adapter = await makeGitHubAdapter(h.runtime);
    const read = () => adapter.getPullRequestActivity!(watchKey, credential("one"), signal());
    const first = await read(); assert.deepEqual(await read(), first);
    assert.deepEqual(h.requests.filter((r) => r.url.includes("/check-runs?")).map((r) => r.ifNoneMatch), [undefined, '"checks"']);
  } finally { await h.runtime.dispose(); }
});

test("detail workflow validators stay within credential and account", async () => {
  const h = harness((request) => {
    if (request.url.includes("/actions/runs?")) return request.ifNoneMatch ? { status: 304 } : { headers: { etag: '"detail"' }, body: { total_count: 0, workflow_runs: [] } };
    return response(request, "Pull request 7", { state: "OPEN", headRefOid: head });
  });
  try {
    const adapter = await makeGitHubAdapter(h.runtime);
    for (const [token, account] of [["one", "alice"], ["one", "alice"], ["two", "alice"], ["one", "bob"]] as const) await adapter.getPullRequestWorkflowRuns!(key, credential(token, account), signal());
    const calls = h.requests.filter((r) => r.url.includes("/actions/runs?") && r.url.includes("per_page=100"));
    assert.deepEqual(calls.map((r) => r.ifNoneMatch), [undefined, '"detail"', undefined, undefined]);
  } finally { await h.runtime.dispose(); }
});

test("panel reads one runs page or one run and one jobs page", async () => {
  const h = harness((request) => {
    if (request.url.includes("/actions/runs/42/jobs?")) return { body: { total_count: 0, jobs: [] } };
    if (request.url.endsWith("/actions/runs/42")) return { body: { head_sha: head, repository: { full_name: key.repository } } };
    if (request.url.includes("/actions/runs?")) return { body: { total_count: 0, workflow_runs: [] } };
    return response(request, "Pull request 7", { state: "OPEN", headRefOid: head });
  });
  try {
    const adapter = await makeGitHubAdapter(h.runtime);
    await adapter.getPullRequestWorkflowRuns!(key, credential("one"), signal());
    let paths = h.requests.filter((r) => r.method === "GET" && r.url.includes("/actions/runs")).map((r) => new URL(r.url).pathname + new URL(r.url).search);
    assert.equal(paths.filter((p) => p.includes("per_page=100")).length, 1);
    assert.equal(paths.filter((p) => p.includes("per_page=30")).length, 1);
    h.requests.length = 0;
    await adapter.getPullRequestWorkflowRuns!({ ...key, runId: 42 }, credential("one"), signal());
    paths = h.requests.filter((r) => r.method === "GET" && r.url.includes("/actions/runs")).map((r) => new URL(r.url).pathname + new URL(r.url).search);
    assert.equal(paths.length, 3);
    assert.ok(paths.some((p) => p.endsWith("/actions/runs/42")));
    assert.ok(paths.some((p) => p.endsWith("/actions/runs/42/jobs?per_page=50")));
  } finally { await h.runtime.dispose(); }
});

test("detail retries a 304 invalidated during a successful write", async () => {
  let release!: () => void, started!: () => void;
  const barrier = new Promise<void>((resolve) => { release = resolve; });
  const observed = new Promise<void>((resolve) => { started = resolve; });
  const h = harness((request) => {
    if (request.method === "PATCH") return { body: { number: 7, base: { ref: "release" } } };
    if (request.url.includes("/actions/runs?") && request.url.includes("per_page=100")) {
      if (request.ifNoneMatch) { started(); return { wait: barrier, status: 304 }; }
      return { headers: { etag: '"detail"' }, body: { total_count: 0, workflow_runs: [] } };
    }
    if (request.url.includes("/actions/runs?")) return { body: { total_count: 0, workflow_runs: [] } };
    return response(request, "Pull request 7", { state: "OPEN", headRefOid: head });
  });
  try {
    const adapter = await makeGitHubAdapter(h.runtime);
    const read = () => adapter.getPullRequestWorkflowRuns!(key, credential("one"), signal());
    await read(); const pending = read(); await observed;
    await adapter.writePullRequest!("pr.update", key, { baseRefName: "release" }, credential("one"), signal());
    release(); await pending;
    const headers = h.requests.filter((r) => r.url.includes("/actions/runs?") && r.url.includes("per_page=100")).map((r) => r.ifNoneMatch);
    assert.deepEqual(headers, [undefined, '"detail"', undefined]);
  } finally { release(); await h.runtime.dispose(); }
});
