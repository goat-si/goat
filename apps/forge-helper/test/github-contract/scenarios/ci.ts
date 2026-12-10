import { coreResponse } from "../../../../../packages/v1/source-control-github/src/server/gitHubPullRequestTestFixtures.ts";
import type { Scenario, Incoming, Reply } from "../scenario.ts";
const sha = "a".repeat(40);
const key = { cwd: "/synthetic", host: "github.com", repository: "acme/web", number: 7 };
const answer = (r: Incoming, host = "github.com"): Reply => {
  if (r.query) return { body: coreResponse({ state: "CLOSED", headRefOid: sha, url: `https://${host}/acme/web/pull/7` }) };
  if (r.path.includes("/deployments?")) return { body: [{ id: 10, sha, environment: "production" }] };
  if (r.path.includes("/statuses?")) return { body: [{ state: "success", environment_url: "https://example.com/" }] };
  if (r.path.includes("/actions/runs?")) return { body: { total_count: 0, workflow_runs: [] } };
  return { status: 599 };
};
const scenario = (name: string, fn: Scenario["answer"], host = "github.com"): Scenario => ({ file: `ci/deploy-${name}.json`, name: `pr.deployments ${name}`, method: "pr.deployments", params: { ...key, host }, answer: fn });
export const scenarios: Scenario[] = [
  scenario("success", (r) => answer(r)),
  scenario("enterprise", (r) => answer(r, "ghe.example.com"), "ghe.example.com"),
  ...[401,403,404].map((status) => scenario(`http-${status}`, (r) => r.query ? answer(r) : { status, body: { message: "refused" } })),
  scenario("rate", (r) => r.query ? answer(r) : { status: 403, headers: { "x-ratelimit-remaining": "0", "x-ratelimit-limit": "5000", "x-ratelimit-resource": "core", "x-ratelimit-reset": "1796950800" }, body: { message: "API rate limit exceeded" } }),
  scenario("malformed", (r) => r.query ? answer(r) : { body: {} }),
  scenario("truncated", (r) => r.query ? answer(r) : r.path.includes("/deployments?") ? { body: Array.from({length:31}, (_, i) => ({id:i+1,sha,environment:"prod"})) } : r.path.includes("/statuses?") ? { body: [] } : { body: { total_count: 0, workflow_runs: [] } }),
  { file: "ci/log-not-action.json", name: "pr.check_log ignores foreign URLs before network", method: "pr.check_log", params: { ...key, checkUrl: "https://example.com/check" }, answer: () => ({ status: 599 }) },
];
const workflow = (name: string, params: Record<string, unknown>, fn: Scenario["answer"]): Scenario => ({ file: `ci/workflow-${name}.json`, name: `pr.workflow_runs ${name}`, method: "pr.workflow_runs", params: { ...key, ...params }, answer: fn });
const run = { id: 12, head_sha: sha, repository: { full_name: "acme/web" }, run_number: 4, run_attempt: 1, name: "CI", status: "completed", conclusion: "success", event: "push", run_started_at: null, updated_at: null, html_url: "https://github.com/acme/web/actions/runs/12" };
scenarios.push(
  workflow("runs", {}, (r) => r.query ? answer(r) : {body:{total_count:1, workflow_runs:[run]}}),
  workflow("jobs", {runId:12}, (r) => r.query ? answer(r) : r.path.includes("/jobs?") ? {body:{total_count:1,jobs:[{id:14,run_id:12,head_sha:sha,name:"build",status:"completed",conclusion:"success",started_at:null,completed_at:null}]}} : {body:run}),
  workflow("malformed", {}, (r) => r.query ? answer(r) : {body:{workflow_runs:[]}}),
  workflow("not-found-job", {runId:12}, (r) => r.query ? answer(r) : {body:{...run,head_sha:"wrong"}}),
);
const check = (name: string, fn: Scenario["answer"], fetch?: Scenario["fetch"]): Scenario => ({ file: `ci/log-${name}.json`, name: `pr.check_log ${name}`, method: "pr.check_log", params: { ...key, checkUrl: "https://github.com/acme/web/actions/runs/12/job/14" }, answer: fn, ...(fetch ? {fetch} : {}) });
scenarios.push(
  check("mismatch", (r) => r.query ? answer(r) : {body:{head_sha:"wrong",run_id:12}}),
  check("job-401", (r) => r.query ? answer(r) : {status:401,body:{message:"unauthorized"}}),
  check("location-401", (r) => r.query ? answer(r) : {body:{head_sha:sha,run_id:12}}, () => ({status:401})),
  check("location-403", (r) => r.query ? answer(r) : {body:{head_sha:sha,run_id:12}}, () => ({status:403})),
);
scenarios.push({ file: "ci/log-enterprise-success.json", name: "pr.check_log enterprise redirect and unauthenticated storage", method: "pr.check_log", params: { ...key, host: "ghe.example.com", checkUrl: "https://ghe.example.com/acme/web/actions/runs/12/job/14" }, answer: (r) => r.query ? answer(r, "ghe.example.com") : {body:{head_sha:sha,run_id:12}}, fetch: (r) => r.path.endsWith("/logs") ? { status:302, headers:{location:"https://ghe.example.com/api/storage/log?sig=synthetic"} } : {body:"first\nsecond\n"} });
scenarios.push(workflow("dispatch-empty", {includeWorkflows:true}, (r) => r.query ? {body:coreResponse({state:"CLOSED",headRefOid:sha,headRepository:{nameWithOwner:"acme/web",viewerPermission:"WRITE"}})} : {body:{total_count:0,workflows:[]}}));
scenarios.push(scenario("pending", (r) => r.query ? {body:coreResponse({ state:"CLOSED",headRefOid:sha,headRepository:{nameWithOwner:"acme/web",viewerPermission:"WRITE"} })} : r.path.includes("/deployments?") ? {body:[]} : r.path.includes("pending_deployments") ? {body:[{environment:{id:42,name:"prod"},current_user_can_approve:true}]} : {body:{total_count:1,workflow_runs:[{id:12,head_sha:sha,status:"waiting",repository:{full_name:"acme/web"},head_repository:{full_name:"acme/web"},head_branch:"feature",pull_requests:[{number:7}],event:"pull_request"}]}}));
const fallback = (r: Incoming): Reply => r.query ? answer(r) : r.path.includes("/check-runs/") ? {status:404} : {body:{head_sha:sha,run_id:12}};
const enterpriseLog = (name: string, fetch: NonNullable<Scenario["fetch"]>): Scenario => ({file:`ci/log-${name}.json`,name:`pr.check_log ${name}`,method:"pr.check_log",params:{...key,host:"ghe.example.com",checkUrl:"https://ghe.example.com/acme/web/actions/runs/12/job/14"},answer:(r) => r.query ? answer(r,"ghe.example.com") : fallback(r),fetch});
scenarios.push(
  check("missing-location", fallback, () => ({status:404})),
  check("refused-host", fallback, () => ({status:302,headers:{location:"https://evil.example/log?sig=synthetic"}})),
  enterpriseLog("storage-failure", (r) => r.path.endsWith("/logs") ? {status:302,headers:{location:"https://ghe.example.com/api/storage/log?sig=synthetic"}} : {status:404}),
  enterpriseLog("oversize", (r) => r.path.endsWith("/logs") ? {status:302,headers:{location:"https://ghe.example.com/api/storage/log?sig=synthetic"}} : {body:"x".repeat(4*1024*1024+1)}),
);
scenarios.push(check("missing-annotations", (r) => r.query ? answer(r) : r.path.includes("/annotations") ? {body:[{path:"src/a.ts",start_line:3,annotation_level:"failure",message:"build failed"}]} : r.path.includes("/check-runs/") ? {body:{conclusion:"failure",output:{title:"Build",summary:"broken"}}} : {body:{head_sha:sha,run_id:12}}, () => ({status:404})));
const definitions = [
  `name: Build\non:\n  workflow_dispatch:\n    inputs:\n      target:\n        type: choice\n        description: 'Deploy: choose target'\n        required: true\n        options: [dev, prod]\n        default: dev\n      dry_run:\n        type: boolean\n        default: false\n      count:\n        type: number\n        default: 3\n      env:\n        type: environment\n      message:\n        description: "Say: \\"hello\\""\njobs:\n  build:\n    runs-on: ubuntu-latest\n`,
  `on: [push, workflow_dispatch]\njobs:\n  x:\n    runs-on: ubuntu-latest\n`,
  `on: workflow_dispatch\n`,
  `on:\n  workflow_dispatch:\n    inputs:\n      value:\n        type: choice\n        options: [a, a]\n`,
];
scenarios.push(workflow("dispatch-definitions", {includeWorkflows:true}, (r) => {
  if (r.query) return {body:coreResponse({state:"CLOSED",headRefOid:sha,headRepository:{nameWithOwner:"acme/web",viewerPermission:"WRITE"}})};
  if (r.path.includes("/actions/workflows?")) return {body:{total_count:definitions.length,workflows:definitions.map((_,i)=>({id:i+1,name:`Workflow ${i+1}`,path:`.github/workflows/flow${i+1}.yml`,state:"active"}))}};
  const match = /flow([1-4])\.yml/u.exec(r.path);
  return match ? {body:{encoding:"base64",content:Buffer.from(definitions[Number(match[1])-1] ?? "").toString("base64")}} : {status:404};
}));
