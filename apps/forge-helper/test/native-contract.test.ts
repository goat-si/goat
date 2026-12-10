// Register the same lifted v1 aliases used by the helper's other node:test suites.
import "./support/v1Hooks.ts";
import assert from "node:assert/strict";
import { mkdir, readFile, readdir, writeFile } from "node:fs/promises";
import { test } from "node:test";
import { fileURLToPath } from "node:url";
import { createServer } from "../src/server.ts";
import { createV1Driver, parseV1Settings } from "../src/drivers/registry.ts";
import { listScopeHash } from "../src/list-cursor.ts";

const token = "fixture-canary";
const root = new URL("../../../crates/goat2-host-forge/tests/fixtures/forge-contract/", import.meta.url);
const origin = "https://forgejo.example";
const pull = {
  number: 7, title: "Example", body: "Body", html_url: `${origin}/acme/web/pulls/7`,
  user: { login: "author" }, state: "open", merged: false,
  head: { ref: "feature", sha: "head", repo: { full_name: "acme/web" } },
  base: { ref: "main", sha: "base", repo: { full_name: "acme/web" } },
  created_at: "2026-01-01T00:00:00Z", updated_at: "2026-01-01T00:00:00Z",
  closed_at: null, merged_at: null, labels: [],
};
const cafePull = {
  id: "pr_one", number: 7, title: "Change", state: "open", draft: false,
  sourceBranch: "feature", targetBranch: "main", headOid: null, observedBaseOid: null,
  mergeRoute: "provider", author: { kind: "local", actorId: "act_one", handle: "alice", displayName: null, avatarUrl: null },
  createdAt: "2026-01-01T00:00:00Z", updatedAt: "2026-01-01T00:00:00Z", version: 4,
  description: "Body", closedAt: null, mergedAt: null, sourceRepo: null,
  capabilities: { comment: true, review: true, merge: true, edit: true, moderate: true },
};
const originPull = { number: 7, title: "Change", state: "open", body: "Body",
  webUrl: "https://cursor.com/codebase/acme/web/pull/7",
  head: { ref: "feature", sha: "head" }, base: { ref: "main", sha: "base" },
  author: { user: { handle: "alice" } }, updatedAt: "2026-01-01T00:00:00Z" };
const forgejoDetail = [{ json: pull }, { json: { full_name: "acme/web", permissions: { push: true, admin: false } } },
  { json: { login: "me" } }, { json: [] }, { json: {} }];
const forgejoActivity = [{ json: [] }, { json: [] }, { json: [] }, { json: [] }, { json: { login: "me" } }];
const cafeDetail = [{ json: cafePull }, { json: { merge: { conflicts: "none", fastForward: null, strategies: [] }, checks: { pending: 0, failing: 0, total: 0 } } },
  { json: { items: [], next: null } }, { json: { items: [], next: null } }];
const cafeActivity = [{ json: cafePull }, { json: { items: [], next: null } }, { json: { items: [], next: null } }, { json: { items: [], next: null } }];
const originNoHead = { ...originPull, head: { ref: "feature", sha: null } };
const originDetail = [{ json: originNoHead }, { json: { name: "web" } }];
const originActivity = [{ json: { comments: [] } }, { json: { reviews: [] } }, { json: { commits: [] } }, { json: originNoHead }];
const originComment = { id: "comment_1", body: "Hello", createdAt: "2026-01-01T00:00:00Z", thread: { id: "thread_1", path: "a.txt", side: "right", endLine: 1 } };
const originActivityWithComment = [{ json: { comments: [originComment] } }, ...originActivity.slice(1)];
const forgejoActivityWithComment = [{ json: [{ id: 42, body: "Hello", user: { login: "alice" }, created_at: "2026-01-01T00:00:00Z" }] }, ...forgejoActivity.slice(1)];
const diff = "diff --git a/a.txt b/a.txt\n--- a/a.txt\n+++ b/a.txt\n@@ -1 +1 @@\n-old\n+new\n";
const commitSha = "0123456789abcdef0123456789abcdef01234567";
const cafeWithHead = { ...cafePull, headOid: commitSha, observedBaseOid: "89abcdef0123456789abcdef0123456789abcdef" };
const cafeSnapshot = { version: 4, headOid: commitSha, comparisonBaseOid: "89abcdef0123456789abcdef0123456789abcdef" };
type Answer = { status?: number; json?: unknown; body?: string; headers?: Record<string, string> };
type Scenario = { name: string; method: string; provider?: "gitcafe" | "cursor-origin"; extra?: Record<string, unknown>; answers: Answer[]; error?: string; list?: boolean; fixedRandom?: boolean; status?: boolean };
const scenarios: Scenario[] = [
  { name: "pr-get-success", method: "pr.get", answers: [{ json: pull }] },
  { name: "forge-providers-success", method: "forge.providers", status: true, answers: [{ json: { login: "me" } }] },
  { name: "pr-get-404", method: "pr.get", error: "not_found", answers: [{ status: 404, body: "missing" }] },
  { name: "pr-get-401", method: "pr.get", error: "unavailable", answers: [{ status: 401, body: "unauthorized" }] },
  { name: "pr-get-429", method: "pr.get", error: "rate_limited", answers: [{ status: 429, headers: { "retry-after": "60" }, body: "limited" }] },
  { name: "pr-get-500", method: "pr.get", error: "transport", answers: [{ status: 500, body: "error" }] },
  { name: "pr-get-malformed", method: "pr.get", error: "transport", answers: [{ body: "{broken" }] },
  { name: "redirect-pr-get", method: "pr.get", answers: [{ status: 302, headers: { location: "/renamed" } }, { json: pull }] },
  { name: "pr-diff-success", method: "pr.diff", answers: [{ body: diff }] },
  { name: "pr-diff-commit", method: "pr.diff", extra: { commit: "0123456789ab" }, answers: [
    { json: [] }, { json: [] }, { json: [{ sha: commitSha, author: null, commit: { message: "Change", committer: { date: "2026-01-01T00:00:00Z" } }, parents: [] }] },
    { json: [] }, { json: { login: "me" } }, { json: [] }, { body: diff },
  ] },
  { name: "pr-diff-file-contents-success", method: "pr.diff_file_contents", extra: { changeType: "change", oldPath: "a.txt", newPath: "a.txt" }, answers: [
    { body: diff }, { json: pull }, { json: { content: "b2xkCg==", encoding: "base64" } }, { json: { content: "bmV3Cg==", encoding: "base64" } },
  ] },
  { name: "pr-detail-success", method: "pr.detail", answers: forgejoDetail },
  { name: "pr-checkout-info-success", method: "pr.checkout_info", answers: forgejoDetail },
  { name: "pr-timeline-empty", method: "pr.timeline", answers: forgejoActivity },
  { name: "pr-update-comment-outside-pr", method: "pr.update_comment", extra: { commentId: "999", kind: "issue-comment", body: "Changed" }, error: "write_precondition", answers: forgejoActivity },
  { name: "pr-update-comment-success", method: "pr.update_comment", extra: { commentId: "42", kind: "issue-comment", body: "Changed" }, answers: [...forgejoActivityWithComment, { json: [] }, { json: {} }] },
  { name: "pr-merge-hold-success", method: "pr.merge_hold", answers: forgejoDetail },
  { name: "pr-routing-identity-unavailable", method: "pr.routing_identity", error: "unavailable", answers: [] },
  { name: "pr-capabilities-success", method: "pr.capabilities", answers: [
    { json: { full_name: "acme/web", permissions: { push: true, admin: false } } }, { json: pull }, { json: { login: "me" } }, ...forgejoDetail,
  ] },
  { name: "pr-reviewer-candidates-success", method: "pr.reviewer_candidates", answers: [{ json: pull }, { json: [{ login: "alice" }] }] },
  { name: "pr-label-candidates-success", method: "pr.label_candidates", answers: [{ json: pull }, { json: [] }] },
  { name: "pr-set-labels-success", method: "pr.set_labels", extra: { labels: ["bug"], applied: true }, answers: [{ json: [{ id: 1, name: "bug" }] }, { json: [] }, { json: {} }] },
  { name: "pr-set-reaction-success", method: "pr.set_reaction", extra: { content: "heart", reacted: true }, answers: [{ json: {} }] },
  { name: "pr-reply-thread-unavailable", method: "pr.reply_thread", extra: { threadId: "1", body: "Reply" }, error: "result_unknown", answers: [] },
  { name: "pr-set-thread-resolution-unavailable", method: "pr.set_thread_resolution", extra: { threadId: "1", resolved: true }, error: "result_unknown", answers: [] },
  { name: "pr-run-action-close", method: "pr.run_action", extra: { action: "close" }, answers: [{ json: { ...pull, state: "closed" } }] },
  { name: "pr-run-action-reopen", method: "pr.run_action", extra: { action: "reopen" }, answers: [{ json: pull }] },
  { name: "pr-run-action-merge", method: "pr.run_action", extra: { action: "merge", mergeMethod: "squash" }, answers: [{ json: { full_name: "acme/web" } }, { json: {} }] },
  { name: "pr-run-action-update-branch", method: "pr.run_action", extra: { action: "update-branch", updateMethod: "merge" }, answers: [{ json: {} }] },
  { name: "pr-comment-success", method: "pr.comment", extra: { body: "Hello" }, answers: [{ json: {} }] },
  { name: "pr-comment-500", method: "pr.comment", extra: { body: "Hello" }, error: "result_unknown", answers: [{ status: 500, body: "error" }] },
  { name: "pr-update-success", method: "pr.update", extra: { title: "Updated" }, answers: [{ json: {} }] },
  { name: "pr-request-reviewers-success", method: "pr.request_reviewers", extra: { reviewers: [{ id: "alice", kind: "user" }], requested: true }, answers: [{ json: {} }] },
  { name: "pr-submit-review-success", method: "pr.submit_review", extra: { verdict: "approve", body: "Looks good", comments: [] }, answers: [{ json: pull }, { json: {} }] },
  { name: "pr-set-file-viewed-unavailable", method: "pr.set_file_viewed", extra: { path: "a.txt", viewed: true }, error: "result_unknown", answers: [] },
  { name: "pr-list-all", method: "pr.list", list: true, answers: [{ json: [pull] }, { json: [] }] },
  { name: "pr-list-authored", method: "pr.list", list: true, extra: { involvement: "authored" }, answers: [{ json: { login: "me" } }, { json: [pull] }, { json: [] }] },
  { name: "pr-list-cursor", method: "pr.list", list: true, extra: { limit: 1, cursor: { delivered: 1,
    updatedBefore: "2026-01-01T00:00:00.000Z", seenAt: [7], scopeHash: listScopeHash({ scopeId: "fixture-scope", state: "open", involvement: "all" }) } },
  answers: [{ json: [pull] }, { json: [{ ...pull, number: 8, html_url: `${origin}/acme/web/pulls/8` }] }] },
  { name: "pr-list-head", method: "pr.list", list: true, extra: { query: "head:feature" }, answers: [{ json: [pull] }] },
  { name: "pr-list-head-fallback", method: "pr.list", list: true, extra: { query: "head:feature" }, answers: [{ json: [{ ...pull, head: { ...pull.head, ref: "other" } }] }, { json: [pull] }] },
  { provider: "gitcafe", name: "pr-get-success", method: "pr.get", answers: [{ json: cafePull }] },
  { provider: "gitcafe", name: "forge-providers-success", method: "forge.providers", status: true, answers: [{ json: { actorId: "actor_1", handle: "me" } }] },
  { provider: "gitcafe", name: "pr-get-404", method: "pr.get", error: "not_found", answers: [{ status: 404, body: "missing" }] },
  { provider: "gitcafe", name: "pr-get-401", method: "pr.get", error: "unavailable", answers: [{ status: 401, body: "unauthorized" }] },
  { provider: "gitcafe", name: "pr-get-429", method: "pr.get", error: "rate_limited", answers: [{ status: 429, headers: { "retry-after": "60" }, body: "limited" }] },
  { provider: "gitcafe", name: "pr-get-500", method: "pr.get", error: "transport", answers: [{ status: 500, body: "error" }] },
  { provider: "gitcafe", name: "pr-get-malformed", method: "pr.get", error: "transport", answers: [{ body: "{broken" }] },
  { provider: "gitcafe", name: "redirect-pr-get", method: "pr.get", answers: [{ status: 302, headers: { location: "/renamed" } }, { json: cafePull }] },
  { provider: "gitcafe", name: "pr-set-file-viewed-unavailable", method: "pr.set_file_viewed", extra: { path: "a.txt", viewed: true }, error: "result_unknown", answers: [] },
  { provider: "gitcafe", name: "pr-comment-success", method: "pr.comment", extra: { body: "Hello" }, answers: [{ json: { id: "comment_1" } }] },
  { provider: "gitcafe", name: "pr-comment-500", method: "pr.comment", extra: { body: "Hello" }, error: "result_unknown", answers: [{ status: 500, body: "error" }] },
  { provider: "gitcafe", name: "pr-detail-success", method: "pr.detail", answers: cafeDetail },
  { provider: "gitcafe", name: "pr-merge-hold-success", method: "pr.merge_hold", answers: cafeDetail },
  { provider: "gitcafe", name: "pr-checkout-info-unsupported", method: "pr.checkout_info", error: "checkout_unsupported", answers: [] },
  { provider: "gitcafe", name: "pr-timeline-empty", method: "pr.timeline", answers: cafeActivity },
  { provider: "gitcafe", name: "pr-diff-empty", method: "pr.diff", answers: [{ json: cafePull }, { json: { version: 4, headOid: "0123456789abcdef0123456789abcdef01234567", comparisonBaseOid: "89abcdef0123456789abcdef0123456789abcdef", items: [], next: null } }] },
  { provider: "gitcafe", name: "pr-diff-commit-unsupported", method: "pr.diff", extra: { commit: "0123456789ab" }, error: "transport", answers: [
    { json: cafeWithHead }, { json: { items: [], next: null } }, { json: { items: [], next: null } },
    { json: { items: [{ oid: commitSha, summary: "Change", time: 1767225600 }], truncated: false, next: null, headOid: commitSha } }, { json: { items: [], next: null } },
  ] },
  { provider: "gitcafe", name: "pr-diff-file-contents-success", method: "pr.diff_file_contents", extra: { changeType: "change", oldPath: "a.txt", newPath: "a.txt" }, answers: [
    { json: cafeWithHead }, { json: { ...cafeSnapshot, items: [{ path: "a.txt", status: "modified" }], next: null } },
    { json: cafeWithHead }, { json: cafeSnapshot },
    { json: { commit: cafeSnapshot.comparisonBaseOid, path: "a.txt", size: 4, binary: false, content: "old\n" } },
    { json: { commit: commitSha, path: "a.txt", size: 4, binary: false, content: "new\n" } },
  ] },
  { provider: "gitcafe", name: "pr-capabilities-success", method: "pr.capabilities", answers: [{ json: cafePull }, ...cafeDetail] },
  { provider: "gitcafe", name: "pr-routing-identity-unavailable", method: "pr.routing_identity", error: "unavailable", answers: [] },
  ...(["close", "reopen", "ready", "draft"] as const).map((action): Scenario => ({ provider: "gitcafe", name: `pr-run-action-${action}`, method: "pr.run_action", extra: { action }, answers: [{ json: cafePull }, { json: {} }] })),
  // The helper uses a random requestId; fixing the RNG makes its wire recording repeatable.
  // Native replay needs a deterministic UUID seam or a UUID-aware request matcher.
  { provider: "gitcafe", name: "pr-run-action-merge", method: "pr.run_action", extra: { action: "merge", mergeMethod: "squash" }, fixedRandom: true, answers: [{ json: cafeWithHead }, { json: { id: "merge_1", state: "completed" } }] },
  { provider: "gitcafe", name: "pr-run-action-update-branch", method: "pr.run_action", extra: { action: "update-branch", stackNumber: 3, expectedStackHeads: [{ number: 7, headSha: commitSha }] }, fixedRandom: true, answers: [
    { json: { stack: { id: "stack_one", number: 3, revision: 5, landingBase: "main", members: [{ pullRequestNumber: 7, title: "Change", state: "open", draft: false, sourceBranch: "feature", position: 1 }] } } },
    { json: cafeWithHead }, { json: { id: "restack_1", state: "completed" } },
  ] },
  { provider: "gitcafe", name: "pr-submit-review-success", method: "pr.submit_review", extra: { verdict: "approve", body: "Looks good", comments: [] }, fixedRandom: true, answers: [{ json: cafeWithHead }, { json: { id: "review_1" } }] },
  { provider: "gitcafe", name: "pr-update-success", method: "pr.update", extra: { title: "Updated" }, answers: [{ json: cafePull }, { json: { version: 5 } }] },
  { provider: "gitcafe", name: "pr-update-comment-success", method: "pr.update_comment", extra: { commentId: "comment_1", kind: "issue-comment", body: "Updated" }, answers: [{ json: { id: "comment_1", version: 2 } }, { json: { id: "comment_1" } }] },
  { provider: "gitcafe", name: "pr-reply-thread-success", method: "pr.reply_thread", extra: { threadId: "thread_1", body: "Reply" }, answers: [{ json: { id: "reply_1" } }] },
  { provider: "gitcafe", name: "pr-set-reaction-success", method: "pr.set_reaction", extra: { content: "heart", reacted: true }, answers: [{ json: cafePull }, { json: { items: [], next: null } }, { json: {} }] },
  { provider: "gitcafe", name: "pr-reviewer-candidates-empty", method: "pr.reviewer_candidates", answers: [{ json: cafePull }, { json: { items: [], next: null } }, { json: { items: [], next: null } }] },
  { provider: "gitcafe", name: "pr-request-reviewers-success", method: "pr.request_reviewers", extra: { reviewers: [{ id: "alice", kind: "user" }], requested: true }, answers: [{ json: cafePull }, { json: { items: [], next: null } }, { json: { version: 5 } }] },
  { provider: "gitcafe", name: "pr-label-candidates-empty", method: "pr.label_candidates", answers: [{ json: { items: [], next: null } }, { json: { items: [], next: null } }] },
  { provider: "gitcafe", name: "pr-set-labels-success", method: "pr.set_labels", extra: { labels: ["bug"], applied: true }, answers: [{ json: { items: [{ id: "label_bug", name: "bug", color: null, description: null }], next: null } }, { json: cafePull }, { json: { items: [], next: null } }, { json: { version: 5 } }] },
  { provider: "gitcafe", name: "pr-set-thread-resolution-missing", method: "pr.set_thread_resolution", extra: { threadId: "missing", resolved: true }, error: "result_unknown", answers: [{ json: { items: [], next: null } }] },
  { provider: "gitcafe", name: "pr-set-thread-resolution-success", method: "pr.set_thread_resolution", extra: { threadId: "root", resolved: true }, answers: [
    { json: { items: [{ id: "root", threadId: "root", version: 2, author: cafePull.author, body: "Review", path: "a.txt", line: 1, side: "right", createdAt: "2026-01-01T00:00:00Z", commitOid: commitSha, resolvedAt: null, capabilities: { edit: true, hide: false, unhide: false, delete: false, resolve: true, unresolve: false } }], next: null } },
    { json: { id: "root", threadId: "root", version: 3 } },
  ] },
  { provider: "cursor-origin", name: "pr-get-success", method: "pr.get", answers: [{ json: originPull }] },
  { provider: "cursor-origin", name: "forge-providers-missing-cli", method: "forge.providers", status: true, answers: [] },
  { provider: "cursor-origin", name: "pr-get-404", method: "pr.get", error: "not_found", answers: [{ status: 404, body: "missing" }] },
  { provider: "cursor-origin", name: "pr-get-401", method: "pr.get", error: "unavailable", answers: [{ status: 401, body: "unauthorized" }] },
  { provider: "cursor-origin", name: "pr-get-429", method: "pr.get", error: "rate_limited", answers: [{ status: 429, headers: { "retry-after": "60" }, body: "limited" }] },
  { provider: "cursor-origin", name: "pr-get-500", method: "pr.get", error: "transport", answers: [{ status: 500, body: "error" }] },
  { provider: "cursor-origin", name: "pr-get-malformed", method: "pr.get", error: "transport", answers: [{ body: "{broken" }] },
  { provider: "cursor-origin", name: "redirect-pr-get", method: "pr.get", answers: [{ status: 302, headers: { location: "/renamed" } }, { json: originPull }] },
  { provider: "cursor-origin", name: "pr-set-file-viewed-unavailable", method: "pr.set_file_viewed", extra: { path: "a.txt", viewed: true }, error: "result_unknown", answers: [] },
  { provider: "cursor-origin", name: "pr-comment-success", method: "pr.comment", extra: { body: "Hello" }, answers: [{ json: {} }] },
  { provider: "cursor-origin", name: "pr-comment-500", method: "pr.comment", extra: { body: "Hello" }, error: "result_unknown", answers: [{ status: 500, body: "error" }] },
  { provider: "cursor-origin", name: "pr-update-success", method: "pr.update", extra: { title: "Updated" }, answers: [{ json: {} }] },
  { provider: "cursor-origin", name: "pr-submit-review-success", method: "pr.submit_review", extra: { verdict: "approve", body: "Looks good", comments: [] }, answers: [{ json: {} }] },
  { provider: "cursor-origin", name: "pr-reply-thread-success", method: "pr.reply_thread", extra: { threadId: "thread_1", body: "Reply" }, answers: [{ json: {} }] },
  { provider: "cursor-origin", name: "pr-detail-success", method: "pr.detail", answers: originDetail },
  { provider: "cursor-origin", name: "pr-merge-hold-success", method: "pr.merge_hold", answers: originDetail },
  { provider: "cursor-origin", name: "pr-checkout-info-unsupported", method: "pr.checkout_info", error: "checkout_unsupported", answers: [] },
  { provider: "cursor-origin", name: "pr-timeline-empty", method: "pr.timeline", answers: originActivity },
  { provider: "cursor-origin", name: "pr-timeline-comments-paginated", method: "pr.timeline", answers: [
    { json: { comments: [originComment], nextPageToken: "page-2" } }, { json: { reviews: [] } }, { json: { commits: [] } }, { json: originNoHead },
    { json: { comments: [{ ...originComment, id: "comment_2", body: "Reply" }] } },
  ] },
  { provider: "cursor-origin", name: "pr-diff-empty", method: "pr.diff", answers: [{ json: originNoHead }, { json: { files: [] } }] },
  { provider: "cursor-origin", name: "pr-diff-commit", method: "pr.diff", extra: { commit: "0123456789ab" }, answers: [
    { json: { comments: [] } }, { json: { reviews: [] } }, { json: { commits: [{ sha: commitSha, commit: { message: "Change" } }] } }, { json: originNoHead }, { json: { files: [] } },
  ] },
  { provider: "cursor-origin", name: "pr-diff-file-contents-unavailable", method: "pr.diff_file_contents", extra: { changeType: "change", oldPath: "a.txt", newPath: "a.txt" }, error: "unavailable", answers: [] },
  { provider: "cursor-origin", name: "pr-update-comment-outside-pr", method: "pr.update_comment", extra: { commentId: "missing", kind: "issue-comment", body: "Changed" }, error: "write_precondition", answers: originActivity },
  { provider: "cursor-origin", name: "pr-update-comment-success", method: "pr.update_comment", extra: { commentId: "comment_1", kind: "review-comment", body: "Changed" }, answers: [...originActivityWithComment, { json: {} }] },
  { provider: "cursor-origin", name: "pr-set-thread-resolution-success", method: "pr.set_thread_resolution", extra: { threadId: "thread_1", resolved: true }, answers: [...originActivityWithComment, { json: {} }] },
  { provider: "cursor-origin", name: "pr-capabilities-success", method: "pr.capabilities", answers: originDetail },
  { provider: "cursor-origin", name: "pr-routing-identity-unavailable", method: "pr.routing_identity", error: "unavailable", answers: [] },
  { provider: "cursor-origin", name: "pr-run-action-merge", method: "pr.run_action", extra: { action: "merge", mergeMethod: "squash" }, answers: [{ json: originPull }, { json: {} }] },
  ...(["close", "reopen", "ready", "draft"] as const).map((action): Scenario => ({ provider: "cursor-origin", name: `pr-run-action-${action}`, method: "pr.run_action", extra: { action }, answers: [{ json: {} }] })),
  { provider: "cursor-origin", name: "pr-reviewer-candidates-unavailable", method: "pr.reviewer_candidates", error: "transport", answers: [] },
  { provider: "cursor-origin", name: "pr-request-reviewers-unavailable", method: "pr.request_reviewers", extra: { reviewers: [{ id: "alice", kind: "user" }], requested: true }, error: "result_unknown", answers: [] },
  { provider: "cursor-origin", name: "pr-label-candidates-unavailable", method: "pr.label_candidates", error: "unavailable", answers: [] },
  { provider: "cursor-origin", name: "pr-set-labels-unavailable", method: "pr.set_labels", extra: { labels: ["bug"], applied: true }, error: "result_unknown", answers: [] },
  { provider: "cursor-origin", name: "pr-set-reaction-unavailable", method: "pr.set_reaction", extra: { content: "heart", reacted: true }, error: "result_unknown", answers: [] },
];

for (const scenario of scenarios) {
  test(`${scenario.provider ?? "forgejo"} ${scenario.name}`, async (t) => {
    t.mock.timers.enable({ apis: ["Date"], now: Date.parse("2026-01-01T00:00:00.000Z") });
    const provider = scenario.provider ?? "forgejo";
    const credentialOrigin = provider === "gitcafe" ? "https://git.cafe" : provider === "cursor-origin" ? "https://origin.cursor.com" : origin;
    const upstream = provider === "cursor-origin" ? "https://api.cursor.com" : credentialOrigin;
    const previousFetch = globalThis.fetch;
    const previousRandom = Math.random;
    const previousPath = process.env.PATH;
    const hostRuntime = Object.fromEntries(Object.entries(process.env).filter(([key]) => /^(GOAT2_|GOAT_|T3CODE_|T3_ACP_MCP_|ELECTRON_RUN_AS_NODE$)/.test(key)));
    // The registry probes every CLI, including Origin; a nonexistent PATH makes each probe missing.
    if (scenario.status) {
      for (const key of Object.keys(hostRuntime)) delete process.env[key];
      process.env.PATH = "/nonexistent";
    }
    if (scenario.fixedRandom) Math.random = () => 0.25;
    const exchanges: unknown[] = [];
    let next = 0;
    globalThis.fetch = async (input, init) => {
      const request = new Request(input, init);
      const url = new URL(request.url);
      assert.equal(url.origin, upstream);
      const answer = scenario.answers[next++];
      assert.ok(answer, `unexpected request ${request.method} ${url.pathname}`);
      const headers: Record<string, string> = {};
      for (const name of ["authorization", "content-type"]) {
        const value = request.headers.get(name);
        if (value !== null) headers[name] = value.replaceAll(token, "{{token}}");
      }
      const body = await request.text();
      const recordedRequest: Record<string, unknown> = { method: request.method, path: url.pathname + url.search, headers };
      if (body) {
        try { recordedRequest.json = JSON.parse(body); } catch { recordedRequest.body = body; }
      }
      const response = { status: answer.status ?? 200, headers: Object.entries(answer.headers ?? {}),
        ...(answer.json === undefined ? {} : { json: answer.json }), ...(answer.body === undefined ? {} : { body: answer.body }) };
      exchanges.push({ request: recordedRequest, response });
      const responseBody = answer.json === undefined ? (answer.body ?? null) : JSON.stringify(answer.json);
      return new Response(responseBody, { status: response.status, ...(answer.headers ? { headers: answer.headers } : {}) });
    };
    const pending = new Map<number, (frame: Record<string, any>) => void>();
    const server = createServer({
      makeDriver: (name, _seed, settings) => name === "v1" ? createV1Driver(parseV1Settings(settings)) : undefined,
      write: (line, done) => { const frame = JSON.parse(line); pending.get(frame.id)?.(frame); done(); },
      diagnostic: (message) => { throw new Error(message); },
      exit: (code) => { assert.equal(code, 0); },
    });
    const send = (id: number, method: string, params: unknown) => new Promise<Record<string, any>>((resolve) => {
      pending.set(id, resolve); server.handleLine(JSON.stringify({ id, method, params }));
    });
    try {
      const init = await send(1, "initialize", { protocol: 1, driver: "v1" });
      assert.deepEqual(init.result, { protocol: 1, driver: "v1" });
      const credential = { provider, origin: credentialOrigin, account: "me", sourceFingerprint: "fixture" };
      const params = { cwd: "/repo", ...(scenario.status ? {} : { host: new URL(credentialOrigin).host, repository: "acme/web",
        ...(scenario.list ? { scopeId: "fixture-scope", state: "open", involvement: "all", limit: 50 } : { number: 7 }) }), credential, ...scenario.extra };
      const frame = await send(2, scenario.method, { ...params, credential: { ...credential, value: token } });
      assert.equal(next, scenario.answers.length, "all scripted exchanges used");
      if (scenario.error) assert.equal(frame.error?.code, scenario.error);
      else assert.ok(frame.result !== undefined, `expected success; got ${frame.error?.code}; ${JSON.stringify(exchanges)}`);
      const result = frame.error ? { error: frame.error.code === "result_unknown" ? "transport" : frame.error.code } : { result: frame.result };
      const fixture = { name: scenario.name, provider, rpc: { method: scenario.method, params, ...result }, exchanges };
      const serialized = `${JSON.stringify(fixture, null, 2)}\n`;
      assert.ok(!serialized.includes(token));
      assert.doesNotMatch(serialized, /gh[pousr]_[A-Za-z0-9]{20,}|github_pat_[A-Za-z0-9_]{20,}|glpat-[A-Za-z0-9_-]{20,}|ATBB[A-Za-z0-9]{20,}|(?:bearer|token|basic) +[A-Za-z0-9+/=_-]{16,}/i);
      const path = fileURLToPath(new URL(`${provider}/${scenario.name}.json`, root));
      if (process.env.GOAT2_RECORD_FORGE_FIXTURES === "1") { await mkdir(fileURLToPath(new URL(`${provider}/`, root)), { recursive: true }); await writeFile(path, serialized); }
      else assert.equal(await readFile(path, "utf8"), serialized);
    } finally {
      await server.close(); globalThis.fetch = previousFetch; Math.random = previousRandom;
      if (previousPath === undefined) delete process.env.PATH; else process.env.PATH = previousPath;
      if (scenario.status) Object.assign(process.env, hostRuntime);
    }
  });
}

test("fixture files satisfy replay loader shape and token rules", async () => {
  const tokenPattern = /gh[pousr]_[A-Za-z0-9]{20,}|github_pat_[A-Za-z0-9_]{20,}|glpat-[A-Za-z0-9_-]{20,}|ATBB[A-Za-z0-9]{20,}|(?:bearer|token|basic) +[A-Za-z0-9+/=_-]{16,}/i;
  const keys = (value: Record<string, unknown>, allowed: string[]) => assert.ok(Object.keys(value).every((key) => allowed.includes(key)));
  for (const provider of ["forgejo", "gitcafe", "cursor-origin"] as const) {
    const dir = new URL(`${provider}/`, root);
    const expected = scenarios.filter((s) => (s.provider ?? "forgejo") === provider).map((s) => `${s.name}.json`).sort();
    assert.deepEqual((await readdir(dir)).sort(), expected);
    for (const name of expected) {
      const text = await readFile(new URL(name, dir), "utf8");
      assert.doesNotMatch(text, tokenPattern);
      const fixture = JSON.parse(text);
      keys(fixture, ["name", "provider", "rpc", "exchanges"]);
      assert.equal(fixture.provider, provider);
      assert.equal(typeof fixture.name, "string");
      keys(fixture.rpc, ["method", "params", "result", "error"]);
      assert.equal(typeof fixture.rpc.method, "string");
      assert.notEqual(fixture.rpc.result != null, fixture.rpc.error != null);
      if (fixture.rpc.error != null) assert.equal(typeof fixture.rpc.error, "string");
      assert.ok(Array.isArray(fixture.exchanges));
      for (const exchange of fixture.exchanges) {
        keys(exchange, ["request", "response"]);
        const { request, response } = exchange;
        keys(request, ["method", "path", "headers", "absentHeaders", "json", "body"]);
        assert.equal(typeof request.method, "string"); assert.equal(typeof request.path, "string");
        assert.ok(Object.values(request.headers ?? {}).every((v) => typeof v === "string"));
        if (request.body != null) assert.equal(typeof request.body, "string");
        keys(response, ["status", "headers", "json", "body", "action"]);
        assert.ok(Number.isInteger(response.status) && response.status >= 0 && response.status <= 65535);
        assert.ok((response.headers ?? []).every((entry: unknown) => Array.isArray(entry) && entry.length === 2 && entry.every((v) => typeof v === "string")));
        if (response.body != null) assert.equal(typeof response.body, "string");
        if (response.action != null) assert.ok(["close", "stall"].includes(response.action));
      }
    }
  }
});
