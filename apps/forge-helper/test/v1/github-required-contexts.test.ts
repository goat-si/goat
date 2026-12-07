import assert from "node:assert/strict";
import { test } from "node:test";
import { readFileSync } from "node:fs";
import { buildSchema, parse, validate } from "graphql";
import { makeGitHubAdapter } from "../../src/drivers/github.ts";
import { parseRequiredContexts } from "../../src/drivers/github-required-contexts.ts";
import { credential, harness, key, response, signal } from "./github-harness.ts";

test("optional branch policy combines protection and ruleset contexts and fails closed", async () => {
  const cases = [
    { branch: ["build"], rules: null, expected: ["build"] },
    { branch: null, rules: ["lint"], expected: ["lint"] },
    { branch: ["build", "same"], rules: ["same", "lint"], expected: ["build", "same", "lint"] },
    { branch: null, rules: null, expected: undefined },
    { status: 403, branch: null, rules: null, expected: undefined },
    { status: 404, branch: null, rules: null, expected: undefined },
    { status: 302, branch: null, rules: null, expected: undefined },
    { errors: true, branch: ["build"], rules: null, expected: undefined },
    { base: "different", branch: ["build"], rules: null, expected: undefined },
    { branch: [42], rules: null, expected: undefined },
    { branch: ["x".repeat(257)], rules: null, expected: undefined },
    { branch: Array.from({ length: 101 }, (_, i) => `job-${i}`), rules: null, expected: undefined },
  ];
  for (const item of cases) {
    const h = harness((request) => {
      if (request.query.includes("RequiredCheckContexts")) return { status: item.status ?? 200, body: { ...(item.errors ? { errors: [{ message: "policy unavailable" }] } : {}), data: { repository: { pullRequest: { baseRef: { name: item.base ?? "main", branchProtectionRule: item.branch === null ? null : { requiredStatusCheckContexts: item.branch }, refUpdateRule: item.rules === null ? null : { requiredStatusCheckContexts: item.rules } } } } } } };
      if (request.query.includes("MergeQueueState")) return { body: { data: { repository: { autoMergeAllowed: false, pullRequest: { id: "PR_fixture", headRefOid: "a".repeat(40), isMergeQueueEnabled: true, mergeQueueEntry: null } } } } };
      if (request.query.includes("PullRequestHeads")) return { body: { data: { repository: { pullRequests: { pageInfo: { hasNextPage: false, endCursor: null }, nodes: [] } } } } };
      if (request.url.includes("/actions/runs?")) return { body: { workflow_runs: [] } };
      if (request.query.includes("PullRequestClosingIssues")) return { body: { data: { repository: { pullRequest: { closingIssuesReferences: { totalCount: 0, nodes: [] } } } } } };
      return response(request, "Pull request 7", { state: "OPEN", headRefOid: "a".repeat(40), isCrossRepository: true, viewerDidAuthor: true, maintainerCanModify: false, headRepositoryOwner: { __typename: "User", login: "alice" }, headRepository: { nameWithOwner: "alice/web", viewerPermission: "WRITE" }, headRef: { id: "ref-1" } });
    });
    try {
      const detail = await (await makeGitHubAdapter(h.runtime)).getPullRequestDetail(key, credential("fixture"), signal()).catch((error) => { throw new Error(`detail failed; operations: ${h.requests.map((r) => /(?:query|mutation)\s+(\w+)/u.exec(r.query)?.[1] ?? "other").join(",")}`, { cause: error }); });
      assert.deepEqual(detail.requiredContexts, item.expected);
      assert.deepEqual(detail.mergeQueue, { enabled: true, autoMergeAllowed: false, entryState: null });
      assert.equal(h.requests.filter((request) => request.query.includes("RequiredCheckContexts")).length, 1);
      if (item.branch?.[0] === "build" && item.rules === null && item.base === undefined) {
        const query = h.requests.find((request) => request.query.includes("RequiredCheckContexts"))?.query ?? "";
        const schema = buildSchema(readFileSync(new URL("../../../../packages/v1/source-control-github/schema/github.graphql", import.meta.url), "utf8"));
        assert.deepEqual(validate(schema, parse(query)).map((error) => error.message), []);
      }
    } finally { await h.runtime.dispose(); }
  }
});

test("a present rule with an unknown context list is not treated as empty", () => {
  assert.equal(parseRequiredContexts({ repository: { pullRequest: { baseRef: { name: "main", branchProtectionRule: { requiredStatusCheckContexts: null }, refUpdateRule: { requiredStatusCheckContexts: ["lint"] } } } } }, "main"), undefined);
});

test("a stalled policy read is cancelled without losing the PR detail", async () => {
  const h = harness((request) => request.query.includes("RequiredCheckContexts") ? "hang" : response(request));
  try {
    const detail = await (await makeGitHubAdapter(h.runtime)).getPullRequestDetail(key, credential("fixture"), signal());
    assert.equal(detail.requiredContexts, undefined);
    assert.equal(detail.summary.number, key.number);
    assert.equal(h.wasInterrupted(), true);
  } finally { await h.runtime.dispose(); }
});
