import * as Effect from "effect/Effect";
import * as Schema from "effect/Schema";
import { GraphQL, GraphQLClient, GraphQLGroup } from "effect/graphql";
import * as GitHubGraphQlClient from "../../../../packages/v1/source-control-github/src/server/gitHubGraphQlClient.ts";

const State = GraphQL.query("MergeQueueState", {
  document: { variables: [{ name: "owner", body: "String!" }, { name: "name", body: "String!" }, { name: "number", body: "Int!" }], selections: [
    { name: "repository", body: ["(owner:$", "owner", " name:$", "name", "){autoMergeAllowed pullRequest(number:$", "number", "){id headRefOid isMergeQueueEnabled mergeQueueEntry{state}}}"] },
  ], fragments: [] },
  variables: { owner: Schema.String, name: Schema.String, number: Schema.Number },
  result: Schema.Struct({ repository: Schema.Unknown }),
});
const Enqueue = GraphQL.mutation("EnqueuePullRequest", {
  document: { variables: [{ name: "id", body: "ID!" }, { name: "head", body: "GitObjectID!" }], selections: [
    { name: "enqueuePullRequest", body: ["(input:{pullRequestId:$", "id", " expectedHeadOid:$", "head", "}){mergeQueueEntry{id}}"] },
  ], fragments: [] },
  variables: { id: Schema.String, head: Schema.String },
  result: Schema.Struct({ enqueuePullRequest: Schema.Unknown }),
});
const Dequeue = GraphQL.mutation("DequeuePullRequest", {
  document: { variables: [{ name: "id", body: "ID!" }], selections: [
    { name: "dequeuePullRequest", body: ["(input:{id:$", "id", "}){mergeQueueEntry{id}}"] },
  ], fragments: [] },
  variables: { id: Schema.String },
  result: Schema.Struct({ dequeuePullRequest: Schema.Unknown }),
});
const Group = GraphQLGroup.make(State, Enqueue, Dequeue).middleware(GitHubGraphQlClient.GitHubGraphQlAuth);
export const makeMergeQueueClient = GraphQLClient.make(Group).pipe(Effect.provide(GitHubGraphQlClient.layer));
