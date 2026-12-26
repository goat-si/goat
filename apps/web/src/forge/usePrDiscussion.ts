import { useSyncExternalStore } from "react";
import { webT } from "../i18n/index.ts";
import { newId } from "../host/client.ts";
import { useOptionalHostClient } from "../host/HostProvider.tsx";
import { keptStoreOf } from "../ui-state/keptText.ts";
import { raise } from "../lib/raise.ts";
import type { ForgePort } from "./forgePort.ts";
import type { PrActionScope } from "./forgePrActionsPort.ts";
import type { PullRequestActionWireInput, PullRequestCommentUpdateWireInput, PullRequestReactionWireInput, PullRequestReviewerRequestWireInput, PullRequestSubmitReviewWireInput, PullRequestThreadReplyWireInput, PullRequestThreadResolutionWireInput } from "@goat2/contracts-rs";
import { discussionStore, withoutSubmittedDraft } from "./prDiscussionStore.ts";
import { localizeForgeError } from "./localizeForgeError.ts";

type DiscussionStore = ReturnType<typeof discussionStore>;
type DiscussionState = ReturnType<DiscussionStore["get"]>;
interface DiscussionActionContext {
  readonly port: ForgePort;
  readonly scope: PrActionScope;
  readonly scopeKey: string;
  readonly store: DiscussionStore;
  readonly update: (change: (current: DiscussionState) => DiscussionState) => void;
  readonly fail: (method: string, error: unknown) => void;
  readonly begin: (method: string) => boolean;
}

// The discussion's async actions live outside the hook: React Compiler does not compile try/finally or a throw inside try.
async function executeDiscussionAction(
  { scopeKey, store, update, fail, begin }: DiscussionActionContext,
  method: string,
  run: (id: string) => Promise<void>,
  draftKey?: string,
): Promise<boolean> {
  if (!begin(method)) return false;
  const submitted = draftKey ? store.get(scopeKey).drafts[draftKey] : undefined;
  try {
    await run(newId());
    if (draftKey) update((current) => withoutSubmittedDraft(current, draftKey, submitted));
    return true;
  } catch (error: unknown) { fail(method, error); return false; }
  finally { update((current) => ({ ...current, pending: false })); }
}

async function commentOnPullRequest(
  { port, scope, scopeKey, store, update, fail, begin }: DiscussionActionContext,
  body: string,
  action: "comment" | "close" | "reopen",
): Promise<boolean> {
  if (!port.commentPr || !begin("pull_request_comment")) return false;
  const submitted = store.get(scopeKey).drafts.composer;
  let posted = false;
  try {
    await port.commentPr({ ...scope, input: { body } }, newId());
    posted = true;
    update((current) => withoutSubmittedDraft(current, "composer", submitted));
    if (action === "comment") return true;
    if (!port.getPrCapabilities || !port.runPrAction || !port.supportsPrMethod?.("pull_request_run_action")) raise(new Error(webT("pullRequestPanel.commentedActionUnavailable")));
    const fresh = await port.getPrCapabilities(scope);
    if (!fresh.capabilities.actions.includes(action) || !fresh.viewerPermissions.actions.includes(action)) raise(new Error(webT("pullRequestPanel.commentedPermissionChanged")));
    await port.runPrAction({ ...scope, input: { action } }, newId());
    return true;
  } catch (error: unknown) { fail(posted ? "pull_request_run_action" : "pull_request_comment", error); return posted; }
  finally { update((current) => ({ ...current, pending: false })); }
}

export function usePrDiscussion(port: ForgePort, scope: PrActionScope, scopeKey: string) {
  const client = useOptionalHostClient();
  const store = discussionStore(port, client ? keptStoreOf(client) : undefined);
  const snapshot = useSyncExternalStore(store.subscribe, () => store.get(scopeKey), () => store.get(scopeKey));
  const update = (change: (current: typeof snapshot) => typeof snapshot) => store.update(scopeKey, change);
  const fail = (method: string, error: unknown) => {
    const detail = typeof error === "object" && error !== null ? error as { code?: string; reason?: string } : {};
    if (detail.code === "unknown_outcome" || detail.reason === "unknown_outcome") {
      update((current) => ({ ...current, uncertain: true, message: webT("pullRequestPanel.actionUncertain") }));
    } else {
      const message = error instanceof Error ? localizeForgeError(error.message) : webT("pullRequestPanel.actionFailed");
      update((current) => ({ ...current, unavailable: detail.reason === "owner_unavailable" ? [...current.unavailable, method] : current.unavailable, message: detail.reason && detail.reason !== "owner_unavailable" ? `${message} (${detail.reason})` : message }));
    }
  };
  const begin = (method: string) => {
    const current = store.get(scopeKey);
    if (current.pending || current.uncertain || current.unavailable.includes(method)) return false;
    update((value) => ({ ...value, pending: true, message: null }));
    return true;
  };
  const actions: DiscussionActionContext = { port, scope, scopeKey, store, update, fail, begin };
  const execute = (method: string, run: (id: string) => Promise<void>, draftKey?: string) => executeDiscussionAction(actions, method, run, draftKey);
  const comment = (body: string, action: "comment" | "close" | "reopen") => commentOnPullRequest(actions, body, action);
  return {
    comment, ...snapshot,
    draft: (key: string, fallback: string) => snapshot.drafts[key] ?? fallback,
    setDraft: (key: string, value: string | null) => update((current) => { const drafts = { ...current.drafts }; if (value === null) delete drafts[key]; else drafts[key] = value; return { ...current, drafts }; }),
    edit: (input: PullRequestCommentUpdateWireInput) => { const run = port.updatePrComment; return run ? execute("pull_request_update_comment", (id) => run({ ...scope, input }, id), `comment:${input.commentId}`) : Promise.resolve(false); },
    deleteComment: (input: PullRequestCommentUpdateWireInput) => { const run = port.updatePrComment; return run ? execute("pull_request_update_comment", (id) => run({ ...scope, input }, id)) : Promise.resolve(false); },
    dismissReview: (input: PullRequestActionWireInput) => { const run = port.runPrAction; return run ? execute("pull_request_run_action", (id) => run({ ...scope, input }, id)) : Promise.resolve(false); },
    react: (input: PullRequestReactionWireInput) => { const run = port.setPrReaction; return run ? execute("pull_request_set_reaction", (id) => run({ ...scope, input }, id)) : Promise.resolve(false); },
    reply: (input: PullRequestThreadReplyWireInput) => { const run = port.replyPrThread; return run ? execute("pull_request_reply_thread", (id) => run({ ...scope, input }, id), `reply:${input.threadId}`) : Promise.resolve(false); },
    resolve: (input: PullRequestThreadResolutionWireInput) => { const run = port.setPrThreadResolution; return run ? execute("pull_request_set_thread_resolution", (id) => run({ ...scope, input }, id)) : Promise.resolve(false); },
    review: (input: PullRequestSubmitReviewWireInput) => { const run = port.submitPrReview; return run ? execute("pull_request_submit_review", (id) => run({ ...scope, input }, id)) : Promise.resolve(false); },
    reviewers: (input: PullRequestReviewerRequestWireInput) => { const run = port.requestPrReviewers; return run ? execute("pull_request_request_reviewers", (id) => run({ ...scope, input }, id)) : Promise.resolve(false); },
  };
}
