import assert from "node:assert/strict";
import { test } from "node:test";
import * as Effect from "effect/Effect";
import { changeMergeQueue, parseMergeQueueResponse, queueMutationSucceeded } from "../src/drivers/github-merge-queue.ts";
import { parseWriteRequest } from "../src/pr-writes.ts";

test("enqueue uses the PR identity and exact expected head; stale state refuses", async () => {
  const head = "a".repeat(40);
  const calls: unknown[] = [];
  const read = () => Effect.succeed({ id: "PR_1", headSha: head, queueEnabled: true, autoMergeAllowed: false, queued: false });
  const write = (input: unknown) => { calls.push(input); return Effect.succeed(undefined); };
  await Effect.runPromise(changeMergeQueue(read, write, { action: "enqueue", headSha: head }));
  assert.deepEqual(calls, [{ action: "enqueue", pullRequestId: "PR_1", expectedHeadOid: head }]);
  await assert.rejects(Effect.runPromise(changeMergeQueue(read, write, { action: "enqueue", headSha: "b".repeat(40) })));
  assert.equal(calls.length, 1);
});

test("queue responses must carry the PR identity, head, repository policy, and entry state", () => {
  const response = { repository: { autoMergeAllowed: false, pullRequest: { id: "PR_1", headRefOid: "a".repeat(40), isMergeQueueEnabled: true, mergeQueueEntry: { state: "QUEUED" } } } };
  assert.deepEqual(parseMergeQueueResponse(response), { id: "PR_1", headSha: "a".repeat(40), queueEnabled: true, autoMergeAllowed: false, queued: true, entryState: "QUEUED" });
  assert.equal(parseMergeQueueResponse({ repository: { ...response.repository, pullRequest: { ...response.repository.pullRequest, mergeQueueEntry: {} } } }), null);
  assert.equal(queueMutationSucceeded({ enqueuePullRequest: { mergeQueueEntry: { id: "entry" } } }, "enqueuePullRequest"), true);
  assert.equal(queueMutationSucceeded({ enqueuePullRequest: null }, "enqueuePullRequest"), false);
});

test("dequeue requires a queued PR and never retries an uncertain mutation", async () => {
  const head = "a".repeat(40);
  let writes = 0;
  const read = () => Effect.succeed({ id: "PR_1", headSha: head, queueEnabled: true, autoMergeAllowed: false, queued: true });
  const write = () => { writes++; return Effect.fail("unknown"); };
  await assert.rejects(Effect.runPromise(changeMergeQueue(read, write, { action: "dequeue", headSha: head })));
  assert.equal(writes, 1);
});

test("enqueue refuses disabled queues, enabled repository auto-merge, and already queued PRs", async () => {
  const headSha = "a".repeat(40);
  let writes = 0;
  const base = { id: "PR_1", headSha, queueEnabled: true, autoMergeAllowed: false, queued: false };
  for (const state of [{ ...base, queueEnabled: false }, { ...base, autoMergeAllowed: true }, { ...base, queued: true }]) {
    await assert.rejects(Effect.runPromise(changeMergeQueue(() => Effect.succeed(state), () => { writes++; return Effect.succeed(undefined); }, { action: "enqueue", headSha })));
  }
  assert.equal(writes, 0);
});

test("queue writes require only an action and the shown head", () => {
  const key = { cwd: "/repo", host: "github.com", repository: "owner/repo", number: 7,
    credential: { provider: "github", origin: "https://github.com", account: null, sourceFingerprint: "fixture", value: "fixture-secret" } };
  const headSha = "a".repeat(40);
  for (const action of ["enqueue-merge-queue", "dequeue-merge-queue"]) {
    assert.equal(parseWriteRequest("pr.run_action", { ...key, action, headSha }).input.headSha, headSha);
    assert.throws(() => parseWriteRequest("pr.run_action", { ...key, action }), { code: "bad_request" });
    assert.throws(() => parseWriteRequest("pr.run_action", { ...key, action, headSha, mergeMethod: "merge" }), { code: "bad_request" });
  }
});
