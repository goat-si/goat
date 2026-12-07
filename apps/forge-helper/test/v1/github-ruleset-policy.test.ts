import assert from "node:assert/strict";
import { test } from "node:test";
import { readRequiredPolicy } from "../../src/drivers/github-ruleset-policy.ts";
import { parsePolicyPage } from "../../src/drivers/github-required-contexts.ts";

test("reads protected, ruleset-only and combined app-scoped requirements", async () => {
  const page = { base: "main", protection: [{ context: "ci", appId: 7 }], rules: [{ context: "lint", appId: null }], hasNextPage: false, endCursor: null };
  const result = await readRequiredPolicy(async () => page, "main");
  assert.deepEqual(result, { state: "complete", contexts: [{ name: "ci", appId: 7 }, { name: "lint", appId: null }], checkApps: [] });
});

test("app proof requires a unique check-run identity in a complete rollup", () => {
  const check = { __typename: "CheckRun", name: "ci", detailsUrl: "https://github.com/owner/repo/actions/runs/1", checkSuite: { app: { databaseId: 7 } } };
  const input = (nodes: unknown[], hasNextPage: boolean) => ({ repository: { pullRequest: { headRefOid: "abc", baseRef: { name: "main", branchProtectionRule: null, rules: { nodes: [], pageInfo: { hasNextPage: false, endCursor: null } } }, commits: { nodes: [{ commit: { oid: "abc", statusCheckRollup: { contexts: { nodes, pageInfo: { hasNextPage } } } } }] } } } });
  assert.deepEqual(parsePolicyPage(input([check], false), "abc").checkApps, [{ name: "ci", url: check.detailsUrl, appId: 7 }]);
  assert.deepEqual(parsePolicyPage(input([check, { __typename: "StatusContext", context: "ci", targetUrl: check.detailsUrl }], false), "abc").checkApps, []);
  assert.deepEqual(parsePolicyPage(input([check], true), "abc").checkApps, []);
  assert.deepEqual(parsePolicyPage(input([check, null], false), "abc").checkApps, []);
  const stale = input([check], false);
  stale.repository.pullRequest.commits.nodes[0]!.commit.oid = "other";
  assert.deepEqual(parsePolicyPage(stale, "abc").checkApps, []);
});
test("refuses to report partial policy as complete when rules are denied or truncated", async () => {
  const page = { base: "main", protection: [{ context: "ci", appId: null }], rules: [], hasNextPage: true, endCursor: "next" };
  assert.equal((await readRequiredPolicy(async () => page, "main", 1)).state, "incomplete");
  assert.equal((await readRequiredPolicy(async () => { throw new Error("403"); }, "main")).state, "unknown");
  assert.equal((await readRequiredPolicy(async (cursor) => { if (cursor) throw new Error("403"); return page; }, "main")).state, "incomplete");
});

test("paginates and deduplicates contexts by name and app", async () => {
  const cursors: Array<string | null> = [];
  const result = await readRequiredPolicy(async (cursor) => {
    cursors.push(cursor);
    return { base: "main", protection: [{ context: "ci", appId: 7 }], rules: cursor === null ? [{ context: "ci", appId: 7 }] : [{ context: "ci", appId: 8 }], hasNextPage: cursor === null, endCursor: cursor === null ? "next" : null };
  }, "main");
  assert.deepEqual(cursors, [null, "next"]);
  assert.deepEqual(result.contexts, [{ name: "ci", appId: 7 }, { name: "ci", appId: 8 }]);
  assert.equal(result.state, "complete");
});
