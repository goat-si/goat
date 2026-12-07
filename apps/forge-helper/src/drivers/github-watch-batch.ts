// A bounded GitHub watch fingerprint; a missing or incomplete alias always requests a full read.
import { createHash } from "node:crypto";
import * as Effect from "effect/Effect";
import * as Schema from "effect/Schema";
import { GraphQL, GraphQLClient, GraphQLGroup } from "effect/graphql";
import * as GitHubGraphQlClient from "../../v1/packages/source-control-github/src/server/gitHubGraphQlClient.ts";

export const WATCH_BATCH_MAX = 10;
export interface WatchKey { readonly host: string; readonly repository: string; readonly number: number }
export interface WatchBatch { readonly query: string; readonly variables: Record<string, string | number | boolean> }
export type WatchBatchCall = (request: WatchBatch) => Effect.Effect<unknown, unknown>;

const declarations = Array.from({ length: WATCH_BATCH_MAX }, (_, index) => `$o${index}:String!,$r${index}:String!,$n${index}:Int!,$a${index}:Boolean!`);
const selections = Array.from({ length: WATCH_BATCH_MAX }, (_, index) => `p${index}:repository(owner:$o${index},name:$r${index}) @include(if:$a${index}){nameWithOwner pullRequest(number:$n${index}){number updatedAt headRefOid state mergeable isDraft reviewDecision comments{totalCount} reviews{totalCount} reviewThreads{totalCount} commits(last:1){nodes{commit{statusCheckRollup{state}}}}}}`);
const QUERY = `query PullRequestWatchBatch(${declarations.join(",")}){${selections.join(" ")}}`;

export function buildWatchFingerprintBatch(keys: readonly WatchKey[]): WatchBatch {
  if (keys.length < 1 || keys.length > WATCH_BATCH_MAX) throw new Error("Invalid watch batch");
  const variables: Record<string, string | number | boolean> = {};
  const first = keys[0];
  if (!first) throw new Error("Invalid watch batch");
  const host = first.host.toLowerCase();
  for (let index = 0; index < WATCH_BATCH_MAX; index++) {
    const key = keys[index];
    const parts = key?.repository.split("/") ?? ["unused", "unused"];
    if (key && (!host || key.host.toLowerCase() !== host || parts.length !== 2 || parts.some((part: string) => !/^[A-Za-z0-9_.-]{1,100}$/u.test(part) || part === "." || part === "..") || !Number.isSafeInteger(key.number) || key.number < 1 || key.number > 2147483647)) throw new Error("Invalid watch batch");
    const owner = parts[0], repository = parts[1];
    if (owner === undefined || repository === undefined) throw new Error("Invalid watch batch");
    variables[`o${index}`] = owner; variables[`r${index}`] = repository; variables[`n${index}`] = key?.number ?? 1; variables[`a${index}`] = key !== undefined;
  }
  if (QUERY.length > 8192) throw new Error("Invalid watch batch");
  return { query: QUERY, variables };
}

function object(value: unknown): Record<string, unknown> | null {
  return value !== null && typeof value === "object" && !Array.isArray(value) ? value as Record<string, unknown> : null;
}
function fingerprint(value: unknown, key: WatchKey): string | null {
  const repository = object(value), pr = object(repository?.pullRequest);
  if (typeof repository?.nameWithOwner !== "string" || repository.nameWithOwner.toLowerCase() !== key.repository.toLowerCase() || !pr || pr.number !== key.number || typeof pr.updatedAt !== "string" || !Number.isFinite(Date.parse(pr.updatedAt)) || typeof pr.headRefOid !== "string" || !pr.headRefOid || pr.headRefOid.length > 128 || typeof pr.state !== "string" || typeof pr.mergeable !== "string" || typeof pr.isDraft !== "boolean" || !(pr.reviewDecision === null || typeof pr.reviewDecision === "string")) return null;
  const counts = [pr.comments, pr.reviews, pr.reviewThreads].map((connection) => object(connection)?.totalCount);
  if (counts.some((count) => typeof count !== "number" || !Number.isSafeInteger(count) || count < 0 || count > 0xffff_ffff)) return null;
  const commits = object(pr.commits), nodes = commits?.nodes;
  if (!Array.isArray(nodes) || nodes.length !== 1) return null;
  const commit = object(object(nodes[0])?.commit);
  if (!commit || !(commit.statusCheckRollup === null || object(commit.statusCheckRollup))) return null;
  const rollup = commit.statusCheckRollup === null ? null : object(commit.statusCheckRollup)?.state;
  if (!(rollup === null || typeof rollup === "string")) return null;
  return createHash("sha256").update(JSON.stringify([pr.updatedAt, pr.headRefOid, pr.state, pr.mergeable, pr.isDraft, pr.reviewDecision, ...counts, rollup])).digest("hex");
}

export function readWatchFingerprintBatch(call: WatchBatchCall, keys: readonly WatchKey[]): Effect.Effect<ReadonlyArray<string | null>, unknown> {
  const request = buildWatchFingerprintBatch(keys);
  return call(request).pipe(Effect.map((answer) => {
    const data = object(answer);
    return keys.map((key, index) => fingerprint(data?.[`p${index}`], key));
  }));
}

/** Uses the v1 pinned GraphQL credential and quota middleware, including enterprise endpoints. */
const operation = GraphQL.query("PullRequestWatchBatch", { document: QUERY,
  variables: Schema.Record(Schema.String, Schema.Unknown), result: Schema.Record(Schema.String, Schema.Unknown) });
export const makeWatchBatchClient = Effect.gen(function* () {
  const client = yield* GraphQLClient.make(GraphQLGroup.make(operation).middleware(GitHubGraphQlClient.GitHubGraphQlAuth)).pipe(Effect.provide(GitHubGraphQlClient.layer));
  return (host: string, request: WatchBatch) => client.PullRequestWatchBatch(request.variables).pipe(
    GitHubGraphQlClient.call({ host, operation: "watchFingerprintBatch", allowReserve: false }));
});
