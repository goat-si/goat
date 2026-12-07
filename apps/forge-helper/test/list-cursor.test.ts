import assert from "node:assert/strict";
import { test } from "node:test";
import { excludeSeenAtBoundary, listCursorAt, listScopeHash } from "../src/list-cursor.ts";
import type { PullRequestListKey } from "../src/protocol.ts";
import type { PullRequestSummary } from "@goat2/contracts-rs";

test("cursor scope separates author and draft filters", () => {
  const scope = { scopeId: "test", state: "all", involvement: "all" } as const;
  assert.notEqual(listScopeHash(scope), listScopeHash({ ...scope, author: "alice" } as typeof scope));
  assert.notEqual(listScopeHash(scope), listScopeHash({ ...scope, draft: false } as typeof scope));
});

test("cursor scope separates review, checks and label filters", () => {
  const scope = { scopeId: "test", state: "all", involvement: "all" } as const;
  assert.notEqual(listScopeHash(scope), listScopeHash({ ...scope, review: "approved" } as typeof scope));
  assert.notEqual(listScopeHash(scope), listScopeHash({ ...scope, checks: "passing" } as typeof scope));
  assert.notEqual(listScopeHash({ ...scope, checks: "passing" } as typeof scope), listScopeHash({ ...scope, checks: "pending" } as typeof scope));
  assert.notEqual(listScopeHash(scope), listScopeHash({ ...scope, labels: ["needs review"] } as typeof scope));
  assert.notEqual(listScopeHash({ ...scope, labels: ["bug", "needs review"] } as typeof scope), listScopeHash({ ...scope, labels: ["bug", "other"] } as typeof scope));
});

test("cursor scope separates repository involvement values", () => {
  const scope = { scopeId: "test", state: "all", involvement: "all" } as const;
  assert.notEqual(listScopeHash(scope), listScopeHash({ ...scope, involvement: "assigned" }));
  assert.notEqual(listScopeHash({ ...scope, involvement: "assigned" }), listScopeHash({ ...scope, involvement: "mentions" }));
});

test("inclusive boundary excludes previously delivered rows and advances over fetched ties", () => {
  const at = "2026-12-01T00:00:00Z";
  const base = { cwd: "/repo", host: "github.com", repository: "a/b", scopeId: "scope", state: "all", involvement: "all", limit: 2 } as const;
  const key: PullRequestListKey = { ...base, cursor: { updatedBefore: at, delivered: 1, seenAt: [1], scopeHash: listScopeHash(base) } };
  const row = (number: number): PullRequestSummary => ({ host: base.host, repository: base.repository, number, title: `${number}`, url: `https://github.com/a/b/pull/${number}`, state: "open", headBranch: "feature", baseBranch: "main", isDraft: false, updatedAt: at, syncedAt: at });
  const fetched = [row(1), row(2), row(2), row(3)];
  const delivered = excludeSeenAtBoundary(key.cursor, fetched);
  assert.deepEqual(delivered.map((item) => item.number), [2, 3]);
  const next = listCursorAt(key, fetched, delivered.length);
  assert.deepEqual(next.seenAt, [1, 2, 3]);
  assert.equal(next.delivered, 3);
});

test("cursor uses the oldest timestamp and rejects missing boundaries", () => {
  const base = { cwd: "/repo", host: "github.com", repository: "a/b", scopeId: "scope", state: "all", involvement: "all", limit: 2 } as const;
  const row = (number: number, updatedAt: string | null): PullRequestSummary => ({ host: base.host, repository: base.repository, number, title: `${number}`, url: `https://github.com/a/b/pull/${number}`, state: "open", headBranch: "feature", baseBranch: "main", isDraft: false, updatedAt, syncedAt: "2026-12-01T00:00:00Z" });
  const older = "2026-11-01T00:00:00Z";
  assert.equal(listCursorAt(base, [row(1, "2026-12-01T00:00:00Z"), row(2, older)], 2).updatedBefore, older);
  assert.throws(() => listCursorAt(base, [], 0), { code: "payload_too_large" });
  assert.throws(() => listCursorAt(base, [row(1, null)], 1), { code: "payload_too_large" });
});
