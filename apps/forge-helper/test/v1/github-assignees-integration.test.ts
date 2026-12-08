import assert from "node:assert/strict";
import { test } from "node:test";
import { coreResponse } from "../../../../packages/v1/source-control-github/src/server/gitHubPullRequestTestFixtures.ts";
import { makeGitHubAdapter } from "../../src/drivers/github.ts";
import { credential, harness, key, response, signal } from "./github-harness.ts";

test("GitHub assignee RPC uses pinned search and a single no-replay write", async () => {
  const h = harness((request) => {
    if (request.query.includes("AssigneePermission")) return { body: { data: { repository: { viewerPermission: "WRITE" } } } };
    if (request.query.includes("AssigneeIdentity")) return { body: { data: { node: { __typename: "User", id: "U_alice", login: "alice" } } } };
    if (request.query.includes("AssigneeCandidates")) return { body: { data: { repository: {
      assignableUsers: { nodes: [{ id: "U_alice", login: "alice", name: "Alice", avatarUrl: null }], pageInfo: { hasNextPage: false } },
      pullRequest: { assignees: { nodes: [], pageInfo: { hasNextPage: false } } },
    } } } };
    if (request.url === "https://api.github.com/repos/acme/web/issues/7/assignees") return { body: {} };
    throw new Error("unexpected request");
  });
  try {
    const adapter = await makeGitHubAdapter(h.runtime);
    const candidates = await adapter.writePullRequest!("pr.assignee_candidates", key, { query: "alice" }, credential("synthetic-assignee"), signal());
    assert.deepEqual(candidates, { candidates: [{ id: "U_alice", login: "alice", name: "Alice", avatarUrl: null, isAssigned: false }], truncated: false });
    await adapter.writePullRequest!("pr.set_assignees", key, { assignees: ["U_alice"], assigned: true }, credential("synthetic-assignee"), signal());
    assert.equal(h.requests.filter((request) => request.method === "POST" && request.url.includes("/issues/")).length, 1);
    assert.ok(h.requests.every((request) => request.authorization === "Bearer synthetic-assignee"));
    assert.deepEqual(h.noReplay, [false, true]);
    await assert.rejects(adapter.writePullRequest!("pr.set_assignees", key, { assignees: ["missing"], assigned: true }, credential("synthetic-assignee"), signal()), { constructor: (await import("../../src/pr-writes.ts")).WritePreconditionError });
    assert.equal(h.requests.filter((request) => request.url.includes("/issues/")).length, 1);
  } finally { await h.runtime.dispose(); }
});

test("an unavailable assignee detail read preserves the PR and omits the optional field", async () => {
  const h = harness((request) => request.query.includes("PullRequestAssignees")
    ? { status: 403, body: { message: "synthetic refusal" } } : response(request));
  try {
    const adapter = await makeGitHubAdapter(h.runtime);
    const detail = await adapter.getPullRequestDetail(key, credential("synthetic-detail-token"), signal());
    assert.equal(detail.summary.title, "Pull request 7");
    assert.equal(Object.hasOwn(detail, "assignees"), false);
    assert.ok(h.requests.every((request) => request.authorization === "Bearer synthetic-detail-token"));
  } finally { await h.runtime.dispose(); }
});

test("an unavailable assignee permission preserves other capabilities and fails closed", async () => {
  const h = harness((request) => {
    if (request.query.includes("AssigneePermission")) return { status: 403, body: { message: "synthetic refusal" } };
    if (request.url === "https://api.github.com/user") return { body: { id: 42, login: "fixture-viewer" } };
    return response(request);
  });
  try {
    const adapter = await makeGitHubAdapter(h.runtime);
    const result = await adapter.writePullRequest!("pr.capabilities", key, {}, credential("synthetic-cap-token"), signal()) as { capabilities: { assignees?: boolean; diff: boolean }; viewerPermissions: { assignees?: boolean; comment: boolean }; accountId: string };
    assert.equal(result.capabilities.diff, true);
    assert.equal(result.viewerPermissions.comment, true);
    assert.equal(result.capabilities.assignees, true);
    assert.equal(result.viewerPermissions.assignees, false);
    assert.equal(result.accountId, "42");
    assert.ok(h.requests.every((request) => request.authorization === "Bearer synthetic-cap-token"));
  } finally { await h.runtime.dispose(); }
});

test("aborting either optional assignee read cancels the enclosing request", async () => {
  for (const operation of ["detail", "permission"] as const) {
    const h = harness((request) => {
      if (request.query.includes(operation === "detail" ? "PullRequestAssignees" : "AssigneePermission")) return "hang";
      if (request.url === "https://api.github.com/user") return { body: { id: 42, login: "fixture-viewer" } };
      return response(request);
    });
    try {
      const adapter = await makeGitHubAdapter(h.runtime);
      const controller = new AbortController();
      const pending = operation === "detail" ? adapter.getPullRequestDetail(key, credential("synthetic-cancel"), controller.signal)
        : adapter.writePullRequest!("pr.capabilities", key, {}, credential("synthetic-cancel"), controller.signal);
      await h.onStart;
      controller.abort();
      await assert.rejects(pending, (error: any) => error.code === "cancelled");
      assert.equal(h.wasInterrupted(), true);
    } finally { await h.runtime.dispose(); }
  }
});

test("stalled optional assignee reads are bounded, interrupted and concurrent with baseline reads", async () => {
  for (const operation of ["detail", "permission"] as const) {
    let releaseBaseline!: () => void;
    const baselineGate = new Promise<void>((resolve) => { releaseBaseline = resolve; });
    const h = harness((request) => {
      if (request.query.includes(operation === "detail" ? "PullRequestAssignees" : "AssigneePermission")) {
        releaseBaseline();
        return "hang";
      }
      if (request.url === "https://api.github.com/user") return { body: { id: 42, login: "fixture-viewer" } };
      if (request.query.includes("PullRequestCore")) return { wait: baselineGate, body: coreResponse({ title: "Pull request 7", state: "CLOSED", headRefOid: "" }) };
      return response(request);
    });
    const controller = new AbortController();
    let deadline: ReturnType<typeof setTimeout> | undefined;
    let pending: Promise<unknown> | undefined;
    try {
      const adapter = await makeGitHubAdapter(h.runtime, undefined, { optionalAssigneeDeadlineMs: 200 });
      pending = operation === "detail" ? adapter.getPullRequestDetail(key, credential("synthetic-timeout"), controller.signal)
        : adapter.writePullRequest!("pr.capabilities", key, {}, credential("synthetic-timeout"), controller.signal);
      const result = await Promise.race([pending, new Promise<never>((_, reject) => { deadline = setTimeout(() => reject(new Error("optional read stalled the request")), 4000); })]) as { summary: { title: string }; capabilities: { diff: boolean; assignees: boolean }; viewerPermissions: { assignees: boolean } };
      if (operation === "detail") {
        assert.equal(result.summary.title, "Pull request 7");
        assert.equal(Object.hasOwn(result, "assignees"), false);
      } else {
        assert.equal(result.capabilities.diff, true);
        assert.equal(result.capabilities.assignees, true);
        assert.equal(result.viewerPermissions.assignees, false);
      }
      assert.equal(h.wasInterrupted(), true);
      assert.ok(h.requests.every((request) => request.authorization === "Bearer synthetic-timeout"));
    } finally {
      if (deadline) clearTimeout(deadline);
      releaseBaseline();
      controller.abort();
      if (pending) await Promise.allSettled([pending]);
      await h.runtime.dispose();
    }
  }
});

test("a baseline read failure interrupts its in-flight optional assignee request", async () => {
  for (const operation of ["detail", "permission"] as const) {
    const h = harness((request) => {
      if (request.query.includes(operation === "detail" ? "PullRequestAssignees" : "AssigneePermission")) return "hang";
      return { status: 403, body: { message: "synthetic refusal" } };
    });
    try {
      const adapter = await makeGitHubAdapter(h.runtime);
      const result = operation === "detail" ? adapter.getPullRequestDetail(key, credential("synthetic-baseline"), signal())
        : adapter.writePullRequest!("pr.capabilities", key, {}, credential("synthetic-baseline"), signal());
      await assert.rejects(result);
      assert.equal(h.wasInterrupted(), true);
    } finally { await h.runtime.dispose(); }
  }
});
