// RL-C1 scenario (docs/design/forge-api-spend.md): one simulated hour of GOAT's GitHub reads driven
// through the real helper GitHub adapter against a fake GitHub that answers every GraphQL request with
// the rateLimit.cost GitHub's documented formula gives for its query (github-cost.ts) and every
// conditional REST read with an ETag (a repeat is a free 304). The hour's call counts come from the
// host's scheduling constants (see the doc); the points are what the spend meter counted. No real
// GitHub call is made. SPEND_SCENARIO_OUT=<file> writes the per-flow table as JSON.
import assert from "node:assert/strict";
import { readFileSync, writeFileSync } from "node:fs";
import { test } from "node:test";
import { makeGitHubAdapter } from "../../src/drivers/github.ts";
import { coreResponse } from "../../../../packages/v1/source-control-github/src/server/gitHubPullRequestTestFixtures.ts";
import { gitHubQueryCost } from "./github-cost.ts";
import { credential, harness, key, node, signal } from "./github-harness.ts";

const fixture = (name: string) => JSON.parse(readFileSync(new URL("../fixtures/pr-watch/" + name, import.meta.url), "utf8"));
const activity = fixture("github-activity.json");
const threads = fixture("github-review-threads.json");
for (const thread of threads.data.repository.pullRequest.reviewThreads.nodes) for (const comment of thread.comments.nodes) Object.assign(comment, { diffHunk: "", originalStartLine: null, originalLine: null });
const activityKey = { cwd: "/synthetic", host: "github.com", repository: "storytold/deckcraft", number: 2582 };
const row = { ...node(), __typename: "PullRequest", createdAt: "2026-07-01T00:00:00Z", repository: { nameWithOwner: "acme/web" }, reviewRequests: { nodes: [] }, labels: { nodes: [] } };
const watchPr = (number: number) => ({
  number, state: "OPEN", mergeable: "MERGEABLE", mergeStateStatus: "CLEAN", isDraft: false, headRefOid: "abc", updatedAt: "2026-12-07T00:00:00Z",
  comments: { totalCount: 0, nodes: [] }, reviews: { totalCount: 0, nodes: [] }, reviewThreads: { totalCount: 0 },
  mergeQueueRemovals: { filteredCount: 0 }, commits: { nodes: [{ commit: { statusCheckRollup: null } }] },
});

function fakeGitHub() {
  const costs = new Map<string, number>();
  const h = harness((request) => {
    if (!request.url.endsWith("/graphql")) {
      const path = new URL(request.url).pathname;
      const etag = '"' + path + '"';
      if (request.ifNoneMatch === etag) return { status: 304, headers: { etag } };
      const headers = { etag };
      if (path === "/user") return { headers, body: { id: 123, login: "fixture-viewer" } };
      if (path.endsWith("/check-runs")) return { headers, body: { total_count: 0, check_runs: [] } };
      if (path.endsWith("/actions/runs")) return { headers, body: { total_count: 0, workflow_runs: [] } };
      if (/\/issues\/\d+$/u.test(path)) return { headers, body: { url: request.url, number: Number(path.split("/").at(-1)), milestone: null, assignees: [] } };
      return { headers, body: [] };
    }
    const cost = gitHubQueryCost(request.query, request.variables ?? {});
    costs.set(cost.operation, cost.cost);
    let body: { data: Record<string, unknown> } = { data: {} };
    if (cost.operation === "PullRequestWatchBatch") {
      for (let index = 0; request.variables?.[`a${index}`] !== undefined; index++) {
        if (request.variables[`a${index}`] !== true) continue;
        body.data[`p${index}`] = { nameWithOwner: `${request.variables[`o${index}`]}/${request.variables[`r${index}`]}`, pullRequest: watchPr(Number(request.variables[`n${index}`])) };
      }
    } else if (cost.operation === "PullRequestCore") {
      body = coreResponse(request.variables?.number === 2582 ? { number: 2582, url: "https://github.com/storytold/deckcraft/pull/2582", headRefOid: "a".repeat(40) } : {}) as typeof body;
    } else if (cost.operation === "PullRequestActivity") body = structuredClone(activity);
    else if (cost.operation === "ReviewThreads") body = structuredClone(threads);
    else if (cost.operation === "PullRequestSearch") body = { data: { search: { pageInfo: { hasNextPage: false, endCursor: null }, nodes: [row] } } };
    else if (cost.operation === "PullRequestList") body = { data: { repository: { pullRequests: { pageInfo: { hasNextPage: false, endCursor: null }, nodes: [row] } } } };
    else if (cost.operation === "PullRequestStackMembership") body = { data: { repository: { pullRequest: null } } };
    body.data.goatRateLimit = { cost: cost.cost };
    return { body };
  });
  return { h, costs };
}

type Totals = { calls: number; graphqlPoints: number; estimatedPoints: number; restCalls: number; notModified: number };
type Operation = Totals & { operation: string };
const zero = (): Totals => ({ calls: 0, graphqlPoints: 0, estimatedPoints: 0, restCalls: 0, notModified: 0 });

/** One hour of GOAT at goat2 for the scenario: [flow, helper call, calls per hour]. */
const items = (count: number, from = 1) => ({ items: Array.from({ length: count }, (_, index) => ({ repository: "acme/web", number: from + index })) });
const SCHEDULE = [
  { flow: "linked-sync fingerprints (10 quiet threads x 4/h)", call: "watch1", count: 40 },
  { flow: "watch sweep fingerprints (5 PRs, every 2 min)", call: "watch5", count: 30 },
  { flow: "watch reconciliation detail (5 PRs x 2/h)", call: "detail", count: 10 },
  { flow: "watch reconciliation activity (5 PRs x 2/h)", call: "activity", count: 10 },
  { flow: "desktop chip mount: thread_pull_request detail", call: "detail", count: 1 },
  { flow: "desktop chip subscription detail (every 60 s)", call: "detail", count: 60 },
  { flow: "PR list open (all, authored, reviewing)", call: "list", count: 1 },
] as const;

test("one simulated hour of GOAT's GitHub reads, metered by the helper", async () => {
  const { h, costs } = fakeGitHub();
  try {
    const adapter = await makeGitHubAdapter(h.runtime);
    const owner = credential("scenario");
    const totals = async (): Promise<{ all: Totals; byOperation: Map<string, Operation> }> => {
      const report = await adapter.spendReport!(owner, signal());
      const byOperation = new Map<string, Operation>();
      const all = zero();
      for (const window of report.windows) for (const op of window.operations) {
        const entry = byOperation.get(op.operation) ?? { operation: op.operation, ...zero() };
        for (const field of ["calls", "graphqlPoints", "estimatedPoints", "restCalls", "notModified"] as const) { entry[field] += op[field]; all[field] += op[field]; }
        byOperation.set(op.operation, entry);
      }
      return { all, byOperation };
    };
    const run: Record<string, (index: number) => Promise<unknown>> = {
      watch1: (index) => adapter.writePullRequest!("pr.watch_fingerprints", key, items(1, 1 + (index % 10)), owner, signal()),
      watch5: () => adapter.writePullRequest!("pr.watch_fingerprints", key, items(5), owner, signal()),
      detail: () => adapter.getPullRequestDetail(key, owner, signal()),
      activity: () => adapter.getPullRequestActivity!(activityKey, owner, signal()),
      list: async () => {
        for (const involvement of ["all", "authored", "reviewing"]) {
          await adapter.listPullRequests!({ cwd: "/synthetic", host: "github.com", repository: "acme/web", scopeId: `scope-${involvement}`, state: "open", involvement, limit: 50 } as never, owner, signal());
        }
      },
    };
    const flows: Array<{ flow: string; count: number; spent: Totals; operations: Operation[] }> = [];
    for (const step of SCHEDULE) {
      const before = await totals();
      for (let index = 0; index < step.count; index++) await run[step.call]!(index);
      const after = await totals();
      const spent = zero();
      for (const field of Object.keys(spent) as Array<keyof Totals>) spent[field] = after.all[field] - before.all[field];
      const operations = [...after.byOperation.values()].map((op) => {
        const was = before.byOperation.get(op.operation) ?? { operation: op.operation, ...zero() };
        return { operation: op.operation, calls: op.calls - was.calls, graphqlPoints: op.graphqlPoints - was.graphqlPoints, estimatedPoints: op.estimatedPoints - was.estimatedPoints, restCalls: op.restCalls - was.restCalls, notModified: op.notModified - was.notModified };
      }).filter((op) => op.calls > 0);
      flows.push({ flow: step.flow, count: step.count, spent, operations });
    }
    const hour = await totals();
    if (process.env.SPEND_SCENARIO_OUT) writeFileSync(process.env.SPEND_SCENARIO_OUT, JSON.stringify({ costs: Object.fromEntries(costs), flows, hour: hour.all, byOperation: [...hour.byOperation.values()] }, null, 2));
    // Every GraphQL answer named its cost: nothing in this hour is an estimate.
    assert.equal(hour.all.estimatedPoints, 0);
    assert.deepEqual(flows.map((flow) => flow.spent.graphqlPoints), EXPECTED_POINTS);
    assert.equal(hour.all.graphqlPoints, EXPECTED_POINTS.reduce((sum, points) => sum + points, 0));
  } finally { await h.runtime.dispose(); }
});

/** Points per flow, in SCHEDULE order (docs/design/forge-api-spend.md). */
const EXPECTED_POINTS = [40, 30, 50, 170, 5, 300, 9];

