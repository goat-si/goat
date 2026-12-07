import assert from "node:assert/strict";
import { test } from "node:test";
import { failClosedPermissions, isAdmittedGitLabReviewMutation, isWriteResult, parseWriteRequest, pullRequestHoldReason, WritePreconditionError, PartialRerunUnknown } from "../src/pr-writes.ts";
import { createServer } from "../src/server.ts";

const key = { cwd: "/repo", host: "example.test", repository: "org/repo", number: 7 };
const credential = { provider: "github", origin: "https://example.test", account: null,
  sourceFingerprint: "fixture", value: "fixture-secret" };

test("review dismissal requires a bounded reason and a GitHub review ID", () => {
  const input = { ...key, credential, action: "dismiss-review", reviewId: "review-1", message: "Outdated review" };
  assert.equal(parseWriteRequest("pr.run_action", input).input.message, "Outdated review");
  for (const bad of [{ message: "" }, { message: "   " }, { message: "x".repeat(1025) }, { reviewId: "" }, { headSha: "abc" }, { credential: { ...credential, provider: "gitlab" } }]) {
    assert.throws(() => parseWriteRequest("pr.run_action", { ...input, ...bad }));
  }
  assert.throws(() => parseWriteRequest("pr.run_action", { ...key, credential, action: "close", reviewId: "review-1", message: "unrelated" }));
});

test("comment deletion only accepts GitHub and a typed comment without a body", () => {
  for (const kind of ["delete-issue-comment", "delete-review-comment"]) {
    assert.deepEqual(parseWriteRequest("pr.update_comment", { ...key, credential, commentId: "abc", kind, body: "" }).input, { commentId: "abc", kind, body: "" });
    assert.throws(() => parseWriteRequest("pr.update_comment", { ...key, credential: { ...credential, provider: "gitlab" }, commentId: "abc", kind, body: "" }));
    assert.throws(() => parseWriteRequest("pr.update_comment", { ...key, credential, commentId: "abc", kind, body: "text" }));
  }
});

test("base candidate RPC is a bounded read and propagates failure", async () => {
  const responses: Array<Record<string, unknown>> = [];
  let fail = false;
  const server = createServer({ makeDriver: () => ({ getPullRequest: async () => { throw new Error(); }, writePullRequest: async () => { if (fail) throw new Error("failed"); return { candidates: ["main", "release"], truncated: false }; } }), write: (line, done) => { responses.push(JSON.parse(line)); done(); }, diagnostic: () => {}, exit: () => {} });
  const send = async (id: number, method: string, params: unknown) => { server.handleLine(JSON.stringify({ id, method, params })); await new Promise((resolve) => setImmediate(resolve)); };
  await send(1, "initialize", { protocol: 1, driver: "fixture" });
  await send(2, "pr.base_candidates", { ...key, credential });
  assert.deepEqual(responses.find((frame) => frame.id === 2)?.result, { candidates: ["main", "release"], truncated: false });
  fail = true;
  await send(3, "pr.base_candidates", { ...key, credential });
  assert.equal((responses.find((frame) => frame.id === 3)?.error as { code: string }).code, "transport");
  assert.equal(isWriteResult("pr.base_candidates", { candidates: Array(101).fill("a"), truncated: true }), false);
  await server.close();
});

test("viewed mutation reports unknown outcomes and is never retried", async () => {
  const responses: Array<Record<string, unknown>> = [];
  let calls = 0;
  const server = createServer({ makeDriver: () => ({ getPullRequest: async () => { throw new Error(); }, writePullRequest: async () => { calls++; throw new Error("lost reply"); } }), write: (line, done) => { responses.push(JSON.parse(line)); done(); }, diagnostic: () => {}, exit: () => {} });
  server.handleLine(JSON.stringify({ id: 1, method: "initialize", params: { protocol: 1, driver: "fixture" } }));
  await new Promise((resolve) => setImmediate(resolve));
  server.handleLine(JSON.stringify({ id: 2, method: "pr.set_file_viewed", params: { ...key, credential, path: "src/a.ts", viewed: true } }));
  await new Promise((resolve) => setImmediate(resolve));
  assert.equal((responses.find((frame) => frame.id === 2)?.error as { code: string }).code, "result_unknown");
  assert.equal(calls, 1);
  await server.close();
});

test("GitLab review mutations are bound to the admitted project and MR", () => {
  const query = "mutation($projectPath: ID!, $iid: String!) { mergeRequestRequestChanges(input: { projectPath: $projectPath, iid: $iid }) { errors } }";
  assert.equal(isAdmittedGitLabReviewMutation(query, { projectPath: "org/repo", iid: "7" }, key), true);
  assert.equal(isAdmittedGitLabReviewMutation(query, { projectPath: "org/other", iid: "7" }, key), false);
  assert.equal(isAdmittedGitLabReviewMutation(query + " mutation { deleteProject { errors } }", { projectPath: "org/repo", iid: "7" }, key), false);
});

test("merge hold check follows rendered v1 labels and Markdown", async () => {
  assert.equal(await pullRequestHoldReason({ isDraft: true, labels: [], body: "" }), "draft");
  assert.equal(await pullRequestHoldReason({ isDraft: false, labels: [{ name: "Do not merge" }], body: "" }), "label");
  assert.equal(await pullRequestHoldReason({ isDraft: false, labels: [], body: "> **HOLD**: wait" }), "description");
  assert.equal(await pullRequestHoldReason({ isDraft: false, labels: [], body: "```\nHOLD: example\n```" }), null);
});

test("capability and candidate replies must have complete typed shapes", () => {
  assert.equal(isWriteResult("pr.capabilities", { capabilities: {}, viewerPermissions: {} }), false);
  assert.equal(isWriteResult("pr.label_candidates", { candidates: [{}], truncated: false }), false);
  assert.equal(isWriteResult("pr.reviewer_candidates", { candidates: [{}], truncated: false }), false);
  assert.equal(isWriteResult("pr.capabilities", { capabilities: { diff: true, comment: true, actions: ["merge"], mergeMethods: ["merge"], search: false, review: { inlineComment: true, reply: true, resolve: true, verdicts: ["approve"] }, reviewers: { request: true, listCandidates: true } }, viewerPermissions: { actions: ["merge"], comment: true, resolve: true, verdicts: ["approve"], requestReviewers: true } }), true);
});

test("assignee, milestone, comment deletion and workflow capabilities coexist and require boolean values", () => {
  const capabilities = { diff: true, comment: true, actions: [], mergeMethods: [], search: false,
    review: { inlineComment: true, reply: true, resolve: true, verdicts: [] },
    reviewers: { request: true, listCandidates: true }, assignees: true, milestone: true, deleteComment: true, workflowRuns: true };
  const viewerPermissions = { actions: [], comment: true, resolve: true, verdicts: [], requestReviewers: true, assignees: false, milestone: true };
  assert.equal(isWriteResult("pr.capabilities", { capabilities, viewerPermissions }), true);
  for (const field of ["assignees", "milestone", "deleteComment", "workflowRuns"] as const) {
    assert.equal(isWriteResult("pr.capabilities", { capabilities: { ...capabilities, [field]: "true" }, viewerPermissions }), false);
  }
});

test("unreported write permissions are explicitly false", () => {
  assert.deepEqual(failClosedPermissions({ actions: [], comment: true, resolve: false, verdicts: [], requestReviewers: false }),
    { actions: [], comment: true, resolve: false, verdicts: [], requestReviewers: false, labels: false, editChangeRequest: false, maintainerEdits: false });
});

test("write requests validate the v1 limits and nested field closure", () => {
  for (const [method, input] of [
    ["pr.update", { title: "x".repeat(1025) }],
    ["pr.comment", { body: "x".repeat(65_537) }],
    ["pr.set_labels", { labels: [], applied: true }],
    ["pr.request_reviewers", { reviewers: Array(26).fill({ id: "a", kind: "user" }), requested: true }],
    ["pr.submit_review", { verdict: "approve", body: "", comments: [{ path: "a", body: "x", position: { kind: "added", newLine: 1, extra: true } }] }],
  ] as const) assert.throws(() => parseWriteRequest(method, { ...key, credential, ...input }), { code: "bad_request" });
});

test("comment validation admits a bounded body and rejects extra fields and null credentials", () => {
  const input = { ...key, credential, body: "hello" };
  assert.equal(parseWriteRequest("pr.comment", input).input.body, "hello");
  assert.throws(() => parseWriteRequest("pr.comment", { ...input, extra: true }), { code: "bad_request" });
  assert.throws(() => parseWriteRequest("pr.comment", { ...input, body: "" }), { code: "bad_request" });
  assert.throws(() => parseWriteRequest("pr.comment", { ...input, credential: null }), { code: "bad_request" });
});

test("server dispatches a comment once with its admitted credential", async () => {
  const seen: unknown[] = [];
  const responses: Array<Record<string, unknown>> = [];
  const server = createServer({
    makeDriver: () => ({ getPullRequest: async () => { throw new Error(); },
      writePullRequest: async (...args: unknown[]) => { seen.push(args); return {}; } }),
    write: (line, done) => { responses.push(JSON.parse(line) as Record<string, unknown>); done(); },
    diagnostic: () => {}, exit: () => {},
  });
  server.handleLine(JSON.stringify({ id: 1, method: "initialize", params: { protocol: 1, driver: "fixture" } }));
  await new Promise((resolve) => setImmediate(resolve));
  server.handleLine(JSON.stringify({ id: 2, method: "pr.comment", params: { ...key, credential, body: "hello" } }));
  await new Promise((resolve) => setImmediate(resolve));
  assert.equal(seen.length, 1);
  const args = seen[0] as [string, unknown, unknown, unknown, { credential: unknown }];
  assert.equal(args[0], "pr.comment");
  assert.equal((args[4].credential as { value: string }).value, credential.value);
  assert.deepEqual(responses.find((frame) => frame.id === 2), { id: 2, result: {} });
  await server.close();
});

test("write replies reject secret-bearing and malformed results", async () => {
  const responses: Array<Record<string, unknown>> = [];
  let result: unknown = { leaked: credential.value };
  const server = createServer({ makeDriver: () => ({ getPullRequest: async () => { throw new Error(); },
    writePullRequest: async () => result }),
    write: (line, done) => { responses.push(JSON.parse(line) as Record<string, unknown>); done(); },
    diagnostic: () => {}, exit: () => {} });
  server.handleLine(JSON.stringify({ id: 1, method: "initialize", params: { protocol: 1, driver: "fixture" } }));
  await new Promise((resolve) => setImmediate(resolve));
  server.handleLine(JSON.stringify({ id: 2, method: "pr.comment", params: { ...key, credential, body: "hello" } }));
  await new Promise((resolve) => setImmediate(resolve));
  result = { unexpected: true };
  server.handleLine(JSON.stringify({ id: 3, method: "pr.comment", params: { ...key, credential, body: "hello" } }));
  await new Promise((resolve) => setImmediate(resolve));
  for (const id of [2, 3]) assert.equal((responses.find((frame) => frame.id === id)?.error as { code: string }).code, "result_unknown");
  await server.close();
});

test("cancelling a dispatched write reports an unknown outcome", async () => {
  const responses: Array<Record<string, unknown>> = [];
  let started = false;
  let finish: (() => void) | undefined;
  const server = createServer({ makeDriver: () => ({ getPullRequest: async () => { throw new Error(); },
    writePullRequest: async () => { started = true; await new Promise<void>((resolve) => { finish = resolve; }); return {}; } }),
    write: (line, done) => { responses.push(JSON.parse(line) as Record<string, unknown>); done(); },
    diagnostic: () => {}, exit: () => {} });
  server.handleLine(JSON.stringify({ id: 1, method: "initialize", params: { protocol: 1, driver: "fixture" } }));
  await new Promise((resolve) => setImmediate(resolve));
  server.handleLine(JSON.stringify({ id: 2, method: "pr.comment", params: { ...key, credential, body: "hello" } }));
  await new Promise((resolve) => setImmediate(resolve));
  assert.equal(started, true);
  server.handleLine(JSON.stringify({ id: 3, method: "cancel", params: { targetId: 2 } }));
  finish!();
  await new Promise((resolve) => setImmediate(resolve));
  await new Promise((resolve) => setImmediate(resolve));
  assert.equal((responses.find((frame) => frame.id === 2)?.error as { code: string }).code, "result_unknown");
  await server.close();
});

test("a transport failure after write dispatch has an unknown outcome", async () => {
  const responses: Array<Record<string, unknown>> = [];
  const server = createServer({ makeDriver: () => ({ getPullRequest: async () => { throw new Error(); },
    writePullRequest: async () => { throw new Error("lost connection"); } }),
    write: (line, done) => { responses.push(JSON.parse(line) as Record<string, unknown>); done(); },
    diagnostic: () => {}, exit: () => {} });
  server.handleLine(JSON.stringify({ id: 1, method: "initialize", params: { protocol: 1, driver: "fixture" } }));
  await new Promise((resolve) => setImmediate(resolve));
  server.handleLine(JSON.stringify({ id: 2, method: "pr.comment", params: { ...key, credential, body: "hello" } }));
  await new Promise((resolve) => setImmediate(resolve));
  assert.equal((responses.find((frame) => frame.id === 2)?.error as { code: string }).code, "result_unknown");
  await server.close();
});

test("milestone wire refuses other providers and reports an uncertain write as result_unknown", async () => {
  const responses: Array<Record<string, unknown>> = [];
  let calls = 0;
  const server = createServer({ makeDriver: () => ({ getPullRequest: async () => { throw new Error(); },
    writePullRequest: async () => { calls++; throw new Error("uncertain"); } }),
    write: (line, done) => { responses.push(JSON.parse(line) as Record<string, unknown>); done(); },
    diagnostic: () => {}, exit: () => {} });
  server.handleLine(JSON.stringify({ id: 1, method: "initialize", params: { protocol: 1, driver: "fixture" } }));
  await new Promise((resolve) => setImmediate(resolve));
  server.handleLine(JSON.stringify({ id: 2, method: "pr.set_milestone", params: { ...key, credential, milestone: null } }));
  server.handleLine(JSON.stringify({ id: 3, method: "pr.set_milestone", params: { ...key, credential: { ...credential, provider: "gitlab" }, milestone: null } }));
  await new Promise((resolve) => setImmediate(resolve));
  assert.equal((responses.find((frame) => frame.id === 2)?.error as { code: string }).code, "result_unknown");
  assert.equal((responses.find((frame) => frame.id === 3)?.error as { code: string }).code, "unavailable");
  assert.equal(calls, 1);
  await server.close();
});

test("a proved pre-dispatch refusal is not reported as an unknown outcome", async () => {
  const responses: Array<Record<string, unknown>> = [];
  const server = createServer({ makeDriver: () => ({ getPullRequest: async () => { throw new Error(); },
    writePullRequest: async () => { throw new WritePreconditionError(); } }),
    write: (line, done) => { responses.push(JSON.parse(line) as Record<string, unknown>); done(); },
    diagnostic: () => {}, exit: () => {} });
  server.handleLine(JSON.stringify({ id: 1, method: "initialize", params: { protocol: 1, driver: "fixture" } }));
  await new Promise((resolve) => setImmediate(resolve));
  server.handleLine(JSON.stringify({ id: 2, method: "pr.update_comment", params: { ...key, credential, commentId: "99", kind: "issue-comment", body: "hello" } }));
  await new Promise((resolve) => setImmediate(resolve));
  assert.equal((responses.find((frame) => frame.id === 2)?.error as { code: string }).code, "write_precondition");
  await server.close();
});

test("shutdown deadline reports an unknown outcome for a pending write", async () => {
  const responses: Array<Record<string, unknown>> = [];
  let started = false;
  const server = createServer({ shutdownGraceMs: 20, makeDriver: () => ({ getPullRequest: async () => { throw new Error(); },
    writePullRequest: async () => { started = true; await new Promise(() => {}); } }),
    write: (line, done) => { responses.push(JSON.parse(line) as Record<string, unknown>); done(); },
    diagnostic: () => {}, exit: () => {} });
  server.handleLine(JSON.stringify({ id: 1, method: "initialize", params: { protocol: 1, driver: "fixture" } }));
  await new Promise((resolve) => setImmediate(resolve));
  server.handleLine(JSON.stringify({ id: 2, method: "pr.comment", params: { ...key, credential, body: "hello" } }));
  await new Promise((resolve) => setImmediate(resolve));
  assert.equal(started, true);
  await server.close();
  assert.equal((responses.find((frame) => frame.id === 2)?.error as { code: string }).code, "result_unknown");
});

test("capability metadata is absent-only and validated", () => {
  const base = { capabilities: { diff: true, comment: true, actions: ["merge"], mergeMethods: ["merge"], search: false, review: { inlineComment: true, reply: true, resolve: true, verdicts: ["approve"] }, reviewers: { request: true, listCandidates: true } }, viewerPermissions: { actions: ["merge"], comment: true, resolve: true, verdicts: ["approve"], requestReviewers: true } };
  assert.equal(isWriteResult("pr.capabilities", { ...base, accountId: "42", autoMergeEnabled: false, autoMergeMethod: "squash", workflowApprovalsRequired: 0 }), true);
  for (const extra of [{ accountId: "" }, { accountId: null }, { autoMergeEnabled: null }, { autoMergeMethod: "other" }, { workflowApprovalsRequired: -1 }, { workflowApprovalsRequired: 1.5 }, { workflowApprovalsRequired: null }]) {
    assert.equal(isWriteResult("pr.capabilities", { ...base, ...extra }), false);
  }
});

test("rerun-all unknown outcome retains the bounded count already accepted", async () => {
  const responses: Array<Record<string, unknown>> = [];
  const server = createServer({ makeDriver: () => ({ getPullRequest: async () => { throw new Error(); }, writePullRequest: async () => { throw new PartialRerunUnknown(2); } }), write: (line, done) => { responses.push(JSON.parse(line)); done(); }, diagnostic: () => {}, exit: () => {} });
  server.handleLine(JSON.stringify({ id: 1, method: "initialize", params: { protocol: 1, driver: "fixture" } }));
  await new Promise((resolve) => setImmediate(resolve));
  server.handleLine(JSON.stringify({ id: 2, method: "pr.run_action", params: { ...key, credential, action: "rerun-all-checks", headSha: "a".repeat(40) } }));
  await new Promise((resolve) => setImmediate(resolve));
  assert.deepEqual(responses.find((frame) => frame.id === 2)?.error, { code: "result_unknown", message: "The write may have been applied", acceptedRuns: 2 });
  await server.close();
});

test("accepted rerun counts cannot leak into another action or exceed the batch limit", async () => {
  assert.throws(() => new PartialRerunUnknown(-1));
  assert.throws(() => new PartialRerunUnknown(51));
  const responses: Array<Record<string, unknown>> = [];
  const server = createServer({ makeDriver: () => ({ getPullRequest: async () => { throw new Error(); }, writePullRequest: async () => { throw new PartialRerunUnknown(2); } }), write: (line, done) => { responses.push(JSON.parse(line)); done(); }, diagnostic: () => {}, exit: () => {} });
  server.handleLine(JSON.stringify({ id: 1, method: "initialize", params: { protocol: 1, driver: "fixture" } })); await new Promise((resolve) => setImmediate(resolve));
  server.handleLine(JSON.stringify({ id: 2, method: "pr.run_action", params: { ...key, credential, action: "close" } })); await new Promise((resolve) => setImmediate(resolve));
  assert.deepEqual(responses.find((frame) => frame.id === 2)?.error, { code: "result_unknown", message: "The write may have been applied" });
  await server.close();
});
