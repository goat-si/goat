import assert from "node:assert/strict";
import { test } from "node:test";
import * as Effect from "effect/Effect";
import * as Layer from "effect/Layer";
import * as Redacted from "effect/Redacted";
import { HttpClient, HttpClientResponse } from "effect/http";
import * as Rate from "../../v1/packages/source-control-core/src/server/SourceControlRateLimit.ts";
import * as Credentials from "../../v1/packages/source-control-github/src/server/GitHubCredentials.ts";
import * as Quota from "../../v1/packages/source-control-github/src/server/GitHubQuota.ts";
import * as Rest from "../../v1/packages/source-control-github/src/server/GitHubRest.ts";
import * as Graph from "../../v1/packages/source-control-github/src/server/gitHubGraphQlClient.ts";
import { makeCommentWriteClient } from "../../src/drivers/github-comment-graphql.ts";

test("comment mutations use the authenticated GitHub GraphQL transport", async () => {
  const requests: Array<{ url: string; body: { query: string; variables: Record<string, unknown> } }> = [];
  const services = Layer.mergeAll(
    Layer.succeed(Credentials.GitHubCredentials, { get: (host) => Effect.succeed({ host, token: Redacted.make("synthetic"), source: "gh" as const, fingerprint: "test" }), invalidate: () => Effect.void }),
    Layer.succeed(HttpClient.HttpClient, HttpClient.make((request) => {
      assert.equal(request.body._tag, "Uint8Array");
      if (request.body._tag !== "Uint8Array") throw new Error("missing body");
      const body = JSON.parse(new TextDecoder().decode(request.body.body)) as { query: string; variables: Record<string, unknown> };
      requests.push({ url: request.url, body });
      assert.equal(request.headers.authorization, "Bearer synthetic");
      if (body.query.includes("CommentDeleteScope")) return Effect.succeed(HttpClientResponse.fromWeb(request, new Response(JSON.stringify({ data: { viewer: { login: "alice" }, repository: { pullRequest: { id: "PR1" } }, node: { __typename: "IssueComment", author: { login: "alice" }, pullRequest: { id: "PR1" } } } }), { headers: { "content-type": "application/json" } })));
      if (body.query.includes("ReviewDismissScope")) return Effect.succeed(HttpClientResponse.fromWeb(request, new Response(JSON.stringify({ data: { repository: { pullRequest: { id: "PR1" } }, node: { __typename: "PullRequestReview", state: "APPROVED", pullRequest: { id: "PR1" } } } }), { headers: { "content-type": "application/json" } })));
      const field = body.query.includes("dismissPullRequestReview") ? "dismissPullRequestReview" : body.query.includes("deleteIssueComment") ? "deleteIssueComment" : "deletePullRequestReviewComment";
      return Effect.succeed(HttpClientResponse.fromWeb(request, new Response(JSON.stringify({ data: { [field]: { clientMutationId: null } } }), { headers: { "content-type": "application/json" } })));
    })), Quota.layer, Rate.layer,
  );
  const layer = Rest.layer.pipe(Layer.provideMerge(services));
  await Effect.runPromise(Effect.gen(function* () {
    const client = yield* makeCommentWriteClient;
    const scope = yield* client.CommentDeleteScope({ owner: "acme", name: "web", number: 7, id: "I" }).pipe(Graph.call({ host: "github.com", operation: "deleteComment" }));
    assert.deepEqual(scope, { viewer: { login: "alice" }, repository: { pullRequest: { id: "PR1" } }, node: { __typename: "IssueComment", author: { login: "alice" }, pullRequest: { id: "PR1" } } });
    yield* client.DeleteIssueComment({ id: "I" }).pipe(Graph.call({ host: "github.com", operation: "deleteComment" }));
    yield* client.DeleteReviewComment({ id: "R" }).pipe(Graph.call({ host: "github.example", operation: "deleteComment" }));
    yield* client.ReviewDismissScope({ owner: "acme", name: "web", number: 7, id: "V" }).pipe(Graph.call({ host: "github.com", operation: "dismissReview" }));
    yield* client.DismissReview({ id: "V", message: "Outdated" }).pipe(Graph.call({ host: "github.com", operation: "dismissReview" }));
  }).pipe(Effect.provide(layer)));
  assert.equal(requests.length, 5);
  assert.equal(requests[0]?.url, "https://api.github.com/graphql");
  assert.equal(requests[2]?.url, "https://github.example/api/graphql");
  assert.match(requests[1]!.body.query, /deleteIssueComment/);
  assert.match(requests[2]!.body.query, /deletePullRequestReviewComment/);
  assert.match(requests[4]!.body.query, /dismissPullRequestReview/);
  assert.match(requests[4]!.body.query, /pullRequestReviewId:\$id/);
  assert.deepEqual(requests.map((request) => request.body.variables.id), ["I", "I", "R", "V", "V"]);
  assert.equal(requests[4]?.body.variables.message, "Outdated");
});
