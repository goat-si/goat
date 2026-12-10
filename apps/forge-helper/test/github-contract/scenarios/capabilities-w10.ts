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
