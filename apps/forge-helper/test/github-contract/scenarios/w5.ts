import type { Scenario } from "../scenario.ts";

const key = { cwd: "/synthetic", host: "github.com", repository: "acme/web" };
const rate = { "x-ratelimit-resource": "core", "x-ratelimit-limit": "5000", "x-ratelimit-remaining": "0", "x-ratelimit-reset": "1796950800" };
export const scenarios: Scenario[] = [
  { file: "w5/spend-empty.json", name: "quota spend before any request", method: "quota.spend", params: {}, answer: () => ({ status: 599 }) },
  ...[
    ["parent", { full_name: "acme/web", fork: true, parent: { full_name: "upstream/web", name: "web", owner: { login: "upstream" } } }],
    ["non-fork", { full_name: "acme/web", fork: false }],
    ["malformed", { full_name: "acme/web", fork: true }],
  ].map(([name, body]): Scenario => ({ file: `w5/repository-${name}.json`, name: `repository parent ${name}`, method: "repository.parent", params: key, answer: () => ({ body }) })),
  ...[401, 403, 404].map((status): Scenario => ({ file: `w5/repository-${status}.json`, name: `repository parent ${status}`, method: "repository.parent", params: key, answer: () => ({ status, body: { message: "failure" } }) })),
  { file: "w5/repository-rate.json", name: "repository parent rate limit", method: "repository.parent", params: key, answer: () => ({ status: 403, headers: rate, body: { message: "API rate limit exceeded" } }) },
  { file: "w5/repository-enterprise.json", name: "repository parent enterprise", method: "repository.parent", params: { ...key, host: "ghe.example.com" }, answer: () => ({ body: { full_name: "acme/web", fork: false } }) },
  ...["ok", "pagination", "limit", "malformed", "401", "403", "404", "rate", "enterprise"].map((variant): Scenario => ({
    file: `w5/viewed-${variant}.json`, name: `viewed files ${variant}`, method: "pr.viewed_files",
    params: { ...key, host: variant === "enterprise" ? "ghe.example.com" : "github.com", number: 7 },
    answer: (request) => {
      if (["401", "403", "404"].includes(variant)) return { status: Number(variant), body: { message: "failure" } };
      if (variant === "rate") return { status: 403, headers: { ...rate, "x-ratelimit-resource": "graphql" }, body: { message: "API rate limit exceeded" } };
      const more = variant === "limit" || variant === "pagination" && request.index === 0;
      return { body: { data: { repository: { pullRequest: { files: { pageInfo: { hasNextPage: more, endCursor: more ? `cursor${request.index}` : null }, nodes: variant === "malformed" ? [null] : [{ path: `src/${request.index}.ts`, viewerViewedState: "VIEWED" }] } } } } } };
    },
  })),
  { file: "w5/providers.json", name: "provider status", method: "forge.providers", params: { cwd: "/synthetic" }, answer: () => ({ body: { id: 42, login: "octocat" } }) },
  ...["401", "403", "404", "rate", "malformed", "enterprise"].map((variant): Scenario => ({
    file: `w5/providers-${variant}.json`, name: `provider status ${variant}`, method: "forge.providers",
    params: { cwd: "/synthetic" },
    credential: { host: variant === "enterprise" ? "ghe.example.com" : "github.com" },
    answer: () => variant === "malformed" ? { body: { login: "octocat" } } : variant === "enterprise" ? { body: { id: 42, login: "octocat" } } : variant === "rate" ? { status: 403, headers: rate, body: { message: "API rate limit exceeded" } } : { status: Number(variant), body: { message: "failure" } },
  })),
  ...["ok", "401", "403", "404", "rate", "enterprise", "malformed"].map((variant): Scenario => ({
    file: `w5/watch-${variant}.json`, name: `watch batch ${variant}`, method: "pr.watch_fingerprints", params: { ...key, host: variant === "enterprise" ? "ghe.example.com" : "github.com", number: 7, items: [{ repository: "acme/web", number: 7 }] },
    answer: () => {
      if (["401", "403", "404"].includes(variant)) return { status: Number(variant), body: { message: "failure" } };
      if (variant === "rate") return { status: 403, headers: { ...rate, "x-ratelimit-resource": "graphql" }, body: { message: "API rate limit exceeded" } };
      const pullRequest = { number: 7, state: "OPEN", mergeable: "MERGEABLE", mergeStateStatus: "CLEAN", isDraft: false, headRefOid: "abc", updatedAt: "2026-01-01T00:00:00Z", comments: { totalCount: 1, nodes: [{ lastEditedAt: null }] }, reviews: { totalCount: 0, nodes: [] }, reviewThreads: { totalCount: 0 }, mergeQueueRemovals: { filteredCount: 0 }, commits: { nodes: [{ commit: { statusCheckRollup: null } }] } };
      return { body: { data: { p0: variant === "malformed" ? null : { nameWithOwner: "acme/web", pullRequest } } } };
    },
  })),
];
