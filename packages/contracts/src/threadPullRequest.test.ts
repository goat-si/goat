import { assert, it } from "@effect/vitest";
import * as Schema from "effect/Schema";

import { ThreadPullRequestLink, ThreadPullRequestWatch } from "./threadPullRequest.ts";

const decodeLinks = Schema.decodeUnknownSync(Schema.Array(ThreadPullRequestLink));
const decodeWatch = Schema.decodeSync(ThreadPullRequestWatch);

const savedWatch = {
  startedAt: "2026-01-01T00:00:00.000Z",
  headSha: "abc123",
  failedChecks: [],
  passed: true,
  remarksThrough: "2026-01-01T00:00:00.000Z",
  remarkIds: [],
  conflicting: false,
  wakes: 0,
};
// A peer built from dev before merge queue removals: the same watch minus that one field.
const { mergeQueueRemovalId: _addedField, ...watchFieldsBeforeRemovals } =
  ThreadPullRequestWatch.fields;
const decodeWatchWithPeerBeforeRemovals = Schema.decodeUnknownSync(
  Schema.Struct(watchFieldsBeforeRemovals),
);

it("distinguishes an unread removal from an empty read across peer versions", () => {
  assert.isFalse(Object.hasOwn(decodeWatch(savedWatch), "mergeQueueRemovalId"));
  for (const mergeQueueRemovalId of ["RMQE_1", null]) {
    const saved = { ...savedWatch, mergeQueueRemovalId };
    assert.strictEqual(decodeWatch(saved).mergeQueueRemovalId, mergeQueueRemovalId);
    assert.isFalse(Object.hasOwn(decodeWatchWithPeerBeforeRemovals(saved), "mergeQueueRemovalId"));
  }
  assert.throws(() => decodeWatch({ ...savedWatch, mergeQueueRemovalId: " " }));
});

it("decodes a watch saved before passed checks were recorded", () => {
  const [link] = decodeLinks([
    {
      host: "github.com",
      repository: "goat-si/goat",
      number: 42,
      url: "https://github.com/goat-si/goat/pull/42",
      source: "agent",
      linkedAt: "2026-01-01T00:00:00.000Z",
      snapshot: null,
      stack: null,
      watch: savedWatch,
    },
  ]);
  assert.deepStrictEqual(link?.watch?.passedChecks, []);
});
