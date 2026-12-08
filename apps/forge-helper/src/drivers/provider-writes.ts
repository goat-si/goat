// Adapts the pinned v1 PullRequestProvider API (PullRequestProvider.ts:451-651).
import type * as Effect from "effect/Effect";
import type { PullRequestProviderApi, PullRequestProviderError } from "../../../../packages/v1/source-control-core/src/server/PullRequestProvider.ts";
import { ForgeError, type PullRequestKey } from "../protocol.ts";
import { failClosedPermissions, pullRequestHoldReason, WritePreconditionError, type WriteMethod } from "../pr-writes.ts";
import { toSummary } from "./mapping.ts";

// Preserve absence: a provider that does not report a field must not imply a value.
export function capabilityMetadata(detail: { autoMergeEnabled?: boolean | undefined; autoMergeMethod?: string | undefined; workflowApprovalsRequired?: number | undefined }, identity?: { accountId: string } | undefined) {
  return { ...(identity === undefined ? {} : { accountId: identity.accountId }),
    ...(detail.autoMergeEnabled === undefined ? {} : { autoMergeEnabled: detail.autoMergeEnabled }),
    ...(detail.autoMergeMethod === undefined ? {} : { autoMergeMethod: detail.autoMergeMethod }),
    ...(detail.workflowApprovalsRequired === undefined ? {} : { workflowApprovalsRequired: detail.workflowApprovalsRequired }) };
}

export async function runProviderWrite(
  api: PullRequestProviderApi, method: WriteMethod, key: PullRequestKey, input: Record<string, unknown>,
  invoke: <A>(effect: Effect.Effect<A, PullRequestProviderError>) => Promise<A>,
  verify: (value: { readonly url: string }) => void,
): Promise<unknown> {
  const args = { ...key, ...input };
  // The v1 Forgejo/Origin endpoints below accept repository-wide item IDs. Scope those IDs to
  // the requested PR before allowing a write; an ID absent from a truncated read fails closed.
  const globalComment = (api.kind === "forgejo" || api.kind === "cursor-origin") &&
    (method === "pr.update_comment" || (method === "pr.set_reaction" && input.subjectId !== undefined));
  const globalThread = api.kind === "cursor-origin" && method === "pr.set_thread_resolution";
  if (globalComment || globalThread) {
    const activity = await invoke(api.getChangeRequestActivity(key));
    const id = String(globalThread ? input.threadId : method === "pr.update_comment" ? input.commentId : input.subjectId);
    const threads = [...activity.reviewThreads, ...(activity.overviewThreads ?? [])];
    const belongs = globalThread ? threads.some((thread) => thread.id === id)
      : activity.comments.some((comment) => comment.id === id) || threads.some((thread) => thread.comments.some((comment) => comment.id === id));
    if (!belongs) throw new WritePreconditionError();
  }
  switch (method) {
    case "pr.assignee_candidates":
    case "pr.set_assignees": throw new ForgeError("unavailable");
    case "pr.milestone_candidates":
    case "pr.set_milestone": throw new ForgeError("unavailable");
    case "pr.routing_identity": if (!api.getRoutingIdentity) throw new ForgeError("unavailable"); return invoke(api.getRoutingIdentity(key));
    case "pr.capabilities": {
      const viewer = await invoke(api.getViewerPermissions({ ...key, includeUpdateBranch: true }));
      // v1 Forgejo permits close/reopen exactly when its per-PR canEdit check passes.
      const editChangeRequest = api.kind === "forgejo" ? viewer.actions.includes("close") : viewer.editChangeRequest;
      const detail = await invoke(api.getChangeRequest(key)); verify(detail);
      const identity = api.getRoutingIdentity ? await invoke(api.getRoutingIdentity(key)) : undefined;
      return { capabilities: api.capabilities, viewerPermissions: failClosedPermissions({ ...viewer, ...(editChangeRequest === undefined ? {} : { editChangeRequest }) }), ...capabilityMetadata(detail, identity) };
    }
    case "pr.merge_hold": { const detail = await invoke(api.getChangeRequest(key)); verify(detail); return { reason: await pullRequestHoldReason(detail) }; }
    case "pr.run_action": { const result = await invoke(api.runAction(args as Parameters<typeof api.runAction>[0])); if (result === undefined) return {}; verify(result); return { summary: toSummary(key, result, new Date().toISOString()) }; }
    case "pr.update": if (!api.updateChangeRequest) throw new ForgeError("unavailable"); await invoke(api.updateChangeRequest(args as Parameters<NonNullable<typeof api.updateChangeRequest>>[0])); break;
    case "pr.comment": await invoke(api.comment(args as Parameters<typeof api.comment>[0])); break;
    case "pr.update_comment": if (!api.updateComment) throw new ForgeError("unavailable"); await invoke(api.updateComment(args as Parameters<NonNullable<typeof api.updateComment>>[0])); break;
    case "pr.submit_review": await invoke(api.submitReview(args as Parameters<typeof api.submitReview>[0])); break;
    case "pr.reply_thread": await invoke(api.replyToThread(args as Parameters<typeof api.replyToThread>[0])); break;
    case "pr.set_thread_resolution": await invoke(api.setThreadResolution(args as Parameters<typeof api.setThreadResolution>[0])); break;
    case "pr.set_reaction": await invoke(api.setReaction(args as Parameters<typeof api.setReaction>[0])); break;
    case "pr.set_file_viewed": throw new ForgeError("unavailable");
    case "pr.reviewer_candidates": return await invoke(api.listReviewerCandidates(args as Parameters<typeof api.listReviewerCandidates>[0]));
    case "pr.request_reviewers": await invoke(api.setReviewerRequest(args as Parameters<typeof api.setReviewerRequest>[0])); break;
    case "pr.label_candidates": if (!api.listLabelCandidates) throw new ForgeError("unavailable"); return await invoke(api.listLabelCandidates(args as Parameters<NonNullable<typeof api.listLabelCandidates>>[0]));
    case "pr.base_candidates": throw new ForgeError("unavailable");
    case "pr.set_labels": if (!api.setLabels) throw new ForgeError("unavailable"); await invoke(api.setLabels(args as Parameters<NonNullable<typeof api.setLabels>>[0])); break;
  }
  return {};
}
