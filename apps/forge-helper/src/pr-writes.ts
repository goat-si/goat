// Request shapes and limits adapted from v1 packages/contracts/src/pullRequest.ts:838-969.
import { ForgeError, hasOnlyKeys, isObject } from "./protocol.ts";
import { isMilestone, isSummary, parsePullRequestRequest } from "./validation.ts";
import type { PullRequestViewerPermissions } from "../../../packages/v1/contracts/src/pullRequest.ts";
import { validIssueWrite, type IssueWrite } from "./drivers/github-issue-writes.ts";

/** Explicitly narrow unreported write permissions so the client and host agree. */
export function failClosedPermissions(viewer: PullRequestViewerPermissions): PullRequestViewerPermissions {
  return { ...viewer, labels: viewer.labels === true, editChangeRequest: viewer.editChangeRequest === true,
    maintainerEdits: viewer.maintainerEdits === true };
}

// Adapted from v1 apps/server/src/pullRequest/pullRequestHold.ts:1-40.
export async function pullRequestHoldReason(detail: { isDraft: boolean; labels: ReadonlyArray<{ name: string }>; body: string }): Promise<"draft" | "label" | "description" | null> {
  if (detail.isDraft) return "draft";
  const holds = new Set(["hold", "on-hold", "do-not-merge", "dont-merge"]);
  if (detail.labels.some(({ name }) => holds.has(name.trim().toLowerCase().replaceAll(/['’]/g, "").replaceAll(/[^a-z0-9]+/g, "-").replaceAll(/^-|-$/g, "")))) return "label";
  const { markdownTextLines } = await import("./markdown-text-lines.ts");
  return markdownTextLines(detail.body).some((line) => /^HOLD\b/u.test(line)) ? "description" : null;
}

const fields = {
  "issue.capabilities": [],
  "issue.candidates": ["query"],
  "issue.create": ["title", "body", "labels", "assignees"],
  "issue.comment": ["body"],
  "issue.update": ["title", "body", "labels", "assignees"],
  "issue.state": ["state", "stateReason"],
  "pr.capabilities": [],
  "pr.routing_identity": [],
  "pr.merge_hold": [],
  "pr.run_action": ["action", "headSha", "mergeMethod", "updateMethod", "stackNumber", "expectedStackHeads", "replyWithSummary", "runId", "reviewId", "message", "workflowId", "workflowInputs", "environmentIds"],
  "pr.update": ["title", "body", "maintainerCanModify", "baseRefName"],
  "pr.comment": ["body"],
  "pr.update_comment": ["commentId", "kind", "body"],
  "pr.submit_review": ["expectedHeadSha", "verdict", "body", "comments", "revision"],
  "pr.reply_thread": ["threadId", "body"],
  "pr.set_thread_resolution": ["threadId", "resolved"],
  "pr.set_reaction": ["subjectId", "content", "reacted"],
  "pr.set_file_viewed": ["path", "viewed"],
  "pr.reviewer_candidates": ["query"],
  "pr.request_reviewers": ["reviewers", "requested"],
  "pr.label_candidates": [],
  "pr.base_candidates": [],
  "pr.set_labels": ["labels", "applied"],
  "pr.assignee_candidates": ["query"],
  "pr.set_assignees": ["assignees", "assigned"],
  "pr.milestone_candidates": ["query"],
  "pr.set_milestone": ["milestone"],
  "pr.watch_fingerprints": ["items"],
} as const;
export type WriteMethod = keyof typeof fields;
/** Refusal proved before a provider mutation is invoked. */
export class WritePreconditionError extends Error {}
/** A re-run batch has a known accepted prefix and an uncertain remainder. */
export class PartialRerunUnknown extends Error {
  readonly acceptedRuns: number;
  constructor(acceptedRuns: number) {
    super("Rerun batch outcome is uncertain");
    if (!Number.isSafeInteger(acceptedRuns) || acceptedRuns < 0 || acceptedRuns > 50) throw new Error("Invalid accepted run count");
    this.acceptedRuns = acceptedRuns;
  }
}
export function isWriteMethod(method: string): method is WriteMethod { return Object.hasOwn(fields, method); }
export function isMutationMethod(method: string): boolean {
  return isWriteMethod(method) && !["issue.capabilities", "issue.candidates", "pr.capabilities", "pr.routing_identity", "pr.merge_hold", "pr.reviewer_candidates", "pr.label_candidates", "pr.base_candidates", "pr.assignee_candidates", "pr.milestone_candidates", "pr.watch_fingerprints"].includes(method);
}
// Exact mutations lifted from v1 source-control-gitlab/src/server/gitLabRequestChanges.ts:8-16.
export function isAdmittedGitLabReviewMutation(query: string, variables: unknown, key: { repository: string; number: number }): boolean {
  if (!isObject(variables) || variables.projectPath !== key.repository || variables.iid !== String(key.number)) return false;
  const compact = query.replace(/\s+/gu, "");
  const request = "mutation($projectPath:ID!,$iid:String!){mergeRequestRequestChanges(input:{projectPath:$projectPath,iid:$iid}){errors}}";
  const reviewer = "mutation($projectPath:ID!,$iid:String!,$reviewers:[String!]!){mergeRequestSetReviewers(input:{projectPath:$projectPath,iid:$iid,reviewerUsernames:$reviewers,operationMode:APPEND}){errors}}";
  if (compact === request) return hasOnlyKeys(variables, ["projectPath", "iid"]);
  return compact === reviewer && hasOnlyKeys(variables, ["projectPath", "iid", "reviewers"]) && Array.isArray(variables.reviewers) && variables.reviewers.length === 1 && nonempty(variables.reviewers[0]);
}
export function isWriteResult(method: WriteMethod, result: unknown): boolean {
  if (!isObject(result)) return false;
  if (method === "issue.capabilities") return hasOnlyKeys(result, ["accountId", "create", "comment", "update", "close", "reopen", "metadata"]) && nonempty(result.accountId, 512) && ["create", "comment", "update", "close", "reopen", "metadata"].every((key) => bool(result[key]));
  if (method === "issue.candidates") return hasOnlyKeys(result, ["labels", "assignees", "truncated"]) && [result.labels, result.assignees].every((v) => Array.isArray(v) && v.length <= 30 && v.every((item) => nonempty(item, 256))) && bool(result.truncated);
  if (method === "issue.create") return hasOnlyKeys(result, ["number", "url"]) && positive(result.number) && nonempty(result.url, 2048);
  if (method === "pr.routing_identity") return hasOnlyKeys(result, ["accountId", "viewer"]) && nonempty(result.accountId) && nonempty(result.viewer);
  if (method === "pr.merge_hold") return hasOnlyKeys(result, ["reason"]) && (result.reason === null || oneOf(result.reason, ["draft", "label", "description"]));
  if (method === "pr.capabilities") return hasOnlyKeys(result, ["capabilities", "viewerPermissions", "accountId", "autoMergeEnabled", "autoMergeMethod", "workflowApprovalsRequired"]) && capabilities(result.capabilities) && permissions(result.viewerPermissions) && optional(result, "accountId", (v) => nonempty(v, 512)) && optional(result, "autoMergeEnabled", bool) && optional(result, "autoMergeMethod", (v) => oneOf(v, ["merge", "squash", "rebase", "fast-forward"])) && optional(result, "workflowApprovalsRequired", (v) => Number.isInteger(v) && typeof v === "number" && v >= 0 && v <= 4294967295);
  if (method === "pr.base_candidates") return hasOnlyKeys(result, ["candidates", "truncated"]) && Array.isArray(result.candidates) && result.candidates.length <= 100 && result.candidates.every((v) => nonempty(v, 255) && !/[\x00-\x20\x7f]/u.test(v)) && bool(result.truncated);
  if (method === "pr.reviewer_candidates" || method === "pr.label_candidates") return hasOnlyKeys(result, ["candidates", "truncated"]) && Array.isArray(result.candidates) && result.candidates.every(method === "pr.reviewer_candidates" ? reviewer : label) && typeof result.truncated === "boolean";
  if (method === "pr.watch_fingerprints") return hasOnlyKeys(result, ["fingerprints"]) && Array.isArray(result.fingerprints) && result.fingerprints.length >= 1 && result.fingerprints.length <= 10 && result.fingerprints.every((value) => value === null || (isObject(value) && hasOnlyKeys(value, ["status", "remarks", "updated"]) && [value.status, value.remarks, value.updated].every((part) => typeof part === "string" && /^[a-f0-9]{64}$/u.test(part))));
  if (method === "pr.assignee_candidates") return hasOnlyKeys(result, ["candidates", "truncated"]) && Array.isArray(result.candidates) && result.candidates.every(assignee) && bool(result.truncated);
  if (method === "pr.milestone_candidates") return hasOnlyKeys(result, ["candidates", "truncated"]) && Array.isArray(result.candidates) && result.candidates.every((v) => isObject(v) && hasOnlyKeys(v, ["number", "title", "description", "dueOn", "isCurrent"]) && bool(v.isCurrent) && isMilestone({ number: v.number, title: v.title, description: v.description, dueOn: v.dueOn })) && bool(result.truncated);
  if (method === "pr.run_action") return hasOnlyKeys(result, ["summary"]) && (!Object.hasOwn(result, "summary") || isSummary(result.summary));
  return hasOnlyKeys(result, []);
}
const text = (value: unknown, max = Infinity): value is string => typeof value === "string" && value.length <= max;
const nonempty = (value: unknown, max = Infinity): value is string => text(value, max) && value.length > 0 && value === value.trim();
const comment = (value: unknown): value is string => text(value, 65_536) && value.length > 0;
const oneOf = (value: unknown, values: readonly string[]) => typeof value === "string" && values.includes(value);
const positive = (value: unknown) => Number.isSafeInteger(value) && (value as number) > 0;
const optional = (input: Record<string, unknown>, key: string, check: (value: unknown) => boolean) => !Object.hasOwn(input, key) || check(input[key]);
const bool = (value: unknown) => typeof value === "boolean";
const strings = (value: unknown) => Array.isArray(value) && value.every((v) => typeof v === "string");
const nullableString = (value: unknown) => value === null || typeof value === "string";
function capabilities(v: unknown): boolean {
  if (!isObject(v) || !hasOnlyKeys(v, ["diff", "comment", "actions", "mergeMethods", "expectedHeadMergeMethods", "deleteBranch", "deleteComment", "updateMethods", "search", "reactions", "viewedFiles", "review", "reviewers", "edit", "stacks", "stackActions", "labels", "assignees", "milestone", "mentions", "referenceSigils", "checksAlwaysReport", "withheldFileDiff", "workflowRuns"])) return false;
  if (!bool(v.diff) || !bool(v.comment) || !strings(v.actions) || !strings(v.mergeMethods) || !bool(v.search) || !isObject(v.review) || !isObject(v.reviewers)) return false;
  const r = v.review, reviewers = v.reviewers;
  return hasOnlyKeys(r, ["inlineComment", "rangeComment", "reply", "resolve", "verdicts"]) && bool(r.inlineComment) && optional(r, "rangeComment", bool) && bool(r.reply) && bool(r.resolve) && strings(r.verdicts) &&
    hasOnlyKeys(reviewers, ["request", "listCandidates", "searchCandidates"]) && bool(reviewers.request) && bool(reviewers.listCandidates) && optional(reviewers, "searchCandidates", bool) &&
    ["expectedHeadMergeMethods", "updateMethods", "referenceSigils"].every((k) => optional(v, k, strings)) &&
    ["deleteBranch", "deleteComment", "reactions", "stacks", "stackActions", "labels", "assignees", "milestone", "mentions", "checksAlwaysReport", "withheldFileDiff", "workflowRuns"].every((k) => optional(v, k, bool)) &&
    optional(v, "viewedFiles", (x) => oneOf(x, ["host", "environment"])) && optional(v, "edit", (x) => isObject(x) && hasOnlyKeys(x, ["changeRequest", "comment", "maintainerEdits"]) && bool(x.changeRequest) && bool(x.comment) && optional(x, "maintainerEdits", bool));
}
function permissions(v: unknown): boolean {
  return isObject(v) && hasOnlyKeys(v, ["stackRebase", "actions", "comment", "resolve", "verdicts", "requestReviewers", "updateMethods", "labels", "assignees", "milestone", "editChangeRequest", "maintainerEdits"]) &&
    strings(v.actions) && bool(v.comment) && bool(v.resolve) && strings(v.verdicts) && bool(v.requestReviewers) &&
    ["stackRebase", "labels", "assignees", "milestone", "editChangeRequest", "maintainerEdits"].every((k) => optional(v, k, bool)) && optional(v, "updateMethods", strings);
}
function assignee(v: unknown): boolean {
  return isObject(v) && hasOnlyKeys(v, ["id", "login", "name", "avatarUrl", "isAssigned"]) && nonempty(v.id) && nonempty(v.login) && Object.hasOwn(v, "name") && nullableString(v.name) && Object.hasOwn(v, "avatarUrl") && nullableString(v.avatarUrl) && bool(v.isAssigned);
}
function reviewer(v: unknown): boolean {
  return isObject(v) && hasOnlyKeys(v, ["id", "kind", "isRequested", "login", "name", "avatarUrl", "isBot"]) && nonempty(v.id) && oneOf(v.kind, ["user", "team"]) && bool(v.isRequested) && nonempty(v.login) && Object.hasOwn(v, "name") && nullableString(v.name) && Object.hasOwn(v, "avatarUrl") && nullableString(v.avatarUrl) && optional(v, "isBot", bool);
}
function label(v: unknown): boolean {
  return isObject(v) && hasOnlyKeys(v, ["name", "color", "description", "isApplied"]) && nonempty(v.name) && Object.hasOwn(v, "color") && nullableString(v.color) && Object.hasOwn(v, "description") && nullableString(v.description) && bool(v.isApplied);
}

function position(value: unknown): boolean {
  if (!isObject(value)) return false;
  if (value.kind === "added") return hasOnlyKeys(value, ["kind", "newLine"]) && positive(value.newLine);
  if (value.kind === "deleted") return hasOnlyKeys(value, ["kind", "oldLine"]) && positive(value.oldLine);
  return value.kind === "context" && hasOnlyKeys(value, ["kind", "oldLine", "newLine", "side"]) &&
    positive(value.oldLine) && positive(value.newLine) && oneOf(value.side, ["left", "right"]);
}
function draft(value: unknown): boolean {
  return isObject(value) && hasOnlyKeys(value, ["path", "oldPath", "position", "startPosition", "body"]) &&
    nonempty(value.path) && optional(value, "oldPath", nonempty) && position(value.position) &&
    optional(value, "startPosition", position) && comment(value.body);
}

export function parseWriteRequest(method: WriteMethod, value: unknown) {
  if (!isObject(value) || !hasOnlyKeys(value, ["cwd", "host", "repository", "number", "credential", "pauses", ...fields[method]])) throw new ForgeError("bad_request");
  const { cwd, host, repository, number, credential, pauses } = value;
  const parsed = parsePullRequestRequest({ cwd, host, repository, number, ...(Object.hasOwn(value, "credential") ? { credential } : {}), ...(Object.hasOwn(value, "pauses") ? { pauses } : {}) });
  if (!parsed.context.credential) throw new ForgeError("unauthenticated");
  const input: Record<string, unknown> = {};
  for (const field of fields[method]) if (Object.hasOwn(value, field)) input[field] = value[field];
  let valid = true;
  switch (method) {
    case "issue.capabilities": break;
    case "issue.candidates": valid = optional(input, "query", (v) => nonempty(v, 100)); break;
    case "issue.create": case "issue.comment": case "issue.update": case "issue.state":
      valid = parsed.context.credential.provider === "github" && validIssueWrite({ ...input, kind: method.slice(6), ...(method === "issue.create" ? {} : { number: parsed.key.number }) } as IssueWrite); break;
    case "pr.run_action":
      valid = oneOf(input.action, ["merge", "ready", "draft", "close", "reopen", "delete-branch", "update-branch", "enable-auto-merge", "disable-auto-merge", "revert", "approve-workflows", "rerun-failed-checks", "cancel-workflow-run", "dismiss-review", "rerun-all-checks", "enqueue-merge-queue", "dequeue-merge-queue", "dispatch-workflow", "approve-deployment", "reject-deployment"]) &&
        optional(input, "headSha", nonempty) && optional(input, "mergeMethod", (v) => oneOf(v, ["merge", "squash", "rebase", "fast-forward"])) &&
        optional(input, "updateMethod", (v) => oneOf(v, ["merge", "rebase"])) && optional(input, "stackNumber", positive) &&
        optional(input, "expectedStackHeads", (v) => Array.isArray(v) && v.every((item) => isObject(item) && hasOnlyKeys(item, ["number", "headSha"]) && positive(item.number) && nonempty(item.headSha))) &&
        optional(input, "replyWithSummary", (v) => v === true) && optional(input, "runId", (v) => typeof v === "number" && Number.isSafeInteger(v) && v > 0) &&
        (input.action === "dismiss-review" ? parsed.context.credential.provider === "github" && nonempty(input.reviewId) && text(input.message, 1024) && input.message.trim().length > 0 && Object.keys(input).every((key) => ["action", "reviewId", "message"].includes(key)) : oneOf(input.action, ["approve-deployment", "reject-deployment"]) ? parsed.context.credential.provider === "github" && !Object.hasOwn(input, "reviewId") && optional(input, "message", (v) => text(v, 1024)) && Array.isArray(input.environmentIds) && input.environmentIds.length >= 1 && input.environmentIds.length <= 30 && input.environmentIds.every(positive) && new Set(input.environmentIds).size === input.environmentIds.length : !Object.hasOwn(input, "reviewId") && !Object.hasOwn(input, "message") && !Object.hasOwn(input, "environmentIds")); break;
    case "pr.update": valid = optional(input, "title", (v) => nonempty(v, 1024)) && optional(input, "body", (v) => text(v, 65_536)) && optional(input, "maintainerCanModify", bool) && optional(input, "baseRefName", (v) => nonempty(v, 255) && !/[\x00-\x20\x7f]/u.test(v)) && (!Object.hasOwn(input, "baseRefName") || Object.keys(input).length === 1) && Object.keys(input).length > 0; break;
    case "pr.comment": valid = comment(input.body); break;
    case "pr.update_comment": valid = nonempty(input.commentId) && ((oneOf(input.kind, ["issue-comment", "review-comment"]) && comment(input.body)) || (oneOf(input.kind, ["delete-issue-comment", "delete-review-comment"]) && input.body === "" && parsed.context.credential.provider === "github")); break;
    case "pr.submit_review": valid = optional(input, "expectedHeadSha", nonempty) && oneOf(input.verdict, ["comment", "approve", "request-changes"]) && text(input.body, 65_536) && Array.isArray(input.comments) && input.comments.every(draft) && optional(input, "revision", (v) => isObject(v) && hasOnlyKeys(v, ["baseSha", "headSha"]) && nonempty(v.headSha) && optional(v, "baseSha", nonempty)); break;
    case "pr.reply_thread": valid = nonempty(input.threadId) && comment(input.body); break;
    case "pr.set_thread_resolution": valid = nonempty(input.threadId) && bool(input.resolved); break;
    case "pr.set_reaction": valid = optional(input, "subjectId", nonempty) && oneOf(input.content, ["thumbs-up", "thumbs-down", "laugh", "hooray", "confused", "heart", "rocket", "eyes"]) && bool(input.reacted); break;
    case "pr.set_file_viewed": valid = text(input.path, 4096) && input.path.length > 0 && bool(input.viewed); break;
    case "pr.reviewer_candidates": valid = optional(input, "query", (v) => nonempty(v, 100)); break;
    case "pr.request_reviewers": valid = Array.isArray(input.reviewers) && input.reviewers.length >= 1 && input.reviewers.length <= 25 && input.reviewers.every((v) => isObject(v) && hasOnlyKeys(v, ["id", "kind"]) && nonempty(v.id) && oneOf(v.kind, ["user", "team"])) && bool(input.requested); break;
    case "pr.set_labels": valid = Array.isArray(input.labels) && input.labels.length >= 1 && input.labels.length <= 25 && input.labels.every((v) => nonempty(v)) && bool(input.applied); break;
    case "pr.watch_fingerprints": valid = Array.isArray(input.items) && input.items.length >= 1 && input.items.length <= 10 && input.items.every((item) => isObject(item) && hasOnlyKeys(item, ["repository", "number"]) && typeof item.repository === "string" && item.repository.split("/").length === 2 && item.repository.split("/").every((part) => /^[A-Za-z0-9_.-]{1,100}$/u.test(part) && part !== "." && part !== "..") && positive(item.number) && (item.number as number) <= 2147483647); break;
    case "pr.assignee_candidates": valid = optional(input, "query", (v) => nonempty(v, 100)); break;
    case "pr.set_assignees": valid = Array.isArray(input.assignees) && input.assignees.length >= 1 && input.assignees.length <= 25 && input.assignees.every((v) => nonempty(v, 512)) && bool(input.assigned); break;
    case "pr.milestone_candidates": valid = optional(input, "query", (v) => nonempty(v, 100)); break;
    case "pr.set_milestone": valid = Object.hasOwn(input, "milestone") && (input.milestone === null || (positive(input.milestone) && (input.milestone as number) <= 4294967295)); break;
  }
  if (!valid) throw new ForgeError("bad_request");
  if (method === "pr.run_action") {
    if (input.action === "dispatch-workflow") {
      if (parsed.context.credential.provider !== "github" || !nonempty(input.headSha) || typeof input.workflowId !== "number" || !Number.isSafeInteger(input.workflowId) || input.workflowId <= 0 || !isObject(input.workflowInputs) || Object.keys(input.workflowInputs).length > 10 || !Object.entries(input.workflowInputs).every(([key, value]) => /^[A-Za-z_][A-Za-z0-9_-]{0,99}$/u.test(key) && text(value, 1024)) || Object.keys(input).some((key) => !["action", "headSha", "workflowId", "workflowInputs"].includes(key))) throw new ForgeError("bad_request");
    } else if (Object.hasOwn(input, "workflowId") || Object.hasOwn(input, "workflowInputs")) throw new ForgeError("bad_request");
  }
  if (method === "pr.run_action" && (oneOf(input.action, ["approve-deployment", "reject-deployment"]) ? !nonempty(input.headSha) || typeof input.runId !== "number" || Object.keys(input).some((key) => !["action", "headSha", "runId", "environmentIds", "message"].includes(key)) : input.action === "cancel-workflow-run" ? !nonempty(input.headSha) || typeof input.runId !== "number" || Object.keys(input).some((key) => !["action", "headSha", "runId"].includes(key)) : Object.hasOwn(input, "runId"))) throw new ForgeError("bad_request");
  // Re-running checks names the head the viewer saw; without it the helper could re-run a newer head.
  if (method === "pr.run_action" && input.action === "rerun-failed-checks" &&
      (!nonempty(input.headSha) || Object.hasOwn(input, "stackNumber") || Object.hasOwn(input, "mergeMethod") || Object.hasOwn(input, "updateMethod"))) {
    throw new ForgeError("bad_request");
  }
  // v1 PullRequestService.ts:1667-1681 refuses head guards on other actions or stacks.
  if (method === "pr.run_action" && input.action === "rerun-all-checks" && (!nonempty(input.headSha) || Object.keys(input).some((key) => !["action", "headSha"].includes(key)))) throw new ForgeError("bad_request");
  if (method === "pr.run_action" && oneOf(input.action, ["enqueue-merge-queue", "dequeue-merge-queue"]) && (!nonempty(input.headSha) || Object.keys(input).some((key) => !["action", "headSha"].includes(key)))) throw new ForgeError("bad_request");
  if (method === "pr.run_action" && Object.hasOwn(input, "headSha") &&
      (!oneOf(input.action, ["merge", "enable-auto-merge", "rerun-failed-checks", "cancel-workflow-run", "rerun-all-checks", "enqueue-merge-queue", "dequeue-merge-queue", "dispatch-workflow", "approve-deployment", "reject-deployment"]) || Object.hasOwn(input, "stackNumber"))) {
    throw new ForgeError("write_precondition");
  }
  // v1 PullRequestService.ts:2019 refuses revision-specific reviews outside GitHub.
  if (method === "pr.submit_review" && Object.hasOwn(input, "revision") && parsed.context.credential.provider !== "github") {
    throw new ForgeError("write_precondition");
  }
  return { ...parsed, input };
}
