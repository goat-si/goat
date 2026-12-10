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
const longTail = structuredClone(tailThread) as any;
longTail.data.repository.pullRequest.reviewThreads.nodes[0].comments.pageInfo.endCursor = "0";
const commitOid = "a".repeat(40);
const commitActivity = structuredClone(activity) as any;
commitActivity.data.repository.pullRequest.commits.nodes = [{ commit: { id: "COMMIT1", oid: commitOid, messageHeadline: "first", committedDate: "2026-12-10T00:00:00Z", parents: { totalCount: 1 }, authors: { nodes: [] } } }];
const commitReviews = structuredClone(reviewPage) as any;
commitReviews.data.repository.pullRequest.commits.nodes = [{ commit: { oid: commitOid, messageHeadline: "first", committedDate: "2026-12-10T00:00:00Z", authors: { nodes: [] } } }];
const enriched = structuredClone(oneThread) as any;
const group = { content: "THUMBS_UP", viewerHasReacted: true, reactors: { totalCount: 2, nodes: [{ __typename: "User", login: "viewer" }, { __typename: "User", login: "alice" }] } };
enriched.data.repository.pullRequest.reactionGroups = [group];
enriched.data.repository.pullRequest.reviewThreads.nodes[0].comments.nodes[0].reactionGroups = [group];
enriched.data.repository.pullRequest.reviewRequests.nodes = [{ requestedReviewer: { __typename: "User", login: "alice", name: "Alice", avatarUrl: "https://example.com/a.png" } }];
const pagedThreads = structuredClone(oneThread) as any;
pagedThreads.data.repository.pullRequest.reviewThreads.pageInfo = { hasNextPage: true, endCursor: "threads-1" };
const secondThread = structuredClone(oneThread) as any;
secondThread.data.repository.pullRequest.reviewThreads.nodes[0].id = "T2";
secondThread.data.repository.pullRequest.reviewThreads.nodes[0].comments.nodes[0].id = "TC2";
const dismissedActivity = structuredClone(activity) as any;
dismissedActivity.data.repository.pullRequest.reviews.nodes = [{ id: "R1", body: "", state: "DISMISSED", submittedAt: "2026-12-10T00:00:00Z", lastEditedAt: null, url: "https://github.com/acme/web/pull/7#review-1", isMinimized: false, author: null }];
const dismissedThreads = structuredClone(reviewPage) as any;
dismissedThreads.data.repository.pullRequest.reviewDismissals.nodes = [{ __typename: "ReviewDismissedEvent", dismissalMessage: "superseded", review: { id: "R1" } }];
dismissedThreads.data.repository.pullRequest.reviews.nodes = [{ id: "R1", lastEditedAt: "2026-12-10T01:00:00Z", author: null, reactionGroups: [group] }];
const dismissalPages = structuredClone(dismissedThreads) as any;
dismissalPages.data.repository.pullRequest.reviewDismissals = { pageInfo: { hasNextPage: true, endCursor: "dismissal-1" }, nodes: [] };
const avatarActivity = structuredClone(activity) as any;
avatarActivity.data.repository.pullRequest.author = { __typename: "User", login: "alice", name: "Alice", avatarUrl: "" };
const avatarThreads = structuredClone(reviewPage) as any;
avatarThreads.data.repository.pullRequest.author = { __typename: "User", login: "alice", avatarUrl: "https://example.com/alice.png" };
const bothPages = structuredClone(activity) as any;
bothPages.data.repository.pullRequest.comments.pageInfo = { hasNextPage: true, endCursor: "comments-1" };
const commitPagedReviews = structuredClone(commitReviews) as any;
commitPagedReviews.data.repository.pullRequest.reviewThreads = pagedThreads.data.repository.pullRequest.reviewThreads;
export const scenarios: Scenario[] = [
  { file: "timeline/invalid-key.json", name: "timeline rejects an empty cwd", method: "pr.timeline", params: { ...key, cwd: "" }, answer: () => ({ status: 599 }) },
  { file: "timeline/enterprise-threads.json", name: "enterprise timeline with a review thread", method: "pr.timeline", params: { ...key, host: "ghe.example.com" }, answer: (request) => ({ body: request.query.includes("PullRequestActivity") ? activity : oneThread }) },
  { file: "timeline/commit-review-pages.json", name: "timeline interleaves commit stats and review pages", method: "pr.timeline", params: key, answer: (request) => ({ body: request.query.includes("PullRequestActivity") ? commitActivity : request.query.includes("PullRequestCommitStats") ? { data: { nodes: [{ __typename: "Commit", oid: commitOid, additions: 3, deletions: 1 }] } } : request.query.includes("ReviewThreadPages") ? secondThread : commitPagedReviews }) },
  { file: "timeline/concurrent-pages.json", name: "timeline pages activity and reviews", method: "pr.timeline", params: key, answer: (request) => ({ body: request.query.includes("PullRequestActivity") ? request.variables?.commentsAfter ? activity : bothPages : request.query.includes("ReviewThreadPages") ? secondThread : pagedThreads }) },
  { file: "timeline/concurrent-multipage.json", name: "timeline interleaves three activity and review pages", method: "pr.timeline", params: key, answer: (request) => { const after = String(request.variables?.commentsAfter ?? request.variables?.after ?? ""); const intermediate = after === "comments-1" || after === "threads-1"; const last = after === "comments-2" || after === "threads-2"; if (request.query.includes("PullRequestActivity")) { const page = structuredClone(activity) as any; page.data.repository.pullRequest.comments.pageInfo = last ? end : { hasNextPage: true, endCursor: intermediate ? "comments-2" : "comments-1" }; return { body: page }; } const page = structuredClone(request.query.includes("ReviewThreadPages") ? secondThread : pagedThreads) as any; page.data.repository.pullRequest.reviewThreads.pageInfo = last ? end : { hasNextPage: true, endCursor: intermediate ? "threads-2" : "threads-1" }; return { body: page }; } },
  { file: "timeline/avatars.json", name: "timeline restores author avatar", method: "pr.timeline", params: key, answer: (request) => ({ body: request.query.includes("PullRequestActivity") ? avatarActivity : avatarThreads }) },
  { file: "timeline/reviews-refused-reviewer.json", name: "timeline retries refused requested reviewer", method: "pr.timeline", params: key, answer: (request) => ({ body: request.query.includes("PullRequestActivity") ? activity : request.variables?.requestedReviewers === 50 ? { errors: [{ message: "forbidden", type: "FORBIDDEN", path: ["repository", "pullRequest", "reviewRequests", "nodes", 0, "requestedReviewer"] }] } : reviewPage }) },
  { file: "timeline/retry-while-paging.json", name: "timeline retries reviewer while activity pages", method: "pr.timeline", params: key, answer: (request) => ({ body: request.query.includes("PullRequestActivity") ? request.variables?.commentsAfter ? activity : bothPages : request.variables?.requestedReviewers === 50 ? { errors: [{ message: "forbidden", type: "FORBIDDEN", path: ["repository", "pullRequest", "reviewRequests", "nodes", 0, "requestedReviewer"] }] } : reviewPage }) },
  { file: "timeline/reviews-other-forbidden.json", name: "timeline does not retry other forbidden fields", method: "pr.timeline", params: key, answer: (request) => ({ body: request.query.includes("PullRequestActivity") ? activity : { errors: [{ message: "forbidden", type: "FORBIDDEN", path: ["repository", "pullRequest", "author"] }] } }) },
  { file: "timeline/reviews-dismissal-page.json", name: "timeline pages dismissal metadata", method: "pr.timeline", params: key, answer: (request) => ({ body: request.query.includes("PullRequestActivity") ? dismissedActivity : request.query.includes("ReviewDismissals") ? { data: { repository: { pullRequest: { timelineItems: dismissedThreads.data.repository.pullRequest.reviewDismissals } } } } : dismissalPages }) },
  { file: "timeline/reviews-dismissal.json", name: "timeline dismissal metadata", method: "pr.timeline", params: key, answer: (request) => ({ body: request.query.includes("PullRequestActivity") ? dismissedActivity : dismissedThreads }) },
  { file: "timeline/reviews-pages.json", name: "timeline pages review threads", method: "pr.timeline", params: key, answer: (request) => ({ body: request.query.includes("PullRequestActivity") ? activity : request.query.includes("ReviewThreadPages") ? secondThread : pagedThreads }) },
  { file: "timeline/reviews-reactions.json", name: "timeline reviewers and reactions", method: "pr.timeline", params: key, answer: (request) => ({ body: request.query.includes("PullRequestActivity") ? activity : enriched }) },
  { file: "timeline/commits.json", name: "timeline commit stats", method: "pr.timeline", params: key, answer: (request) => ({ body: request.query.includes("PullRequestCommitStats") ? { data: { nodes: [{ __typename: "Commit", oid: commitOid, additions: 3, deletions: 1 }] } } : request.query.includes("PullRequestActivity") ? commitActivity : commitReviews }) },
  { file: "timeline/reviews-empty.json", name: "timeline with available empty review threads", method: "pr.timeline", params: key, answer: (request) => ({ body: request.query.includes("PullRequestActivity") ? activity : reviewPage }) },
  { file: "timeline/reviews-thread.json", name: "timeline with a review thread", method: "pr.timeline", params: key, answer: (request) => ({ body: request.query.includes("PullRequestActivity") ? activity : oneThread }) },
  { file: "timeline/reviews-tail.json", name: "timeline completes a review thread tail", method: "pr.timeline", params: key, answer: (request) => ({ body: request.query.includes("PullRequestActivity") ? activity : request.query.includes("ReviewThreadComments") ? { data: { viewer: { login: "viewer" }, repository: { pullRequest: { id: "PR_7" } }, node: { __typename: "PullRequestReviewThread", pullRequest: { id: "PR_7" }, comments: { totalCount: 2, pageInfo: end, nodes: [tailComment] } } } } : tailThread }) },
  { file: "timeline/reviews-tail-limit.json", name: "timeline stops after 100 thread cursors", method: "pr.timeline", params: key, answer: (request) => ({ body: request.query.includes("PullRequestActivity") ? activity : request.query.includes("ReviewThreadComments") ? { data: { viewer: { login: "viewer" }, repository: { pullRequest: { id: "PR_7" } }, node: { __typename: "PullRequestReviewThread", pullRequest: { id: "PR_7" }, comments: { totalCount: 2, pageInfo: { hasNextPage: true, endCursor: String(Number(request.variables?.after) + 1) }, nodes: [] } } } } : longTail }) },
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
