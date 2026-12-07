import * as Effect from "effect/Effect";
import * as Schema from "effect/Schema";
import { GraphQL, GraphQLClient, GraphQLGroup } from "effect/graphql";
import * as GitHubGraphQlClient from "../../v1/packages/source-control-github/src/server/gitHubGraphQlClient.ts";

const Query = GraphQL.query("RequiredCheckContexts", {
  document: { variables: [{ name: "owner", body: "String!" }, { name: "name", body: "String!" }, { name: "number", body: "Int!" }], selections: [
    { name: "repository", body: ["(owner:$", "owner", " name:$", "name", "){pullRequest(number:$", "number", "){baseRef{name branchProtectionRule{requiredStatusCheckContexts} refUpdateRule{requiredStatusCheckContexts}}}}"] },
  ], fragments: [] },
  variables: { owner: Schema.String, name: Schema.String, number: Schema.Number },
  result: Schema.Struct({ repository: Schema.Unknown }),
});
const Group = GraphQLGroup.make(Query).middleware(GitHubGraphQlClient.GitHubGraphQlAuth);
export const makeRequiredContextsClient = GraphQLClient.make(Group).pipe(Effect.provide(GitHubGraphQlClient.layer));

/** Return undefined on incomplete or unbounded policy; never turn an unknown read into an empty policy. */
export function parseRequiredContexts(value: unknown, expectedBase: string): string[] | undefined {
  if (!value || typeof value !== "object") return undefined;
  const repo = (value as { repository?: unknown }).repository;
  if (!repo || typeof repo !== "object") return undefined;
  const pr = (repo as { pullRequest?: unknown }).pullRequest;
  if (!pr || typeof pr !== "object") return undefined;
  const ref = (pr as { baseRef?: unknown }).baseRef;
  if (!ref || typeof ref !== "object") return undefined;
  const fields = ref as Record<string, unknown>;
  if (fields.name !== expectedBase) return undefined;
  if (!Object.hasOwn(fields, "branchProtectionRule") || !Object.hasOwn(fields, "refUpdateRule")) return undefined;
  if (fields.branchProtectionRule === null && fields.refUpdateRule === null) return undefined;
  const contexts = new Set<string>();
  for (const rule of [fields.branchProtectionRule, fields.refUpdateRule]) {
    if (rule === null) continue;
    if (!rule || typeof rule !== "object" || !Object.hasOwn(rule, "requiredStatusCheckContexts")) return undefined;
    const entries = (rule as { requiredStatusCheckContexts?: unknown }).requiredStatusCheckContexts;
    if (entries === null) return undefined;
    if (!Array.isArray(entries) || entries.length > 100) return undefined;
    for (const entry of entries) {
      if (typeof entry !== "string" || !entry || entry !== entry.trim() || Buffer.byteLength(entry, "utf8") > 256 || /\p{Cc}/u.test(entry)) return undefined;
      contexts.add(entry);
      if (contexts.size > 100) return undefined;
    }
  }
  return [...contexts];
}
