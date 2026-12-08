import assert from "node:assert/strict";
import { test } from "node:test";
import { coreResponse } from "../../../../packages/v1/source-control-github/src/server/gitHubPullRequestTestFixtures.ts";
import { makeGitHubAdapter } from "../../src/drivers/github.ts";
import { createServer } from "../../src/server.ts";
import { credential, harness, key, response, signal } from "./github-harness.ts";

test("GitHub milestone RPC pins reads and a single verified no-replay PATCH", async () => {
  const item = { number: 2, title: "Release", description: null, due_on: null, state: "open" };
  const h = harness((request) => {
    if (request.query.includes("AssigneePermission")) return { body: { data: { repository: { viewerPermission: "WRITE" } } } };
    if (request.url.includes("/milestones?")) return { body: [item] };
    if (request.url.endsWith("/milestones/2")) return { body: { ...item, url: request.url } };
    if (request.url.endsWith("/issues/7")) return { body: { url: request.url, number: 7, milestone: item } };
    throw new Error("unexpected request");
  });
  try {
    const adapter = await makeGitHubAdapter(h.runtime);
    assert.deepEqual(await adapter.writePullRequest!("pr.milestone_candidates", key, {}, credential("synthetic-milestone"), signal()), {
      candidates: [{ number: 2, title: "Release", description: null, dueOn: null, isCurrent: true }], truncated: false,
    });
    assert.deepEqual(await adapter.writePullRequest!("pr.set_milestone", key, { milestone: 2 }, credential("synthetic-milestone"), signal()), {});
    assert.equal(h.requests.filter((request) => request.method === "PATCH").length, 1);
    assert.ok(h.requests.every((request) => request.authorization === "Bearer synthetic-milestone"));
    assert.deepEqual(h.noReplay, [false, true]);
  } finally { await h.runtime.dispose(); }
});

test("misrouted milestone issue responses fail reads and surface an unknown PATCH outcome", async () => {
  const item = { number: 2, title: "Release", description: null, due_on: null, state: "open" };
  const h = harness((request) => {
    if (request.query.includes("AssigneePermission")) return { body: { data: { repository: { viewerPermission: "WRITE" } } } };
    if (request.url.includes("/milestones?")) return { body: [item] };
    if (request.url.endsWith("/milestones/2")) return { body: { ...item, url: request.url } };
    if (request.url.endsWith("/issues/7")) return { body: { url: "https://api.github.com/repos/acme/other/issues/7", number: 7, milestone: item } };
    return response(request);
  });
  try {
    const adapter = await makeGitHubAdapter(h.runtime);
    const detail = await adapter.getPullRequestDetail(key, credential("synthetic-milestone-route"), signal());
    assert.equal(detail.summary.title, "Pull request 7");
    assert.equal(Object.hasOwn(detail, "milestone"), false);
    const waiters = new Map<number, (frame: any) => void>();
    const server = createServer({ makeDriver: () => ({
      getPullRequest: (input, abort, context) => adapter.getPullRequest(input, context.credential!, abort),
      writePullRequest: (method, input, fields, abort, context) => adapter.writePullRequest!(method, input, fields, context.credential!, abort),
    }), write: (line, done) => { const frame = JSON.parse(line); waiters.get(frame.id)?.(frame); done(); }, diagnostic: () => {}, exit: () => {} });
    const send = (id: number, method: string, params: unknown) => new Promise<any>((resolve) => {
      waiters.set(id, resolve); server.handleLine(JSON.stringify({ id, method, params }));
    });
    try {
      await send(1, "initialize", { protocol: 1, driver: "real" });
      const candidateFrame = await send(2, "pr.milestone_candidates", { ...key, credential: credential("synthetic-milestone-route") });
      assert.equal(candidateFrame.error.code, "transport");
      const writeFrame = await send(3, "pr.set_milestone", { ...key, credential: credential("synthetic-milestone-route"), milestone: 2 });
      assert.equal(writeFrame.error.code, "result_unknown");
      assert.equal(h.requests.filter((request) => request.method === "PATCH").length, 1);
    } finally { await server.close(); }
  } finally { await h.runtime.dispose(); }
});

test("milestone optional reads run alongside other reads, time out independently and fail closed", async () => {
  for (const operation of ["detail", "permission"] as const) {
    let releaseBaseline!: () => void;
    const baselineGate = new Promise<void>((resolve) => { releaseBaseline = resolve; });
    let optionalStarts = 0;
    const h = harness((request) => {
      const optional = operation === "detail" ? request.query.includes("PullRequestAssignees") || request.url.endsWith("/issues/7") : request.query.includes("AssigneePermission");
      if (optional) {
        optionalStarts++;
        if (operation === "permission" || optionalStarts === 2) releaseBaseline();
        return "hang";
      }
      if (request.url === "https://api.github.com/user") return { body: { id: 42, login: "fixture-viewer" } };
      if (request.query.includes("PullRequestCore")) return { wait: baselineGate, body: coreResponse({ title: "Pull request 7", state: "CLOSED", headRefOid: "" }) };
      return response(request);
    });
    const controller = new AbortController();
    let timer: ReturnType<typeof setTimeout> | undefined;
    let pending: Promise<unknown> | undefined;
    try {
      const adapter = await makeGitHubAdapter(h.runtime, undefined, { optionalAssigneeDeadlineMs: 200 });
      pending = operation === "detail" ? adapter.getPullRequestDetail(key, credential("synthetic-milestone-deadline"), controller.signal)
        : adapter.writePullRequest!("pr.capabilities", key, {}, credential("synthetic-milestone-deadline"), controller.signal);
      const result = await Promise.race([pending, new Promise<never>((_, reject) => { timer = setTimeout(() => reject(new Error("optional milestone read stalled")), 4000); })]) as { summary: { title: string }; capabilities: { diff: boolean; milestone: boolean }; viewerPermissions: { milestone: boolean } };
      if (operation === "detail") {
        assert.equal(optionalStarts, 2);
        assert.equal(result.summary.title, "Pull request 7");
        assert.equal(Object.hasOwn(result, "milestone"), false);
        assert.equal(Object.hasOwn(result, "assignees"), false);
      } else {
        assert.equal(result.capabilities.diff, true);
        assert.equal(result.capabilities.milestone, true);
        assert.equal(result.viewerPermissions.milestone, false);
      }
      assert.equal(h.wasInterrupted(), true);
      assert.ok(h.requests.every((request) => request.authorization === "Bearer synthetic-milestone-deadline"));
    } finally {
      if (timer) clearTimeout(timer);
      releaseBaseline();
      controller.abort();
      if (pending) await Promise.allSettled([pending]);
      await h.runtime.dispose();
    }
  }
});

test("parent cancellation interrupts optional milestone detail and permission reads", async () => {
  for (const operation of ["detail", "permission"] as const) {
    const h = harness((request) => {
      if (operation === "detail" ? request.url.endsWith("/issues/7") : request.query.includes("AssigneePermission")) return "hang";
      if (request.url === "https://api.github.com/user") return { body: { id: 42, login: "fixture-viewer" } };
      return response(request);
    });
    try {
      const adapter = await makeGitHubAdapter(h.runtime);
      const controller = new AbortController();
      const pending = operation === "detail" ? adapter.getPullRequestDetail(key, credential("synthetic-milestone-abort"), controller.signal)
        : adapter.writePullRequest!("pr.capabilities", key, {}, credential("synthetic-milestone-abort"), controller.signal);
      await h.onStart;
      controller.abort();
      await assert.rejects(pending, (error: any) => error.code === "cancelled");
      assert.equal(h.wasInterrupted(), true);
    } finally { await h.runtime.dispose(); }
  }
});

test("unavailable milestone detail is omitted without losing other PR data", async () => {
  const h = harness((request) => request.url.endsWith("/issues/7") ? { status: 403, body: {} } : response(request));
  try {
    const adapter = await makeGitHubAdapter(h.runtime);
    const detail = await adapter.getPullRequestDetail(key, credential("synthetic-milestone-refused"), signal());
    assert.equal(detail.summary.title, "Pull request 7");
    assert.equal(detail.assignees?.length, 1);
    assert.equal(Object.hasOwn(detail, "milestone"), false);
  } finally { await h.runtime.dispose(); }
});
