import type { Incoming, Reply, Scenario } from "../scenario.ts";

const key = { cwd: "/synthetic", host: "github.com", repository: "acme/web", number: 7 };
const ghe = { cwd: "/synthetic", host: "ghe.example.com", repository: "acme/web", number: 7 };
const quota = (resource: string, remaining: number) => ({ "x-ratelimit-resource": resource, "x-ratelimit-limit": "5000", "x-ratelimit-remaining": String(remaining), "x-ratelimit-reset": "1796950800" });
const user = (request: Incoming): Reply | undefined => request.path.endsWith("/user") ? { body: { id: 42, login: "octocat" }, headers: quota("core", 4999) } : undefined;

export const scenarios: Scenario[] = [
  { file: "identity/rest-user.json", name: "pr.routing_identity: GET /user names the account", method: "pr.routing_identity", params: key,
    answer: (request) => user(request) ?? { status: 599 } },
  { file: "identity/enterprise-rest-user.json", name: "pr.routing_identity on GitHub Enterprise Server uses /api/v3", method: "pr.routing_identity", params: ghe,
    answer: (request) => user(request) ?? { status: 599 } },
  { file: "identity/graphql-fallback.json", name: "pr.routing_identity: a 403 on /user falls back to the GraphQL viewer", method: "pr.routing_identity", params: key,
    answer: (request) => request.path.endsWith("/user") ? { status: 403, body: { message: "Resource not accessible by integration" } }
      : { body: { data: { viewer: { databaseId: 42, login: "octocat" } } }, headers: quota("graphql", 4990) } },
  { file: "identity/unauthorized.json", name: "pr.routing_identity: 401 is unavailable", method: "pr.routing_identity", params: key,
    answer: () => ({ status: 401, body: { message: "Bad credentials" } }) },
  { file: "identity/rate-limited.json", name: "pr.routing_identity: a primary rate limit answers rate_limited", method: "pr.routing_identity", params: key,
    answer: () => ({ status: 403, body: { message: "API rate limit exceeded" }, headers: quota("core", 0) }) },
  { file: "identity/invalid-user.json", name: "pr.routing_identity: an answer without a login is transport", method: "pr.routing_identity", params: key,
    answer: () => ({ body: { id: 42 } }) },
];
