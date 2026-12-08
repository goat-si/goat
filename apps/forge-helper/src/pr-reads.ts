import { isDispatchWorkflows } from "./drivers/github-workflow-dispatch.ts";
// v1 shapes: packages/contracts/src/pullRequest.ts:123-206,242-250,698-764.
import type { PullRequestActivity, PullRequestDiffResult, PullRequestDiffFileContentsResult } from "@goat2/contracts-rs";
import { ForgeError, hasOnlyKeys, isObject, type PullRequestKey } from "./protocol.ts";
import { parsePullRequestRequest } from "./validation.ts";
import { resumeCursor } from "./diff-frame.ts";
import { MAX_REVIEW_HUNK_BYTES } from "./review-hunks.ts";

type RecordValue = Record<string, unknown>;
const str = (v: unknown): v is string => typeof v === "string";
const id = (v: unknown): v is string => str(v) && v.length > 0 && v === v.trim();
const bool = (v: unknown): v is boolean => typeof v === "boolean";
const count = (v: unknown): v is number => typeof v === "number" && Number.isInteger(v) && v >= 0 && v <= 0xffffffff;
const safeId = (v: unknown): v is number => typeof v === "number" && Number.isSafeInteger(v) && v > 0;
const nullable = (v: unknown, check: (value: unknown) => boolean) => v === null || check(v);
const optional = (v: RecordValue, key: string, check: (value: unknown) => boolean) => !Object.hasOwn(v, key) || check(v[key]);
const array = (v: unknown, check: (value: unknown) => boolean) => Array.isArray(v) && v.every(check);
const object = (v: unknown, keys: string[]): v is RecordValue => isObject(v) && hasOnlyKeys(v, keys);
const actor = (v: unknown): boolean => object(v, ["login", "name", "avatarUrl", "isBot"]) && id(v.login) && nullable(v.name, str) && nullable(v.avatarUrl, str) && optional(v, "isBot", bool);
const reaction = (v: unknown): boolean => object(v, ["content", "count", "actors", "viewerHasReacted"]) && ["thumbs-up", "thumbs-down", "laugh", "hooray", "confused", "heart", "rocket", "eyes"].includes(v.content as string) && count(v.count) && v.count > 0 && array(v.actors, id) && bool(v.viewerHasReacted);
const comment = (v: unknown, thread: boolean): boolean => {
  if (!object(v, thread ? ["id", "author", "body", "createdAt", "editedAt", "url", "reviewUrl", "reactions", "canEdit", "diffHunk", "originalStartLine", "originalLine"] : ["id", "kind", "author", "body", "createdAt", "editedAt", "url", "path", "reviewState", "reactions", "canEdit"])) return false;
  return id(v.id) && nullable(v.author, actor) && str(v.body) && str(v.createdAt) && optional(v, "editedAt", (x) => nullable(x, str)) && nullable(v.url, str) && optional(v, "reactions", (x) => array(x, reaction)) && optional(v, "canEdit", bool) && (thread ? optional(v, "diffHunk", (x) => str(x) && Buffer.byteLength(x, "utf8") <= MAX_REVIEW_HUNK_BYTES) && optional(v, "originalStartLine", (x) => count(x) && x > 0) && optional(v, "originalLine", (x) => count(x) && x > 0) && optional(v, "reviewUrl", (x) => nullable(x, str)) : ["issue-comment", "review-comment", "review"].includes(v.kind as string) && nullable(v.path, str) && nullable(v.reviewState, str));
};
const thread = (v: unknown, overview: boolean): boolean => object(v, ["id", "path", "line", "side", "isResolved", "isOutdated", "comments", "commentCount", "nextCommentsCursor", "canResolve"]) && id(v.id) && (overview ? v.path === null && v.line === null : id(v.path) && nullable(v.line, (x) => count(x) && x > 0)) && ["left", "right"].includes(v.side as string) && bool(v.isResolved) && bool(v.isOutdated) && array(v.comments, (x) => comment(x, true)) && optional(v, "commentCount", count) && optional(v, "nextCommentsCursor", id) && optional(v, "canResolve", bool);
const commit = (v: unknown): boolean => object(v, ["oid", "messageHeadline", "committedDate", "additions", "deletions", "authors"]) && id(v.oid) && str(v.messageHeadline) && str(v.committedDate) && optional(v, "additions", count) && optional(v, "deletions", count) && optional(v, "authors", (x) => array(x, actor));
export const isTimeline = (v: unknown): v is PullRequestActivity => object(v, ["author", "reviewers", "comments", "commentCount", "commentsTruncated", "reviewThreadsTruncated", "reviewThreads", "overviewThreads", "commits", "reactions"]) && optional(v, "author", (x) => nullable(x, actor)) && optional(v, "reviewers", (x) => array(x, actor)) && array(v.comments, (x) => comment(x, false)) && count(v.commentCount) && bool(v.commentsTruncated) && optional(v, "reviewThreadsTruncated", bool) && array(v.reviewThreads, (x) => thread(x, false)) && optional(v, "overviewThreads", (x) => array(x, (y) => thread(y, true))) && array(v.commits, commit) && optional(v, "reactions", (x) => array(x, reaction));
const revision = (v: unknown): boolean => object(v, ["baseSha", "headSha"]) && id(v.baseSha) && id(v.headSha);
export const isDiff = (v: unknown): v is PullRequestDiffResult => object(v, ["patch", "truncated", "nextCursor", "omittedFileStats", "revision", "withheldFilesReadable"]) && str(v.patch) && bool(v.truncated) && nullable(v.nextCursor, id) && optional(v, "revision", revision) && optional(v, "withheldFilesReadable", bool) && optional(v, "omittedFileStats", (x) => array(x, (y) => object(y, ["path", "additions", "deletions"]) && id(y.path) && typeof y.additions === "number" && Number.isFinite(y.additions) && typeof y.deletions === "number" && Number.isFinite(y.deletions)));
export const isContents = (v: unknown): v is PullRequestDiffFileContentsResult => object(v, ["oldContents", "newContents"]) && str(v.oldContents) && str(v.newContents);
export interface ViewedFiles { files: ReadonlyArray<{ path: string; state: "viewed" | "unviewed" | "dismissed" }>; truncated: boolean }
export const isViewedFiles = (v: unknown): v is ViewedFiles => object(v, ["files", "truncated"]) && bool(v.truncated) && array(v.files, (file) => object(file, ["path", "state"]) && str(file.path) && file.path.length > 0 && file.path.length <= 4096 && ["viewed", "unviewed", "dismissed"].includes(file.state as string));
export interface CheckLogKey extends PullRequestKey { checkUrl: string }
export interface WorkflowRunsKey extends PullRequestKey { runId?: number; includeWorkflows?: boolean }
export interface WorkflowRunsResult { runs: import("./drivers/github-workflow-runs.ts").WorkflowRun[]; jobs: import("./drivers/github-workflow-runs.ts").WorkflowJob[]; truncated: boolean; workflows?: import("./drivers/github-workflow-dispatch.ts").DispatchWorkflow[] }
export interface DeploymentResult { headSha: string; deployments: Array<{ id: number; environment: string; state: string | null; environmentUrl: string | null }>; pendingReviews: Array<{ runId: number; environments: Array<{ id: number; name: string }>; canApprove: boolean }>; truncated: boolean }
const deploymentText = (value: unknown): value is string => id(value) && Buffer.byteLength(value, "utf8") <= 256 && !/\p{Cc}/u.test(value);
const deploymentUrl = (value: unknown): boolean => {
  if (!str(value) || value.length > 2048) return false;
  try { const url = new URL(value); return url.protocol === "https:" && !url.username && !url.password; } catch { return false; }
};
export function isDeployments(v: unknown): v is DeploymentResult {
  if (!object(v, ["headSha", "deployments", "pendingReviews", "truncated"]) || !str(v.headSha) || !/^[0-9a-f]{40,64}$/iu.test(v.headSha) || !bool(v.truncated) || !Array.isArray(v.deployments) || v.deployments.length > 30 || !Array.isArray(v.pendingReviews) || v.pendingReviews.length > 30) return false;
  const deployments = new Set<number>();
  for (const entry of v.deployments) {
    if (!object(entry, ["id", "environment", "state", "environmentUrl"]) || !safeId(entry.id) || !deploymentText(entry.environment) || !nullable(entry.state, deploymentText) || !nullable(entry.environmentUrl, deploymentUrl) || deployments.has(entry.id)) return false;
    deployments.add(entry.id);
  }
  const reviews = new Set<string>();
  for (const review of v.pendingReviews) {
    if (!object(review, ["runId", "environments", "canApprove"]) || !safeId(review.runId) || !bool(review.canApprove) || !Array.isArray(review.environments) || review.environments.length === 0 || review.environments.length > 30) return false;
    for (const environment of review.environments) {
      if (!object(environment, ["id", "name"]) || !safeId(environment.id) || !deploymentText(environment.name)) return false;
      const key = `${review.runId}:${environment.id}`;
      if (reviews.has(key)) return false;
      reviews.add(key);
    }
  }
  return true;
}
export const isWorkflowRuns = (v: unknown): v is WorkflowRunsResult => object(v, ["runs", "jobs", "truncated", "workflows"]) && optional(v, "workflows", isDispatchWorkflows) && bool(v.truncated) && Array.isArray(v.runs) && v.runs.length <= 30 && Array.isArray(v.jobs) && v.jobs.length <= 50 && v.runs.every((x: unknown) => object(x, ["id", "name", "runNumber", "attempt", "status", "conclusion", "event", "startedAt", "updatedAt", "url"]) && safeId(x.id) && str(x.name) && count(x.runNumber) && count(x.attempt) && str(x.status) && nullable(x.conclusion, str) && str(x.event) && nullable(x.startedAt, str) && nullable(x.updatedAt, str) && nullable(x.url, str)) && v.jobs.every((x: unknown) => object(x, ["id", "name", "status", "conclusion", "startedAt", "completedAt"]) && safeId(x.id) && str(x.name) && str(x.status) && nullable(x.conclusion, str) && nullable(x.startedAt, str) && nullable(x.completedAt, str));
export const isCheckLog = (v: unknown): v is { log: string | null; detail: string | null } => object(v, ["log", "detail"]) && nullable(v.log, str) && nullable(v.detail, str);
export interface DiffKey extends PullRequestKey { cursor?: string; commit?: string; path?: string; revision?: { baseSha: string; headSha: string } }
export interface ContentsKey extends PullRequestKey { commit?: string; changeType: "change" | "rename-pure" | "rename-changed" | "new" | "deleted"; oldPath: string; newPath: string }
export function parseRead(value: unknown, method: "pr.timeline" | "pr.viewed_files" | "pr.diff" | "pr.diff_file_contents" | "pr.check_log" | "pr.workflow_runs" | "pr.deployments") {
  const extra = method === "pr.workflow_runs" ? ["runId", "includeWorkflows"] : method === "pr.check_log" ? ["checkUrl"] : method === "pr.diff" ? ["cursor", "commit", "path", "revision"] : method === "pr.diff_file_contents" ? ["commit", "changeType", "oldPath", "newPath"] : [];
  if (!object(value, ["cwd", "host", "repository", "number", "credential", "pauses", ...extra])) throw new ForgeError("bad_request");
  const base: RecordValue = {};
  for (const k of ["cwd", "host", "repository", "number", "credential", "pauses"]) if (Object.hasOwn(value, k)) base[k] = value[k];
  const parsed = parsePullRequestRequest(base);
  if (!optional(value, "cursor", id) || !optional(value, "commit", id) || !optional(value, "path", (x) => str(x) && x.length >= 1 && x.length <= 4096) || !optional(value, "revision", revision)) throw new ForgeError("bad_request");
  if (method === "pr.diff_file_contents" && (!["change", "rename-pure", "rename-changed", "new", "deleted"].includes(value.changeType as string) || !id(value.oldPath) || !id(value.newPath))) throw new ForgeError("bad_request");
  if (method === "pr.check_log" && (!str(value.checkUrl) || value.checkUrl.length > 4096)) throw new ForgeError("bad_request");
  if (method === "pr.workflow_runs" && !optional(value, "runId", (x) => typeof x === "number" && Number.isSafeInteger(x) && x > 0)) throw new ForgeError("bad_request");
  if (method === "pr.workflow_runs" && (!optional(value, "includeWorkflows", bool) || value.includeWorkflows === true && value.runId !== undefined)) throw new ForgeError("bad_request");
  const options: RecordValue = {};
  for (const k of extra) if (Object.hasOwn(value, k)) options[k] = value[k];
  if (method === "pr.diff") {
    const resume = resumeCursor(value);
    if (resume) { if (resume.source === null) delete options.cursor; else options.cursor = resume.source; }
  }
  return { key: { ...parsed.key, ...options }, context: parsed.context };
}
