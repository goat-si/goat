import type { Scenario } from "../scenario.ts";

const key = { cwd: "/synthetic", host: "github.com", repository: "acme/web", number: 7 };
const activity = { data: { repository: { pullRequest: { author: null, commits: { nodes: [] }, comments: { nodes: [], pageInfo: { hasNextPage: false, endCursor: null } }, reviews: { nodes: [], pageInfo: { hasNextPage: false, endCursor: null } } } } } };
export const scenarios: Scenario[] = [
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
