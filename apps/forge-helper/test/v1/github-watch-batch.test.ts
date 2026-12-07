import assert from "node:assert/strict";
import { test } from "node:test";
import * as Effect from "effect/Effect";
import { buildWatchFingerprintBatch, readWatchFingerprintBatch, WATCH_BATCH_MAX } from "../../src/drivers/github-watch-batch.ts";

const keys = [
  { host: "github.com", repository: "owner/one", number: 1 },
  { host: "github.com", repository: "other/two", number: 2 },
];
const row = { number: 1, updatedAt: "2026-12-08T00:00:00Z", headRefOid: "abc", state: "OPEN", mergeable: "MERGEABLE", isDraft: false, reviewDecision: null, comments: { totalCount: 3 }, reviews: { totalCount: 2 }, reviewThreads: { totalCount: 1 }, commits: { nodes: [{ commit: { statusCheckRollup: { state: "PENDING" } } }] } };

test("batch query uses aliases and variables and preserves missing PRs as fallback", async () => {
  let calls = 0;
  const fake = (input: ReturnType<typeof buildWatchFingerprintBatch>) => {
    calls++;
    assert.match(input.query, /p0:repository/);
    assert.match(input.query, /p1:repository/);
    assert.equal(input.query.includes("owner/one"), false);
    assert.deepEqual([input.variables.o0, input.variables.r0, input.variables.n0], ["owner", "one", 1]);
    return Effect.succeed({ p0: { nameWithOwner: "owner/one", pullRequest: row }, p1: null });
  };
  const result = await Effect.runPromise(readWatchFingerprintBatch(fake, keys));
  assert.equal(calls, 1);
  assert.equal(typeof result[0], "string");
  assert.equal(result[1], null);
});

test("a mismatched alias or incomplete response falls back for that PR", async () => {
  const result = await Effect.runPromise(readWatchFingerprintBatch(() => Effect.succeed({
    p0: { nameWithOwner: "owner/other", pullRequest: row },
    p1: { nameWithOwner: "other/two", pullRequest: { ...row, number: 2, reviews: null } },
  }), keys));
  assert.deepEqual(result, [null, null]);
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
  assert.equal(isWriteResult("pr.watch_fingerprints", { fingerprints: ["a".repeat(64), null] }), true);
});

test("fingerprint changes when head, activity counts or check rollup change", async () => {
  const read = (item: unknown) => Effect.runPromise(readWatchFingerprintBatch(() => Effect.succeed({ p0: { nameWithOwner: "owner/one", pullRequest: item } }), [keys[0]!]));
  const original = (await read(row))[0];
  assert.ok(original);
  for (const changed of [
    { ...row, headRefOid: "def" },
    { ...row, comments: { totalCount: 4 } },
    { ...row, reviews: { totalCount: 3 } },
    { ...row, reviewThreads: { totalCount: 2 } },
    { ...row, commits: { nodes: [{ commit: { statusCheckRollup: { state: "FAILURE" } } }] } },
  ]) assert.notEqual((await read(changed))[0], original);
});
