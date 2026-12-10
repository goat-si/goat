import { coreResponse } from "../../../../../packages/v1/source-control-github/src/server/gitHubPullRequestTestFixtures.ts";
import type { Incoming, Reply, Scenario } from "../scenario.ts";
const key = { cwd: "/synthetic", host: "github.com", repository: "acme/web", number: 7 };
const end = { hasNextPage: false, endCursor: null };
const activity = { data: { repository: { pullRequest: { author: null, commits: { nodes: [] }, comments: { nodes: [], pageInfo: end }, reviews: { nodes: [], pageInfo: end } } } } };
const threads = { data: { viewer: { login: "viewer" }, repository: { pullRequest: { reviewThreads: { totalCount: 0, pageInfo: end, nodes: [] }, viewerCanUpdate: true, viewerDidAuthor: false, author: null, reactionGroups: [], comments: { nodes: [] }, reviews: { nodes: [] }, reviewRequests: { nodes: [] }, latestReviews: { nodes: [] }, reviewDismissals: { pageInfo: end, nodes: [] }, commits: { nodes: [] } } } } };
const answer = (r: Incoming, host = "github.com"): Reply => {
 if (r.query.includes("PullRequestActivity")) return { body: activity };
 if (r.query.includes("ReviewThreads")) return { body: threads };
 if (r.query.includes("PullRequestCore")) return { body: coreResponse({ state: "CLOSED", headRefOid: "a".repeat(40), url: `https://${host}/acme/web/pull/7` }) };
 if (r.path.endsWith("/user")) return { body: { id: 42, login: "viewer" } };
 if (r.path.includes("/check-runs")) return { body: { check_runs: [] } };
 return { status: 599 };
};
const scenario = (name: string, fn: (r: Incoming) => Reply, host = "github.com"): Scenario => ({ file: `activity/${name}.json`, name: `activity ${name}`, method: "pr.activity", params: { ...key, host }, answer: fn });
const tailThreads = structuredClone(threads) as any;
tailThreads.data.repository.pullRequest.reviewThreads = { totalCount: 1, pageInfo: end, nodes: [{ id: "T1", path: "src/a.ts", line: 1, diffSide: "RIGHT", isResolved: false, isOutdated: false, comments: { totalCount: 2, pageInfo: { hasNextPage: true, endCursor: "tail-1" }, nodes: [{ id: "TC1", body: "thread", createdAt: "2026-12-10T00:00:00Z", lastEditedAt: null, url: "https://github.com/acme/web/pull/7#discussion_1", isMinimized: false, author: null, pullRequestReview: null, reactionGroups: [], diffHunk: "@@ -1 +1 @@", originalStartLine: null, originalLine: 1 }] } }] };
const tailReply = (repeat: boolean, incomplete: boolean) => ({ data: { viewer: { login: "viewer" }, repository: { pullRequest: { id: "PR_7" } }, node: { __typename: "PullRequestReviewThread", pullRequest: { id: "PR_7" }, comments: { totalCount: 2, pageInfo: repeat ? { hasNextPage: true, endCursor: "tail-1" } : end, nodes: incomplete || repeat ? [] : [{ id: "TC2", body: "reply", createdAt: "2026-12-10T01:00:00Z", lastEditedAt: null, url: "https://github.com/acme/web/pull/7#discussion_2", isMinimized: false, author: null, pullRequestReview: null, reactionGroups: [], diffHunk: "@@ -1 +1 @@", originalStartLine: null, originalLine: 1 }] } } } });
const checkRow = (n: number) => ({ node_id: `check-${n}`, name: `Build ${n}`, status: "completed", conclusion: "success", started_at: null, completed_at: null, html_url: "https://github.com/check", app: { slug: "ci" } });
export const scenarios: Scenario[] = [
 scenario("checks-limit", r => r.path.includes("/check-runs") ? { body: { check_runs: Array.from({length:100}, (_, n) => checkRow(n)) } } : answer(r)),
 scenario("checks-pages", r => r.path.includes("/check-runs") ? { body: { check_runs: r.path.includes("page=2") ? [checkRow(100)] : Array.from({length:100}, (_, n) => checkRow(n)) } } : answer(r)),
 ...["success", "repeat", "incomplete"].map(kind => scenario(`tail-${kind}`, r => r.query.includes("ReviewThreadComments") ? { body: tailReply(kind === "repeat", kind === "incomplete") } : r.query.includes("ReviewThreads") ? { body: tailThreads } : answer(r))),
 (() => { let reads = 0; return scenario("raw-new-comment", r => {
   if (r.query.includes("PullRequestActivity")) { reads++; if (reads === 2) { const page = structuredClone(activity) as any; page.data.repository.pullRequest.comments.nodes = [{ id: "C2", body: "new", createdAt: "2026-12-10T02:00:00Z", lastEditedAt: null, url: "https://github.com/acme/web/pull/7#new", isMinimized: false, author: { __typename: "Bot", login: "ci", avatarUrl: "https://example.com/ci.png" } }]; return { body: page }; } }
   return r.query.includes("ReviewThreadComments") ? { body: tailReply(false, false) } : r.query.includes("ReviewThreads") ? { body: tailThreads } : answer(r);
 }); })(),
 scenario("bad-head", r => r.query.includes("PullRequestCore") ? { body: coreResponse({ state: "CLOSED", headRefOid: "bad", url: "https://github.com/acme/web/pull/7" }) } : answer(r)),
 scenario("activity-pages", r => {
   if (!r.query.includes("PullRequestActivity")) return answer(r);
   const page = structuredClone(activity);
   page.data.repository.pullRequest.comments.pageInfo = r.variables?.commentsAfter ? end : { hasNextPage: true, endCursor: "next" };
   return { body: page };
 }),
 scenario("happy", r => answer(r)),
 scenario("enterprise", r => answer(r, "ghe.example.com"), "ghe.example.com"),
 ...["activity", "viewer", "core", "checks"].flatMap(part => [401,403,404,429].map(status => scenario(`${part}-${status}`, r => {
   const match = part === "activity" ? r.query.includes("PullRequestActivity") : part === "viewer" ? r.path.endsWith("/user") : part === "core" ? r.query.includes("PullRequestCore") : r.path.includes("/check-runs");
   return match ? { status, body: { message: status === 429 ? "API rate limit exceeded" : "refused" }, ...(status === 429 ? { headers: { "x-ratelimit-remaining": "0", "x-ratelimit-reset": "1796950800" } } : {}) } : answer(r);
 }))),
 scenario("malformed", r => r.path.includes("/check-runs") ? { body: {} } : answer(r)),
];
