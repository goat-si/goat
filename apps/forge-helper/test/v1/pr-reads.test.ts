import assert from "node:assert/strict";
import { test } from "node:test";
import * as Effect from "effect/Effect";
import type { PullRequestProviderApi } from "../../../../packages/v1/source-control-core/src/server/PullRequestProvider.ts";
import { prReaders } from "../../src/drivers/pr-reads.ts";
import type { CredentialSnapshot } from "../../src/protocol.ts";

const sha = "a".repeat(40);
const key = { cwd: "/repo", host: "example.test", repository: "owner/repo", number: 1 };
const credential = { provider: "github", origin: "https://example.test", account: null, sourceFingerprint: "fixture", value: "fixture-secret" } as CredentialSnapshot;
const signal = new AbortController().signal;

test("checkout reports unsupported provider head refs explicitly", async () => {
  const api = {} as PullRequestProviderApi;
  const readers = prReaders(api, () => { throw new Error("provider must not be called"); });
  for (const provider of ["bitbucket", "gitcafe", "cursor-origin"]) {
    await assert.rejects(readers.checkout(key, { ...credential, provider }, signal), { code: "checkout_unsupported" });
  }
});

test("provider PR reads scope commits and file contents to the requested change", async () => {
  const seen: string[] = [];
  const api = {
    capabilities: { diff: true, withheldFileDiff: true },
    getChangeRequestActivity: () => Effect.succeed({ comments: [], commentCount: 0, commentsTruncated: false, reviewThreads: [], commits: [{ oid: sha, messageHeadline: "title", committedDate: "date" }] }),
    getDiff: (input: { commit?: string }) => { seen.push(input.commit ?? "head"); return Effect.succeed({ patch: "", truncated: false, nextCursor: null }); },
    getDiffFilePaths: () => Effect.succeed({ files: [{ oldPath: "a", newPath: "a" }], nextCursor: null }),
    getDiffFileContents: () => Effect.succeed({ oldContents: "old", newContents: "new" }),
  } as unknown as PullRequestProviderApi;
  const readers = prReaders(api, (effect) => Effect.runPromise(effect));
  assert.equal((await readers.timeline(key, credential, signal)).commits[0]?.oid, sha);
  assert.equal((await readers.diff({ ...key, commit: sha.slice(0, 8) }, credential, signal)).patch, "");
  assert.deepEqual(seen, [sha]);
  await assert.rejects(readers.diff({ ...key, commit: "b".repeat(8) }, credential, signal), { code: "not_found" });
  assert.equal((await readers.contents({ ...key, changeType: "change", oldPath: "a", newPath: "a" }, credential, signal)).newContents, "new");
  await assert.rejects(readers.contents({ ...key, changeType: "change", oldPath: "secret", newPath: "secret" }, credential, signal), { code: "not_found" });
});

test("timeline completes paginated overview thread tails", async () => {
  const comment = (id: string) => ({ id, author: null, body: id, createdAt: "date", url: null });
  const overview = { id: "overview", path: null, line: null, side: "right", isResolved: false, isOutdated: false, comments: [comment("first")], commentCount: 2, nextCommentsCursor: "cursor" } as const;
  const api = {
    getChangeRequestActivity: () => Effect.succeed({ comments: [], commentCount: 2, commentsTruncated: false, reviewThreads: [], overviewThreads: [overview], commits: [] }),
    getReviewThreadComments: (input: { threadId: string; cursor: string }) => {
      assert.equal(input.threadId, "overview"); assert.equal(input.cursor, "cursor");
      return Effect.succeed({ comments: [comment("second")], nextCursor: null });
    },
  } as unknown as PullRequestProviderApi;
  const timeline = await prReaders(api, (effect) => Effect.runPromise(effect)).timeline(key, credential, signal);
  assert.deepEqual(timeline.overviewThreads?.[0]?.comments.map((item) => item.id), ["first", "second"]);
  assert.equal(timeline.overviewThreads?.[0]?.nextCommentsCursor, undefined);
});

test("overview tails refuse repeated cursors and incomplete pages", async () => {
  const overview = { id: "overview", path: null, line: null, side: "right", isResolved: false, isOutdated: false, comments: [], commentCount: 2, nextCommentsCursor: "cursor" };
  for (const [nextCursor, code] of [["cursor", "payload_too_large"], [null, "transport"]] as const) {
    const api = { getChangeRequestActivity: () => Effect.succeed({ comments: [], commentCount: 2, commentsTruncated: false, reviewThreads: [], overviewThreads: [overview], commits: [] }),
      getReviewThreadComments: () => Effect.succeed({ comments: [], nextCursor }) } as unknown as PullRequestProviderApi;
    await assert.rejects(prReaders(api, (effect) => Effect.runPromise(effect)).timeline(key, credential, signal), { code });
  }
});
