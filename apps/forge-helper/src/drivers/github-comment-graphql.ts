import * as Effect from "effect/Effect";
import * as Schema from "effect/Schema";
import { GraphQL, GraphQLClient, GraphQLGroup } from "effect/graphql";
import * as GitHubGraphQlClient from "../../../../packages/v1/source-control-github/src/server/gitHubGraphQlClient.ts";
import { PullRequestSubject } from "../../../../packages/v1/source-control-github/src/server/pullRequestReads.graphql.ts";

const Scope = GraphQL.query("CommentDeleteScope", {
  document: {
    variables: [{ name: "owner", body: "String!" }, { name: "name", body: "String!" }, { name: "number", body: "Int!" }, { name: "id", body: "ID!" }],
    selections: [
      { name: "viewer", body: ["{login}"] },
      { name: "repository", body: ["(owner:$", "owner", " name:$", "name", "){pullRequest(number:$", "number", "){id}}"] },
      { name: "node", body: ["(id:$", "id", "){__typename ... on IssueComment { author { login } issuePullRequest: pullRequest { id } } ... on PullRequestReviewComment { author { login } reviewPullRequest: pullRequest { id } }}"] },
    ], fragments: [],
  },
  variables: { owner: Schema.String, name: Schema.String, number: Schema.Number, id: Schema.String },
  result: Schema.Struct({ viewer: Schema.Unknown, repository: Schema.Unknown, node: Schema.Unknown }),
});
const mutation = <N extends string>(name: N, field: string) => GraphQL.mutation(name, {
  document: { variables: [{ name: "id", body: "ID!" }], selections: [{ name: field, body: ["(input:{id:$", "id", "}){clientMutationId}"] }], fragments: [] },
  variables: { id: Schema.String }, result: Schema.Struct({ [field]: Schema.NullOr(Schema.Struct({ clientMutationId: Schema.NullOr(Schema.String) })) }),
});
const DeleteIssue = mutation("DeleteIssueComment", "deleteIssueComment");
const DeleteReview = mutation("DeleteReviewComment", "deletePullRequestReviewComment");
const ReviewScope = GraphQL.query("ReviewDismissScope", {
  document: {
    variables: [{ name: "owner", body: "String!" }, { name: "name", body: "String!" }, { name: "number", body: "Int!" }, { name: "id", body: "ID!" }],
    selections: [
      { name: "repository", body: ["(owner:$", "owner", " name:$", "name", "){pullRequest(number:$", "number", "){id}}"] },
      { name: "node", body: ["(id:$", "id", "){__typename ... on PullRequestReview { state pullRequest { id } }}"] },
    ], fragments: [],
  },
  variables: { owner: Schema.String, name: Schema.String, number: Schema.Number, id: Schema.String },
  result: Schema.Struct({ repository: Schema.Unknown, node: Schema.Unknown }),
});
const DismissReview = GraphQL.mutation("DismissReview", {
  document: { variables: [{ name: "id", body: "ID!" }, { name: "message", body: "String!" }], selections: [{ name: "dismissPullRequestReview", body: ["(input:{pullRequestReviewId:$", "id", " message:$", "message", "}){clientMutationId}"] }], fragments: [] },
  variables: { id: Schema.String, message: Schema.String },
  result: Schema.Struct({ dismissPullRequestReview: Schema.NullOr(Schema.Struct({ clientMutationId: Schema.NullOr(Schema.String) })) }),
});
const Group = GraphQLGroup.make(Scope, PullRequestSubject, DeleteIssue, DeleteReview, ReviewScope, DismissReview).middleware(GitHubGraphQlClient.GitHubGraphQlAuth);
export const makeCommentWriteClient = GraphQLClient.make(Group).pipe(Effect.provide(GitHubGraphQlClient.layer));
