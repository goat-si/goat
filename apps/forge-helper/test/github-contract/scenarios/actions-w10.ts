import type { Scenario } from "../scenario.ts";

const key = { cwd: "/synthetic", host: "github.com", repository: "acme/web", number: 7 };
const sha = "a".repeat(40);
const actions = ["merge", "close", "reopen", "ready", "draft", "update-branch", "enable-auto-merge", "disable-auto-merge", "rerun-failed-checks", "rerun-all-checks", "cancel-workflow-run", "dispatch-workflow", "approve-deployment", "reject-deployment", "dismiss-review", "enqueue-merge-queue", "dequeue-merge-queue"];
export const scenarios: Scenario[] = actions.map((action) => ({
  file: `actions/${action}-unauthorized.json`, name: `${action}: upstream 401`, method: "pr.run_action",
  params: { ...key, action, ...(["merge", "rerun-failed-checks", "rerun-all-checks", "cancel-workflow-run", "dispatch-workflow", "approve-deployment", "reject-deployment", "enqueue-merge-queue", "dequeue-merge-queue"].includes(action) ? { headSha: sha } : {}), ...(action === "cancel-workflow-run" ? { runId: 123 } : {}),
    ...(action === "dispatch-workflow" ? { workflowId: 123, workflowInputs: {} } : {}),
    ...(["approve-deployment", "reject-deployment"].includes(action) ? { runId: 123, environmentIds: [1] } : {}),
    ...(action === "dismiss-review" ? { reviewId: "PRR_1", message: "reason" } : {}) },
  answer: () => ({ status: 401, body: { message: "Bad credentials" } }),
}));
