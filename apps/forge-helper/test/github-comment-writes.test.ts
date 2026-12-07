import assert from "node:assert/strict";
import { test } from "node:test";
import { commentDeleteScope, deleteGitHubComment } from "../src/drivers/github-comment-writes.ts";

test("scope binds node kind, PR and the authenticated author's login", () => {
  const payload = { viewer: { login: "Alice" }, repository: { pullRequest: { id: "PR1" } }, node: { __typename: "IssueComment", author: { login: "alice" }, issuePullRequest: { id: "PR1" } } };
  assert.deepEqual(commentDeleteScope(payload, "issue-comment"), { belongs: true, authored: true });
  assert.deepEqual(commentDeleteScope(payload, "review-comment"), { belongs: false, authored: true });
  assert.deepEqual(commentDeleteScope({ ...payload, node: { __typename: "PullRequestReviewComment", author: { login: "alice" }, reviewPullRequest: { id: "PR1" } } }, "review-comment"), { belongs: true, authored: true });
  assert.deepEqual(commentDeleteScope({ ...payload, node: { __typename: "PullRequestReviewComment", author: { login: "alice" }, issuePullRequest: { id: "PR1" } } }, "review-comment"), { belongs: false, authored: true });
  assert.deepEqual(commentDeleteScope({ ...payload, viewer: { login: "bob" } }, "issue-comment"), { belongs: true, authored: false });
  assert.deepEqual(commentDeleteScope({ ...payload, repository: { pullRequest: { id: "PR2" } } }, "issue-comment"), { belongs: false, authored: true });
  assert.deepEqual(commentDeleteScope({ viewer: null, repository: null, node: null }, "issue-comment"), { belongs: false, authored: false });
});

test("delete checks PR scope and ownership before invoking either GitHub mutation", async () => {
  for (const kind of ["issue-comment", "review-comment"] as const) {
    const calls: unknown[] = [];
    const send = async (commentKind: string, id: string) => { calls.push({ commentKind, id }); };
    await assert.rejects(deleteGitHubComment({ id: "C1", kind }, async () => ({ belongs: false, authored: true }), send));
    await assert.rejects(deleteGitHubComment({ id: "C1", kind }, async () => ({ belongs: true, authored: false }), send));
    assert.equal(calls.length, 0);
    await deleteGitHubComment({ id: "C1", kind }, async () => ({ belongs: true, authored: true }), send);
    assert.equal(calls.length, 1);
    assert.deepEqual(calls[0], { commentKind: kind, id: "C1" });
  }
});

test("delete does not retry an uncertain transport failure", async () => {
  let calls = 0;
  await assert.rejects(deleteGitHubComment({ id: "C1", kind: "issue-comment" }, async () => ({ belongs: true, authored: true }), async () => { calls++; throw new Error("lost response"); }));
  assert.equal(calls, 1);
});
