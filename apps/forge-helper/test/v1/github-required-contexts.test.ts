import assert from "node:assert/strict";
import { test } from "node:test";
import { readFileSync } from "node:fs";
import { buildSchema, parse, validate } from "graphql";
import { makeGitHubAdapter } from "../../src/drivers/github.ts";
import { credential, harness, key, response, signal } from "./github-harness.ts";

const head = "a".repeat(40);
const protectedCheck = (context: string, appId: number | null) => ({ context, app: appId === null ? null : { databaseId: appId } });
const rule = (context: string, integrationId: number | null) => ({ type: "REQUIRED_STATUS_CHECKS", parameters: { __typename: "RequiredStatusChecksParameters", requiredStatusChecks: [{ context, integrationId }] } });
const raw = (branch: unknown, rules: unknown, headRefOid = head) => ({ data: { repository: { pullRequest: { headRefOid, baseRef: { name: "main", branchProtectionRule: branch, rules }, commits: { nodes: [] } } } } });
const connection = (nodes: unknown[], more = false, cursor: string | null = null) => ({ nodes, pageInfo: { hasNextPage: more, endCursor: cursor } });
const protection = (checks: unknown[]) => ({ requiresStatusChecks: true, requiredStatusChecks: checks });

test("real adapter reads protected and active ruleset policy with conservative completeness", async () => {
  const cases: Array<{ body?: unknown; status?: number; state: string; contexts: unknown[] }> = [
    { body: raw(protection([protectedCheck("build", 7)]), connection([])), state: "complete", contexts: [{ name: "build", appId: 7 }] },
    { body: raw(null, connection([rule("lint", 8)])), state: "complete", contexts: [{ name: "lint", appId: 8 }] },
    { body: raw(protection([protectedCheck("build", null)]), connection([rule("lint", 8), rule("build", null)])), state: "complete", contexts: [{ name: "build", appId: null }, { name: "lint", appId: 8 }] },
    { body: raw(null, null), state: "unknown", contexts: [] },
    { body: raw(protection([]), null), state: "incomplete", contexts: [] },
    { body: raw(null, connection([], true, "repeat")), state: "incomplete", contexts: [] },
    { body: raw(null, connection([{ type: "REQUIRED_STATUS_CHECKS", parameters: null }])), state: "incomplete", contexts: [] },
    { body: raw(null, connection([{ type: "REQUIRED_WORKFLOW_STATUS_CHECKS", parameters: null }])), state: "incomplete", contexts: [] },
    { body: raw(null, connection([{ type: "FUTURE_RULE", parameters: null }])), state: "incomplete", contexts: [] },
    { body: raw(null, connection([rule("x".repeat(257), null)])), state: "unknown", contexts: [] },
    { body: raw(null, connection(Array.from({ length: 51 }, (_, index) => rule(`job-${index}`, null)))), state: "incomplete", contexts: [] },
    { body: raw(protection(Array.from({ length: 101 }, (_, index) => protectedCheck(`job-${index}`, null))), connection([])), state: "incomplete", contexts: [] },
    { status: 403, body: {}, state: "unknown", contexts: [] },
    { status: 404, body: {}, state: "unknown", contexts: [] },
    { status: 302, body: {}, state: "unknown", contexts: [] },
    { body: { ...raw(null, connection([])), errors: [{ message: "rules unavailable" }] }, state: "unknown", contexts: [] },
    { body: raw(null, connection([]), "b".repeat(40)), state: "unknown", contexts: [] },
  ];
  for (const item of cases) {
    const h = harness((request) => {
      if (request.query.includes("RequiredCheckContexts")) return { status: item.status ?? 200, body: item.body };
      if (request.query.includes("MergeQueueState")) return { body: { data: { repository: { autoMergeAllowed: false, pullRequest: { id: "PR_fixture", headRefOid: head, isMergeQueueEnabled: true, mergeQueueEntry: null } } } } };
      if (request.query.includes("PullRequestHeads")) return { body: { data: { repository: { pullRequests: { pageInfo: { hasNextPage: false, endCursor: null }, nodes: [] } } } } };
      if (request.url.includes("/actions/runs?")) return { body: { workflow_runs: [] } };
      if (request.query.includes("PullRequestClosingIssues")) return { body: { data: { repository: { pullRequest: { closingIssuesReferences: { totalCount: 0, nodes: [] } } } } } };
      return response(request, "Pull request 7", { state: "OPEN", headRefOid: head, isCrossRepository: true, viewerDidAuthor: true, maintainerCanModify: false, headRepositoryOwner: { __typename: "User", login: "alice" }, headRepository: { nameWithOwner: "alice/web", viewerPermission: "WRITE" }, headRef: { id: "ref-1" } });
    });
    try {
      const detail = await (await makeGitHubAdapter(h.runtime)).getPullRequestDetail(key, credential("fixture"), signal());
      assert.deepEqual(detail.requiredPolicy, { state: item.state, contexts: item.contexts, checkApps: [] });
      assert.deepEqual(detail.mergeQueue, { enabled: true, autoMergeAllowed: false, entryState: null });
      const requests = h.requests.filter((request) => request.query.includes("RequiredCheckContexts"));
      assert.ok(requests.length >= 1 && requests.length <= 4);
      if (item.state === "complete") {
        const schema = buildSchema(readFileSync(new URL("../../../../packages/v1/source-control-github/schema/github.graphql", import.meta.url), "utf8"));
        assert.deepEqual(validate(schema, parse(requests[0]?.query ?? "")).map((error) => error.message), []);
      }
    } finally { await h.runtime.dispose(); }
  }
});

test("a stalled policy read is cancelled and remains explicitly unknown", async () => {
  const h = harness((request) => request.query.includes("RequiredCheckContexts") ? "hang" : response(request));
  try {
    const detail = await (await makeGitHubAdapter(h.runtime)).getPullRequestDetail(key, credential("fixture"), signal());
    assert.equal(detail.requiredPolicy?.state, "unknown");
    assert.equal(detail.summary.number, key.number);
    assert.equal(h.wasInterrupted(), true);
  } finally { await h.runtime.dispose(); }
});

test("real adapter follows bounded ruleset pages with the admitted credential", async () => {
  const h = harness((request) => {
    if (request.query.includes("RequiredCheckContexts")) {
      const second = request.variables?.after === "next";
      return { body: raw(null, second ? connection([rule("deploy", 8)]) : connection([rule("build", 7)], true, "next")) };
    }
    if (request.query.includes("PullRequestHeads")) return { body: { data: { repository: { pullRequests: { pageInfo: { hasNextPage: false, endCursor: null }, nodes: [] } } } } };
    if (request.url.includes("/actions/runs?")) return { body: { workflow_runs: [] } };
    return response(request, "Pull request 7", { state: "OPEN", headRefOid: head });
  });
  try {
    const detail = await (await makeGitHubAdapter(h.runtime)).getPullRequestDetail(key, credential("fixture"), signal());
    assert.deepEqual(detail.requiredPolicy?.contexts, [{ name: "build", appId: 7 }, { name: "deploy", appId: 8 }]);
    assert.equal(detail.requiredPolicy?.state, "complete");
    const requests = h.requests.filter((request) => request.query.includes("RequiredCheckContexts"));
    assert.deepEqual(requests.map((request) => request.variables?.after), [null, "next"]);
    assert.ok(requests.every((request) => request.authorization === "Bearer fixture"));
  } finally { await h.runtime.dispose(); }
});
