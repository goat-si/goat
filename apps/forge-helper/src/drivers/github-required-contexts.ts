import * as Effect from "effect/Effect";
import * as Schema from "effect/Schema";
import { GraphQL, GraphQLClient, GraphQLGroup } from "effect/graphql";
import * as GitHubGraphQlClient from "../../../../packages/v1/source-control-github/src/server/gitHubGraphQlClient.ts";
import type { PolicyPage } from "./github-ruleset-policy.ts";
import { safeHttpUrl } from "../safeHttpUrl.ts";

const Query = GraphQL.query("RequiredCheckContexts", {
  document: { variables: [{ name: "owner", body: "String!" }, { name: "name", body: "String!" }, { name: "number", body: "Int!" }, { name: "after", body: "String" }], selections: [
    { name: "repository", body: ["(owner:$", "owner", " name:$", "name", "){pullRequest(number:$", "number", "){headRefOid baseRef{name branchProtectionRule{requiresStatusChecks requiredStatusChecks{context app{databaseId}}} rules(first:50 after:$", "after", "){nodes{type parameters{__typename ... on RequiredStatusChecksParameters{requiredStatusChecks{context integrationId}}}} pageInfo{hasNextPage endCursor}}} commits(last:1){nodes{commit{oid statusCheckRollup{contexts(first:100){pageInfo{hasNextPage} nodes{__typename ... on StatusContext{context targetUrl} ... on CheckRun{name detailsUrl checkSuite{app{databaseId}}}}}}}}}}}"] },
  ], fragments: [] },
  variables: { owner: Schema.String, name: Schema.String, number: Schema.Number, after: Schema.NullOr(Schema.String) },
  result: Schema.Struct({ repository: Schema.Unknown }),
});
const Group = GraphQLGroup.make(Query).middleware(GitHubGraphQlClient.GitHubGraphQlAuth);
export const makeRequiredContextsClient = GraphQLClient.make(Group).pipe(Effect.provide(GitHubGraphQlClient.layer));

const object = (value: unknown): value is Record<string, unknown> => typeof value === "object" && value !== null && !Array.isArray(value);
// Only rules known not to introduce status-check requirements may be ignored.
const NON_STATUS_RULES = new Set(["AUTHORIZATION", "BRANCH_NAME_PATTERN", "COMMITTER_EMAIL_PATTERN", "COMMIT_AUTHOR_EMAIL_PATTERN", "COMMIT_MESSAGE_PATTERN", "COPILOT_CODE_REVIEW", "CREATION", "DELETION", "FILE_EXTENSION_RESTRICTION", "FILE_PATH_RESTRICTION", "LICENSE_COMPLIANCE_SCANNING", "LOCK_BRANCH", "MAX_FILE_PATH_LENGTH", "MAX_FILE_SIZE", "MAX_REF_UPDATES", "MERGE_QUEUE", "MERGE_QUEUE_LOCKED_REF", "NON_FAST_FORWARD", "PULL_REQUEST", "REQUIRED_DEPLOYMENTS", "REQUIRED_LINEAR_HISTORY", "REQUIRED_REVIEW_THREAD_RESOLUTION", "REQUIRED_SIGNATURES", "SECRET_SCANNING", "TAG", "TAG_NAME_PATTERN", "UPDATE", "WORKFLOW_UPDATES"]);

/** Decode one policy page; unavailable rules and unsupported required-workflow rules are incomplete. */
export function parsePolicyPage(value: unknown, expectedHead: string | undefined): PolicyPage {
  if (!object(value) || !object(value.repository) || !object(value.repository.pullRequest)) throw new Error("invalid policy response");
  const pr = value.repository.pullRequest;
  if (typeof pr.headRefOid !== "string" || !expectedHead || pr.headRefOid !== expectedHead || !object(pr.baseRef) || typeof pr.baseRef.name !== "string") throw new Error("stale policy response");
  const ref = pr.baseRef;
  const base = ref.name;
  if (typeof base !== "string") throw new Error("invalid base ref");
  const protection: Array<{ context: string; appId: number | null }> = [];
  if (!Object.hasOwn(ref, "branchProtectionRule")) throw new Error("missing protection");
  if (ref.branchProtectionRule !== null) {
    const rule = ref.branchProtectionRule;
    if (!object(rule) || typeof rule.requiresStatusChecks !== "boolean") throw new Error("invalid protection");
    if (rule.requiresStatusChecks) {
      if (!Array.isArray(rule.requiredStatusChecks)) throw new Error("unknown protected checks");
      if (rule.requiredStatusChecks.length > 100) return { base, protection: [], rules: [], hasNextPage: false, endCursor: null, incomplete: true };
      for (const check of rule.requiredStatusChecks) {
        if (!object(check) || typeof check.context !== "string" || !Object.hasOwn(check, "app") || !(check.app === null || object(check.app) && typeof check.app.databaseId === "number")) throw new Error("invalid protected check");
        protection.push({ context: check.context, appId: check.app === null ? null : (check.app as { databaseId: number }).databaseId });
      }
    }
  }
  if (ref.branchProtectionRule === null && ref.rules === null) throw new Error("policy unavailable");
  if (!object(ref.rules) || !Array.isArray(ref.rules.nodes) || !object(ref.rules.pageInfo) || typeof ref.rules.pageInfo.hasNextPage !== "boolean" || !(ref.rules.pageInfo.endCursor === null || typeof ref.rules.pageInfo.endCursor === "string")) return { base, protection, rules: [], hasNextPage: false, endCursor: null, incomplete: true };
  if (ref.rules.nodes.length > 50) return { base, protection, rules: [], hasNextPage: false, endCursor: null, incomplete: true };
  const rules: Array<{ context: string; appId: number | null }> = [];
  for (const rule of ref.rules.nodes) {
    if (!object(rule) || typeof rule.type !== "string") return { base, protection, rules: [], hasNextPage: false, endCursor: null, incomplete: true };
    if (rule.type !== "REQUIRED_STATUS_CHECKS") {
      if (!NON_STATUS_RULES.has(rule.type)) return { base, protection, rules: [], hasNextPage: false, endCursor: null, incomplete: true };
      continue;
    }
    if (!object(rule.parameters) || rule.parameters.__typename !== "RequiredStatusChecksParameters" || !Array.isArray(rule.parameters.requiredStatusChecks)) return { base, protection, rules: [], hasNextPage: false, endCursor: null, incomplete: true };
    if (rule.parameters.requiredStatusChecks.length > 100 || rules.length + rule.parameters.requiredStatusChecks.length > 100) return { base, protection, rules: [], hasNextPage: false, endCursor: null, incomplete: true };
    for (const check of rule.parameters.requiredStatusChecks) {
      if (!object(check) || typeof check.context !== "string" || !Object.hasOwn(check, "integrationId") || !(check.integrationId === null || typeof check.integrationId === "number")) throw new Error("invalid ruleset check");
      rules.push({ context: check.context, appId: check.integrationId });
    }
  }
  const checkApps: Array<{ name: string; url: string | null; appId: number }> = [];
  if (object(pr.commits) && Array.isArray(pr.commits.nodes)) {
    const last = pr.commits.nodes.at(-1);
    const commit = object(last) && object(last.commit) ? last.commit : undefined;
    const rollup = commit && commit.oid === expectedHead && object(commit.statusCheckRollup) ? commit.statusCheckRollup : undefined;
    const connection = rollup && object(rollup.contexts) ? rollup.contexts : undefined;
    if (connection && Array.isArray(connection.nodes) && connection.nodes.length <= 100 && connection.nodes.every((node) => object(node) && (node.__typename === "CheckRun" || node.__typename === "StatusContext")) && object(connection.pageInfo) && connection.pageInfo.hasNextPage === false) {
      const counts = new Map<string, number>();
      const candidates: Array<{ name: string; url: string; appId: number }> = [];
      for (const check of connection.nodes) {
        if (!object(check)) continue;
        const name = check.__typename === "CheckRun" ? check.name : check.__typename === "StatusContext" ? check.context : undefined;
        const url = safeHttpUrl(check.__typename === "CheckRun" ? check.detailsUrl : check.targetUrl);
        if (typeof name !== "string" || url === null) continue;
        const key = JSON.stringify([name, url]);
        counts.set(key, (counts.get(key) ?? 0) + 1);
        if (check.__typename === "CheckRun" && object(check.checkSuite) && object(check.checkSuite.app) && typeof check.checkSuite.app.databaseId === "number") candidates.push({ name, url, appId: check.checkSuite.app.databaseId });
      }
      for (const candidate of candidates) if (counts.get(JSON.stringify([candidate.name, candidate.url])) === 1) checkApps.push(candidate);
    }
  }
  return { base, protection, rules, hasNextPage: ref.rules.pageInfo.hasNextPage, endCursor: ref.rules.pageInfo.endCursor, checkApps };
}
