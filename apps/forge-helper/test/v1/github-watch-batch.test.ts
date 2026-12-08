import assert from "node:assert/strict";
import { test } from "node:test";
import * as Effect from "effect/Effect";
import { buildWatchFingerprintBatch, readWatchFingerprintBatch, WATCH_BATCH_MAX } from "../../src/drivers/github-watch-batch.ts";

const keys = [
  { host: "github.com", repository: "owner/one", number: 1 },
  { host: "github.com", repository: "other/two", number: 2 },
];
const counts = (state: string, count: number) => [{ state, count }];
const row = {
  number: 1, state: "OPEN", mergeable: "MERGEABLE", mergeStateStatus: "BLOCKED", isDraft: false, headRefOid: "abc", updatedAt: "2026-12-07T00:00:00Z",
  comments: { totalCount: 3, nodes: [{ lastEditedAt: null }] }, reviews: { totalCount: 2, nodes: [] }, reviewThreads: { totalCount: 1 },
  mergeQueueRemovals: { filteredCount: 0 },
  commits: { nodes: [{ commit: { statusCheckRollup: { contexts: { checkRunCountsByState: counts("IN_PROGRESS", 2), statusContextCountsByState: [] } } } }] },
};
const one = async (item: unknown) => (await Effect.runPromise(readWatchFingerprintBatch(() => Effect.succeed({ p0: { nameWithOwner: "owner/one", pullRequest: item } }), [keys[0]!])))[0];

test("one aliased request answers every pull request and a missing alias falls back", async () => {
  let calls = 0;
  const fake = (input: ReturnType<typeof buildWatchFingerprintBatch>) => {
    calls++;
    assert.match(input.query, /p0:repository/);
    assert.match(input.query, /p1:repository/);
    assert.equal(input.query.includes("owner/one"), false);
    assert.deepEqual([input.variables.o0, input.variables.r0, input.variables.n0, input.variables.a0, input.variables.a2], ["owner", "one", 1, true, false]);
    assert.equal(input.variables.mq, true);
    return Effect.succeed({ p0: { nameWithOwner: "owner/one", pullRequest: row }, p1: null });
  };
  const result = await Effect.runPromise(readWatchFingerprintBatch(fake, keys));
  assert.equal(calls, 1);
  assert.match(result[0]!.status, /^[a-f0-9]{64}$/u);
  assert.match(result[0]!.remarks, /^[a-f0-9]{64}$/u);
  assert.equal(result[1], null);
});

test("a mismatched alias or incomplete response falls back for that PR", async () => {
  const result = await Effect.runPromise(readWatchFingerprintBatch(() => Effect.succeed({
    p0: { nameWithOwner: "owner/other", pullRequest: row },
    p1: { nameWithOwner: "other/two", pullRequest: { ...row, number: 2, reviews: null } },
  }), keys));
  assert.deepEqual(result, [null, null]);
  assert.equal(await one({ ...row, mergeQueueRemovals: undefined }), null);
  assert.equal(await one({ ...row, commits: { nodes: [] } }), null);
  assert.equal(await one({ ...row, comments: { totalCount: -1, nodes: [] } }), null);
});

test("enterprise hosts skip merge queue removals", async () => {
  const enterprise = { host: "ghe.example", repository: "owner/one", number: 1 };
  const request = buildWatchFingerprintBatch([enterprise]);
  assert.equal(request.variables.mq, false);
  const [value] = await Effect.runPromise(readWatchFingerprintBatch(() => Effect.succeed({ p0: { nameWithOwner: "owner/one", pullRequest: { ...row, mergeQueueRemovals: undefined } } }), [enterprise]));
  assert.ok(value);
});

test("batch refuses invalid identities and oversize requests", () => {
  assert.throws(() => buildWatchFingerprintBatch([]));
  assert.throws(() => buildWatchFingerprintBatch(Array(WATCH_BATCH_MAX + 1).fill(keys[0])));
  assert.throws(() => buildWatchFingerprintBatch([{ ...keys[0]!, repository: "bad/../name" }]));
  assert.throws(() => buildWatchFingerprintBatch([keys[0]!, { ...keys[1]!, host: "elsewhere" }]));
});

test("batch RPC validates bounds and is a read", async () => {
  const { isMutationMethod, isWriteMethod, parseWriteRequest, isWriteResult } = await import("../../src/pr-writes.ts");
  const credential = { provider: "github", origin: "https://github.com", account: null, sourceFingerprint: "fixture", value: "fixture" };
  const request = { cwd: "/repo", ...keys[0]!, credential, items: keys.map(({ repository, number }) => ({ repository, number })) };
  assert.equal(isWriteMethod("pr.watch_fingerprints"), true);
  assert.equal(isMutationMethod("pr.watch_fingerprints"), false);
  assert.equal(parseWriteRequest("pr.watch_fingerprints", request).input.items instanceof Array, true);
  assert.throws(() => parseWriteRequest("pr.watch_fingerprints", { ...request, items: Array(WATCH_BATCH_MAX + 1).fill(request.items[0]) }));
  const pair = { status: "a".repeat(64), remarks: "b".repeat(64), updated: "c".repeat(64) };
  assert.equal(isWriteResult("pr.watch_fingerprints", { fingerprints: [pair, null] }), true);
  assert.equal(isWriteResult("pr.watch_fingerprints", { fingerprints: ["a".repeat(64)] }), false);
  assert.equal(isWriteResult("pr.watch_fingerprints", { fingerprints: [{ ...pair, extra: "x" }] }), false);
});

test("status moves with head, mergeability and checks; remarks move with comments, reviews and edits", async () => {
  const original = await one(row);
  assert.ok(original);
  for (const changed of [
    { ...row, headRefOid: "def" },
    { ...row, mergeable: "CONFLICTING" },
    { ...row, mergeStateStatus: "BEHIND" },
    { ...row, state: "MERGED" },
    { ...row, mergeQueueRemovals: { filteredCount: 1 } },
    { ...row, commits: { nodes: [{ commit: { statusCheckRollup: { contexts: { checkRunCountsByState: [...counts("IN_PROGRESS", 1), ...counts("SUCCESS", 1)], statusContextCountsByState: [] } } } }] } },
  ]) {
    const next = await one(changed);
    assert.notEqual(next!.status, original.status, JSON.stringify(changed));
    assert.equal(next!.remarks, original.remarks);
  }
  for (const changed of [
    { ...row, comments: { totalCount: 4, nodes: [] } },
    { ...row, comments: { totalCount: 3, nodes: [{ lastEditedAt: "2026-12-07T00:00:00Z" }] } },
    { ...row, reviews: { totalCount: 3, nodes: [] } },
    { ...row, reviewThreads: { totalCount: 2 } },
  ]) {
    const next = await one(changed);
    assert.notEqual(next!.remarks, original.remarks, JSON.stringify(changed));
    assert.equal(next!.status, original.status);
  }
  // Zero counts and their order do not matter.
  const reordered = await one({ ...row, commits: { nodes: [{ commit: { statusCheckRollup: { contexts: { checkRunCountsByState: [...counts("FAILURE", 0), ...counts("IN_PROGRESS", 2)], statusContextCountsByState: null } } } }] } });
  assert.deepEqual(reordered, original);
});
