import type { Scenario } from "../scenario.ts";

const sha = "a".repeat(40);
const layer = { number: 7, state: "open", head: { ref: "feature", sha } };
const stack = { number: 1, url: "https://github.com/acme/web/stacks/1", base: "main", pull_requests: [layer] };
const base: Scenario = {
  file: "actions-stack/permission.json", name: "stack update permission refused", method: "pr.run_action",
  params: { cwd: "/synthetic", host: "github.com", repository: "acme/web", number: 7, action: "update-branch", stackNumber: 1, expectedStackHeads: [{ number: 7, headSha: sha }] },
  answer: (r) => r.index === 0 ? { body: [stack] } : { body: { data: { _0_repository: { pullRequest: { headRepository: { viewerPermission: "READ" }, maintainerCanModify: false } } } } },
};
export const scenarios: Scenario[] = [base,
  { ...base, file: "actions-stack/not-top.json", name: "stack update not top", answer: () => ({ body: [{ ...stack, pull_requests: [layer, { ...layer, number: 8 }] }] }) },
  { ...base, file: "actions-stack/closed.json", name: "stack update closed", answer: () => ({ body: [{ ...stack, pull_requests: [{ ...layer, state: "closed" }] }] }) },
  { ...base, file: "actions-stack/moved.json", name: "stack update stale head", params: { ...base.params, expectedStackHeads: [{ number: 7, headSha: "b".repeat(40) }] } },
  { ...base, file: "actions-stack/malformed.json", name: "stack update malformed", answer: () => ({ body: [{ number: 1 }] }) },
  { ...base, file: "actions-stack/empty.json", name: "stack update empty", answer: () => ({ body: [] }) },
  { ...base, file: "actions-stack/enterprise.json", name: "stack update enterprise", params: { ...base.params, host: "ghe.example.com" } },
  { ...base, file: "actions-stack/multiple-permission.json", name: "stack update multiple permission", params: { ...base.params, number: 8, expectedStackHeads: [{ number: 7, headSha: sha }, { number: 8, headSha: "b".repeat(40) }] }, answer: (r) => r.index === 0 ? { body: [{ ...stack, pull_requests: [layer, { ...layer, number: 8, head: { ref: "upper", sha: "b".repeat(40) } }] }] } : { body: { data: { _0_repository: { pullRequest: { headRepository: { viewerPermission: "WRITE" }, maintainerCanModify: false } }, _1_repository: { pullRequest: { headRepository: { viewerPermission: "READ" }, maintainerCanModify: false } } } } } },
  ...[401, 403, 404, 429].map((status): Scenario => ({ ...base, file: `actions-stack/http-${status}.json`, name: `stack update HTTP ${status}`, answer: () => ({ status, body: { message: "refused" }, ...(status === 429 ? { headers: { "x-ratelimit-remaining": "0", "x-ratelimit-reset": "1796950800" } } : {}) }) })),
  ...[401, 403, 404, 429].map((status): Scenario => ({ ...base, file: `actions-stack/access-${status}.json`, name: `stack access HTTP ${status}`, answer: (r) => r.index === 0 ? base.answer(r) : ({ status, body: { message: "refused" }, ...(status === 429 ? { headers: { "x-ratelimit-remaining": "0", "x-ratelimit-reset": "1796950800" } } : {}) }) })),
];
