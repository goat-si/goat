import { coreResponse } from "../../../../../packages/v1/source-control-github/src/server/gitHubPullRequestTestFixtures.ts";
import type { Incoming, Reply, Scenario } from "../scenario.ts";

const key = { cwd: "/synthetic", host: "github.com", repository: "acme/web", number: 7 };
const answer = (r: Incoming): Reply => {
  if (r.query.includes("PullRequestCore")) return { body: coreResponse({ state: "CLOSED" }) };
  if (r.query.includes("PullRequestAssignees")) return { body: { data: { repository: { assignableUsers: { nodes: [], pageInfo: { hasNextPage: false } }, pullRequest: { assignees: { nodes: [], pageInfo: { hasNextPage: false } } } } } } };
  if (r.query.includes("MergeQueueState")) return { body: { data: { repository: { autoMergeAllowed: false, pullRequest: { id: "PR_1", headRefOid: "abc123", isMergeQueueEnabled: true, mergeQueueEntry: null } } } } };
  if (r.query.includes("RequiredCheckContexts")) return { body: { data: { repository: { pullRequest: { headRefOid: "abc123", baseRef: { name: "main", branchProtectionRule: null, rules: { nodes: [], pageInfo: { hasNextPage: false, endCursor: null } } }, commits: { nodes: [] } } } } } };
  if (r.query.includes("PullRequestClosingIssues")) return { body: { data: { repository: { pullRequest: { closingIssuesReferences: { totalCount: 0, nodes: [] } } } } } };
  if (r.path.endsWith("/issues/7")) return { body: { number: 7, url: "https://api.github.com/repos/acme/web/issues/7", milestone: null } };
  return { status: 599 };
};
const scenario = (slug: string, fn: (r: Incoming) => Reply, host = "github.com"): Scenario => ({ file: `detail/${slug}.json`, name: `detail ${slug}`, method: "pr.detail", params: { ...key, host }, answer: fn });
const coreError = (status: number) => (r: Incoming): Reply => r.query.includes("PullRequestCore") ? { status, body: { message: "refused" } } : answer(r);
export const scenarios: Scenario[] = [
  scenario("happy", answer),
  ...[401,403,404].map(status => scenario(`core-${status}`, coreError(status))),
  scenario("core-rate", r => r.query.includes("PullRequestCore") ? { status: 403, headers: { "x-ratelimit-resource": "graphql", "x-ratelimit-remaining": "0", "x-ratelimit-reset": "1796950800" }, body: { message: "API rate limit exceeded" } } : answer(r)),
  scenario("core-malformed", r => r.query.includes("PullRequestCore") ? { body: { data: { repository: { pullRequest: { number: 7 } } } } } : answer(r)),
  scenario("queue-error", r => r.query.includes("MergeQueueState") ? { status: 403 } : answer(r)),
  scenario("queue-stale", r => r.query.includes("MergeQueueState") ? { body: { data: { repository: { autoMergeAllowed: true, pullRequest: { id: "PR_1", headRefOid: "stale", isMergeQueueEnabled: true, mergeQueueEntry: null } } } } } : answer(r)),
  scenario("policy-error", r => r.query.includes("RequiredCheckContexts") ? { status: 403 } : answer(r)),
  scenario("closing-error", r => r.query.includes("PullRequestClosingIssues") ? { status: 403 } : answer(r)),
  scenario("assignees-rate", r => r.query.includes("PullRequestAssignees") ? { status: 403, headers: { "x-ratelimit-resource": "graphql", "x-ratelimit-remaining": "0", "x-ratelimit-reset": "1796950800" }, body: { message: "API rate limit exceeded" } } : answer(r)),
  scenario("assignees-error", r => r.query.includes("PullRequestAssignees") ? { status: 403 } : answer(r)),
  scenario("milestone-error", r => r.path.endsWith("/issues/7") ? { status: 403 } : answer(r)),
  scenario("policy-pages", r => r.query.includes("RequiredCheckContexts") ? { body: { data: { repository: { pullRequest: { headRefOid: "abc123", baseRef: { name: "main", branchProtectionRule: { requiresStatusChecks: true, requiredStatusChecks: [{ context: "build", app: null }] }, rules: { nodes: [{ type: "REQUIRED_STATUS_CHECKS", parameters: { __typename: "RequiredStatusChecksParameters", requiredStatusChecks: [{ context: r.variables?.after ? "test" : "lint", integrationId: 22 }] } }], pageInfo: { hasNextPage: !r.variables?.after, endCursor: r.variables?.after ? null : "cursor1" } } }, commits: { nodes: [] } } } } } } : answer(r)),
  scenario("policy-incomplete", r => r.query.includes("RequiredCheckContexts") ? { body: { data: { repository: { pullRequest: { headRefOid: "abc123", baseRef: { name: "main", branchProtectionRule: null, rules: { nodes: [{type: "REQUIRED_WORKFLOWS"}], pageInfo: { hasNextPage: false, endCursor: null } } }, commits: { nodes: [] } } } } } } : answer(r)),
  scenario("closing-valid", r => r.query.includes("PullRequestClosingIssues") ? { body: { data: { repository: { pullRequest: { closingIssuesReferences: { totalCount: 2, nodes: [{number: 3, title: "Fix issue", state: "OPEN", url: "https://github.com/acme/web/issues/3", repository: { nameWithOwner: "acme/web" } }] } } } } } } : answer(r)),
  scenario("policy-second-page-fails", r => r.query.includes("RequiredCheckContexts") ? (r.variables?.after ? { status: 403 } : { body: { data: { repository: { pullRequest: { headRefOid: "abc123", baseRef: { name: "main", branchProtectionRule: null, rules: { nodes: [], pageInfo: { hasNextPage: true, endCursor: "cursor1" } } }, commits: { nodes: [] } } } } } }) : answer(r)),
  scenario("closing-invalid", r => r.query.includes("PullRequestClosingIssues") ? { body: { data: { repository: { pullRequest: { closingIssuesReferences: { totalCount: 1, nodes: [{number: 3, title: "wrong", state: "OPEN", url: "https://evil.example/issues/3", repository: { nameWithOwner: "acme/web" } }] } } } } } } : answer(r)),
  scenario("enterprise", r => {
    if (r.query.includes("PullRequestCore")) return { body: coreResponse({ state: "CLOSED", url: "https://ghe.example.com/acme/web/pull/7" }) };
    if (r.path.endsWith("/issues/7")) return { body: { number: 7, url: "https://ghe.example.com/api/v3/repos/acme/web/issues/7", milestone: null } };
    return answer(r);
  }, "ghe.example.com"),
];
