// v1 RPC shapes: packages/contracts/src/rpc.ts:1374-1470 and pullRequest.ts:838-969.
// Each write requires its own advertised host command.
import {
  PullRequestSetFilesViewedInput, WS_METHODS, PullRequestCapabilities, PullRequestDetail, PullRequestOperationError, PullRequestReviewerCandidateList,
  PullRequestLabelCandidateList, PullRequestSummary, PullRequestViewerPermissions,
  type PullRequestActionInput, type PullRequestCommentInput, type PullRequestCommentUpdateInput,
  type PullRequestLabelChangeInput, type PullRequestReactionInput, type PullRequestRef,
  type PullRequestReviewerCandidatesInput, type PullRequestReviewerRequestInput,
  type PullRequestSubmitReviewInput, type PullRequestThreadReplyInput,
  type PullRequestThreadResolutionInput, type PullRequestUpdateInput,
} from "@goat2/contracts";
import { normalizePullRequestState } from "@goat2/client";
import * as Effect from "effect/Effect";
import * as Schema from "effect/Schema";
import type { PullRequestSummary as HostPullRequestSummary } from "@goat2/contracts-rs";
import { getGoat2ProjectRoot, type Goat2Wire } from "./threadRegistry.ts";
import { Goat2CommandError, Goat2ResultUnknownError, Goat2WireClosedError } from "./wire.ts";

export type PullRequestWriteCommandName =
  | "pull_request_set_file_viewed" | "pull_request_run_action" | "pull_request_update" | "pull_request_comment"
  | "pull_request_update_comment" | "pull_request_submit_review" | "pull_request_reply_thread"
  | "pull_request_set_thread_resolution" | "pull_request_set_reaction" | "pull_request_reviewer_candidates"
  | "pull_request_request_reviewers" | "pull_request_label_candidates" | "pull_request_set_labels";

type Reference = { readonly projectId: string; readonly repository: string; readonly number: number;
  readonly host?: string | undefined; readonly expectedAccountId?: string | undefined; readonly allowStale?: boolean | undefined };
type Input = Reference & object;
type Response = { readonly pullRequestAction?: { readonly summary?: unknown }; readonly pullRequestCapabilities?: unknown;
  readonly pullRequestReviewerCandidates?: unknown; readonly pullRequestLabelCandidates?: unknown };

export function toPullRequestWriteCommand<T extends Reference>(type: PullRequestWriteCommandName, cwd: string, input: T) {
  const { projectId: _projectId, host, repository, number, expectedAccountId, allowStale: _allowStale, ...fields } = input;
  return { type, cwd, pullRequest: { host: host ?? "github.com", repository, number }, input: { ...fields, ...(expectedAccountId === undefined ? {} : { expectedAccountId }) } };
}

function failure(operation: string, error: unknown): PullRequestOperationError {
  if (error instanceof PullRequestOperationError) return error;
  const detail = error instanceof Goat2ResultUnknownError || error instanceof Goat2WireClosedError
    ? "The pull request write may have been applied; refresh before trying again."
    : error instanceof Goat2CommandError || error instanceof Error ? error.message : `Pull request ${operation} failed`;
  const result = new PullRequestOperationError({ operation, detail, cause: error });
  if (error instanceof Goat2ResultUnknownError || error instanceof Goat2WireClosedError || (error instanceof Goat2CommandError && error.reason === "unknown_outcome")) {
    Object.defineProperty(result, "retryable", { value: false, enumerable: true });
  }
  return result;
}

function execute(wire: Goat2Wire, type: PullRequestWriteCommandName, input: Input): Effect.Effect<Response, PullRequestOperationError> {
  return Effect.suspend(() => {
    const cwd = getGoat2ProjectRoot(wire, input.projectId);
    if (cwd === undefined) return Effect.fail(failure(type, new Error("Workspace root is unknown.")));
    let command: ReturnType<typeof toPullRequestWriteCommand>;
    try { command = toPullRequestWriteCommand(type, cwd, input); }
    catch (error) { return Effect.fail(failure(type, error)); }
    // The wire creates one clientRequestId per command; these frames are added by the wiring slice.
    return wire.command(command as unknown as Parameters<Goat2Wire["command"]>[0]).pipe(
      Effect.map((value) => value as unknown as Response),
      Effect.mapError((error) => failure(type, error)),
    );
  });
}

function voidWrite(wire: Goat2Wire, type: PullRequestWriteCommandName, input: Input) {
  return execute(wire, type, input).pipe(Effect.asVoid);
}

export function toV1WriteSummary(ref: Reference, summary: HostPullRequestSummary): PullRequestSummary {
  return Schema.decodeUnknownSync(PullRequestSummary)({
    provider: summary.host.toLowerCase().includes("gitlab") ? "gitlab" : "github",
    projectId: ref.projectId, repository: summary.repository, number: summary.number,
    title: summary.title, url: summary.url,
    state: normalizePullRequestState(summary.state),
    isDraft: summary.isDraft, headBranch: summary.headBranch, baseBranch: summary.baseBranch,
    updatedAt: summary.updatedAt ?? summary.syncedAt,
    ...(summary.author !== undefined ? { author: summary.author } : {}),
    ...(summary.additions !== undefined ? { additions: summary.additions } : {}),
    ...(summary.deletions !== undefined ? { deletions: summary.deletions } : {}),
    ...(summary.changedFiles !== undefined ? { changedFiles: summary.changedFiles } : {}),
    ...(summary.reviewDecision !== undefined ? { reviewDecision: summary.reviewDecision } : {}),
    ...(summary.checksState !== undefined ? { checksState: summary.checksState } : {}),
    ...(summary.mergeability !== undefined ? { mergeability: summary.mergeability } : {}),
    ...(summary.rebaseRequired !== undefined ? { rebaseRequired: summary.rebaseRequired } : {}),
  });
}

export const runGoat2PullRequestAction = (wire: Goat2Wire, input: PullRequestActionInput) =>
  execute(wire, "pull_request_run_action", input).pipe(Effect.flatMap((response) => {
    const summary = response?.pullRequestAction?.summary;
    if (summary === undefined || !input.replyWithSummary) return Effect.succeed(undefined);
    return Effect.try({ try: () => toV1WriteSummary(input, summary as HostPullRequestSummary), catch: (error) => failure("runAction", error) });
  }));
export const updateGoat2PullRequest = (wire: Goat2Wire, input: PullRequestUpdateInput) => voidWrite(wire, "pull_request_update", input);
export const commentOnGoat2PullRequest = (wire: Goat2Wire, input: PullRequestCommentInput) => voidWrite(wire, "pull_request_comment", input);
export const updateGoat2PullRequestComment = (wire: Goat2Wire, input: PullRequestCommentUpdateInput) => voidWrite(wire, "pull_request_update_comment", input);
export const submitGoat2PullRequestReview = (wire: Goat2Wire, input: PullRequestSubmitReviewInput) => voidWrite(wire, "pull_request_submit_review", input);
export const replyToGoat2PullRequestThread = (wire: Goat2Wire, input: PullRequestThreadReplyInput) => voidWrite(wire, "pull_request_reply_thread", input);
export const setGoat2PullRequestThreadResolution = (wire: Goat2Wire, input: PullRequestThreadResolutionInput) => voidWrite(wire, "pull_request_set_thread_resolution", input);
export const setGoat2PullRequestReaction = (wire: Goat2Wire, input: PullRequestReactionInput) => voidWrite(wire, "pull_request_set_reaction", input);
export const requestGoat2PullRequestReviewers = (wire: Goat2Wire, input: PullRequestReviewerRequestInput) => voidWrite(wire, "pull_request_request_reviewers", input);
export const setGoat2PullRequestLabels = (wire: Goat2Wire, input: PullRequestLabelChangeInput) => voidWrite(wire, "pull_request_set_labels", input);

export const getGoat2PullRequestReviewerCandidates = (wire: Goat2Wire, input: PullRequestReviewerCandidatesInput) =>
  execute(wire, "pull_request_reviewer_candidates", input).pipe(Effect.flatMap((response) => Effect.try({
    try: () => Schema.decodeUnknownSync(PullRequestReviewerCandidateList)(response?.pullRequestReviewerCandidates),
    catch: (error) => failure("reviewerCandidates", error),
  })));
export const getGoat2PullRequestLabelCandidates = (wire: Goat2Wire, input: PullRequestRef) =>
  execute(wire, "pull_request_label_candidates", input).pipe(Effect.flatMap((response) => Effect.try({
    try: () => Schema.decodeUnknownSync(PullRequestLabelCandidateList)(response?.pullRequestLabelCandidates),
    catch: (error) => failure("labelCandidates", error),
  })));

export function applyGoat2PullRequestPermissions(detail: PullRequestDetail, raw: unknown): PullRequestDetail {
  if (typeof raw !== "object" || raw === null || !("capabilities" in raw) || !("viewerPermissions" in raw)) throw new Error("Host did not return pull request permissions.");
  const fields = raw as Record<string, unknown>;
  if (fields.autoMergeEnabled !== undefined && typeof fields.autoMergeEnabled !== "boolean") throw new Error("Invalid auto merge state.");
  if (fields.autoMergeMethod !== undefined && !["merge", "squash", "rebase", "fast-forward"].includes(String(fields.autoMergeMethod))) throw new Error("Invalid auto merge method.");
  if (fields.workflowApprovalsRequired !== undefined && (!Number.isSafeInteger(fields.workflowApprovalsRequired) || (fields.workflowApprovalsRequired as number) < 0)) throw new Error("Invalid workflow approvals.");
  return { ...detail, capabilities: Schema.decodeUnknownSync(PullRequestCapabilities)(raw.capabilities),
    viewerPermissions: Schema.decodeUnknownSync(PullRequestViewerPermissions)(raw.viewerPermissions),
    ...(fields.autoMergeEnabled === undefined ? {} : { autoMergeEnabled: fields.autoMergeEnabled as boolean }),
    ...(fields.autoMergeMethod === undefined ? {} : { autoMergeMethod: fields.autoMergeMethod as "merge" | "squash" | "rebase" | "fast-forward" }),
    ...(fields.workflowApprovalsRequired === undefined ? {} : { workflowApprovalsRequired: fields.workflowApprovalsRequired as number }) };

}

export function getGoat2PullRequestPermissions(wire: Goat2Wire, input: PullRequestRef & { readonly threadId?: string }, detail: PullRequestDetail) {
  return Effect.suspend(() => {
    const cwd = getGoat2ProjectRoot(wire, input.projectId);
    if (cwd === undefined) return Effect.fail(failure("capabilities", new Error("Workspace root is unknown.")));
    const command = { type: "pull_request_capabilities", cwd, ...(input.threadId ? { threadId: input.threadId } : {}), pullRequest: { host: input.host ?? "github.com", repository: input.repository, number: input.number },
      ...(input.expectedAccountId === undefined ? {} : { expectedAccountId: input.expectedAccountId }) };
    return wire.command(command as unknown as Parameters<Goat2Wire["command"]>[0]).pipe(
      Effect.flatMap((value) => Effect.try({ try: () => applyGoat2PullRequestPermissions(detail, (value as unknown as Response)?.pullRequestCapabilities), catch: (error) => failure("capabilities", error) })),
      // GOAT 2 has no v1 environment-local viewed store. GitHub reports host-backed state.
      Effect.map((result) => {
        if (result.capabilities.viewedFiles === "host" &&
          wire.supportsPullRequestMethod("pull_request_viewed_files") &&
          wire.supportsPullRequestMethod("pull_request_set_file_viewed")) return result;
        const { viewedFiles: _unused, ...capabilities } = result.capabilities;
        return { ...result, capabilities };
      }),
      Effect.mapError((error) => failure("capabilities", error)),
    );
  });
}

// GOAT 1 packages/contracts/src/pullRequestMethods.ts:21-36; session gates each command by host status.
export const registerGoat2PrWriteMethods = () => ({
  [WS_METHODS.pullRequestsSetFilesViewed]: (wire: Goat2Wire, input: unknown) => Effect.gen(function* () {
    if (input && typeof input === "object" && "threadId" in input && input.threadId) {
      return yield* Effect.fail(new PullRequestOperationError({
        operation: "setFilesViewed", detail: "Cannot update viewed files outside the current project.",
      }));
    }
    const { files, ...ref } = yield* Effect.try({
      try: () => Schema.decodeUnknownSync(PullRequestSetFilesViewedInput)(input),
      catch: (error) => failure("setFilesViewed", error),
    });
    for (const { path, viewed } of files) {
      const file = { ...ref, path, viewed };
      yield* voidWrite(wire, "pull_request_set_file_viewed", file);
    }
  }),
  "pullRequests.runAction": (wire: Goat2Wire, input: unknown) => runGoat2PullRequestAction(wire, input as PullRequestActionInput),
  "pullRequests.update": (wire: Goat2Wire, input: unknown) => updateGoat2PullRequest(wire, input as PullRequestUpdateInput),
  "pullRequests.comment": (wire: Goat2Wire, input: unknown) => commentOnGoat2PullRequest(wire, input as PullRequestCommentInput),
  "pullRequests.updateComment": (wire: Goat2Wire, input: unknown) => updateGoat2PullRequestComment(wire, input as PullRequestCommentUpdateInput),
  "pullRequests.submitReview": (wire: Goat2Wire, input: unknown) => submitGoat2PullRequestReview(wire, input as PullRequestSubmitReviewInput),
  "pullRequests.replyToThread": (wire: Goat2Wire, input: unknown) => replyToGoat2PullRequestThread(wire, input as PullRequestThreadReplyInput),
  "pullRequests.setThreadResolution": (wire: Goat2Wire, input: unknown) => setGoat2PullRequestThreadResolution(wire, input as PullRequestThreadResolutionInput),
  "pullRequests.setReaction": (wire: Goat2Wire, input: unknown) => setGoat2PullRequestReaction(wire, input as PullRequestReactionInput),
  "pullRequests.requestReviewers": (wire: Goat2Wire, input: unknown) => requestGoat2PullRequestReviewers(wire, input as PullRequestReviewerRequestInput),
  "pullRequests.setLabels": (wire: Goat2Wire, input: unknown) => setGoat2PullRequestLabels(wire, input as PullRequestLabelChangeInput),
  "pullRequests.reviewerCandidates": (wire: Goat2Wire, input: unknown) => getGoat2PullRequestReviewerCandidates(wire, input as PullRequestReviewerCandidatesInput),
  "pullRequests.labelCandidates": (wire: Goat2Wire, input: unknown) => getGoat2PullRequestLabelCandidates(wire, input as PullRequestRef),
});
