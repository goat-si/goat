import assert from "node:assert/strict";
import { test } from "node:test";
import { dismissGitHubReview, reviewDismissScope } from "../src/drivers/github-review-writes.ts";

test("dismissal admits only an approved or changes-requested review of this PR", async () => {
  const payload = { repository: { pullRequest: { id: "PR1" } }, node: { __typename: "PullRequestReview", state: "APPROVED", pullRequest: { id: "PR1" } } };
  assert.equal(reviewDismissScope(payload), true);
  assert.equal(reviewDismissScope({ ...payload, node: { ...payload.node, state: "DISMISSED" } }), false);
  assert.equal(reviewDismissScope({ ...payload, node: { ...payload.node, state: "CHANGES_REQUESTED" } }), true);
  assert.equal(reviewDismissScope({ ...payload, node: { ...payload.node, pullRequest: { id: "PR2" } } }), false);
  let calls = 0;
  await assert.rejects(dismissGitHubReview("R1", "reason", async () => false, async () => { calls++; }));
  assert.equal(calls, 0);
  await assert.rejects(dismissGitHubReview("R1", "reason", async () => true, async () => { calls++; throw new Error("lost response"); }));
  assert.equal(calls, 1);
});
