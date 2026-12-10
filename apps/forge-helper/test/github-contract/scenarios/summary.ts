import type { Scenario } from "../scenario.ts";

const key = { cwd: "/synthetic", host: "github.com", repository: "acme/web", number: 7 };
const pr = (host: string) => ({ number: 7, title: "Improve things", url: `https://${host}/acme/web/pull/7`, state: "OPEN", isDraft: false, mergeable: "MERGEABLE", reviewDecision: "APPROVED", additions: 3, deletions: 1, changedFiles: 2, updatedAt: "2026-12-10T00:00:00.000Z", mergedAt: null, closedAt: null, headRefName: "feature", baseRefName: "main", author: { __typename: "User", login: "octocat", name: "Octocat", avatarUrl: "https://avatars.example.com/a" }, latestReviews: { nodes: [] }, commits: { nodes: [{ commit: { statusCheckRollup: { state: "SUCCESS" } } }] }, stack: null, stackEntry: null });
const scenario = (file: string, name: string, answer: Scenario["answer"], host = "github.com"): Scenario => ({ file: `summary/${file}.json`, name, method: "pr.get", params: { ...key, host }, answer });
export const scenarios: Scenario[] = [
  scenario("happy", "pr.get returns a summary", () => ({ body: { data: { repository: { pullRequest: pr("github.com") } } } })),
  scenario("enterprise", "pr.get uses the enterprise GraphQL endpoint", () => ({ body: { data: { repository: { pullRequest: pr("ghe.example.com") } } } }), "ghe.example.com"),
  scenario("unauthorized", "pr.get maps 401", () => ({ status: 401, body: { message: "Bad credentials" } })),
  scenario("forbidden", "pr.get maps 403", () => ({ status: 403, body: { message: "Forbidden" } })),
  scenario("rate", "pr.get maps primary rate limit", () => ({ status: 403, headers: { "x-ratelimit-resource": "graphql", "x-ratelimit-limit": "5000", "x-ratelimit-remaining": "0", "x-ratelimit-reset": "1796950800" }, body: { message: "API rate limit exceeded" } })),
  scenario("not-found", "pr.get maps missing pull request", () => ({ body: { data: { repository: { pullRequest: null } } } })),
  scenario("malformed", "pr.get rejects a malformed answer", () => ({ body: { data: { repository: { pullRequest: { number: 7 } } } } })),
  scenario("malformed-nested", "pr.get rejects malformed check rollup", () => ({ body: { data: { repository: { pullRequest: { ...pr("github.com"), commits: { nodes: [{ commit: { statusCheckRollup: { state: 4 } } }] } } } } } })),
  scenario("invalid-enum", "pr.get maps an unknown mergeable state", () => ({ body: { data: { repository: { pullRequest: { ...pr("github.com"), mergeable: "SOMETHING" } } } } })),
  scenario("invalid-date", "pr.get rejects a non-string timestamp", () => ({ body: { data: { repository: { pullRequest: { ...pr("github.com"), updatedAt: 123 } } } } })),
  scenario("malformed-root", "pr.get rejects missing repository field", () => ({ body: { data: {} } })),
  scenario("unsupported-stack", "pr.get handles a server rejecting stack fields", () => ({ body: { errors: [{ message: "Cannot query field 'stack' on type 'PullRequest'.", type: "GRAPHQL_VALIDATION_FAILED" }] } })),
  scenario("wrong-url", "pr.get rejects another repository URL", () => ({ body: { data: { repository: { pullRequest: { ...pr("github.com"), url: "https://github.com/acme/other/pull/7" } } } } })),
  scenario("review-and-checks", "pr.get maps review and pending checks", () => ({ body: { data: { repository: { pullRequest: { ...pr("github.com"), author: null, reviewDecision: "REVIEW_REQUIRED", latestReviews: { nodes: [{ state: "CHANGES_REQUESTED", isMinimized: false, author: { __typename: "User", login: "alice" } }] }, commits: { nodes: [{ commit: { statusCheckRollup: { state: "PENDING" } } }] } } } } } })),
];
