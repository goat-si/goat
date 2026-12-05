import assert from "node:assert/strict";
import { test } from "node:test";
import * as Effect from "effect/Effect";
import { runProviderWrite } from "../src/drivers/provider-writes.ts";

test("provider comment uses the requested identity exactly once", async () => {
  let calls = 0;
  const key = { cwd: "/repo", host: "example.test", repository: "org/repo", number: 7 };
  const provider = { comment: (input: unknown) => { calls++; assert.deepEqual(input, { ...key, body: "hello" }); return Effect.void; } };
  const result = await runProviderWrite(provider as never, "pr.comment", key, { body: "hello" }, (effect) => Effect.runPromise(effect as Effect.Effect<unknown>) as never, () => {});
  assert.deepEqual(result, {});
  assert.equal(calls, 1);
});

test("repository-wide comment IDs must belong to the requested PR before a write", async () => {
  let calls = 0;
  const key = { cwd: "/repo", host: "example.test", repository: "org/repo", number: 7 };
  const provider = { kind: "forgejo", getChangeRequestActivity: () => Effect.succeed({ comments: [], reviewThreads: [] }),
    updateComment: () => { calls++; return Effect.void; } };
  await assert.rejects(runProviderWrite(provider as never, "pr.update_comment", key, { commentId: "99", kind: "issue-comment", body: "hello" }, (effect) => Effect.runPromise(effect as Effect.Effect<unknown>) as never, () => {}));
  assert.equal(calls, 0);
  const allowed = { ...provider, getChangeRequestActivity: () => Effect.succeed({ comments: [{ id: "99" }], reviewThreads: [] }) };
  await runProviderWrite(allowed as never, "pr.update_comment", key, { commentId: "99", kind: "issue-comment", body: "hello" }, (effect) => Effect.runPromise(effect as Effect.Effect<unknown>) as never, () => {});
  assert.equal(calls, 1);
});

test("capability reads preserve reported GitHub and GitLab metadata", async () => {
  const key = { cwd: "/repo", host: "example.test", repository: "org/repo", number: 7 };
  for (const kind of ["github", "gitlab"]) {
    const provider = { kind, capabilities: {}, getViewerPermissions: () => Effect.succeed({ actions: [], comment: false, resolve: false, verdicts: [], requestReviewers: false }),
      getChangeRequest: () => Effect.succeed({ url: `https://example.test/org/repo/pull/7`, autoMergeEnabled: true, autoMergeMethod: "squash", workflowApprovalsRequired: 0 }),
      getRoutingIdentity: () => Effect.succeed({ accountId: "42", viewer: "alice" }) };
    const result = await runProviderWrite(provider as never, "pr.capabilities", key, {}, (effect) => Effect.runPromise(effect as Effect.Effect<unknown>) as never, () => {});
    assert.deepEqual({ accountId: (result as Record<string, unknown>).accountId, autoMergeEnabled: (result as Record<string, unknown>).autoMergeEnabled, autoMergeMethod: (result as Record<string, unknown>).autoMergeMethod, workflowApprovalsRequired: (result as Record<string, unknown>).workflowApprovalsRequired }, { accountId: "42", autoMergeEnabled: true, autoMergeMethod: "squash", workflowApprovalsRequired: 0 });
  }
});
