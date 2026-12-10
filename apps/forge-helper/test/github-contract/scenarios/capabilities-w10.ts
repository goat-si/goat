import type { Scenario } from "../scenario.ts";
import { coreResponse } from "../../../../../packages/v1/source-control-github/src/server/gitHubPullRequestTestFixtures.ts";

const key = { cwd: "/synthetic", host: "github.com", repository: "acme/web", number: 7 };
const methods = ["pr.capabilities", "pr.merge_hold"];
export const scenarios: Scenario[] = methods.flatMap((method) => {
  const slug = method.slice(3).replaceAll("_", "-");
  const statusCases = [401, 403, 404].map((status) => ({
    file: `capabilities/${slug}-${status}.json`,
    name: `${method}: upstream ${status}`,
    method,
    params: key,
    answer: () => ({ status, body: { message: "refused" } }),
  }));
  return [...statusCases,
    { file: `capabilities/${slug}-rate.json`, name: `${method}: rate limit`, method, params: key,
      answer: () => ({ status: 403, body: { message: "API rate limit exceeded" }, headers: { "x-ratelimit-remaining": "0", "x-ratelimit-reset": "1796950800" } }) },
    { file: `capabilities/${slug}-malformed.json`, name: `${method}: malformed upstream`, method, params: key,
      answer: () => ({ body: { data: {} } }) },
    { file: `capabilities/${slug}-enterprise-401.json`, name: `${method}: enterprise 401`, method,
      params: { ...key, host: "ghe.example.com" }, answer: () => ({ status: 401, body: { message: "refused" } }) },
  ];
});

scenarios.push(...[
  { file: "capabilities/merge-hold-clear.json", name: "no merge hold", method: "pr.merge_hold", params: key,
    answer: () => ({ body: coreResponse({ state: "CLOSED", body: "Ready to merge" }) }) },
  { file: "capabilities/merge-hold-draft.json", name: "draft holds merge", method: "pr.merge_hold", params: key,
    answer: () => ({ body: coreResponse({ state: "CLOSED", isDraft: true }) }) },
  { file: "capabilities/merge-hold-description.json", name: "description holds merge", method: "pr.merge_hold", params: key,
    answer: () => ({ body: coreResponse({ state: "CLOSED", body: "HOLD until green" }) }) },
]);

for (const [slug, body] of Object.entries({ heading: "## HOLD waiting", list: "- HOLD waiting", fenced: "```\nHOLD waiting\n```", comment: "<!--\nHOLD waiting\n-->" })) scenarios.push({ file: `capabilities/merge-hold-${slug}.json`, name: `hold ${slug}`, method: "pr.merge_hold", params: key, answer: () => ({ body: coreResponse({ state: "CLOSED", body }) }) });

for (const [slug, host, permission, draft] of [
  ["happy", "github.com", "WRITE", false], ["read-only", "github.com", "READ", false],
  ["triage", "github.com", "TRIAGE", false], ["draft", "github.com", "WRITE", true],
  ["enterprise", "ghe.example.com", "WRITE", false],
] as const) scenarios.push({ file: `capabilities/capabilities-${slug}.json`, name: `capabilities ${slug}`, method: "pr.capabilities", params: { ...key, host }, answer: (r) => {
  if (r.query.includes("AssigneePermission")) return { body: { data: { repository: { viewerPermission: permission } } } };
  if (r.query.includes("PullRequestCore")) { const body = coreResponse({ state: "CLOSED", isDraft: draft, url: `https://${host}/acme/web/pull/7` }); body.data.repository.viewerPermission = permission; return { body }; }
  if (r.path.endsWith("/user")) return { body: { id: 42, login: "octocat" } };
  return { status: 599 };
} });

for (const [slug, override] of Object.entries({
  label: { labels: { nodes: [{ name: " Don’t Merge ", color: "abcdef", description: null }] } },
  incomplete: { labels: { nodes: [], totalCount: 1, pageInfo: { hasNextPage: true } } },
  html: { body: "<div>\nHOLD waiting\n</div>" },
  inline: { body: "**HOLD** [until](https://example.com)" },
})) scenarios.push({ file: `capabilities/merge-hold-${slug}.json`, name: `hold ${slug}`, method: "pr.merge_hold", params: key, answer: () => ({ body: coreResponse({ state: "CLOSED", ...override }) }) });

scenarios.push({ file: "capabilities/capabilities-fallback.json", name: "viewer fallback after core error", method: "pr.capabilities", params: key, answer: r => {
  if (r.query.includes("AssigneePermission")) return { body: { data: { repository: { viewerPermission: "WRITE" } } } };
  if (r.query.includes("PullRequestCore")) return r.index === 2 ? { status: 403 } : { body: coreResponse({state:"CLOSED"}) };
  if (r.query.includes("ViewerPermissions")) return { body: {data:{repository:{mergeCommitAllowed:true,squashMergeAllowed:false,rebaseMergeAllowed:true,autoMergeAllowed:true,viewerPermission:"READ",pullRequest:{viewerCanUpdate:false,viewerDidAuthor:false,headRepository:null}}}} };
  if (r.path.endsWith("/user")) return { body: { id: 42, login: "octocat" } };
  return { status: 599 };
} });

for (const [slug, changes, permissionFailure] of [
  ["same-repository", { headRepository: { nameWithOwner: "acme/web", viewerPermission: "WRITE" }, headRef: { id: "R" } }, -1],
  ["fork", { headRepository: { nameWithOwner: "octocat/web", viewerPermission: "WRITE" }, headRef: { id: "R" } }, -1],
  ["held-label", { labels: {nodes:[{name:"do not merge",color:"abcdef",description:null}]} }, -1],
  ["incomplete-labels", { labels: {nodes:[],totalCount:1,pageInfo:{hasNextPage:true}} }, -1],
  ["optional-milestone-error", {}, 0],
  ["optional-assignee-error", {}, 1],
] as const) scenarios.push({ file: `capabilities/capabilities-${slug}.json`, name: `capabilities ${slug}`, method: "pr.capabilities", params: key, answer: r => {
  if (r.query.includes("AssigneePermission")) return r.index === permissionFailure ? { status: 403 } : { body: { data: { repository: { viewerPermission: "WRITE" } } } };
  if (r.query.includes("PullRequestCore")) return {body:coreResponse({state:"CLOSED",...changes})};
  if (r.path.endsWith("/user")) return {body:{id:42,login:"octocat"}};
  return {status:599};
} });
scenarios.push({file:"capabilities/merge-hold-list-paragraph.json", name:"hold in continued list paragraph", method:"pr.merge_hold", params:key, answer:()=>({body:coreResponse({state:"CLOSED",body:"- a\n\n    HOLD"})})});
