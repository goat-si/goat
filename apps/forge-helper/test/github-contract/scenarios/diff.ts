import type { Scenario } from "../scenario.ts";
import { createHash } from "node:crypto";

const key = { cwd: "/synthetic", host: "github.com", repository: "acme/web", number: 7 };
const patch = "diff --git a/a.txt b/a.txt\n--- a/a.txt\n+++ b/a.txt\n@@ -1 +1 @@\n-old\n+new\n";
const largePatch = `diff --git a/a b/a\n${"a".repeat(550_000)}\ndiff --git a/b b/b\n${"b".repeat(550_000)}\n`;
const digest = (value: unknown) => createHash("sha256").update(JSON.stringify(value)).digest("hex");
const scope = digest([key.cwd, key.host, key.repository, key.number, null, null, null, ["github", "https://github.com", "octocat", "stable-fingerprint", null, null, null, null]]);
const page = digest({ patch: largePatch, truncated: false, nextCursor: null });
const resume = "goat2-diff-v1:" + Buffer.from(JSON.stringify({ scope, source: null, offset: 1, page })).toString("base64url");
const sha = "a".repeat(40);
const end = { hasNextPage: false, endCursor: null };
const commitActivity = { data: { repository: { pullRequest: { author: null, commits: { nodes: [{ commit: { id: "COMMIT1", oid: sha, messageHeadline: "first", committedDate: "2026-12-10T00:00:00Z", parents: { totalCount: 1 }, authors: { nodes: [] } } }] }, comments: { nodes: [], pageInfo: end }, reviews: { nodes: [], pageInfo: end } } } } };
const commitThreads = { data: { viewer: { login: "viewer" }, repository: { pullRequest: { reviewThreads: { totalCount: 0, pageInfo: end, nodes: [] }, viewerCanUpdate: true, viewerDidAuthor: false, author: null, reactionGroups: [], comments: { nodes: [] }, reviews: { nodes: [] }, reviewRequests: { nodes: [] }, latestReviews: { nodes: [] }, reviewDismissals: { pageInfo: end, nodes: [] }, commits: { nodes: [{ commit: { oid: sha, messageHeadline: "first", committedDate: "2026-12-10T00:00:00Z", authors: { nodes: [] } } }] } } } } };
const commitAnswer = (request: Parameters<Scenario["answer"]>[0]) => request.query.includes("PullRequestCommitStats") ? { body: { data: { nodes: [{ __typename: "Commit", oid: sha, additions: 3, deletions: 1 }] } } } : request.query.includes("PullRequestActivity") ? { body: commitActivity } : request.query.includes("ReviewThreads") ? { body: commitThreads } : { body: { files: [{ filename: "a.txt", status: "modified", additions: 1, deletions: 1, patch: "@@ -1 +1 @@\n-old\n+new" }] } };
export const scenarios: Scenario[] = [
  { file: "diff/commit.json", name: "diff resolves listed commit prefix", method: "pr.diff", params: { ...key, commit: "aaaaaaa" }, answer: commitAnswer },
  { file: "diff/commit-unlisted.json", name: "diff rejects unlisted commit", method: "pr.diff", params: { ...key, commit: "bbbbbbb" }, answer: commitAnswer },
  { file: "diff/commit-invalid.json", name: "diff rejects invalid commit", method: "pr.diff", params: { ...key, commit: "not-a-sha" }, answer: commitAnswer },
  { file: "diff/commit-untrimmed.json", name: "diff validates commit before reads", method: "pr.diff", params: { ...key, commit: " aaaaaaa" }, answer: commitAnswer },
  { file: "diff/contents-commit.json", name: "file contents for listed root commit", method: "pr.diff_file_contents", params: { ...key, commit: "aaaaaaa", changeType: "new", oldPath: "a.txt", newPath: "a.txt" }, answer: (request) => request.query ? commitAnswer(request) : request.path.includes("/contents/") ? { body: "new\n" } : request.path.includes("?") ? { body: { files: [{ filename: "a.txt", status: "added", additions: 1, deletions: 0, patch: "@@ -0,0 +1 @@\n+new" }] } } : { body: { sha, parents: [] } } },
  { file: "diff/truncated-pinned.json", name: "oversized diff pins omitted file revisions", method: "pr.diff", params: key, answer: (request) => request.index === 0 ? { body: "x".repeat(8 * 1024 * 1024 + 1) } : request.path.includes("/files?") ? { body: [{ filename: "a.txt", status: "modified", additions: 1, deletions: 1 }] } : request.path.includes("/compare/") ? { body: { files: [{ filename: "a.txt", status: "modified", additions: 1, deletions: 1 }] } } : { body: { base: { sha: "a".repeat(40) }, head: { sha: "b".repeat(40) } } } },
  { file: "diff/frame-first.json", name: "diff frame splits complete files", method: "pr.diff", params: key, answer: () => ({ body: largePatch }) },
  { file: "diff/frame-resume.json", name: "diff frame resumes complete files", method: "pr.diff", params: { ...key, cursor: resume }, answer: () => ({ body: largePatch }) },
  { file: "diff/simple.json", name: "aggregate diff", method: "pr.diff", params: key,
    answer: () => ({ body: patch }) },
  { file: "diff/enterprise.json", name: "enterprise aggregate diff", method: "pr.diff", params: { ...key, host: "ghe.example.com" },
    answer: () => ({ body: patch }) },
  ...[401, 403, 404].map((status): Scenario => ({ file: `diff/status-${status}.json`, name: `diff status ${status}`, method: "pr.diff", params: key,
    answer: () => ({ status, body: { message: "refused" } }) })),
  { file: "diff/rate-limit.json", name: "diff primary rate limit", method: "pr.diff", params: key,
    answer: () => ({ status: 403, body: { message: "API rate limit exceeded" }, headers: { "x-ratelimit-resource": "core", "x-ratelimit-limit": "5000", "x-ratelimit-remaining": "0", "x-ratelimit-reset": "1796950800" } }) },
  { file: "diff/invalid-cursor.json", name: "diff invalid page cursor", method: "pr.diff", params: { ...key, cursor: "nope" },
    answer: () => ({ status: 599 }) },
  { file: "diff/page.json", name: "diff file page", method: "pr.diff", params: { ...key, cursor: "2" },
    answer: () => ({ body: [{ filename: "src/a.txt", status: "modified", additions: 1, deletions: 1, patch: "@@ -1 +1 @@\n-old\n+new" }] }) },
  { file: "diff/page-next.json", name: "diff file page with next cursor", method: "pr.diff", params: { ...key, cursor: "2" },
    answer: () => ({ body: Array.from({ length: 30 }, (_, index) => ({ filename: `f${index}`, status: "added", additions: 1, deletions: 0, patch: "@@ -0,0 +1 @@\n+x" })) }) },
  { file: "diff/page-invalid.json", name: "diff malformed file page", method: "pr.diff", params: { ...key, cursor: "2" },
    answer: () => ({ body: { message: "not an array" } }) },
  { file: "diff/full-refused-files.json", name: "diff full endpoint refusal falls back to files", method: "pr.diff", params: key,
    answer: (request) => request.index === 0 ? { status: 403, body: { message: "too large" } } : { body: [{ filename: "a.txt", status: "modified", additions: 1, deletions: 1, patch: "@@ -1 +1 @@\n-old\n+new" }] } },
  { file: "diff/contents.json", name: "file contents through aggregate patch", method: "pr.diff_file_contents", params: { ...key, changeType: "change", oldPath: "a.txt", newPath: "a.txt" },
    answer: (request) => {
      if (request.headers.accept === "application/vnd.github.diff") return { body: patch };
      if (request.path.includes("/compare/")) return { body: { merge_base_commit: { sha: "c".repeat(40) } } };
      if (request.path.includes("/contents/")) return { body: request.path.includes("ref=" + "c".repeat(40)) ? "old\n" : "new\n" };
      return { body: { base: { sha: "a".repeat(40) }, head: { sha: "b".repeat(40) } } };
    } },
  { file: "diff/contents-unlisted.json", name: "file contents rejects path absent from diff", method: "pr.diff_file_contents", params: { ...key, changeType: "change", oldPath: "other.txt", newPath: "other.txt" }, answer: () => ({ body: patch }) },
  { file: "diff/contents-rate-limit.json", name: "file contents primary rate limit", method: "pr.diff_file_contents", params: { ...key, changeType: "change", oldPath: "a.txt", newPath: "a.txt" }, answer: (request) => request.index === 0 ? { body: patch } : { status: 403, body: { message: "API rate limit exceeded" }, headers: { "x-ratelimit-resource": "core", "x-ratelimit-limit": "5000", "x-ratelimit-remaining": "0", "x-ratelimit-reset": "1796950800" } } },
  ...[401, 403, 404].map((status): Scenario => ({ file: `diff/contents-status-${status}.json`, name: `file contents status ${status}`, method: "pr.diff_file_contents", params: { ...key, changeType: "change", oldPath: "a.txt", newPath: "a.txt" },
    answer: (request) => request.index === 0 ? { body: patch } : { status, body: { message: "refused" } } })),
  { file: "diff/contents-malformed.json", name: "file contents invalid revisions", method: "pr.diff_file_contents", params: { ...key, changeType: "change", oldPath: "a.txt", newPath: "a.txt" },
    answer: (request) => request.index === 0 ? { body: patch } : { body: { base: {}, head: {} } } },
  { file: "diff/contents-enterprise.json", name: "enterprise file contents", method: "pr.diff_file_contents", params: { ...key, host: "ghe.example.com", changeType: "new", oldPath: "a.txt", newPath: "a.txt" },
    answer: (request) => request.index === 0 ? { body: patch } : request.path.includes("/contents/") ? { body: "new\n" } : { body: { base: { sha: "a".repeat(40) }, head: { sha: "b".repeat(40) } } } },
  { file: "diff/withheld-file.json", name: "withheld file uses pinned comparison", method: "pr.diff", params: { ...key, path: "a.txt", revision: { baseSha: "a".repeat(40), headSha: "b".repeat(40) } },
    answer: (request) => request.index === 0 ? { body: { base: { sha: "a".repeat(40) }, head: { sha: "b".repeat(40) } } } : { body: patch } },
  { file: "diff/withheld-revision-changed.json", name: "withheld file refuses changed revision", method: "pr.diff", params: { ...key, path: "a.txt", revision: { baseSha: "c".repeat(40), headSha: "b".repeat(40) } },
    answer: () => ({ body: { base: { sha: "a".repeat(40) }, head: { sha: "b".repeat(40) } } }) },
  { file: "diff/withheld-long-line.json", name: "withheld file bounds long lines", method: "pr.diff", params: { ...key, path: "a.txt", revision: { baseSha: "a".repeat(40), headSha: "b".repeat(40) } },
    answer: (request) => request.index === 0 ? { body: { base: { sha: "a".repeat(40) }, head: { sha: "b".repeat(40) } } } : { body: `diff --git a/a.txt b/a.txt\n--- a/a.txt\n+++ b/a.txt\n@@ -1 +1 @@\n-${"x".repeat(1100)}\n+new\n` } },
];
