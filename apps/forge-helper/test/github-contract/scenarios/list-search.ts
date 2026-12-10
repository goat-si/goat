import type { Incoming, Reply, Scenario } from "../scenario.ts";
import { createHash } from "node:crypto";

const list = { cwd: "/synthetic", host: "ghe.example.com", repository: "acme/web", scopeId: "scope", state: "open", involvement: "all", limit: 2 };
const search = { cwd: "/synthetic", host: "ghe.example.com", scopeId: "scope", state: "open", relation: "all", repositories: ["acme/web"], limit: 2 };
const quota = { "x-ratelimit-resource": "graphql", "x-ratelimit-limit": "5000", "x-ratelimit-remaining": "0", "x-ratelimit-reset": "1796950800" };
const row = (host: string, number = 7) => ({ number, title: "Example", url: `https://${host}/acme/web/pull/${number}`, author: { __typename: "User", login: "octocat", name: null, avatarUrl: "https://example.com/avatar" }, headRefName: "feature", baseRefName: "main", state: "OPEN", isDraft: false, mergeable: "MERGEABLE", reviewDecision: null, latestReviews: { nodes: [] }, additions: 2, deletions: 1, createdAt: "2026-12-01T00:00:00Z", updatedAt: "2026-12-10T00:00:00Z", mergedAt: null, repository: { nameWithOwner: "acme/web" }, reviewRequests: { nodes: [] }, labels: { nodes: [{ name: "bug", color: "aabbcc", description: null }] }, commits: { nodes: [] } });
const page = (nodes: unknown[]) => ({ pageInfo: { hasNextPage: false, endCursor: null }, nodes });
const success = (request: Incoming, host: string): Reply => request.path.endsWith("/user") ? { body: { id: 42, login: "octocat" } } : request.query.includes("PullRequestList(") ? { body: { data: { repository: { pullRequests: page([row(host)]) } } } } : { body: { data: { search: page([row(host)]) } } };
const fail = (status: number, body: unknown, headers?: Record<string, string>) => (request: Incoming): Reply => request.path.endsWith("/user") ? { body: { id: 42, login: "octocat" } } : { status, body, ...(headers ? { headers } : {}) };
const hash = (v: unknown) => createHash("sha256").update(JSON.stringify(v)).digest("hex");
const listCursor = { updatedBefore: "2026-12-10T00:00:00Z", delivered: 1, seenAt: [7], scopeHash: hash(["scope", "", "open", "all"]) };
const searchCursor = { updatedBefore: "2026-12-10T00:00:00Z", seenAt: [{ repository: "acme/web", number: 7 }], scopeHash: hash(["scope", "all", "open", ["acme/web"], [], ""]) };
export const scenarios: Scenario[] = [
  { file: "list/enterprise.json", name: "pr.list GHES row", method: "pr.list", params: list, answer: (r) => success(r, list.host) },
  { file: "list/filters.json", name: "pr.list filters", method: "pr.list", params: { ...list, author: "octocat", draft: false, review: "approved", checks: "passing", labels: ["bug"], query: "example" }, answer: (r) => success(r, list.host) },
  { file: "list/fallback.json", name: "pr.list search falls back to repository listing", method: "pr.list", params: list, answer: (r) => r.query.includes("PullRequestSearch(") ? { body: { data: { search: page([]) } } } : success(r, list.host) },
  { file: "list/dotcom.json", name: "pr.list github.com stack lookup", method: "pr.list", params: { ...list, host: "github.com" }, answer: (r) => r.query.includes("PullRequestSearch(") || r.path.endsWith("/user") ? success(r, "github.com") : { body: { data: {} } } },
  { file: "list/dotcom-two.json", name: "pr.list batched stack lookup", method: "pr.list", params: { ...list, host: "github.com" }, answer: (r) => r.path.endsWith("/user") ? { body: { id: 42, login: "octocat" } } : r.query.includes("PullRequestSearch(") ? { body: { data: { search: page([row("github.com"), row("github.com", 8)]) } } } : { body: { data: {} } } },
  { file: "list/cursor.json", name: "pr.list continues past seen boundary", method: "pr.list", params: { ...list, limit: 1, cursor: listCursor }, answer: (r) => r.path.endsWith("/user") ? { body: { id: 42, login: "octocat" } } : { body: { data: { search: page([row(list.host), row(list.host, 8), row(list.host, 9)]) } } } },
  { file: "list/pages.json", name: "pr.list collects multiple upstream pages", method: "pr.list", params: list, answer: (r) => r.path.endsWith("/user") ? { body: { id: 42, login: "octocat" } } : r.variables?.after === null ? { body: { data: { search: { pageInfo: { hasNextPage: true, endCursor: "next" }, nodes: [row(list.host)] } } } } : { body: { data: { search: page([row(list.host, 8)]) } } } },
  { file: "list/unauthorized.json", name: "pr.list 401", method: "pr.list", params: list, answer: () => ({ status: 401, body: { message: "Bad credentials" } }) },
  { file: "list/forbidden.json", name: "pr.list forbidden", method: "pr.list", params: list, answer: fail(403, { message: "Forbidden" }) },
  { file: "list/rate.json", name: "pr.list rate limit", method: "pr.list", params: list, answer: fail(403, { message: "API rate limit exceeded" }, quota) },
  { file: "list/not-found.json", name: "pr.list not found", method: "pr.list", params: list, answer: fail(404, { message: "Not Found" }) },
  { file: "list/malformed.json", name: "pr.list malformed", method: "pr.list", params: list, answer: fail(200, { data: { search: "bad" } }) },
  { file: "search/enterprise.json", name: "pr.search GHES row", method: "pr.search", params: search, answer: (r) => success(r, search.host) },
  { file: "search/viewer.json", name: "pr.search viewer relation", method: "pr.search", params: { ...search, relation: "authored" }, answer: (r) => success(r, search.host) },
  { file: "search/cursor.json", name: "pr.search continues past seen boundary", method: "pr.search", params: { ...search, limit: 1, cursor: searchCursor }, answer: () => ({ body: { data: { search: page([row(search.host), row(search.host, 8), row(search.host, 9)]) } } }) },
  { file: "search/coverage.json", name: "pr.search probes silent repository", method: "pr.search", params: search, answer: () => ({ body: { data: { search: page([]) } } }) },
  { file: "search/short-page.json", name: "pr.search stops at a short page with continuation", method: "pr.search", params: search, answer: () => ({ body: { data: { search: { pageInfo: { hasNextPage: true, endCursor: "next" }, nodes: [row(search.host)] } } } }) },
  { file: "search/unauthorized.json", name: "pr.search 401", method: "pr.search", params: search, answer: fail(401, { message: "Bad credentials" }) },
  { file: "search/forbidden.json", name: "pr.search forbidden", method: "pr.search", params: search, answer: fail(403, { message: "Forbidden" }) },
  { file: "search/rate.json", name: "pr.search rate limit", method: "pr.search", params: search, answer: fail(403, { message: "API rate limit exceeded" }, quota) },
  { file: "search/not-found.json", name: "pr.search not found", method: "pr.search", params: search, answer: fail(404, { message: "Not Found" }) },
  { file: "search/malformed.json", name: "pr.search malformed", method: "pr.search", params: search, answer: fail(200, { data: { search: "bad" } }) },
];
