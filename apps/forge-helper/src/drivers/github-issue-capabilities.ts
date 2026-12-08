import * as Effect from "effect/Effect";
import * as Schema from "effect/Schema";
import { GraphQL, GraphQLClient, GraphQLGroup } from "effect/graphql";
import * as GitHubGraphQlClient from "../../../../packages/v1/source-control-github/src/server/gitHubGraphQlClient.ts";

export interface IssueCapabilityKey { host: string; repository: string; number: number }
export interface IssueCapabilities { accountId: string; create: boolean; comment: boolean; update: boolean; close: boolean; reopen: boolean; metadata: boolean }
const PermissionQuery = GraphQL.query("IssueWritePermissions", {
  document: {
    variables: [{ name: "owner", body: "String!" }, { name: "name", body: "String!" }, { name: "number", body: "Int!" }],
    selections: [{ name: "repository", body: ["(owner:$", "owner", " name:$", "name", "){viewerPermission viewerCanCreateIssues issue(number:$", "number", "){viewerCanUpdate viewerCanUpdateMetadata viewerCanClose viewerCanReopen}}"] }, { name: "viewer", body: ["{id}"] }],
    fragments: [],
  },
  variables: { owner: Schema.String, name: Schema.String, number: Schema.Number },
  result: Schema.Struct({ repository: Schema.Unknown, viewer: Schema.Unknown }),
});
const CandidateQuery = GraphQL.query("IssueWriteCandidates", {
  document: {
    variables: [{ name: "owner", body: "String!" }, { name: "name", body: "String!" }, { name: "query", body: "String" }],
    selections: [{ name: "repository", body: ["(owner:$", "owner", " name:$", "name", "){labels(first:30 query:$", "query", "){nodes{name}pageInfo{hasNextPage}} assignableUsers(first:30 query:$", "query", "){nodes{login}pageInfo{hasNextPage}}}"] }],
    fragments: [],
  },
  variables: { owner: Schema.String, name: Schema.String, query: Schema.NullOr(Schema.String) },
  result: Schema.Struct({ repository: Schema.Unknown }),
});

export const makeIssueWriteGraphql = Effect.gen(function* () {
  const client = yield* GraphQLClient.make(GraphQLGroup.make(PermissionQuery, CandidateQuery).middleware(GitHubGraphQlClient.GitHubGraphQlAuth)).pipe(Effect.provide(GitHubGraphQlClient.layer));
  return (input: IssueCapabilityKey, mode: "permissions" | "candidates", query?: string): Effect.Effect<unknown, unknown> => {
    const [owner, name, ...extra] = input.repository.split("/");
    if (!owner || !name || extra.length || !/^[A-Za-z0-9_.-]+$/u.test(owner) || !/^[A-Za-z0-9_.-]+$/u.test(name) || [owner, name].some((part) => part === "." || part === "..") || !Number.isSafeInteger(input.number) || input.number < 1 || input.number > 2147483647 || (query !== undefined && (!query || query.length > 100 || query.trim() !== query))) return Effect.fail(new Error("invalid issue query"));
    const request = mode === "permissions"
      ? client.IssueWritePermissions({ owner, name, number: input.number })
      : client.IssueWriteCandidates({ owner, name, query: query ?? null });
    return request.pipe(GitHubGraphQlClient.call({ host: input.host, operation: "issueWritePermissions", allowReserve: true }));
  };
});
export { parseIssueCapabilities, parseIssueCandidates } from "./github-issue-validation.ts";
