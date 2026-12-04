import assert from "node:assert/strict";
import { test } from "node:test";
import * as Effect from "effect/Effect";
import type { PullRequestProviderApi } from "../../v1/packages/source-control-core/src/server/PullRequestProvider.ts";
import { prReaders } from "../../src/drivers/pr-reads.ts";
import type { CredentialSnapshot } from "../../src/protocol.ts";

const sha = "a".repeat(40);
const key = { cwd: "/repo", host: "example.test", repository: "owner/repo", number: 1 };
const credential = { provider: "github", origin: "https://example.test", account: null, sourceFingerprint: "fixture", value: "fixture-secret" } as CredentialSnapshot;
const signal = new AbortController().signal;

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
