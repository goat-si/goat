import type { Incoming, Reply, Scenario } from "../scenario.ts";

const key = { cwd: "/synthetic", host: "github.com", repository: "acme/web", number: 7 };
const actor = { id: "U_1", login: "alice", name: "Alice", avatarUrl: "https://avatars.githubusercontent.com/u/1" };
const milestone = { number: 2, title: "Release", description: null, due_on: null, state: "open", url: "https://api.github.com/repos/acme/web/milestones/2" };
const issue = { number: 7, url: "https://api.github.com/repos/acme/web/issues/7", milestone };
const answer = (r: Incoming): Reply => {
  if (r.query.includes("AssigneePermission")) return { body: { data: { repository: { viewerPermission: "WRITE" } } } };
  if (r.query.includes("AssigneeIdentity")) return { body: { data: { node: { __typename: "User", id: "U_1", login: "alice" } } } };
  if (r.query.includes("AssigneeCandidates")) return { body: { data: { repository: { assignableUsers: { nodes: [actor], pageInfo: { hasNextPage: false } }, pullRequest: { assignees: { nodes: [], pageInfo: { hasNextPage: false } } } } } } };
  if (r.path.includes("/milestones?")) return { body: [milestone] };
  if (r.path.endsWith("/milestones/2")) return { body: milestone };
  if (r.path.endsWith("/issues/7/assignees")) return { body: {} };
  if (r.path.endsWith("/issues/7")) return { body: issue };
  return { status: 599 };
};
const methods = [
  { method: "pr.assignee_candidates", params: {} },
  { method: "pr.set_assignees", params: { assignees: ["U_1"], assigned: true } },
  { method: "pr.milestone_candidates", params: {} },
  { method: "pr.set_milestone", params: { milestone: 2 } },
];
const cases: Scenario[] = methods.flatMap(({ method, params }) => {
  const slug = method.slice(3).replaceAll("_", "-");
  return [
    { file: `people/${slug}-happy.json`, name: `${method} happy`, method, params: { ...key, ...params }, answer },
    ...[401, 403, 404].map((status) => ({ file: `people/${slug}-${status}.json`, name: `${method} ${status}`, method, params: { ...key, ...params }, answer: () => ({ status, body: { message: "refused" } }) })),
    { file: `people/${slug}-rate.json`, name: `${method} rate limited`, method, params: { ...key, ...params }, answer: () => ({ status: 403, body: { message: "API rate limit exceeded" }, headers: { "x-ratelimit-remaining": "0", "x-ratelimit-reset": "1796950800" } }) },
    { file: `people/${slug}-malformed.json`, name: `${method} malformed`, method, params: { ...key, ...params }, answer: () => ({ body: {} }) },
  ];
});

const gheKey = { ...key, host: "ghe.example.com" };
const gheAnswer = (r: Incoming): Reply => {
  const result = answer(r);
  if (result === "close" || !result.body) return result;
  return { ...result, body: JSON.parse(JSON.stringify(result.body).replaceAll("https://api.github.com", "https://ghe.example.com/api/v3")) };
};
export const scenarios: Scenario[] = [...cases,
  ...methods.map(({ method, params }) => ({ file: `people/${method.slice(3).replaceAll("_", "-")}-ghe.json`, name: `${method} enterprise`, method, params: { ...gheKey, ...params }, answer: gheAnswer })),
  { file: "people/set-assignees-denied.json", name: "assignee write requires permission", method: "pr.set_assignees", params: { ...key, assignees: ["U_1"], assigned: true }, answer: () => ({ body: { data: { repository: { viewerPermission: "READ" } } } }) },
  { file: "people/set-milestone-denied.json", name: "milestone write requires permission", method: "pr.set_milestone", params: { ...key, milestone: 2 }, answer: () => ({ body: { data: { repository: { viewerPermission: "READ" } } } }) },
  { file: "people/set-milestone-bad-result.json", name: "milestone write verifies the result", method: "pr.set_milestone", params: { ...key, milestone: 2 }, answer: (r) => r.method === "PATCH" ? { body: { ...issue, milestone: null } } : answer(r) },
  { file: "people/milestone-pagination.json", name: "milestone search follows next page", method: "pr.milestone_candidates", params: { ...key, query: "release" }, answer: (r) => r.path.includes("/milestones?") && r.path.includes("page=1") ? { body: [], headers: { link: '<https://api.github.com/repos/acme/web/milestones?page=2>; rel="next"' } } : answer(r) },
  { file: "people/milestone-truncated.json", name: "unfiltered milestone list reports next page", method: "pr.milestone_candidates", params: key, answer: (r) => r.path.includes("/milestones?") ? { body: [milestone], headers: { link: '<https://api.github.com/repos/acme/web/milestones?page=2>; rel="next"' } } : answer(r) },
  { file: "people/assignee-truncated.json", name: "assignable user list reports truncation", method: "pr.assignee_candidates", params: key, answer: () => ({ body: { data: { repository: { assignableUsers: { nodes: [actor], pageInfo: { hasNextPage: true } }, pullRequest: { assignees: { nodes: [], pageInfo: { hasNextPage: false } } } } } } }) },
  { file: "people/set-assignees-unknown.json", name: "unanswered assignee mutation is unknown", method: "pr.set_assignees", params: { ...key, assignees: ["U_1"], assigned: true }, answer: (r) => r.path.endsWith("/issues/7/assignees") ? "close" : answer(r) },
  { file: "people/assignee-incomplete.json", name: "assignee list refuses incomplete assigned list", method: "pr.assignee_candidates", params: key, answer: () => ({ body: { data: { repository: { assignableUsers: { nodes: [], pageInfo: { hasNextPage: false } }, pullRequest: { assignees: { nodes: [], pageInfo: { hasNextPage: true } } } } } } }) },
];
