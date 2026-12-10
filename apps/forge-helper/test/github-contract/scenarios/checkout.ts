import { coreResponse } from "../../../../../packages/v1/source-control-github/src/server/gitHubPullRequestTestFixtures.ts";
import type { Scenario } from "../scenario.ts";

const key = { cwd: "/synthetic", host: "github.com", repository: "acme/web", number: 7 };
const scenario = (file: string, name: string, answer: Scenario["answer"], host = "github.com"): Scenario => ({ file: `checkout/${file}.json`, name, method: "pr.checkout_info", params: { ...key, host }, answer });
export const scenarios: Scenario[] = [
  scenario("happy", "checkout returns the pull ref", () => ({ body: coreResponse({ state: "CLOSED" }) })),
  scenario("enterprise", "checkout on GitHub Enterprise Server", () => ({ body: coreResponse({ state: "CLOSED", url: "https://ghe.example.com/acme/web/pull/7" }) }), "ghe.example.com"),
  scenario("open", "checkout reads unfinished workflow runs", (request) => request.query ? { body: coreResponse() } : { body: { total_count: 0, workflow_runs: [] } }),
  scenario("fork", "checkout reads fork workflow approvals", (request) => {
    if (request.query.includes("PullRequestCore")) return { body: coreResponse({ isCrossRepository: true, headRepositoryOwner: { __typename: "User", login: "alice" }, headRepository: { nameWithOwner: "alice/web", viewerPermission: "WRITE" }, headRef: { id: "REF" } }) };
    if (request.query.includes("PullRequestHeads")) return { body: { data: { repository: { pullRequests: { nodes: [{ number: 7, headRefOid: "abc123", isCrossRepository: true, headRepositoryOwner: { __typename: "User", login: "alice" } }], pageInfo: { hasNextPage: false, endCursor: null } } } } } };
    return { body: { total_count: 0, workflow_runs: [] } };
  }),
  scenario("fork-heads-forbidden", "checkout tolerates an unavailable fork head list", (request) => {
    if (request.query.includes("PullRequestCore")) return { body: coreResponse({ isCrossRepository: true, headRepositoryOwner: { __typename: "User", login: "alice" }, headRepository: { nameWithOwner: "alice/web", viewerPermission: "WRITE" }, headRef: { id: "REF" } }) };
    if (request.query.includes("PullRequestHeads")) return { status: 403, body: { message: "Forbidden" } };
    return { body: { total_count: 0, workflow_runs: [] } };
  }),
  scenario("missing-pull-ref", "checkout tolerates a missing comparison pull ref", () => ({ body: { ...coreResponse({ state: "CLOSED", baseRef: { compare: null } }), errors: [{ type: "NOT_FOUND", message: "Could not resolve to a Ref", path: ["repository", "pullRequest", "baseRef", "compare"] }] } })),
  scenario("reviewer-refused", "checkout retries when requested reviewers are forbidden", (request) => request.index === 0
    ? { body: { ...coreResponse({ state: "CLOSED" }), errors: [{ type: "FORBIDDEN", message: "Reviewers forbidden", path: ["repository", "pullRequest", "reviewRequests", "nodes", 0, "requestedReviewer"] }] } }
    : { body: coreResponse({ state: "CLOSED" }) }),
  scenario("forged-reviewer-message", "checkout does not retry a forged error message", () => ({ body: { errors: [{ type: "FORBIDDEN", message: "no (at repository.pullRequest.reviewRequests.nodes.0.requestedReviewer)" }] } })),
  scenario("checks-pages", "checkout walks paginated check contexts", (request) => {
    if (request.query.includes("PullRequestCore")) return { body: coreResponse({ state: "CLOSED", commits: { nodes: [{ commit: { statusCheckRollup: { contexts: { nodes: [], pageInfo: { hasNextPage: true } } } } }] } }) };
    if (request.query.includes("PullRequestCheckContexts")) return { body: { data: { repository: { pullRequest: { headRefOid: "abc123", commits: { nodes: [{ commit: { statusCheckRollup: { contexts: { nodes: [], pageInfo: { hasNextPage: false, endCursor: null } } } } }] } } } } } };
    return { status: 599 };
  }),
  scenario("checks-head-changed", "checkout rejects checks from a different head", (request) => {
    if (request.query.includes("PullRequestCore")) return { body: coreResponse({ state: "CLOSED", commits: { nodes: [{ commit: { statusCheckRollup: { contexts: { nodes: [], pageInfo: { hasNextPage: true } } } } }] } }) };
    return { body: { data: { repository: { pullRequest: { headRefOid: "different", commits: { nodes: [{ commit: { statusCheckRollup: { contexts: { nodes: [], pageInfo: { hasNextPage: false, endCursor: null } } } } }] } } } } } };
  }),
  scenario("unauthorized", "checkout maps 401", () => ({ status: 401, body: { message: "Bad credentials" } })),
  scenario("forbidden", "checkout maps 403", () => ({ status: 403, body: { message: "Forbidden" } })),
  scenario("rate", "checkout maps primary rate limit", () => ({ status: 403, headers: { "x-ratelimit-resource": "graphql", "x-ratelimit-limit": "5000", "x-ratelimit-remaining": "0", "x-ratelimit-reset": "1796950800" }, body: { message: "API rate limit exceeded" } })),
  scenario("not-found", "checkout maps missing pull request", () => ({ body: { data: { repository: null } } })),
  scenario("malformed", "checkout rejects malformed core", () => ({ body: { data: { repository: { pullRequest: { number: 7 } } } } })),
  scenario("malformed-check", "checkout rejects malformed check context", () => ({ body: coreResponse({ state: "CLOSED", commits: { nodes: [{ commit: { statusCheckRollup: { contexts: { nodes: [{ __typename: "CheckRun", name: "bad" }], pageInfo: { hasNextPage: false } } } } }] } }) })),
];
