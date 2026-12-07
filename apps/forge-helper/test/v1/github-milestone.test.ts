import assert from "node:assert/strict";
import { test } from "node:test";
import * as Effect from "effect/Effect";
import { listMilestoneCandidates, readMilestone, setMilestone } from "../../src/drivers/github-milestone.ts";
import type { GraphqlCall, RestCall } from "../../src/drivers/github-assignees.ts";
import { isWriteMethod, isMutationMethod, isWriteResult, parseWriteRequest, WritePreconditionError } from "../../src/pr-writes.ts";
import { isDetail } from "../../src/validation.ts";

const key = { host: "github.com", repository: "owner/repo", number: 7 };
const credential = { provider: "github", origin: "https://github.com", account: null, sourceFingerprint: "fixture", value: "fixture" };
const milestone = { number: 2, title: "Release", description: null, due_on: "2027-01-01T00:00:00Z", state: "open", url: "https://api.github.com/repos/owner/repo/milestones/2" };
const normalized = { number: 2, title: "Release", description: null, dueOn: "2027-01-01T00:00:00Z" };
const response = (data: unknown, headers: Record<string, string> = {}) => ({ status: 200, headers, body: JSON.stringify(data), truncated: false, invalidUtf8: false });
const permission = (value: unknown): GraphqlCall => () => Effect.succeed({ repository: { viewerPermission: value } });
const issue = (value: unknown = milestone) => ({ url: "https://api.github.com/repos/owner/repo/issues/7", number: 7, milestone: value });

test("search finds a later open milestone and a fresh numbered read admits its write", async () => {
  const later = { ...milestone, number: 99, title: "Later release", url: "https://api.github.com/repos/owner/repo/milestones/99" };
  const first = Array.from({ length: 50 }, (_, i) => ({ ...milestone, number: i + 1, title: `Release ${i + 1}` }));
  const calls: Parameters<RestCall>[0][] = [];
  const rest: RestCall = (input) => {
    calls.push(input);
    if (input.path.includes("/milestones?") && input.path.includes("page=1")) return Effect.succeed(response(first, { link: '<https://api.github.com/repos/owner/repo/milestones?page=2>; rel="next"' }));
    if (input.path.includes("/milestones?") && input.path.includes("page=2")) return Effect.succeed(response([later]));
    if (input.path.endsWith("/milestones/99")) return Effect.succeed(response(later));
    return Effect.succeed(response(issue(input.method === "PATCH" ? later : null)));
  };
  const list = await Effect.runPromise(listMilestoneCandidates(rest, { ...key, query: "later" }));
  assert.deepEqual(list.candidates.map((item) => item.number), [99]);
  await Effect.runPromise(setMilestone(permission("WRITE"), rest, { ...key, milestone: 99 }));
  assert.equal(calls.filter((call) => call.method === "PATCH").length, 1);
  assert.ok(calls.some((call) => call.path.endsWith("/milestones/99")));
});

test("search stops at its page bound and rejects invalid queries", async () => {
  const calls: string[] = [];
  const rest: RestCall = (input) => {
    calls.push(input.path);
    return Effect.succeed(input.path.includes("/milestones?") ? response([], { link: '<https://api.github.com/next>; rel="next"' }) : response(issue(null)));
  };
  const result = await Effect.runPromise(listMilestoneCandidates(rest, { ...key, query: "missing" }));
  assert.equal(result.truncated, true);
  assert.equal(calls.filter((path) => path.includes("/milestones?")).length, 10);
  for (const query of ["", " padded ", "x".repeat(101)]) {
    await assert.rejects(Effect.runPromise(listMilestoneCandidates(rest, { ...key, query })));
  }
});

test("milestone reads reject malformed and misrouted issue identities", async () => {
  for (const wrong of [
    { ...issue(), url: undefined }, { ...issue(), number: undefined }, { ...issue(), number: 8 },
    { ...issue(), url: "not a URL" }, { ...issue(), url: "http://api.github.com/repos/owner/repo/issues/7" },
    { ...issue(), url: "https://other.example/repos/owner/repo/issues/7" },
    { ...issue(), url: "https://api.github.com/repos/other/repo/issues/7" },
    { ...issue(), url: "https://api.github.com/repos/owner/repo/issues/8" },
    { ...issue(), url: "https://api.github.com/repos/owner/repo/issues/7?other=1" },
    { ...issue(), url: "https://user@api.github.com/repos/owner/repo/issues/7" },
  ]) {
    await assert.rejects(Effect.runPromise(readMilestone(() => Effect.succeed(response(wrong)), key)));
  }
});

test("PATCH responses with the requested milestone but wrong issue cannot report success", async () => {
  for (const value of [2, null]) for (const wrong of [
    { ...issue(value === null ? null : milestone), url: "https://api.github.com/repos/owner/repo/issues/8" },
    { ...issue(value === null ? null : milestone), url: "https://api.github.com/repos/other/repo/issues/7" },
    { ...issue(value === null ? null : milestone), number: 8 },
    { milestone: value === null ? null : milestone },
  ]) {
    let patches = 0;
    const rest: RestCall = (input) => input.method === "GET" ? Effect.succeed(response(milestone)) : (patches++, Effect.succeed(response(wrong)));
    await assert.rejects(Effect.runPromise(setMilestone(permission("WRITE"), rest, { ...key, milestone: value })));
    assert.equal(patches, 1);
  }
});

test("issue identity accepts GitHub Enterprise Server and enterprise cloud API URLs", async () => {
  for (const [host, url] of [
    ["github.enterprise.test:8443", "https://github.enterprise.test:8443/api/v3/repos/owner/repo/issues/7"],
    ["tenant.ghe.com", "https://api.tenant.ghe.com/repos/owner/repo/issues/7"],
  ] as const) {
    const input = { ...key, host };
    const rest: RestCall = (request) => request.method === "GET" && request.path.endsWith("/milestones/2") ? Effect.succeed(response({ ...milestone, url: url.replace("/issues/7", "/milestones/2") })) : Effect.succeed(response({ ...issue(), url }));
    assert.deepEqual(await Effect.runPromise(readMilestone(rest, input)), { current: normalized });
    assert.deepEqual(await Effect.runPromise(setMilestone(permission("WRITE"), rest, { ...input, milestone: 2 })), {});
  }
});

test("open milestones are bounded, indicate current and report a next page", async () => {
  const requests: Parameters<RestCall>[0][] = [];
  const rest: RestCall = (input) => { requests.push(input); return Effect.succeed(input.path.includes("/milestones?") ? response([milestone], { link: '<https://api.github.com/page=2>; rel="next"' }) : response(issue())); };
  assert.deepEqual(await Effect.runPromise(listMilestoneCandidates(rest, key)), { candidates: [{ ...normalized, isCurrent: true }], truncated: true });
  assert.deepEqual(requests.map(({ method, path }) => [method, path]), [["GET", "repos/owner/repo/milestones?state=open&per_page=50&page=1"], ["GET", "repos/owner/repo/issues/7"]]);
});

test("detail reads the issue's current milestone even when it is closed", async () => {
  const rest: RestCall = () => Effect.succeed(response(issue({ ...milestone, state: "closed" })));
  assert.deepEqual(await Effect.runPromise(readMilestone(rest, key)), { current: normalized });
  assert.deepEqual(await Effect.runPromise(readMilestone(() => Effect.succeed(response(issue(null))), key)), { current: null });
  await assert.rejects(Effect.runPromise(readMilestone(() => Effect.succeed(response({})), key)));
});

test("write and clear require confirmed write permission, issue a single PATCH, and verify the returned milestone", async () => {
  for (const chosen of [2, null]) {
    const requests: Parameters<RestCall>[0][] = [];
    const rest: RestCall = (input) => { requests.push(input); return Effect.succeed(input.method === "GET" ? response(milestone) : response(issue(chosen === null ? null : milestone))); };
    assert.deepEqual(await Effect.runPromise(setMilestone(permission("WRITE"), rest, { ...key, milestone: chosen })), {});
    assert.equal(requests.filter((request) => request.method === "GET").length, chosen === null ? 0 : 1);
    assert.deepEqual(requests.filter((request) => request.method === "PATCH"), [{ host: key.host, operation: "setMilestone", method: "PATCH", path: "repos/owner/repo/issues/7", body: { milestone: chosen } }]);
  }
  for (const p of ["READ", "TRIAGE", null, "unknown"]) {
    let calls = 0;
    const result = await Effect.runPromise(Effect.result(setMilestone(permission(p), () => { calls++; return Effect.succeed(response({})); }, { ...key, milestone: 2 })));
    assert.ok(result._tag === "Failure" && result.failure instanceof WritePreconditionError);
    assert.equal(calls, 0);
  }
  let calls = 0;
  const unavailable: GraphqlCall = () => Effect.fail("unavailable");
  const result = await Effect.runPromise(Effect.result(setMilestone(unavailable, () => { calls++; return Effect.succeed(response({})); }, { ...key, milestone: 2 })));
  assert.ok(result._tag === "Failure" && result.failure instanceof WritePreconditionError);
  assert.equal(calls, 0);
});

test("stale, closed, or wrong-repository milestone selections never mutate; clear needs no lookup", async () => {
  for (const entries of [null, { ...milestone, number: 3 }, { ...milestone, state: "closed" }, { ...milestone, url: "https://api.github.com/repos/other/repo/milestones/2" }]) {
    const requests: Parameters<RestCall>[0][] = [];
    const result = await Effect.runPromise(Effect.result(setMilestone(permission("WRITE"), (input) => { requests.push(input); return Effect.succeed(response(entries)); }, { ...key, milestone: 2 })));
    assert.ok(result._tag === "Failure" && result.failure instanceof WritePreconditionError);
    assert.equal(requests.filter((request) => request.method === "PATCH").length, 0);
  }
  const requests: Parameters<RestCall>[0][] = [];
  assert.deepEqual(await Effect.runPromise(setMilestone(permission("WRITE"), (input) => { requests.push(input); return Effect.succeed(response(issue(null))); }, { ...key, milestone: null })), {});
  assert.deepEqual(requests.map((request) => request.method), ["PATCH"]);
});

test("silent denial, malformed replies and transport failures never succeed or retry", async () => {
  for (const answer of [response(issue(null)), response({ ...issue(), milestone: undefined }), { ...response(issue()), truncated: true }, { ...response(issue()), invalidUtf8: true }]) {
    let calls = 0;
    const rest: RestCall = (input) => { if (input.method === "GET") return Effect.succeed(response(milestone)); calls++; return Effect.succeed(answer); };
    await assert.rejects(Effect.runPromise(setMilestone(permission("ADMIN"), rest, { ...key, milestone: 2 })));
    assert.equal(calls, 1);
  }
  let calls = 0;
  await assert.rejects(Effect.runPromise(setMilestone(permission("WRITE"), () => { calls++; return Effect.fail("uncertain"); }, { ...key, milestone: null })));
  assert.equal(calls, 1);
});

test("milestone RPC and detail validate strict shapes, including a required nullable mutation field", () => {
  assert.equal(isWriteMethod("pr.milestone_candidates"), true);
  assert.equal(isMutationMethod("pr.milestone_candidates"), false);
  assert.equal(isMutationMethod("pr.set_milestone"), true);
  assert.deepEqual(parseWriteRequest("pr.milestone_candidates", { ...key, cwd: "/repo", credential }).input, {});
  assert.deepEqual(parseWriteRequest("pr.milestone_candidates", { ...key, cwd: "/repo", credential, query: "later" }).input, { query: "later" });
  for (const query of ["", " padded ", "x".repeat(101), null]) assert.throws(() => parseWriteRequest("pr.milestone_candidates", { ...key, cwd: "/repo", credential, query }));
  assert.deepEqual(parseWriteRequest("pr.set_milestone", { ...key, cwd: "/repo", credential, milestone: null }).input, { milestone: null });
  for (const invalid of [{}, { milestone: 0 }, { milestone: "2" }]) assert.throws(() => parseWriteRequest("pr.set_milestone", { ...key, cwd: "/repo", credential, ...invalid }));
  assert.equal(isWriteResult("pr.milestone_candidates", { candidates: [{ ...normalized, isCurrent: true }], truncated: false }), true);
  assert.equal(isWriteResult("pr.milestone_candidates", { candidates: [{ ...normalized, isCurrent: 1 }], truncated: false }), false);
  const summary = { host: "github.com", repository: "owner/repo", number: 7, url: "https://github.com/owner/repo/pull/7", state: "open", title: "Title", headBranch: "feature", baseBranch: "main", isDraft: false, updatedAt: null, syncedAt: "2026-01-01T00:00:00Z" };
  assert.equal(isDetail({ summary, milestone: { current: normalized } }), true);
  assert.equal(isDetail({ summary, milestone: { current: null } }), true);
  assert.equal(isDetail({ summary, milestone: {} }), false);
});
