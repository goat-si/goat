import { coreResponse } from "../../../../../packages/v1/source-control-github/src/server/gitHubPullRequestTestFixtures.ts";
import { at, type Scenario } from "../scenario.ts";
const sha = "a".repeat(40);
const key = { cwd: "/synthetic", host: "github.com", repository: "acme/web", number: 7 };
const run = { id: 42, head_sha: sha, status: "waiting", conclusion: null, event: "pull_request", head_branch: "feature", head_repository: { full_name: "acme/web" }, repository: { full_name: "acme/web" }, pull_requests: [{ number: 7 }] };
const core = (host: string) => coreResponse({ state: "CLOSED", headRefOid: sha, headRepository: { nameWithOwner: "acme/web", viewerPermission: "WRITE" }, url: `https://${host}/acme/web/pull/7` });
const scenario = (file: string, action: string, answer: Scenario["answer"], extra: Record<string, unknown> = {}, host = "github.com"): Scenario => ({ file: `actions-ci/${file}.json`, name: file, method: "pr.run_action", params: { ...key, host, action, headSha: sha, ...extra }, answer });
const cancel = (status: string, host = "github.com"): Scenario["answer"] => (req) => req.query ? { body: core(host) } : req.method === "GET" ? { body: { ...run, status } } : { status: 202 };
const deployment = (host = "github.com"): Scenario["answer"] => (req) => req.query ? { body: core(host) } : req.method === "POST" ? { body: [{ id: 8, sha }] } : req.url.includes("pending_deployments") ? { body: [{ environment: { id: 3, name: "prod" }, current_user_can_approve: true }] } : { body: run };
const checkedCore = (host: string) => coreResponse({ state: "CLOSED", headRefOid: sha, headRepository: { nameWithOwner: "acme/web", viewerPermission: "WRITE" }, url: `https://${host}/acme/web/pull/7`, commits: { nodes: [{ commit: { statusCheckRollup: { contexts: { nodes: [{ __typename: "StatusContext", context: "build", state: "FAILURE", targetUrl: `https://${host}/acme/web/actions/runs/42`, createdAt: "2026-12-01T01:00:00Z", description: null }], pageInfo: { hasNextPage: false } } } } }] } });
const rerun = (host = "github.com", status = 201): Scenario["answer"] => (req) => req.query ? { body: checkedCore(host) } : req.method === "GET" ? { body: { ...run, status: "completed", conclusion: "failure" } } : { status };
const dispatch = (host = "github.com", postStatus = 204): Scenario["answer"] => (req) => {
 if (req.query) return { body: core(host) };
 if (req.path.includes("git/ref/heads/")) return { body: { object: { sha } } };
 if (req.path.includes("actions/workflows?")) return { body: { total_count: 1, workflows: [{ id: 10, name: "Deploy", path: ".github/workflows/deploy.yml", state: "active" }] } };
 if (req.path.includes("/contents/")) return { body: { encoding: "base64", content: Buffer.from(JSON.stringify({ on: { workflow_dispatch: { inputs: { environment: { type: "choice", options: ["dev", "prod"], required: true } } } } })).toString("base64") } };
 return { status: postStatus };
};
export const scenarios: Scenario[] = [
 scenario("rerun-failed-happy", "rerun-failed-checks", rerun()),
 scenario("rerun-all-happy", "rerun-all-checks", rerun()),
 scenario("rerun-enterprise", "rerun-all-checks", rerun("ghe.example.com"), {}, "ghe.example.com"),
 scenario("rerun-failed-refused", "rerun-failed-checks", rerun("github.com", 403)),
 scenario("rerun-all-unknown", "rerun-all-checks", rerun("github.com", 500)),
 ...[401,403,404,429].map((status) => scenario(`dispatch-ref-${status}`, "dispatch-workflow", (req) => req.query ? { body: core("github.com") } : { status, ...(status === 429 ? { headers: { "x-ratelimit-resource": "core", "x-ratelimit-limit": "5000", "x-ratelimit-remaining": "0", "x-ratelimit-reset": "1796950800" } } : {}), body: { message: "refused" } }, { workflowId: 10, workflowInputs: {} })),
 ...[401,403,404,429].map((status) => scenario(`rerun-failed-write-${status}`, "rerun-failed-checks", rerun("github.com", status))),
 scenario("dispatch-happy", "dispatch-workflow", dispatch(), { workflowId: 10, workflowInputs: { environment: "prod" } }),
 scenario("dispatch-enterprise", "dispatch-workflow", dispatch("ghe.example.com"), { workflowId: 10, workflowInputs: { environment: "dev" } }, "ghe.example.com"),
 scenario("dispatch-refused", "dispatch-workflow", dispatch(), { workflowId: 10, workflowInputs: { environment: "wrong" } }),
 scenario("dispatch-unknown", "dispatch-workflow", dispatch("github.com", 200), { workflowId: 10, workflowInputs: { environment: "prod" } }),
 scenario("cancel-happy", "cancel-workflow-run", cancel("queued"), { runId: 42 }),
 scenario("cancel-enterprise", "cancel-workflow-run", cancel("in_progress", "ghe.example.com"), { runId: 42 }, "ghe.example.com"),
 scenario("cancel-refused", "cancel-workflow-run", cancel("completed"), { runId: 42 }),
 scenario("approve-happy", "approve-deployment", deployment(), { runId: 42, environmentIds: [3], message: "ship" }),
 scenario("reject-happy", "reject-deployment", deployment(), { runId: 42, environmentIds: [3] }),
 scenario("deploy-enterprise", "approve-deployment", deployment("ghe.example.com"), { runId: 42, environmentIds: [3] }, "ghe.example.com"),
 scenario("deploy-refused", "approve-deployment", (req) => req.query ? { body: core("github.com") } : { body: { ...run, head_sha: "different" } }, { runId: 42, environmentIds: [3] }),
 scenario("cancel-unknown", "cancel-workflow-run", (req) => req.query ? { body: core("github.com") } : req.method === "GET" ? { body: { ...run, status: "queued" } } : { status: 200 }, { runId: 42 }),
 scenario("cancel-malformed", "cancel-workflow-run", (req) => req.query ? { body: core("github.com") } : { body: { ...run, status: "queued", id: 43 } }, { runId: 42 }),
 scenario("deploy-unknown", "approve-deployment", (req) => req.query ? { body: core("github.com") } : req.method === "POST" ? { body: [] } : req.path.includes("pending_deployments") ? { body: [{ environment: { id: 3, name: "prod" }, current_user_can_approve: true }] } : { body: run }, { runId: 42, environmentIds: [3] }),
 scenario("deploy-not-authorized", "reject-deployment", (req) => req.query ? { body: core("github.com") } : req.path.includes("pending_deployments") ? { body: [{ environment: { id: 3, name: "prod" }, current_user_can_approve: false }] } : { body: run }, { runId: 42, environmentIds: [3] }),
 ...["rerun-failed-checks", "rerun-all-checks"].map((action) => scenario(`${action}-partial`, action, (req) => {
   if (req.query) {
     const result = checkedCore("github.com");
     const contexts = at(result, ["data", "repository", "pullRequest", "commits", "nodes", 0, "commit", "statusCheckRollup", "contexts", "nodes"]) as Array<Record<string, unknown>>;
     const first = contexts[0];
     if (first === undefined) throw new Error("scenario: the checked core has no check context");
     contexts.push({ ...first, context: "test", targetUrl: "https://github.com/acme/web/actions/runs/43" });
     return { body: result };
   }
   if (req.method === "GET") return { body: { ...run, id: req.path.includes("/43") ? 43 : 42, status: "completed", conclusion: "failure" } };
   return { status: req.path.includes("/43/") ? 403 : 201 };
 })),
 scenario("rerun-all-checks-refused-first", "rerun-all-checks", (req) => {
   if (req.query) {
     const result = checkedCore("github.com");
     const contexts = at(result, ["data", "repository", "pullRequest", "commits", "nodes", 0, "commit", "statusCheckRollup", "contexts", "nodes"]) as Array<Record<string, unknown>>;
     const first = contexts[0];
     if (first === undefined) throw new Error("scenario: the checked core has no check context");
     contexts.push({ ...first, context: "test", targetUrl: "https://github.com/acme/web/actions/runs/43" });
     return { body: result };
   }
   if (req.method === "GET") return { body: { ...run, id: req.path.includes("/43") ? 43 : 42, status: "completed", conclusion: "failure" } };
   // A definite refusal of the first run does not stop the batch; the second is accepted.
   return { status: req.path.includes("/42/") ? 403 : 201 };
 }),
 scenario("dispatch-yaml", "dispatch-workflow", (req) => req.path.includes("/contents/") ? { body: { encoding: "base64", content: Buffer.from("on:\n  workflow_dispatch:\n    inputs:\n      environment:\n        type: choice\n        required: true\n        options:\n          - dev\n          - prod\n").toString("base64") } } : dispatch()(req), { workflowId: 10, workflowInputs: { environment: "prod" } }),
 scenario("rerun-no-checks", "rerun-failed-checks", (req) => ({ body: core("github.com") })),
 scenario("rerun-wrong-run", "rerun-all-checks", (req) => req.query ? { body: checkedCore("github.com") } : { body: { ...run, id: 43, status: "completed", conclusion: "success" } }),
 ...["rerun-failed-checks", "rerun-all-checks", "cancel-workflow-run", "dispatch-workflow", "approve-deployment", "reject-deployment"].flatMap((action) => [401,403,404,429].map((status) => scenario(`${action}-core-${status}`, action, () => ({ status, ...(status === 429 ? { headers: { "x-ratelimit-resource": "graphql", "x-ratelimit-limit": "5000", "x-ratelimit-remaining": "0", "x-ratelimit-reset": "1796950800" } } : {}), body: { message: "refused" } }), action === "cancel-workflow-run" ? { runId: 42 } : action === "dispatch-workflow" ? { workflowId: 10, workflowInputs: {} } : action.includes("deployment") ? { runId: 42, environmentIds: [3] } : {}))),
];
