import assert from "node:assert/strict";
import { test } from "node:test";
import { readFileSync } from "node:fs";
import * as Schema from "effect/Schema";
import { coreResponse } from "../../v1/packages/source-control-github/src/server/gitHubPullRequestTestFixtures.ts";
import { PullRequestActivity as ActivityQuery, PullRequestCore } from "../../v1/packages/source-control-github/src/server/pullRequestReads.graphql.ts";
import { toPullRequestActivityPage, toPullRequestCore } from "../../v1/packages/source-control-github/src/server/gitHubPullRequestJson.ts";
import { completeReviewThreadTails, makeGitHubAdapter, parseCheckRunPage } from "../../src/drivers/github.ts";
import { createServer } from "../../src/server.ts";
import { isDetail } from "../../src/validation.ts";
import { credential, harness, key, node, response, signal } from "./github-harness.ts";

test("GitHub activity payload preserves a Bot author without a bot suffix", () => {
  // GitHub's active activity endpoint is GraphQL: __typename carries the same actor type
  // that its REST payload exposes as user.type.
  const response = { repository: { pullRequest: {
    comments: { pageInfo: { hasNextPage: false, endCursor: null }, nodes: [{
      id: "IC_fixture", body: "automated review", createdAt: "2026-01-01T00:00:00Z",
      lastEditedAt: null, url: "https://github.com/acme/web/pull/7#issuecomment-1",
      isMinimized: false, author: { __typename: "Bot", login: "automation", avatarUrl: "https://avatars.githubusercontent.com/u/1" },
    }] },
    reviews: { pageInfo: { hasNextPage: false, endCursor: null }, nodes: [] },
  } } };
  const decoded = Schema.decodeUnknownSync(ActivityQuery.result)(response);
  const remark = toPullRequestActivityPage(decoded)!.remarks[0]!;
  assert.equal(remark.author?.login, "automation");
  assert.equal(remark.author?.isBot, true);
  assert.equal(JSON.parse(JSON.stringify(remark)).author.isBot, true);
});
test("check-run pages retain stable IDs, actors, timestamps and conclusions", () => {
  const row = { node_id: "CR_123", name: "build", app: { slug: "actions" }, status: "completed", conclusion: "success",
    started_at: "2026-01-01T00:00:00Z", completed_at: "2026-01-01T00:01:00Z", html_url: "https://example.test/run/1" };
  assert.deepEqual(parseCheckRunPage(JSON.stringify({ check_runs: [row] })), [{ id: "CR_123", name: "build", author: "actions",
    status: "completed", conclusion: "success", startedAt: row.started_at, completedAt: row.completed_at, url: row.html_url }]);
  for (const invalid of ["invalid JSON", "{}", JSON.stringify({ check_runs: [{ ...row, node_id: "" }] }), JSON.stringify({ check_runs: [{ ...row, started_at: 3 }] })]) {
    assert.throws(() => parseCheckRunPage(invalid), { code: "transport" });
  }
});
test("check-run pages strip unsafe html_url schemes and credentials while preserving http(s)", () => {
  const base = { node_id: "CR_1", name: "ci", app: { slug: "actions" }, status: "completed", conclusion: "success",
    started_at: "2026-01-01T00:00:00Z", completed_at: "2026-01-01T00:01:00Z" };
  const unsafe = [
    "javascript:alert(1)",
    "JAVASCRIPT:alert(1)",
    "java\tscript:alert(1)",
    "data:text/html,<script>alert(1)</script>",
    "file:///etc/passwd",
    "tel:123",
    "https://user:pass@evil.example/run/1",
    "https://user@evil.example/run/1",
    "https://example.test/run/1\r\nX-Injected: 1",
    "https://example.test/run 1",
  ];
  for (const [idx, badUrl] of unsafe.entries()) {
    const parsed = parseCheckRunPage(JSON.stringify({ check_runs: [{ ...base, node_id: `CR_BAD_${idx}`, html_url: badUrl }] }));
    assert.equal(parsed[0]?.url, null, `expected unsafe check html_url to be stripped: ${badUrl}`);
  }
  const safeUrls = [
    "https://github.com/goat-si/goat/actions/runs/42",
    "http://git.internal:8080/ci/run/9",
  ];
  for (const [idx, goodUrl] of safeUrls.entries()) {
    const parsed = parseCheckRunPage(JSON.stringify({ check_runs: [{ ...base, node_id: `CR_OK_${idx}`, html_url: goodUrl }] }));
    assert.equal(parsed[0]?.url, goodUrl, `expected safe check html_url to be preserved: ${goodUrl}`);
  }
});
test("activity tails preserve truncation and reject repeated or incomplete pages", async () => {
  const comment = (id: string) => ({ id, author: null, body: id, createdAt: "2026-01-01T00:00:00Z", url: null });
  const initial = { comments: [], commentsTruncated: true, reviewThreadsTruncated: false, commentCount: 2,
    commits: [], reviewThreads: [{ id: "thread", path: "src/a", line: null, side: "right", isResolved: false,
      isOutdated: false, comments: [comment("first")], commentCount: 2, nextCommentsCursor: "page-1" }] } as const;
  const seen: string[] = [];
  const completed = await completeReviewThreadTails(initial, async (thread, cursor) => {
    seen.push(`${thread}:${cursor}`);
    return { comments: [comment("second")], nextCursor: null };
  });
  assert.deepEqual(seen, ["thread:page-1"]);
  assert.equal(completed.commentsTruncated, true);
  assert.deepEqual(completed.comments.map((c) => [c.id, c.kind, c.path]), [["second", "review-comment", "src/a"]]);
  const proved = await completeReviewThreadTails(initial, async () => ({ comments: [comment("second")], nextCursor: null }), true);
  assert.equal(proved.commentsTruncated, false);
  await assert.rejects(completeReviewThreadTails(initial, async () => ({ comments: [], nextCursor: "page-1" })), { code: "payload_too_large" });
  await assert.rejects(completeReviewThreadTails(initial, async () => ({ comments: [], nextCursor: null })), { code: "transport" });
  const truncated = { ...initial, reviewThreadsTruncated: true };
  assert.equal(await completeReviewThreadTails(truncated, async () => { throw Error("must not read"); }), truncated);
});
test("queue writes use the real adapter with one non-replayed guarded mutation", async () => {
  const head = "a".repeat(40);
  for (const queued of [false, true]) {
    const h = harness((request) => {
      if (request.query.includes("MergeQueueState")) return { body: { data: { repository: { autoMergeAllowed: false, pullRequest: { id: "PR_fixture", headRefOid: head, isMergeQueueEnabled: true, mergeQueueEntry: queued ? { state: "QUEUED" } : null } } } } };
      if (request.query.includes("EnqueuePullRequest")) return { body: { data: { enqueuePullRequest: { mergeQueueEntry: { id: "entry" } } } } };
      if (request.query.includes("DequeuePullRequest")) return { body: { data: { dequeuePullRequest: { mergeQueueEntry: { id: "entry" } } } } };
      throw new Error("unexpected request");
    });
    try {
      const adapter = await makeGitHubAdapter(h.runtime);
      await adapter.writePullRequest!("pr.run_action", key, { action: queued ? "dequeue-merge-queue" : "enqueue-merge-queue", headSha: head }, credential("fixture-token"), signal());
      const writes = h.requests.filter((request) => request.query.includes(queued ? "DequeuePullRequest" : "EnqueuePullRequest"));
      assert.equal(writes.length, 1);
      assert.deepEqual(writes[0]?.variables, queued ? { id: "PR_fixture" } : { id: "PR_fixture", head });
      if (!queued) assert.match(writes[0]?.query ?? "", /expectedHeadOid:\$head/u);
      assert.deepEqual(h.noReplay, [false, true]);
    } finally { await h.runtime.dispose(); }
  }
});
test("viewed read rejects missing connections and missing continuation cursors", async () => {
  for (const repository of [null, { pullRequest: null }, { pullRequest: { files: null } }, { pullRequest: { files: { pageInfo: { hasNextPage: true, endCursor: null }, nodes: [] } } }, { pullRequest: { files: { pageInfo: { hasNextPage: true, endCursor: "  " }, nodes: [] } } }]) {
    const h = harness(() => ({ body: { data: { repository } } }));
    try {
      const adapter = await makeGitHubAdapter(h.runtime);
      await assert.rejects(adapter.getPullRequestViewedFiles!(key, credential("fixture-token"), signal()));
    } finally { await h.runtime.dispose(); }
  }
});
test("GitHub viewed write checks the PR file and sends one mutation", async () => {
  let mutationCount = 0;
  const h = harness((request) => {
    if (request.query.includes("PullRequestFilesViewed")) return { body: { data: { repository: { pullRequest: { files: { pageInfo: { hasNextPage: false, endCursor: null }, nodes: [{ path: "src/a.ts", viewerViewedState: "UNVIEWED" }] } } } } } };
    if (request.query.includes("PullRequestNodeId")) return { body: { data: { repository: { pullRequest: { id: "PR_fixture" } } } } };
    if (request.query.includes("SetFileViewed")) { mutationCount++; return { body: { data: { markFileAsViewed: mutationCount === 1 ? { clientMutationId: null } : null, unmarkFileAsViewed: mutationCount === 1 ? null : { clientMutationId: null } } } }; }
    throw new Error("unexpected request");
  });
  try {
    const adapter = await makeGitHubAdapter(h.runtime);
    await adapter.writePullRequest!("pr.set_file_viewed", key, { path: "src/a.ts", viewed: true }, credential("fixture-token"), signal());
    assert.equal(h.requests.filter((request) => request.query.includes("SetFileViewed")).length, 1);
    const mutation = h.requests.find((request) => request.query.includes("SetFileViewed"));
    assert.match(mutation?.query ?? "", /markFileAsViewed/);
    assert.match(mutation?.query ?? "", /unmarkFileAsViewed/);
    assert.deepEqual(mutation?.variables, { _0_pullRequestId: "PR_fixture", _0_path: "src/a.ts", _0_viewed: true });
    await assert.rejects(adapter.writePullRequest!("pr.set_file_viewed", key, { path: "other", viewed: true }, credential("fixture-token"), signal()));
    assert.equal(h.requests.filter((request) => request.query.includes("SetFileViewed")).length, 1);
    await adapter.writePullRequest!("pr.set_file_viewed", key, { path: "src/a.ts", viewed: false }, credential("fixture-token"), signal());
    assert.equal(h.requests.filter((request) => request.query.includes("SetFileViewed")).length, 2);
    assert.deepEqual(h.requests.filter((request) => request.query.includes("SetFileViewed"))[1]?.variables, { _0_pullRequestId: "PR_fixture", _0_path: "src/a.ts", _0_viewed: false });
    assert.equal(h.noReplay.filter(Boolean).length, 2);
  } finally { await h.runtime.dispose(); }
});
test("viewed write refuses a path beyond the five-page bound without a mutation", async () => {
  let page = 0;
  const h = harness((request) => {
    if (!request.query.includes("PullRequestFilesViewed")) throw new Error("mutation must not be sent");
    page++;
    return { body: { data: { repository: { pullRequest: { files: { pageInfo: { hasNextPage: true, endCursor: `page-${page}` }, nodes: [{ path: `src/${page}.ts`, viewerViewedState: "UNVIEWED" }] } } } } } };
  });
  try {
    const adapter = await makeGitHubAdapter(h.runtime);
    await assert.rejects(adapter.writePullRequest!("pr.set_file_viewed", key, { path: "src/6.ts", viewed: true }, credential("fixture-token"), signal()));
    assert.equal(page, 5);
    assert.equal(h.requests.some((request) => request.query.includes("SetFileViewed")), false);
  } finally { await h.runtime.dispose(); }
});
test("GitHub viewed read pages with the admitted credential and reports the bounded tail", async () => {
  let page = 0;
  const h = harness((request) => {
    assert.match(request.query, /PullRequestFilesViewed/);
    page++;
    return { body: { data: { repository: { pullRequest: { files: { pageInfo: { hasNextPage: true, endCursor: `cursor-${page}` }, nodes: [{ path: `src/${page}.ts`, viewerViewedState: page === 1 ? "DISMISSED" : "VIEWED" }] } } } } } };
  });
  try {
    const adapter = await makeGitHubAdapter(h.runtime);
    const result = await adapter.getPullRequestViewedFiles!(key, credential("fixture-token"), signal());
    assert.equal(h.requests.length, 5);
    assert.ok(h.requests.every((request) => request.authorization === "Bearer fixture-token"));
    assert.equal(result.truncated, true);
    assert.equal(result.files[0]?.state, "dismissed");
    assert.equal(result.files[4]?.state, "viewed");
  } finally { await h.runtime.dispose(); }
});
test("GitHub comment write uses one mutation with the admitted credential", async () => {
  const h = harness((request) => {
    if (request.query.includes("PullRequestNodeId")) return { body: { data: { repository: { pullRequest: { id: "PR_fixture" } } } } };
    if (request.query.includes("AddComment")) return { body: { data: { addComment: { clientMutationId: null } } } };
    throw new Error("unexpected request");
  });
  try {
    const adapter = await makeGitHubAdapter(h.runtime);
    assert.ok(adapter.writePullRequest);
    await adapter.writePullRequest("pr.comment", key, { body: "hello" }, credential("synthetic-write"), signal());
    assert.equal(h.requests.filter((request) => request.query.includes("AddComment")).length, 1);
    assert.ok(h.requests.every((request) => request.authorization === "Bearer synthetic-write"));
    assert.deepEqual(h.noReplay, [true]);
  } finally { await h.runtime.dispose(); }
});
test("GitHub changes a pull request base once through the admitted credential", async () => {
  const h = harness((request) => {
    assert.equal(request.url, "https://api.github.com/repos/acme/web/pulls/7");
    assert.equal(request.method, "PATCH");
    assert.deepEqual(request.body, { base: "release" });
    return { body: { number: 7, base: { ref: "release" } } };
  });
  try {
    const adapter = await makeGitHubAdapter(h.runtime);
    await adapter.writePullRequest!("pr.update", key, { baseRefName: "release" }, credential("synthetic-write"), signal());
    assert.equal(h.requests.length, 1);
    assert.deepEqual(h.noReplay, [true]);
  } finally { await h.runtime.dispose(); }
});
test("GitHub base candidates are fetched on demand from the target repository", async () => {
  const h = harness((request) => {
    if (request.url === "https://api.github.com/repos/acme/web/branches?per_page=100") return { body: [{ name: "main" }, { name: "release" }] };
    if (request.query.includes("PullRequestClosingIssues")) return { body: { data: { repository: { pullRequest: {} } } } };
    return response(request, "Pull request 7", { state: "OPEN" });
  });
  try {
    const adapter = await makeGitHubAdapter(h.runtime);
    const candidates = await adapter.writePullRequest!("pr.base_candidates", key, {}, credential("synthetic"), signal());
    assert.deepEqual(candidates, { candidates: ["main", "release"], truncated: false });
  } finally { await h.runtime.dispose(); }
});
test("GitHub detail does not wait for or request a stalled base-branch endpoint", async () => {
  const h = harness((request) => {
    if (request.url.includes("/branches?")) return "hang";
    if (request.query.includes("PullRequestClosingIssues")) return { body: { data: { repository: { pullRequest: {} } } } };
    return response(request, "Pull request 7", { state: "OPEN" });
  });
  try {
    const adapter = await makeGitHubAdapter(h.runtime);
    await adapter.getPullRequestDetail(key, credential("synthetic"), AbortSignal.timeout(1000));
    assert.equal(h.requests.some((request) => request.url.includes("/branches?")), false);
    assert.equal(h.requests.some((request) => request.query.includes("PullRequestClosingIssues")), true);
  } finally { await h.runtime.dispose(); }
});
test("GitHub base change reports unknown outcome for a malformed response without retrying", async () => {
  const h = harness(() => ({ body: {} }));
  try {
    const adapter = await makeGitHubAdapter(h.runtime);
    await assert.rejects(adapter.writePullRequest!("pr.update", key, { baseRefName: "release" }, credential("synthetic-write"), signal()), { code: "result_unknown" });
    assert.equal(h.requests.length, 1);
    assert.deepEqual(h.noReplay, [true]);
  } finally { await h.runtime.dispose(); }
});

test("GitHub routing identity is read with the admitted credential", async () => {
  const h = harness((request) => {
    if (request.url === "https://api.github.com/user") return { body: { id: 42, login: "fixture-viewer" } };
    throw new Error("unexpected request");
  });
  try {
    const adapter = await makeGitHubAdapter(h.runtime);
    const result = await adapter.writePullRequest!("pr.routing_identity", key, {}, credential("synthetic-write"), signal());
    assert.deepEqual(result, { accountId: "42", viewer: "fixture-viewer" });
    assert.equal(h.requests.length, 1);
    assert.ok(h.requests.every((request) => request.authorization === "Bearer synthetic-write"));
  } finally { await h.runtime.dispose(); }
});

test("GitHub detail exposes maintainer edit eligibility and current setting", async () => {
  const h = harness((request) => request.query.includes("PullRequestClosingIssues")
    ? { body: { data: { repository: { pullRequest: {} } } } }
    : response(request, "Pull request 7", { state: "OPEN", isCrossRepository: true, viewerDidAuthor: true,
      maintainerCanModify: false, headRepositoryOwner: { __typename: "User", login: "alice" },
      headRepository: { nameWithOwner: "alice/web", viewerPermission: "WRITE" }, headRef: { id: "ref-1" } }));
  try {
    const adapter = await makeGitHubAdapter(h.runtime);
    const detail = await adapter.getPullRequestDetail(key, credential("synthetic"), signal());
    assert.equal(detail.maintainerCanModify, false);
    assert.equal(detail.canEditMaintainerEdits, true);
    assert.deepEqual(detail.assignees, [{ login: "alice", name: "Alice", avatarUrl: "https://avatars.example/alice" }]);
    assert.deepEqual(detail.milestone, { current: null });
    assert.equal(isDetail(detail), true);
  } finally { await h.runtime.dispose(); }
});

test("GitHub maintainer edit eligibility fails closed for non-author, non-fork or closed PRs", async () => {
  for (const override of [{ viewerDidAuthor: false }, { isCrossRepository: false }, { state: "CLOSED" }, { headRepositoryOwner: { __typename: "Organization", login: "acme" } }, { headRef: null }, { headRepository: null }]) {
    const h = harness((request) => request.query.includes("PullRequestClosingIssues")
      ? { body: { data: { repository: { pullRequest: {} } } } }
      : response(request, "Pull request 7", { state: "OPEN", isCrossRepository: true, viewerDidAuthor: true,
        maintainerCanModify: true, headRepositoryOwner: { __typename: "User", login: "alice" },
        headRepository: { nameWithOwner: "alice/web", viewerPermission: "WRITE" }, headRef: { id: "ref-1" }, ...override }));
    try {
      const adapter = await makeGitHubAdapter(h.runtime);
      assert.equal((await adapter.getPullRequestDetail(key, credential("synthetic"), signal())).canEditMaintainerEdits, false);
    } finally { await h.runtime.dispose(); }
  }
});

test("detail reads closing issues separately and tolerates unsupported connections", async () => {
  const issue = { number: 23, title: "Repair cache", state: "OPEN", url: "https://github.com/other/repo/issues/23", repository: { nameWithOwner: "other/repo" } };
  for (const connection of [{ totalCount: 12, nodes: [issue] }, null, undefined, "unsupported"] as const) {
    const h = harness((request) => request.query.includes("PullRequestClosingIssues")
      ? connection === "unsupported" ? { body: { errors: [{ message: "unknown field" }] } } : { body: { data: { repository: { pullRequest: connection === undefined ? {} : { closingIssuesReferences: connection } } } } }
      : response(request));
    try {
      const adapter = await makeGitHubAdapter(h.runtime);
      const detail = await adapter.getPullRequestDetail(key, credential("synthetic"), signal());
      assert.deepEqual(detail.closingIssues, connection && connection !== "unsupported" ? { totalCount: 12, issues: [{ number: 23, title: "Repair cache", state: "open", url: issue.url, repository: "other/repo" }] } : undefined);
      assert.deepEqual(detail.assignees, [{ login: "alice", name: "Alice", avatarUrl: "https://avatars.example/alice" }]);
      assert.deepEqual(detail.milestone, { current: null });
      assert.equal(isDetail(detail), true);
      assert.equal(h.requests.filter((r) => r.query.includes("PullRequestClosingIssues")).length, 1);
    } finally { await h.runtime.dispose(); }
  }
});

test("a stalled optional closing issues query is cancelled without losing detail", async () => {
  const h = harness((request) => request.query.includes("PullRequestClosingIssues") ? "hang" : response(request));
  try {
    const adapter = await makeGitHubAdapter(h.runtime);
    const waiters = new Map<number, (frame: any) => void>();
    const server = createServer({
      makeDriver: () => ({
        getPullRequest: (input, abort, context) => adapter.getPullRequest(input, context.credential!, abort),
        getPullRequestDetail: (input, abort, context) => adapter.getPullRequestDetail(input, context.credential!, abort),
      }),
      write: (line, done) => { const frame = JSON.parse(line); waiters.get(frame.id)?.(frame); done(); },
      diagnostic: () => {}, exit: () => {},
    });
    const send = (id: number, method: string, params: unknown) => new Promise<any>((resolve) => {
      waiters.set(id, resolve); server.handleLine(JSON.stringify({ id, method, params }));
    });
    try {
      await send(1, "initialize", { protocol: 1, driver: "real" });
      const deadline = AbortSignal.timeout(8000);
      const timeout = new Promise<never>((_, reject) => deadline.addEventListener("abort", () => reject(new Error("detail deadline exceeded")), { once: true }));
      const frame = await Promise.race([send(2, "pr.detail", { ...key, credential: credential("synthetic") }), timeout]);
      assert.equal(frame.result.summary.title, "Pull request 7");
      assert.equal(frame.result.closingIssues, undefined);
    } finally { await server.close(); }
    assert.equal(h.wasInterrupted(), true);
    assert.equal(h.noReplay.at(-1), true);
  } finally { await h.runtime.dispose(); }
});

test("closing issue query refuses redirects and validates and bounds payloads", async () => {
  const issue = { number: 23, title: "x".repeat(300), state: "OPEN", url: "https://github.com/other/repo/issues/23", repository: { nameWithOwner: "other/repo" } };
  for (const payload of [{ totalCount: 1, nodes: [issue] }, { totalCount: 11, nodes: Array(11).fill(issue) }, { totalCount: 0, nodes: [issue] }, { totalCount: 1, nodes: [{ ...issue, repository: { nameWithOwner: "../bad" } }] }, 307, 308] as const) {
    const h = harness((request) => request.query.includes("PullRequestClosingIssues")
      ? typeof payload === "number" ? { status: payload, headers: { location: "https://api.github.com/other" } } : { body: { data: { repository: { pullRequest: { closingIssuesReferences: payload } } } } }
      : response(request));
    try {
      const adapter = await makeGitHubAdapter(h.runtime);
      const detail = await adapter.getPullRequestDetail(key, credential("synthetic"), signal());
      if (typeof payload !== "number" && payload.totalCount === 1 && payload.nodes[0]?.repository.nameWithOwner === "other/repo") {
        assert.equal(detail.closingIssues?.issues[0]?.title, "x".repeat(255) + "…");
      } else assert.equal(detail.closingIssues, undefined);
      assert.equal(h.noReplay.at(-1), true);
      assert.equal(h.requests.filter((r) => r.query.includes("PullRequestClosingIssues")).length, 1);
    } finally { await h.runtime.dispose(); }
  }
});

test("caller cancellation still cancels a stalled optional query", async () => {
  const h = harness((request) => request.query.includes("PullRequestClosingIssues") ? "hang" : response(request));
  try {
    const adapter = await makeGitHubAdapter(h.runtime);
    const controller = new AbortController();
    const pending = adapter.getPullRequestDetail(key, credential("synthetic"), controller.signal);
    await h.onStart;
    controller.abort();
    await assert.rejects(pending, { code: "cancelled" });
    assert.equal(h.wasInterrupted(), true);
  } finally { await h.runtime.dispose(); }
});

test("GitHub list uses the admitted credential and retains the scope on an empty page", async () => {
  const h = harness((request) => {
    if (request.url === "https://api.github.com/user") return { body: { id: 123, login: "fixture-viewer" } };
    if (request.query.includes("PullRequestSearch")) return { body: { data: { search: { pageInfo: { hasNextPage: false, endCursor: null }, nodes: [] } } } };
    if (request.query.includes("PullRequestList")) return { body: { data: { repository: { pullRequests: { pageInfo: { hasNextPage: false, endCursor: null }, nodes: [] } } } } };
    throw new Error("unexpected list request");
  });
  try {
    const adapter = await makeGitHubAdapter(h.runtime);
    const page = await adapter.listPullRequests!({ cwd: key.cwd, host: key.host, repository: key.repository, scopeId: "scope", state: "all", involvement: "all", limit: 20 }, credential("synthetic-list"), signal());
    assert.equal(page.scopeId, "scope");
    assert.deepEqual(page.items, []);
    assert.ok(h.requests.every((request) => request.authorization === "Bearer synthetic-list"));
  } finally { await h.runtime.dispose(); }
});

test("GitHub list carries labels from its GraphQL rows", async () => {
  const row = { ...node(), __typename: "PullRequest", createdAt: "2026-07-01T00:00:00Z",
    repository: { nameWithOwner: "acme/web" }, reviewRequests: { nodes: [] },
    labels: { nodes: [{ name: "bug", color: "ff0000", description: null }] } };
  const h = harness((request) => {
    if (request.url === "https://api.github.com/user") return { body: { id: 123, login: "fixture-viewer" } };
    if (request.query.includes("PullRequestSearch")) return { body: { data: { search: { pageInfo: { hasNextPage: false, endCursor: null }, nodes: [row] } } } };
    if (request.query.includes("PullRequestList")) return { body: { data: { repository: { pullRequests: { pageInfo: { hasNextPage: false, endCursor: null }, nodes: [row] } } } } };
    if (request.query.includes("PullRequestStackMembership")) return { body: { data: { repository: { pullRequest: null } } } };
    throw new Error("unexpected list request");
  });
  try {
    const adapter = await makeGitHubAdapter(h.runtime);
    const result = await adapter.listPullRequests!({ cwd: key.cwd, host: key.host, repository: key.repository, scopeId: "scope", state: "all", involvement: "all", limit: 20 }, credential("synthetic"), signal());
    assert.deepEqual(result.items[0]?.labels, [{ name: "bug", color: "ff0000" }]);
  } finally { await h.runtime.dispose(); }
});

test("GitHub list sends author and draft search qualifiers", async () => {
  const h = harness((request) => {
    if (request.url === "https://api.github.com/user") return { body: { id: 123, login: "viewer" } };
    if (request.query.includes("PullRequestSearch")) return { body: { data: { search: { pageInfo: { hasNextPage: false, endCursor: null }, nodes: [] } } } };
    throw new Error("unexpected request");
  });
  try {
    const adapter = await makeGitHubAdapter(h.runtime);
    await adapter.listPullRequests!({ cwd: key.cwd, host: key.host, repository: key.repository, scopeId: "scope", state: "all", involvement: "all", limit: 20, author: "alice", draft: false }, credential("synthetic"), signal());
    const query = h.requests.find((r) => r.query.includes("PullRequestSearch"))?.variables?.q;
    assert.match(String(query), /author:"alice"/);
    assert.match(String(query), /draft:false/);
  } finally { await h.runtime.dispose(); }
});

test("GitHub list sends review, checks and label search qualifiers", async () => {
  const h = harness((request) => {
    if (request.url === "https://api.github.com/user") return { body: { id: 123, login: "viewer" } };
    if (request.query.includes("PullRequestSearch")) return { body: { data: { search: { pageInfo: { hasNextPage: false, endCursor: null }, nodes: [] } } } };
    throw new Error("unexpected request");
  });
  try {
    const adapter = await makeGitHubAdapter(h.runtime);
    const input = { cwd: key.cwd, host: key.host, repository: key.repository, scopeId: "scope", state: "all", involvement: "all", limit: 20, review: "approved", checks: "passing", labels: ["needs review"] } as const;
    const page = await adapter.listPullRequests!(input, credential("synthetic"), signal());
    assert.deepEqual(page.serverFilteredFields, ["review", "checks", "labels"]);
    const query = String(h.requests.find((r) => r.query.includes("PullRequestSearch"))?.variables?.q);
    assert.match(query, /review:approved/);
    assert.match(query, /status:success/);
    assert.match(query, /label:"needs review"/);
  } finally { await h.runtime.dispose(); }
});

test("GitHub list sends pending checks as a search qualifier", async () => {
  const h = harness((request) => {
    if (request.url === "https://api.github.com/user") return { body: { id: 123, login: "viewer" } };
    if (request.query.includes("PullRequestSearch")) return { body: { data: { search: { pageInfo: { hasNextPage: false, endCursor: null }, nodes: [] } } } };
    throw new Error("unexpected request");
  });
  try {
    const adapter = await makeGitHubAdapter(h.runtime);
    const input = { cwd: key.cwd, host: key.host, repository: key.repository, scopeId: "scope", state: "all", involvement: "all", limit: 20, checks: "pending" } as const;
    await adapter.listPullRequests!(input, credential("synthetic"), signal());
    assert.match(String(h.requests.find((r) => r.query.includes("PullRequestSearch"))?.variables?.q), /status:pending/);
  } finally { await h.runtime.dispose(); }
});

test("GitHub list requires every selected label", async () => {
  const h = harness((request) => {
    if (request.url === "https://api.github.com/user") return { body: { id: 123, login: "viewer" } };
    if (request.query.includes("PullRequestSearch")) return { body: { data: { search: { pageInfo: { hasNextPage: false, endCursor: null }, nodes: [] } } } };
    throw new Error("unexpected request");
  });
  try {
    const adapter = await makeGitHubAdapter(h.runtime);
    const input = { cwd: key.cwd, host: key.host, repository: key.repository, scopeId: "scope", state: "all", involvement: "all", limit: 20, labels: ["bug", "needs review"] } as const;
    await adapter.listPullRequests!(input, credential("synthetic"), signal());
    const query = String(h.requests.find((r) => r.query.includes("PullRequestSearch"))?.variables?.q);
    assert.match(query, /label:"bug"/);
    assert.match(query, /label:"needs review"/);
  } finally { await h.runtime.dispose(); }
});

test("GitHub list distinguishes authentication and permission failures", async () => {
  for (const [status, code] of [[401, "unauthenticated"], [403, "forbidden"]] as const) {
    const h = harness(() => ({ status, body: { message: "synthetic failure" } }));
    try {
      const adapter = await makeGitHubAdapter(h.runtime);
      await assert.rejects(adapter.listPullRequests!({ cwd: key.cwd, host: key.host, repository: key.repository, scopeId: "scope", state: "all", involvement: "all", limit: 20 }, credential("synthetic"), signal()), { code });
    } finally { await h.runtime.dispose(); }
  }
});

test("recorded GitHub bot comments and review pass through the activity driver", async () => {
  // Public storytold/deckcraft#2582 GraphQL responses, captured 2026-12-03. Only the
  // authenticated viewer login in the review-thread response was replaced for privacy.
  const activity = JSON.parse(readFileSync(new URL("../fixtures/pr-watch/github-activity.json", import.meta.url), "utf8"));
  const threads = JSON.parse(readFileSync(new URL("../fixtures/pr-watch/github-review-threads.json", import.meta.url), "utf8"));
  for (const thread of threads.data.repository.pullRequest.reviewThreads.nodes) for (const comment of thread.comments.nodes) Object.assign(comment, { diffHunk: "", originalStartLine: null, originalLine: null });
  const normalized = JSON.parse(readFileSync(new URL("../fixtures/pr-watch/github-normalized.json", import.meta.url), "utf8"));
  const sha = "a".repeat(40);
  const realKey = { cwd: "/synthetic", host: "github.com", repository: "storytold/deckcraft", number: 2582 };
  const h = harness((request) => {
    if (request.url === "https://api.github.com/user") return { body: { id: 123, login: "fixture-viewer" } };
    if (request.url.includes("/check-runs?")) return { body: { check_runs: [] } };
    if (request.query.includes("PullRequestActivity")) return { body: activity };
    if (request.query.includes("ReviewThreads")) return { body: threads };
    if (request.query.includes("PullRequestCore")) return { body: coreResponse({ number: 2582, url: "https://github.com/storytold/deckcraft/pull/2582", state: "CLOSED", headRefOid: sha }) };
    throw new Error(`unexpected GitHub request: ${request.url} ${request.query.slice(0, 100)}`);
  });
  try {
    const adapter = await makeGitHubAdapter(h.runtime);
    const result = await adapter.getPullRequestActivity!(realKey, credential("fixture"), signal());
    for (const kind of ["issue-comment", "review-comment", "review"]) {
      assert.ok(result.comments.some((comment) => comment.kind === kind && comment.author?.isBot === true), kind);
    }
    assert.deepEqual(result, normalized);
    const timeline = await adapter.getPullRequestTimeline!(realKey, credential("fixture"), signal());
    assert.ok(timeline.comments.some((comment) => comment.kind === "review"));
    assert.ok(Array.isArray(timeline.reviewThreads));
    assert.ok(Array.isArray(timeline.commits));
  } finally { await h.runtime.dispose(); }
});

test("getPullRequestActivity strips unsafe comment URLs while preserving safe http(s) URLs", async () => {
  const activity = JSON.parse(readFileSync(new URL("../fixtures/pr-watch/github-activity.json", import.meta.url), "utf8"));
  const threads = JSON.parse(readFileSync(new URL("../fixtures/pr-watch/github-review-threads.json", import.meta.url), "utf8"));
  for (const thread of threads.data.repository.pullRequest.reviewThreads.nodes) for (const comment of thread.comments.nodes) Object.assign(comment, { diffHunk: "", originalStartLine: null, originalLine: null });
  const nodes = activity.data.repository.pullRequest.comments.nodes;
  assert.ok(nodes.length >= 1, "fixture must contain at least 1 issue comment");
  const safeUrl = nodes[0].url;
  nodes.push(
    { ...nodes[0], id: "IC_bad_js", url: "javascript:alert(1)" },
    { ...nodes[0], id: "IC_bad_cred", url: "https://user:pass@evil.example/comment/3" },
  );
  const sha = "a".repeat(40);
  const realKey = { cwd: "/synthetic", host: "github.com", repository: "storytold/deckcraft", number: 2582 };
  const h = harness((request) => {
    if (request.url === "https://api.github.com/user") return { body: { id: 123, login: "fixture-viewer" } };
    if (request.url.includes("/check-runs?")) return { body: { check_runs: [] } };
    if (request.query.includes("PullRequestActivity")) return { body: activity };
    if (request.query.includes("ReviewThreads")) return { body: threads };
    if (request.query.includes("PullRequestCore")) return { body: coreResponse({ number: 2582, url: "https://github.com/storytold/deckcraft/pull/2582", state: "CLOSED", headRefOid: sha }) };
    throw new Error(`unexpected GitHub request: ${request.url}`);
  });
  try {
    const adapter = await makeGitHubAdapter(h.runtime);
    const result = await adapter.getPullRequestActivity!(realKey, credential("fixture"), signal());
    const safeComment = result.comments.find((c) => c.id === nodes[0].id);
    const badJsComment = result.comments.find((c) => c.id === "IC_bad_js");
    const badCredComment = result.comments.find((c) => c.id === "IC_bad_cred");
    assert.equal(safeComment?.url, safeUrl);
    assert.equal(badJsComment?.url, null);
    assert.equal(badCredComment?.url, null);
  } finally { await h.runtime.dispose(); }
});

test("real driver normalizes summary and detail, including nullable author and head SHA", async () => {
  const h = harness((request) => response(request));
  try {
    const adapter = await makeGitHubAdapter(h.runtime);
    const before = Date.now();
    const summary = await adapter.getPullRequest(key, credential("synthetic-one"), signal());
    assert.equal(summary.title, "Pull request 7"); assert.equal(summary.host, key.host); assert.equal(summary.repository, key.repository);
    assert.equal(summary.number, 7); assert.equal(summary.author, undefined); assert.equal(summary.changedFiles, 2);
    assert.ok(Date.parse(summary.syncedAt) >= before);
    const detail = await adapter.getPullRequestDetail(key, credential("synthetic-one"), signal());
    assert.equal(detail.summary.title, "Pull request 7"); assert.equal(detail.summary.author, undefined);
    assert.equal(detail.headSha, undefined); assert.equal(detail.body, ""); assert.deepEqual(detail.reviewers, []);
    assert.deepEqual(detail.assignees, [{ login: "alice", name: "Alice", avatarUrl: "https://avatars.example/alice" }]);
    assert.deepEqual(detail.mergeCapabilities, { merge: true, squash: false, rebase: true });
    assert.equal(h.requests.length, 6);
    assert.ok(h.requests.every((r) => r.authorization === "Bearer synthetic-one"));
    assert.deepEqual(detail.milestone, { current: null });
    const detailRead = h.requests.find((r) => r.query.includes("PullRequestAssignees"))!;
    assert.equal(detailRead.query.includes("assignableUsers"), false);
    assert.deepEqual(h.processes, [["gh", "config", "get", "http_unix_socket"]]);
  } finally { await h.runtime.dispose(); }
});

test("GitHub detail preserves merge state and the base comparison count", async () => {
  for (const status of ["BEHIND", "BLOCKED", "UNSTABLE", "DIRTY", "HAS_HOOKS", "CLEAN", "UNKNOWN", "DRAFT"]) {
    const h = harness((request) => response(request, "PR", { state: "OPEN", mergeStateStatus: status, baseRef: { compare: { behindBy: 2 } } }));
    try {
      const detail = await (await makeGitHubAdapter(h.runtime)).getPullRequestDetail(key, credential("fixture"), signal());
      assert.equal(detail.mergeStateStatus, status);
      assert.equal(detail.behindBy, 2);
      assert.deepEqual(detail.assignees, [{ login: "alice", name: "Alice", avatarUrl: "https://avatars.example/alice" }]);
      assert.deepEqual(detail.milestone, { current: null });
      assert.equal(isDetail(detail), true);
      assert.ok(h.requests.some((request) => request.query.includes("mergeStateStatus") && request.query.includes("behindBy")));
    } finally { await h.runtime.dispose(); }
  }
  for (const [state, baseRef, expected] of [["OPEN", { compare: { behindBy: 0 } }, 0], ["OPEN", null, undefined], ["CLOSED", { compare: { behindBy: 2 } }, undefined]] as const) {
    const h = harness((request) => response(request, "PR", { state, baseRef }));
    try {
      const detail = await (await makeGitHubAdapter(h.runtime)).getPullRequestDetail(key, credential("fixture"), signal());
      assert.equal(detail.mergeStateStatus, "BLOCKED");
      assert.equal(detail.behindBy, expected);
    } finally { await h.runtime.dispose(); }
  }
});

test("future GitHub merge states survive GraphQL decoding and the detail response", async () => {
  let status: unknown = "FUTURE_MERGE_STATE";
  const decoded = Schema.decodeUnknownSync(PullRequestCore.result)(coreResponse({ state: "OPEN", mergeStateStatus: status }).data);
  assert.equal(toPullRequestCore(decoded)?.viewerAccess.canMergeNow, false);
  const h = harness((request) => response(request, "PR", { state: "OPEN", mergeStateStatus: status }));
  let server: ReturnType<typeof createServer> | undefined;
  try {
    const adapter = await makeGitHubAdapter(h.runtime);
    const waiters = new Map<number, (frame: any) => void>();
    server = createServer({
      makeDriver: () => ({
        getPullRequest: (input, abort, context) => adapter.getPullRequest(input, context.credential!, abort),
        getPullRequestDetail: (input, abort, context) => adapter.getPullRequestDetail(input, context.credential!, abort),
      }),
      write: (line, done) => { const frame = JSON.parse(line); waiters.get(frame.id)?.(frame); done(); },
      diagnostic: () => {}, exit: () => {},
    });
    const send = (id: number, method: string, params: unknown) => new Promise<any>((resolve) => {
      waiters.set(id, resolve); server!.handleLine(JSON.stringify({ id, method, params }));
    });
    await send(1, "initialize", { protocol: 1, driver: "real" });
    const frame = await send(2, "pr.detail", { ...key, credential: credential("fixture") });
    assert.equal(frame.result?.mergeStateStatus, "FUTURE_MERGE_STATE");
    assert.equal(frame.result?.behindBy, 2);
    assert.deepEqual(frame.result?.assignees, [{ login: "alice", name: "Alice", avatarUrl: "https://avatars.example/alice" }]);
    assert.deepEqual(frame.result?.milestone, { current: null });
    for (const [id, invalidStatus] of [[3, null], [4, 42]] as const) {
      status = invalidStatus;
      const invalid = await send(id, "pr.detail", { ...key, credential: credential("fixture") });
      assert.deepEqual(invalid.error, { code: "transport", message: "Forge request failed" });
    }
  } finally {
    await server?.close();
    await h.runtime.dispose();
  }
});

test("checkout info reads the fork through the admitted provider credential", async () => {
  const h = harness((request) => response(request, "Fork PR", { isCrossRepository: true, headRepository: { nameWithOwner: "contributor/web-fork", viewerPermission: "WRITE" }, headRepositoryOwner: { __typename: "User", login: "contributor" }, headRefOid: "abc123456789" }));
  try {
    const adapter = await makeGitHubAdapter(h.runtime);
    const info = await adapter.getCheckoutInfo!(key, credential("synthetic-checkout"), signal());
    assert.equal(info.headRepositoryNameWithOwner, "contributor/web-fork");
    assert.equal(info.isCrossRepository, true);
    assert.equal(info.headRef, "refs/pull/7/head");
    assert.ok(h.requests.every((request) => request.authorization === "Bearer synthetic-checkout"));
  } finally { await h.runtime.dispose(); }
});

test("concurrent accounts and same-account rotation use the admitted token without replay", async () => {
  const h = harness((request) => response(request, request.authorization!));
  try {
    const adapter = await makeGitHubAdapter(h.runtime);
    const [a, b] = await Promise.all([
      adapter.getPullRequest(key, credential("synthetic-a", "a"), signal()),
      adapter.getPullRequest(key, credential("synthetic-b", "b"), signal()),
    ]);
    assert.equal(a.title, "Bearer synthetic-a"); assert.equal(b.title, "Bearer synthetic-b");
    const rotated = await adapter.getPullRequest(key, credential("synthetic-rotated", "a"), signal());
    assert.equal(rotated.title, "Bearer synthetic-rotated");
    assert.deepEqual(h.requests.map((r) => r.authorization).sort(), ["Bearer synthetic-a", "Bearer synthetic-b", "Bearer synthetic-rotated"].sort());
  } finally { await h.runtime.dispose(); }
});

test("authentication, permission, missing and rate-limit errors are fixed and never retry", async () => {
  for (const [status, expected] of [[401, "unavailable"], [403, "unavailable"], [404, "not_found"], [429, "rate_limited"]] as const) {
    const h = harness(() => ({ status, body: { message: "synthetic-credential should never escape" } }));
    try {
      const adapter = await makeGitHubAdapter(h.runtime);
      await assert.rejects(adapter.getPullRequest(key, credential("synthetic-credential"), signal()), (error: any) => {
        assert.equal(error.code, expected); assert.ok(!error.message.includes("synthetic-credential")); return true;
      });
      assert.equal(h.requests.length, 1); assert.equal(h.requests[0]!.authorization, "Bearer synthetic-credential");
      assert.equal(h.processes.length, 1);
    } finally { await h.runtime.dispose(); }
  }
});

test("abort interrupts the provider's in-flight HTTP effect", async () => {
  const h = harness(() => "hang");
  try {
    const adapter = await makeGitHubAdapter(h.runtime);
    const controller = new AbortController();
    const pending = adapter.getPullRequest(key, credential("synthetic-abort"), controller.signal);
    await h.onStart;
    controller.abort();
    await assert.rejects(pending, (error: any) => error.code === "cancelled");
    assert.equal(h.wasInterrupted(), true);
  } finally { await h.runtime.dispose(); }
});

test("status probes the CLI and rechecks the exact snapshot rather than a cached or ambient login", async () => {
  let revoked = false;
  const h = harness((request) => {
    assert.equal(request.url, "https://api.github.com/user");
    assert.equal(request.authorization, "Bearer synthetic-status");
    return revoked ? { status: 401, body: { message: "private" } } : { body: { id: 123, login: "verified-user" } };
  });
  try {
    const adapter = await makeGitHubAdapter(h.runtime);
    const first = await adapter.status({ cwd: "/synthetic", credential: credential("synthetic-status") }, signal());
    assert.equal(first.status, "available"); assert.equal(first.version, "2.80.0");
    assert.deepEqual(first.auth, { status: "authenticated", account: "verified-user", host: "github.com", detail: null });
    revoked = true;
    const second = await adapter.status({ cwd: "/synthetic", credential: credential("synthetic-status") }, signal());
    assert.equal(second.auth.status, "unauthenticated"); assert.equal(second.auth.account, null);
    assert.equal(h.requests.length, 2);
    const unknown = await adapter.status({ cwd: "/synthetic" }, signal());
    assert.equal(unknown.auth.status, "unknown"); assert.equal(unknown.auth.account, null);
    assert.deepEqual(h.processes, [["gh", "config", "get", "http_unix_socket"], ["gh", "--version"], ["gh", "--version"], ["gh", "--version"]]);
  } finally { await h.runtime.dispose(); }
});

test("quota reserve and rate-limit backoff are separate and scoped to the admitted identity", async () => {
  let rateLimited = false;
  const reset = Math.floor(Date.now() / 1000) + 3600;
  const h = harness((request) => {
    if (request.authorization === "Bearer synthetic-quota") {
      return { ...(response(request) as object), headers: { "x-ratelimit-resource": "graphql", "x-ratelimit-limit": "5000", "x-ratelimit-remaining": "499", "x-ratelimit-reset": String(reset) } };
    }
    if (request.authorization === "Bearer synthetic-backoff" && !rateLimited) {
      rateLimited = true;
      return { status: 429, headers: { "retry-after": "120" }, body: { message: "rate limited" } };
    }
    return response(request);
  });
  try {
    const adapter = await makeGitHubAdapter(h.runtime);
    const quota = credential("synthetic-quota", "one"), backoff = credential("synthetic-backoff", "two"), other = credential("synthetic-other", "three");
    await adapter.getPullRequest(key, quota, signal());
    await assert.rejects(adapter.getPullRequest(key, quota, signal()), (error: any) => error.code === "rate_limited");
    const observed = await adapter.quotaState(quota, signal());
    assert.deepEqual(observed, { primary: [{ resource: "graphql", limit: 5000, remaining: 499, resetAtMs: reset * 1000 }], backoffRetryAt: null });
    await assert.rejects(adapter.getPullRequest(key, backoff, signal()), (error: any) => error.code === "rate_limited");
    await assert.rejects(adapter.getPullRequest(key, backoff, signal()), (error: any) => error.code === "rate_limited");
    const paused = await adapter.quotaState(backoff, signal());
    assert.deepEqual(paused.primary, []); assert.ok((paused.backoffRetryAt ?? 0) > Date.now());
    assert.deepEqual(await adapter.quotaState(other, signal()), { primary: [], backoffRetryAt: null });
    await adapter.getPullRequest(key, other, signal());
    assert.deepEqual(h.requests.map((r) => r.authorization), ["Bearer synthetic-quota", "Bearer synthetic-backoff", "Bearer synthetic-other"]);
    assert.ok(!JSON.stringify([observed, paused]).includes("synthetic-"));
  } finally { await h.runtime.dispose(); }
});

test("missing check log metadata respects exhausted core quota", async () => {
  const reset = Math.floor(Date.now() / 1000) + 3600;
  const h = harness((request) => {
    if (request.query.includes("PullRequestCore")) return { body: coreResponse() };
    if (request.url.includes("/actions/runs?")) return { body: { workflow_runs: [] } };
    if (request.url.endsWith("/actions/jobs/2")) return { body: { head_sha: "abc123", run_id: 1 }, headers: { "x-ratelimit-resource": "core", "x-ratelimit-limit": "5000", "x-ratelimit-remaining": "0", "x-ratelimit-reset": String(reset) } };
    throw new Error("metadata must not be fetched with exhausted quota");
  });
  const originalFetch = globalThis.fetch;
  globalThis.fetch = async () => new Response(null, { status: 404 });
  try {
    const adapter = await makeGitHubAdapter(h.runtime);
    await assert.rejects(adapter.getPullRequestCheckLog!({ ...key, checkUrl: "https://github.com/acme/web/actions/runs/1/job/2" }, credential("synthetic-quota-check"), signal()), { code: "rate_limited" });
    assert.equal(h.requests.filter((request) => request.url.includes("/check-runs/")).length, 0);
  } finally { globalThis.fetch = originalFetch; await h.runtime.dispose(); }
});

test("missing log metadata uses pinned policy with redirect refusal", async () => {
  const h = harness((request) => {
    if (request.query.includes("PullRequestCore")) return { body: coreResponse() };
    if (request.url.includes("/actions/runs?")) return { body: { workflow_runs: [] } };
    if (request.url.endsWith("/actions/jobs/2")) return { body: { head_sha: "abc123", run_id: 1 } };
    if (request.url.endsWith("/check-runs/2")) return { body: { output: { title: "Failure" } } };
    if (request.url.endsWith("/check-runs/2/annotations?per_page=50")) return { body: [] };
    throw new Error("unexpected request");
  });
  const originalFetch = globalThis.fetch;
  globalThis.fetch = async () => new Response(null, { status: 404 });
  try {
    const adapter = await makeGitHubAdapter(h.runtime);
    const result = await adapter.getPullRequestCheckLog!({ ...key, checkUrl: "https://github.com/acme/web/actions/runs/1/job/2" }, credential("synthetic-check"), signal());
    assert.match(result.log ?? "", /Failure/);
    assert.deepEqual(h.noReplay.slice(-2), [true, true]);
    assert.equal(h.requests.filter((r) => r.url.includes("/check-runs/")).length, 2);
    assert.ok(h.requests.every((r) => r.authorization === "Bearer synthetic-check"));
  } finally { globalThis.fetch = originalFetch; await h.runtime.dispose(); }
});

test("rejects wrong provider, origin, returned PR identity and non-TLS snapshot before disclosure", async () => {
  const h = harness((request) => {
    const result = response(request) as { body: { data: { repository: { pullRequest: { url: string } } } } };
    result.body.data.repository.pullRequest.url = "https://github.com/acme/other/pull/7";
    return result;
  });
  try {
    const adapter = await makeGitHubAdapter(h.runtime);
    for (const bad of [
      { ...credential("synthetic-bad"), provider: "gitlab" },
      { ...credential("synthetic-bad"), origin: "https://other.test" },
      { ...credential("synthetic-bad"), origin: "http://github.com" },
    ]) await assert.rejects(adapter.getPullRequest(key, bad, signal()), (error: any) => error.code === "bad_request");
    assert.equal(h.requests.length, 0);
    await assert.rejects(adapter.getPullRequest(key, credential("synthetic-good"), signal()), (error: any) => error.code === "transport");
    assert.equal(h.requests.length, 1);
  } finally { await h.runtime.dispose(); }
});

test("real adapter through server refuses canaries in title, body and URL", async () => {
  const secret = "synthetic-content-canary";
  let field: "title" | "body" | "url" = "title";
  const h = harness((request) => response(request, field === "title" ? `title ${secret}` : "safe", {
    body: field === "body" ? `body ${secret}` : "safe",
    url: field === "url" ? `https://github.com/acme/web/pull/7?${secret}` : "https://github.com/acme/web/pull/7",
  }));
  try {
    const adapter = await makeGitHubAdapter(h.runtime);
    const frames: any[] = [];
    const waiters = new Map<number, (frame: any) => void>();
    const server = createServer({
      makeDriver: () => ({
        getPullRequest: (input, abort, context) => adapter.getPullRequest(input, context.credential!, abort),
        getPullRequestDetail: (input, abort, context) => adapter.getPullRequestDetail(input, context.credential!, abort),
      }),
      write: (line, done) => { const frame = JSON.parse(line); frames.push(frame); waiters.get(frame.id)?.(frame); done(); },
      diagnostic: () => {}, exit: () => {},
    });
    const send = (id: number, method: string, params: unknown) => new Promise<any>((resolve) => {
      waiters.set(id, resolve); server.handleLine(JSON.stringify({ id, method, params }));
    });
    await send(1, "initialize", { protocol: 1, driver: "real" });
    for (const [id, name] of [[2, "title"], [3, "body"], [4, "url"]] as const) {
      field = name;
      const frame = await send(id, "pr.detail", { ...key, credential: credential(secret) });
      assert.deepEqual(frame.error, { code: "transport", message: "Forge request failed" });
      assert.equal(Object.hasOwn(frame, "result"), false);
    }
    assert.ok(!JSON.stringify(frames).includes(secret));
    await server.close();
  } finally { await h.runtime.dispose(); }
});

test("a missing gh construction probe does not prevent token-backed reads", async () => {
  const h = harness((request) => response(request), true);
  try {
    const adapter = await makeGitHubAdapter(h.runtime);
    assert.equal((await adapter.getPullRequest(key, credential("synthetic-token"), signal())).number, 7);
    assert.equal(h.requests[0]!.authorization, "Bearer synthetic-token");
    assert.deepEqual(h.processes, [["gh", "config", "get", "http_unix_socket"]]);
  } finally { await h.runtime.dispose(); }
});

test("concurrent detail reads and rotation remain isolated on the same PR", async () => {
  const h = harness((request) => response(request, request.authorization!));
  try {
    const adapter = await makeGitHubAdapter(h.runtime);
    const [a, b] = await Promise.all([
      adapter.getPullRequestDetail(key, credential("synthetic-detail-a", "same"), signal()),
      adapter.getPullRequestDetail(key, credential("synthetic-detail-b", "other"), signal()),
    ]);
    assert.equal(a.summary.title, "Bearer synthetic-detail-a"); assert.equal(b.summary.title, "Bearer synthetic-detail-b");
    const rotated = await adapter.getPullRequestDetail(key, credential("synthetic-detail-c", "same"), signal());
    assert.equal(rotated.summary.title, "Bearer synthetic-detail-c");
    assert.deepEqual(h.requests.map((r) => r.authorization).sort(), ["a", "b", "c"].flatMap((suffix) => Array(5).fill(`Bearer synthetic-detail-${suffix}`)).sort());
  } finally { await h.runtime.dispose(); }
});

test("abort interrupts detail and status HTTP work", async () => {
  for (const operation of ["detail", "status"] as const) {
    const h = harness(() => "hang");
    try {
      const adapter = await makeGitHubAdapter(h.runtime);
      const controller = new AbortController();
      const pending = operation === "detail"
        ? adapter.getPullRequestDetail(key, credential("synthetic-abort"), controller.signal)
        : adapter.status({ cwd: "/synthetic", credential: credential("synthetic-abort") }, controller.signal);
      await h.onStart;
      controller.abort();
      await assert.rejects(pending, (error: any) => error.code === "cancelled");
      assert.equal(h.wasInterrupted(), true, operation);
    } finally { await h.runtime.dispose(); }
  }
});

test("ambient synthetic GH tokens cannot override a refused admitted credential", async () => {
  const oldGh = process.env.GH_TOKEN, oldGithub = process.env.GITHUB_TOKEN;
  process.env.GH_TOKEN = "synthetic-ambient-gh"; process.env.GITHUB_TOKEN = "synthetic-ambient-github";
  const h = harness(() => ({ status: 401, body: { message: "synthetic error" } }));
  try {
    const adapter = await makeGitHubAdapter(h.runtime);
    await assert.rejects(adapter.getPullRequest(key, credential("synthetic-admitted"), signal()), (error: any) => error.code === "unavailable");
    assert.deepEqual(h.requests.map((r) => r.authorization), ["Bearer synthetic-admitted"]);
    assert.deepEqual(h.processes, [["gh", "config", "get", "http_unix_socket"]]);
  } finally {
    if (oldGh === undefined) delete process.env.GH_TOKEN; else process.env.GH_TOKEN = oldGh;
    if (oldGithub === undefined) delete process.env.GITHUB_TOKEN; else process.env.GITHUB_TOKEN = oldGithub;
    await h.runtime.dispose();
  }
});

test("a forbidden status lookup reports unknown rather than asserting the token is invalid", async () => {
  const h = harness(() => ({ status: 403, body: { message: "permission denied" } }));
  try {
    const adapter = await makeGitHubAdapter(h.runtime);
    const status = await adapter.status({ cwd: "/synthetic", credential: credential("synthetic-permission") }, signal());
    assert.equal(status.auth.status, "unknown"); assert.equal(status.auth.account, null);
    assert.ok(h.requests.every((r) => r.authorization === "Bearer synthetic-permission"));
  } finally { await h.runtime.dispose(); }
});

test("quota reserve survives adapter restart and remains scoped", async () => {
  const reset = Math.floor(Date.now() / 1000) + 3600;
  const first = harness((request) => ({ ...(response(request) as object), headers: { "x-ratelimit-resource": "graphql", "x-ratelimit-limit": "5000", "x-ratelimit-remaining": "499", "x-ratelimit-reset": String(reset) } }));
  const second = harness((request) => response(request));
  try {
    const a = credential("synthetic-a", "a"), b = credential("synthetic-b", "b");
    const old = await makeGitHubAdapter(first.runtime), fresh = await makeGitHubAdapter(second.runtime);
    await old.getPullRequest(key, a, signal());
    const pauses = await old.pauseUpdates(a, signal());
    assert.deepEqual(pauses, [{ mechanism: "primary-quota-reserve", until: reset * 1000 }]);
    await fresh.restorePauses(a, pauses, signal());
    await assert.rejects(fresh.getPullRequest(key, a, signal()), (error: any) => error.code === "rate_limited");
    await fresh.getPullRequest(key, b, signal());
    assert.deepEqual(second.requests.map((r) => r.authorization), ["Bearer synthetic-b"]);
    assert.ok(!JSON.stringify(pauses).includes("synthetic-a"));
  } finally { await first.runtime.dispose(); await second.runtime.dispose(); }
});

test("rate-limit backoff survives adapter restart and remains scoped", async () => {
  const first = harness(() => ({ status: 429, headers: { "retry-after": "120" }, body: { message: "synthetic-secret" } }));
  const second = harness((request) => response(request));
  try {
    const a = credential("synthetic-a", "a"), b = credential("synthetic-b", "b");
    const old = await makeGitHubAdapter(first.runtime), fresh = await makeGitHubAdapter(second.runtime);
    await assert.rejects(old.getPullRequest(key, a, signal()), (error: any) => error.code === "rate_limited");
    const pauses = await old.pauseUpdates(a, signal());
    assert.equal(pauses.length, 1); assert.equal(pauses[0]!.mechanism, "rate-limit-backoff");
    assert.ok(pauses[0]!.until > Date.now());
    await fresh.restorePauses(a, pauses, signal());
    await assert.rejects(fresh.getPullRequest(key, a, signal()), (error: any) => error.code === "rate_limited");
    await fresh.getPullRequest(key, b, signal());
    assert.deepEqual(second.requests.map((r) => r.authorization), ["Bearer synthetic-b"]);
    assert.ok(!JSON.stringify(pauses).includes("synthetic-a"));
  } finally { await first.runtime.dispose(); await second.runtime.dispose(); }
});

test("real GitHub observations travel over the helper wire and restore into a new server", async () => {
  for (const mechanism of ["primary-quota-reserve", "rate-limit-backoff"] as const) {
    const reset = Math.floor(Date.now() / 1000) + 120;
    const first = harness((request) => mechanism === "rate-limit-backoff"
      ? { status: 429, headers: { "retry-after": "120" }, body: { message: "synthetic-provider-text" } }
      : { ...(response(request) as object), headers: { "x-ratelimit-resource": "graphql", "x-ratelimit-limit": "5000", "x-ratelimit-remaining": "499", "x-ratelimit-reset": String(reset) } });
    const second = harness((request) => response(request));
    const servers: ReturnType<typeof createServer>[] = [];
    try {
      const old = await makeGitHubAdapter(first.runtime), fresh = await makeGitHubAdapter(second.runtime);
      const makeServer = (adapter: typeof old) => {
        const waiters = new Map<number, (frame: any) => void>();
        const server = createServer({
          makeDriver: () => ({
            getPullRequest: (input, abort, context) => adapter.getPullRequest(input, context.credential!, abort),
            pauseUpdates: (snapshot, abort) => adapter.pauseUpdates(snapshot, abort),
            restorePauses: (snapshot, pauses, abort) => adapter.restorePauses(snapshot, pauses, abort),
          }),
          write: (line, done) => { const frame = JSON.parse(line); waiters.get(frame.id)?.(frame); done(); },
          diagnostic: () => {}, exit: () => {},
        });
        servers.push(server);
        return (id: number, method: string, params: unknown) => new Promise<any>((resolve) => {
          waiters.set(id, resolve); server.handleLine(JSON.stringify({ id, method, params }));
        });
      };
      const before = makeServer(old), after = makeServer(fresh);
      await before(1, "initialize", { protocol: 1, driver: "real" });
      const a = credential("synthetic-wire-a", "a"), b = credential("synthetic-wire-b", "b");
      const observed = await before(2, "pr.get", { ...key, credential: a });
      assert.equal(observed.pauses.length, 1);
      assert.equal(observed.pauses[0].mechanism, mechanism);
      assert.equal(observed.pauses[0].identity.account, "a");
      if (mechanism === "primary-quota-reserve") assert.ok(observed.result);
      else assert.equal(observed.error.code, "rate_limited");
      assert.doesNotMatch(JSON.stringify(observed), /synthetic-wire-a|synthetic-provider-text/);
      const pauses = observed.pauses.map(({ mechanism: kind, until }: { mechanism: string; until: number }) => ({ mechanism: kind, until }));
      await after(3, "initialize", { protocol: 1, driver: "real" });
      const blocked = await after(4, "pr.get", { ...key, credential: a, pauses });
      assert.equal(blocked.error.code, "rate_limited");
      assert.equal(blocked.error.retryAt, pauses[0].until);
      assert.ok((await after(5, "pr.get", { ...key, credential: b })).result);
      assert.deepEqual(second.requests.map((request) => request.authorization), ["Bearer synthetic-wire-b"]);
    } finally { for (const server of servers) await server.close(); await first.runtime.dispose(); await second.runtime.dispose(); }
  }
});

test("GitHub preserves a provider-reported retry deadline for PR and status reads", async () => {
  const h = harness((request) => response(request));
  try {
    const adapter = await makeGitHubAdapter(h.runtime);
    const snapshot = credential("synthetic-retry-deadline");
    const retryAt = Date.now() + 120_000;
    await adapter.restorePauses(snapshot, [{ mechanism: "rate-limit-backoff", until: retryAt }], signal());
    await assert.rejects(adapter.getPullRequest(key, snapshot, signal()), (error: any) => {
      assert.equal(error.code, "rate_limited"); assert.equal(error.retryAt, retryAt); return true;
    });
  } finally { await h.runtime.dispose(); }
  const statusRetryAt = (Math.floor(Date.now() / 1000) + 120) * 1000;
  const statusHarness = harness(() => ({ status: 429, headers: { "retry-after": new Date(statusRetryAt).toUTCString() }, body: { message: "synthetic-provider-message" } }));
  try {
    const adapter = await makeGitHubAdapter(statusHarness.runtime);
    await assert.rejects(adapter.status({ cwd: key.cwd, credential: credential("synthetic-status-rate") }, signal()), (error: any) => {
      assert.equal(error.code, "rate_limited"); assert.equal(error.retryAt, statusRetryAt); return true;
    });
  } finally { await statusHarness.runtime.dispose(); }
});

test("GitHub capabilities carry admitted account and fresh auto-merge metadata", async () => {
  const h = harness((request) => {
    if (request.url === "https://api.github.com/user") return { body: { id: 42, login: "fixture-viewer" } };
    return response(request, "Pull request 7", { autoMergeRequest: { mergeMethod: "SQUASH" } });
  });
  try {
    const adapter = await makeGitHubAdapter(h.runtime);
    const result = await adapter.writePullRequest!("pr.capabilities", key, {}, credential("synthetic-write"), signal()) as Record<string, unknown>;
    assert.equal(result.accountId, "42");
    assert.equal(result.autoMergeEnabled, true);
    assert.equal(result.autoMergeMethod, "squash");
    assert.equal(result.workflowApprovalsRequired, 0);
    assert.equal((result.capabilities as { assignees: boolean }).assignees, true);
    assert.equal((result.capabilities as { milestone: boolean }).milestone, true);
    assert.equal((result.capabilities as { workflowRuns: boolean }).workflowRuns, true);
    assert.equal((result.capabilities as { deleteComment: boolean }).deleteComment, true);
    assert.equal((result.viewerPermissions as { assignees: boolean }).assignees, true);
    assert.ok((result.capabilities as { actions: string[] }).actions.includes("cancel-workflow-run"));
    assert.ok((result.capabilities as { actions: string[] }).actions.includes("dismiss-review"));
    const actions = (result.viewerPermissions as { actions: string[] }).actions;
    assert.equal(actions.includes("cancel-workflow-run"), actions.includes("approve-workflows"));
    assert.equal(actions.includes("dismiss-review"), actions.includes("approve-workflows"));
    assert.ok(h.requests.every((request) => request.authorization === "Bearer synthetic-write"));
  } finally { await h.runtime.dispose(); }
});

test("GitHub capabilities suppress enqueue for holds using full PR detail", async () => {
  for (const [held, extra] of [
    [true, { body: "HOLD: wait" }],
    [true, { labels: { nodes: [{ name: "do-not-merge", color: "ffffff", description: null }] } }],
    [true, { labels: { nodes: Array.from({ length: 100 }, (_, index) => ({ name: `label-${index}`, color: "ffffff", description: null })) } }],
    [false, { body: "Ready" }],
  ] as const) {
    const h = harness((request) => request.url === "https://api.github.com/user" ? { body: { id: 42, login: "fixture-viewer" } } : response(request, "Pull request 7", { state: "OPEN", ...extra }));
    try {
      const adapter = await makeGitHubAdapter(h.runtime);
      const result = await adapter.writePullRequest!("pr.capabilities", key, {}, credential("synthetic-write"), signal()) as { viewerPermissions: { actions: string[] } };
      assert.equal(result.viewerPermissions.actions.includes("enqueue-merge-queue"), !held);
      assert.equal(result.viewerPermissions.actions.includes("dequeue-merge-queue"), true);
    } finally { await h.runtime.dispose(); }
  }
});

for (const [field, expected] of [["accountId", "42"], ["autoMergeEnabled", true], ["autoMergeMethod", "squash"], ["workflowApprovalsRequired", 0]] as const) {
  test(`GitHub capability field ${field}`, async () => {
    const h = harness((request) => request.url === "https://api.github.com/user" ? { body: { id: 42, login: "fixture-viewer" } } : response(request, "Pull request 7", { autoMergeRequest: { mergeMethod: "SQUASH" } }));
    try {
      const adapter = await makeGitHubAdapter(h.runtime);
      const result = await adapter.writePullRequest!("pr.capabilities", key, {}, credential("synthetic-write"), signal()) as Record<string, unknown>;
      assert.equal(result[field], expected);
    } finally { await h.runtime.dispose(); }
  });
}
