// GitHub watch fingerprints for many pull requests in one aliased GraphQL request. The status and
// remarks parts follow GOAT 1 / v1 pullRequestBatches.graphql PullRequestWatchFingerprint and
// gitHubPullRequestJson.ts toPullRequestWatchFingerprint: the host reads detail only when status
// changes and activity only when remarks change; `updated` follows updatedAt for linked PR
// summaries. A missing or malformed alias answers null, and
// the host then falls back to its full reads for that pull request.
import { createHash } from "node:crypto";
import * as Effect from "effect/Effect";
import * as Schema from "effect/Schema";
import { GraphQL, GraphQLClient, GraphQLGroup } from "effect/graphql";
import * as GitHubGraphQlClient from "../../../../packages/v1/source-control-github/src/server/gitHubGraphQlClient.ts";

export const WATCH_BATCH_MAX = 10;
export interface WatchKey { readonly host: string; readonly repository: string; readonly number: number }
export interface WatchBatch { readonly query: string; readonly variables: Record<string, string | number | boolean> }
export interface WatchFingerprint { readonly status: string; readonly remarks: string; readonly updated: string }
export type WatchBatchCall = (request: WatchBatch) => Effect.Effect<unknown, unknown>;

const COUNTS = "{state count}";
const FIELDS = "number state mergeable mergeStateStatus isDraft headRefOid updatedAt" +
  " comments(first:100,orderBy:{field:UPDATED_AT,direction:DESC}){totalCount nodes{lastEditedAt}}" +
  " reviews(last:100){totalCount nodes{lastEditedAt}} reviewThreads{totalCount}" +
  " mergeQueueRemovals:timelineItems(itemTypes:[REMOVED_FROM_MERGE_QUEUE_EVENT]) @include(if:$mq){filteredCount}" +
  ` commits(last:1){nodes{commit{statusCheckRollup{contexts{checkRunCountsByState${COUNTS} statusContextCountsByState${COUNTS}}}}}}`;
const declarations = ["$mq:Boolean!", ...Array.from({ length: WATCH_BATCH_MAX }, (_, index) => `$o${index}:String!,$r${index}:String!,$n${index}:Int!,$a${index}:Boolean!`)];
const selections = Array.from({ length: WATCH_BATCH_MAX }, (_, index) => `p${index}:repository(owner:$o${index},name:$r${index}) @include(if:$a${index}){nameWithOwner pullRequest(number:$n${index}){${FIELDS}}}`);
const QUERY = `query PullRequestWatchBatch(${declarations.join(",")}){${selections.join(" ")}}`;

export function buildWatchFingerprintBatch(keys: readonly WatchKey[]): WatchBatch {
  if (keys.length < 1 || keys.length > WATCH_BATCH_MAX) throw new Error("Invalid watch batch");
  const first = keys[0];
  if (!first) throw new Error("Invalid watch batch");
  const host = first.host.toLowerCase();
  // Merge queue removals exist on github.com only (v1 GitHubPullRequestApi getPullRequestWatchFingerprint).
  const variables: Record<string, string | number | boolean> = { mq: host === "github.com" };
  for (let index = 0; index < WATCH_BATCH_MAX; index++) {
    const key = keys[index];
    const parts = key?.repository.split("/") ?? ["unused", "unused"];
    if (key && (!host || key.host.toLowerCase() !== host || parts.length !== 2 || parts.some((part: string) => !/^[A-Za-z0-9_.-]{1,100}$/u.test(part) || part === "." || part === "..") || !Number.isSafeInteger(key.number) || key.number < 1 || key.number > 2147483647)) throw new Error("Invalid watch batch");
    const owner = parts[0], repository = parts[1];
    if (owner === undefined || repository === undefined) throw new Error("Invalid watch batch");
    variables[`o${index}`] = owner; variables[`r${index}`] = repository; variables[`n${index}`] = key?.number ?? 1; variables[`a${index}`] = key !== undefined;
  }
  return { query: QUERY, variables };
}

function object(value: unknown): Record<string, unknown> | null {
  return value !== null && typeof value === "object" && !Array.isArray(value) ? value as Record<string, unknown> : null;
}
const count = (value: unknown): value is number => typeof value === "number" && Number.isSafeInteger(value) && value >= 0 && value <= 0xffff_ffff;
const text = (value: unknown, max = 128): value is string => typeof value === "string" && value.length > 0 && value.length <= max;
/** Total count and newest edit of a remarks connection, or null when the answer is malformed. */
function edited(value: unknown): [number, string] | null {
  const connection = object(value);
  if (!connection || !count(connection.totalCount) || !Array.isArray(connection.nodes) || connection.nodes.length > 100) return null;
  let newest = "";
  for (const node of connection.nodes) {
    const at = object(node)?.lastEditedAt;
    if (!(at === null || at === undefined || text(at, 64))) return null;
    if (typeof at === "string" && at > newest) newest = at;
  }
  return [connection.totalCount, newest];
}
function stateCounts(value: unknown): string | null {
  if (value === null || value === undefined) return "";
  if (!Array.isArray(value) || value.length > 32) return null;
  const parts: string[] = [];
  for (const item of value) {
    const entry = object(item);
    if (!entry || !text(entry.state, 64) || !count(entry.count)) return null;
    if (entry.count > 0) parts.push(`${entry.state}:${entry.count}`);
  }
  return parts.sort().join(",");
}
const digest = (parts: ReadonlyArray<unknown>) => createHash("sha256").update(JSON.stringify(parts)).digest("hex");

function fingerprint(value: unknown, key: WatchKey, mergeQueue: boolean): WatchFingerprint | null {
  const repository = object(value), pr = object(repository?.pullRequest);
  if (typeof repository?.nameWithOwner !== "string" || repository.nameWithOwner.toLowerCase() !== key.repository.toLowerCase() || !pr || pr.number !== key.number) return null;
  if (!text(pr.state, 32) || !text(pr.mergeable, 32) || !text(pr.mergeStateStatus, 32) || typeof pr.isDraft !== "boolean" || !text(pr.headRefOid) || !text(pr.updatedAt, 64)) return null;
  const comments = edited(pr.comments), reviews = edited(pr.reviews), threads = object(pr.reviewThreads)?.totalCount;
  if (!comments || !reviews || !count(threads)) return null;
  const removals = mergeQueue ? object(pr.mergeQueueRemovals)?.filteredCount : 0;
  if (!count(removals)) return null;
  const nodes = object(pr.commits)?.nodes;
  if (!Array.isArray(nodes) || nodes.length !== 1) return null;
  const commit = object(object(nodes[0])?.commit);
  if (!commit || !(commit.statusCheckRollup === null || object(commit.statusCheckRollup))) return null;
  const contexts = commit.statusCheckRollup === null ? null : object(object(commit.statusCheckRollup)?.contexts);
  if (commit.statusCheckRollup !== null && !contexts) return null;
  const runs = stateCounts(contexts?.checkRunCountsByState), statuses = stateCounts(contexts?.statusContextCountsByState);
  if (runs === null || statuses === null) return null;
  return {
    status: digest([pr.state, pr.mergeable, pr.mergeStateStatus, pr.isDraft, pr.headRefOid, runs, statuses, removals]),
    remarks: digest([...comments, ...reviews, threads]),
    // Title, labels, reviews and other summary fields move updatedAt (linked PR summaries).
    updated: digest([pr.updatedAt]),
  };
}

export function readWatchFingerprintBatch(call: WatchBatchCall, keys: readonly WatchKey[]): Effect.Effect<ReadonlyArray<WatchFingerprint | null>, unknown> {
  const request = buildWatchFingerprintBatch(keys);
  return call(request).pipe(Effect.map((answer) => {
    const data = object(answer);
    return keys.map((key, index) => fingerprint(data?.[`p${index}`], key, request.variables.mq === true));
  }));
}

/** Uses the v1 pinned GraphQL credential and quota middleware, including enterprise endpoints. */
const operation = GraphQL.query("PullRequestWatchBatch", { document: QUERY,
  variables: Schema.Record(Schema.String, Schema.Unknown), result: Schema.Record(Schema.String, Schema.Unknown) });
export const makeWatchBatchClient = Effect.gen(function* () {
  const client = yield* GraphQLClient.make(GraphQLGroup.make(operation).middleware(GitHubGraphQlClient.GitHubGraphQlAuth)).pipe(Effect.provide(GitHubGraphQlClient.layer));
  // A background read: below the quota reserve it is refused with a retry time (GitHubQuota).
  return (host: string, request: WatchBatch) => client.PullRequestWatchBatch(request.variables).pipe(
    GitHubGraphQlClient.call({ host, operation: "watchFingerprintBatch", allowReserve: false }));
});
