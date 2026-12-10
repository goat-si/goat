import type { Scenario } from "../scenario.ts";

const key = { cwd: "/synthetic", host: "github.com", repository: "acme/web", number: 7 };
const activity = { data: { repository: { pullRequest: { author: null, commits: { nodes: [] }, comments: { nodes: [], pageInfo: { hasNextPage: false, endCursor: null } }, reviews: { nodes: [], pageInfo: { hasNextPage: false, endCursor: null } } } } } };
const end = { hasNextPage: false, endCursor: null };
const reviewPage = { data: { viewer: { login: "viewer" }, repository: { pullRequest: { reviewThreads: { totalCount: 0, pageInfo: end, nodes: [] }, viewerCanUpdate: true, viewerDidAuthor: false, author: null, reactionGroups: [], comments: { nodes: [] }, reviews: { nodes: [] }, reviewRequests: { nodes: [] }, latestReviews: { nodes: [] }, reviewDismissals: { pageInfo: end, nodes: [] }, commits: { nodes: [] } } } } };
const oneThread = structuredClone(reviewPage);
oneThread.data.repository.pullRequest.reviewThreads = { totalCount: 1, pageInfo: end, nodes: [{ id: "T1", path: "src/a.ts", line: 1, diffSide: "RIGHT", isResolved: false, isOutdated: false, comments: { totalCount: 1, pageInfo: end, nodes: [{ id: "TC1", body: "thread", createdAt: "2026-12-10T00:00:00Z", lastEditedAt: null, url: "https://github.com/acme/web/pull/7#discussion_1", isMinimized: false, author: null, pullRequestReview: null, reactionGroups: [], diffHunk: "@@ -1 +1 @@", originalStartLine: null, originalLine: 1 }] } }] } as typeof reviewPage.data.repository.pullRequest.reviewThreads;
const tailThread = structuredClone(oneThread) as any;
tailThread.data.repository.pullRequest.reviewThreads.nodes[0].comments.totalCount = 2;
tailThread.data.repository.pullRequest.reviewThreads.nodes[0].comments.pageInfo = { hasNextPage: true, endCursor: "tail-1" };
const tailComment = { ...tailThread.data.repository.pullRequest.reviewThreads.nodes[0].comments.nodes[0], id: "TC2", body: "reply", createdAt: "2026-12-10T01:00:00Z" };
export const scenarios: Scenario[] = [
  { file: "timeline/reviews-empty.json", name: "timeline with available empty review threads", method: "pr.timeline", params: key, answer: (request) => ({ body: request.query.includes("PullRequestActivity") ? activity : reviewPage }) },
  { file: "timeline/reviews-thread.json", name: "timeline with a review thread", method: "pr.timeline", params: key, answer: (request) => ({ body: request.query.includes("PullRequestActivity") ? activity : oneThread }) },
  { file: "timeline/reviews-tail.json", name: "timeline completes a review thread tail", method: "pr.timeline", params: key, answer: (request) => ({ body: request.query.includes("PullRequestActivity") ? activity : request.query.includes("ReviewThreadComments") ? { data: { viewer: { login: "viewer" }, repository: { pullRequest: { id: "PR_7" } }, node: { __typename: "PullRequestReviewThread", pullRequest: { id: "PR_7" }, comments: { totalCount: 2, pageInfo: end, nodes: [tailComment] } } } } : tailThread }) },
  ...["missing", "repeated"].map((kind): Scenario => ({ file: `timeline/reviews-tail-${kind}.json`, name: `timeline rejects ${kind} thread tail`, method: "pr.timeline", params: key, answer: (request) => ({ body: request.query.includes("PullRequestActivity") ? activity : request.query.includes("ReviewThreadComments") ? { data: { viewer: { login: "viewer" }, repository: { pullRequest: { id: "PR_7" } }, node: { __typename: "PullRequestReviewThread", pullRequest: { id: "PR_7" }, comments: { totalCount: 2, pageInfo: kind === "repeated" ? { hasNextPage: true, endCursor: "tail-1" } : end, nodes: [] } } } } : tailThread }) })),
  { file: "timeline/activity-pages.json", name: "timeline pages issue comments after review failure", method: "pr.timeline", params: key,
    answer: (request) => {
      if (!request.query.includes("PullRequestActivity")) return { status: 403, body: { message: "forbidden" } };
      const second = request.variables?.commentsAfter === "cursor-1";
      const comment = { id: second ? "C2" : "C1", body: second ? "second" : "first", createdAt: second ? "2026-12-10T01:00:00Z" : "2026-12-10T00:00:00Z", lastEditedAt: null, url: "https://github.com/acme/web/pull/7#issuecomment-1", isMinimized: false, author: { __typename: "User", login: "alice", name: "Alice", avatarUrl: "https://example.com/a.png" } };
      return { body: { data: { repository: { pullRequest: { ...(second ? {} : { author: null, commits: { nodes: [] }, reviews: { nodes: [], pageInfo: { hasNextPage: false, endCursor: null } } }), comments: { nodes: [comment], pageInfo: { hasNextPage: !second, endCursor: second ? null : "cursor-1" } } } } } } };
    } },
  { file: "timeline/reviews-fallback.json", name: "timeline with unavailable review threads", method: "pr.timeline", params: key,
    answer: (request) => request.query.includes("PullRequestActivity") ? { body: activity } : { status: 403, body: { message: "forbidden" } } },
  { file: "timeline/enterprise.json", name: "enterprise timeline with unavailable review threads", method: "pr.timeline", params: { ...key, host: "ghe.example.com" },
    answer: (request) => request.query.includes("PullRequestActivity") ? { body: activity } : { status: 403, body: { message: "forbidden" } } },
  ...[401, 403, 404].map((status): Scenario => ({ file: `timeline/status-${status}.json`, name: `timeline status ${status}`, method: "pr.timeline", params: key,
    answer: () => ({ status, body: { message: "refused" } }) })),
  { file: "timeline/rate-limit.json", name: "timeline primary rate limit", method: "pr.timeline", params: key,
    answer: () => ({ status: 403, body: { message: "API rate limit exceeded" }, headers: { "x-ratelimit-resource": "graphql", "x-ratelimit-limit": "5000", "x-ratelimit-remaining": "0", "x-ratelimit-reset": "1796950800" } }) },
  { file: "timeline/malformed.json", name: "timeline malformed response", method: "pr.timeline", params: key,
    answer: () => ({ body: { data: {} } }) },
  { file: "timeline/activity-remarks.json", name: "timeline includes issue and review remarks", method: "pr.timeline", params: key,
    answer: (request) => request.query.includes("PullRequestActivity") ? { body: { data: { repository: { pullRequest: { author: { __typename: "User", login: "alice", name: "Alice", avatarUrl: "https://example.com/a.png" }, commits: { nodes: [] }, comments: { pageInfo: { hasNextPage: false, endCursor: null }, nodes: [{ id: "C1", body: "hello", createdAt: "2026-12-10T00:00:00Z", lastEditedAt: null, url: "https://github.com/acme/web/pull/7#issuecomment-1", isMinimized: false, author: { __typename: "User", login: "alice", name: "Alice", avatarUrl: "https://example.com/a.png" } }] }, reviews: { pageInfo: { hasNextPage: false, endCursor: null }, nodes: [{ id: "R1", body: "looks good", state: "APPROVED", submittedAt: "2026-12-10T01:00:00Z", lastEditedAt: null, url: "https://github.com/acme/web/pull/7#pullrequestreview-1", isMinimized: false, author: { __typename: "User", login: "alice", name: "Alice", avatarUrl: "https://example.com/a.png" } }] } } } } } } : { status: 403, body: { message: "forbidden" } } },
];
