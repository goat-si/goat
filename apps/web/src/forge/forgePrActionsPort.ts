import type { ForgeProviderStatus, PullRequestPermissionsResult, PullRequestReviewerCandidateList, PullRequestLabelCandidateList, MachineRef, ThreadId } from "@goat2/contracts-rs";
import { webT } from "../i18n/index.ts";
import type { HostClient } from "../host/client.ts";
import type { CommandBody, CommandError } from "../host/wire.ts";
import type { PullRequestAssigneeCandidateList, PullRequestMilestoneCandidateList } from "@goat2/contracts-rs";
export type { PullRequestAssigneeCandidate as AssigneeCandidate, PullRequestAssigneeCandidateList as AssigneeCandidates } from "@goat2/contracts-rs";
export type { PullRequestMilestone as Milestone, PullRequestMilestoneCandidateList as MilestoneCandidates } from "@goat2/contracts-rs";
export type PrActionScope = Pick<CommandBody<"pull_request_capabilities">, "cwd" | "pullRequest" | "threadId" | "machine">;

export type PrActionMethod = "pull_request_capabilities" | "pull_request_viewed_files" | "pull_request_run_action" | "pull_request_update" | "pull_request_comment" | "pull_request_update_comment" | "pull_request_reply_thread" | "pull_request_set_thread_resolution" | "pull_request_set_reaction" | "pull_request_set_file_viewed" | "pull_request_submit_review" | "pull_request_reviewer_candidates" | "pull_request_request_reviewers" | "pull_request_label_candidates" | "pull_request_base_candidates" | "pull_request_set_labels" | "pull_request_assignee_candidates" | "pull_request_set_assignees" | "pull_request_milestone_candidates" | "pull_request_set_milestone" | "git_prepare_pull_request_thread" | "link_thread_pull_request";
export interface PrActionsPort {
  supportsPrMethod?(method: PrActionMethod): boolean;
  getPrCapabilities?(scope: PrActionScope): Promise<PullRequestPermissionsResult>;
  runPrAction?(input: Omit<CommandBody<"pull_request_run_action">, "type">, clientRequestId: string): Promise<void>;
  updatePr?(input: Omit<CommandBody<"pull_request_update">, "type">, clientRequestId: string): Promise<void>;
  commentPr?(input: Omit<CommandBody<"pull_request_comment">, "type">, clientRequestId: string): Promise<void>;
  updatePrComment?(input: Omit<CommandBody<"pull_request_update_comment">, "type">, clientRequestId: string): Promise<void>;
  replyPrThread?(input: Omit<CommandBody<"pull_request_reply_thread">, "type">, clientRequestId: string): Promise<void>;
  setPrThreadResolution?(input: Omit<CommandBody<"pull_request_set_thread_resolution">, "type">, clientRequestId: string): Promise<void>;
  setPrFileViewed?(input: Omit<CommandBody<"pull_request_set_file_viewed">, "type">, clientRequestId: string): Promise<void>;
  setPrReaction?(input: Omit<CommandBody<"pull_request_set_reaction">, "type">, clientRequestId: string): Promise<void>;
  submitPrReview?(input: Omit<CommandBody<"pull_request_submit_review">, "type">, clientRequestId: string): Promise<void>;
  getPrReviewerCandidates?(input: Omit<CommandBody<"pull_request_reviewer_candidates">, "type">): Promise<PullRequestReviewerCandidateList>;
  requestPrReviewers?(input: Omit<CommandBody<"pull_request_request_reviewers">, "type">, clientRequestId: string): Promise<void>;
  getPrLabelCandidates?(input: Omit<CommandBody<"pull_request_label_candidates">, "type">): Promise<PullRequestLabelCandidateList>;
  getPrBaseCandidates?(input: Omit<CommandBody<"pull_request_base_candidates">, "type">): Promise<string[]>;
  setPrLabels?(input: Omit<CommandBody<"pull_request_set_labels">, "type">, clientRequestId: string): Promise<void>;
  getPrAssigneeCandidates?(input: Omit<CommandBody<"pull_request_assignee_candidates">, "type">): Promise<PullRequestAssigneeCandidateList>;
  setPrAssignees?(input: Omit<CommandBody<"pull_request_set_assignees">, "type">, clientRequestId: string): Promise<void>;
  getPrMilestoneCandidates?(input: PrActionScope & { input: { query?: string } }): Promise<PullRequestMilestoneCandidateList>;
  setPrMilestone?(input: PrActionScope & { input: { milestone: number | null; expectedAccountId?: string } }, clientRequestId: string): Promise<void>;
  observePrProviders?(scope: { cwd?: string; threadId?: ThreadId; machine?: MachineRef }, providers: ReadonlyArray<ForgeProviderStatus>): void;
}
export class PrActionError extends Error {
  readonly code: string;
  readonly reason: string;
  readonly retryable: boolean;
  readonly details: CommandError["details"];
  constructor(error: CommandError | undefined, fallback: string) {
    super(error?.message || fallback);
    this.code = error?.code ?? "internal";
    this.reason = error?.reason ?? "internal";
    this.retryable = error?.retryable ?? false;
    this.details = error?.details;
  }
}
export function createPrActionsPort(client: HostClient, hooks: {
  enabled: () => boolean;
  supports: (method: PrActionMethod) => boolean;
  epoch: () => number;
  scopeKey: (input: PrActionScope) => string;
  workspaceKey: (input: { cwd?: string; threadId?: ThreadId; machine?: MachineRef }) => string;
  machineKey: (input: { cwd?: string; threadId?: ThreadId; machine?: MachineRef }) => string;
  machineLabel: (input: { cwd?: string; threadId?: ThreadId; machine?: MachineRef }) => string | undefined;
  generation: (scope: PrActionScope) => number;
  invalidate: (scope: PrActionScope) => void;
}): PrActionsPort {
  const capabilityAccounts = new Map<string, { fingerprint: string; generation: number; epoch: number; scope: PrActionScope; accountId?: string }>();
  const supports = (method: PrActionMethod) => hooks.enabled() && hooks.supports(method);
  const unavailable = () => new PrActionError(undefined, webT("pullRequestPanel.actionsUnavailable"));
  function ownerError(scope: PrActionScope, error: CommandError | undefined, fallback: string): PrActionError {
    const machine = hooks.machineLabel(scope);
    if (machine && error && ["remote_outdated", "remote_unsupported", "unsupported", "not_available"].some((reason) => error.reason === reason || error.code === reason)) {
      return new PrActionError({ ...error, reason: "owner_unavailable", message: webT("pullRequestPanel.actionsUnavailableOnMachine", { machine }), retryable: false }, fallback);
    }
    return new PrActionError(error, fallback);
  }
  async function fingerprint(scope: PrActionScope): Promise<string> {
    const result = await client.forgeProviders({ cwd: scope.cwd, ...(scope.threadId ? { threadId: scope.threadId } : {}), ...(scope.machine ? { machine: scope.machine } : {}) });
    if (!result.ok) throw ownerError(scope, result.error, webT("pullRequestPanel.forgeAccountCheckFailed"));
    if (!result.value?.forgeProviders) throw new Error(webT("pullRequestPanel.forgeAccountInvalidResponse"));
    return providerFingerprint(result.value.forgeProviders);
  }
  function providerFingerprint(providers: ReadonlyArray<ForgeProviderStatus>): string {
    return JSON.stringify(providers.map((provider) => [provider.kind, provider.status, provider.auth.status, provider.auth.host, provider.auth.account, provider.auth.accounts]).sort((a, b) => String(a[0]).localeCompare(String(b[0]))));
  }
  function invalidateChangedAccounts(scope: { cwd?: string; threadId?: ThreadId; machine?: MachineRef }, observed: string): void {
    const workspace = hooks.workspaceKey(scope);
    for (const [key, previous] of capabilityAccounts) {
      const sameTarget = hooks.machineKey(previous.scope) === hooks.machineKey(scope) && (!scope.cwd || hooks.workspaceKey(previous.scope) === workspace);
      if (sameTarget && previous.fingerprint !== observed) {
        capabilityAccounts.delete(key); hooks.invalidate(previous.scope);
      }
    }
  }
  async function checkAccount(scope: PrActionScope): Promise<string | undefined> {
    const key = hooks.scopeKey(scope), previous = capabilityAccounts.get(key);
    if (!previous || previous.generation !== hooks.generation(scope) || previous.epoch !== hooks.epoch()) throw new PrActionError({ code: "failed_precondition", reason: "stale_capability", message: webT("pullRequestPanel.permissionsStale"), retryable: false }, "");
    const actual = await fingerprint(scope);
    if (actual !== previous.fingerprint || previous.generation !== hooks.generation(scope) || previous.epoch !== hooks.epoch()) {
      if (actual !== previous.fingerprint) invalidateChangedAccounts(scope, actual);
      else if (capabilityAccounts.get(key) === previous) { capabilityAccounts.delete(key); hooks.invalidate(scope); }
      throw new PrActionError({ code: "failed_precondition", reason: "account_changed", message: webT("pullRequestPanel.forgeAccountChanged"), retryable: false }, "");
    }
    return previous.accountId;
  }
  async function mutation(scope: PrActionScope, method: PrActionMethod, run: (accountId: string | undefined) => ReturnType<HostClient["pullRequestUpdate"]>): Promise<void> {
    if (!supports(method)) throw unavailable();
    const accountId = await checkAccount(scope);
    if (!supports(method)) throw unavailable();
    let result: Awaited<ReturnType<HostClient["pullRequestUpdate"]>>;
    try { result = await run(accountId); }
    catch {
      capabilityAccounts.delete(hooks.scopeKey(scope));
      hooks.invalidate(scope);
      throw new PrActionError({ code: "unknown_outcome", reason: "transport_error", message: webT("pullRequestPanel.actionUncertain"), retryable: false }, "");
    }
    const accountRefused = !result.ok && accountId !== undefined && result.error?.code === "failed_precondition" && result.error.message === "The signed-in account could not be verified.";
    if (result.ok || accountRefused || result.error?.code === "unknown_outcome" || result.error?.reason === "unknown_outcome") {
      capabilityAccounts.delete(hooks.scopeKey(scope));
      hooks.invalidate(scope);
    }
    if (accountRefused) throw new PrActionError({ code: "failed_precondition", reason: "account_changed", message: webT("pullRequestPanel.forgeAccountVerifyFailed"), retryable: false }, "");
    if (!result.ok) throw ownerError(scope, result.error, webT("pullRequestPanel.actionFailed"));
  }
  async function candidateRead(scope: PrActionScope, method: PrActionMethod, run: () => ReturnType<HostClient["pullRequestReviewerCandidates"]>) {
    if (!supports(method)) throw unavailable();
    await checkAccount(scope);
    if (!supports(method)) throw unavailable();
    const generation = hooks.generation(scope), epoch = hooks.epoch();
    const result = await run();
    if (!result.ok) throw ownerError(scope, result.error, webT("pullRequestPanel.candidatesLoadFailed"));
    if (generation !== hooks.generation(scope) || epoch !== hooks.epoch() || !supports(method)) throw new PrActionError({ code: "failed_precondition", reason: "stale_capability", message: webT("pullRequestPanel.permissionsChangedWhileLoadingCandidates"), retryable: false }, "");
    return result.value;
  }
  return {
    supportsPrMethod: supports,
    observePrProviders(scope, providers) {
      invalidateChangedAccounts(scope, providerFingerprint(providers));
    },
    async getPrCapabilities(scope) {
      if (!supports("pull_request_capabilities")) throw unavailable();
      const generation = hooks.generation(scope), epoch = hooks.epoch();
      const before = await fingerprint(scope);
      const previous = capabilityAccounts.get(hooks.scopeKey(scope));
      if (previous && previous.fingerprint !== before) {
        invalidateChangedAccounts(scope, before);
        throw new PrActionError({ code: "failed_precondition", reason: "account_changed", message: webT("pullRequestPanel.forgeAccountChanged"), retryable: false }, "");
      }
      const result = await client.pullRequestCapabilities(scope);
      if (!result.ok) throw ownerError(scope, result.error, webT("pullRequestPanel.permissionsLoadFailed"));
      if (!result.value?.pullRequestCapabilities) throw new Error(webT("pullRequestPanel.permissionsInvalidResponse"));
      const after = await fingerprint(scope);
      if (before !== after || generation !== hooks.generation(scope) || epoch !== hooks.epoch() || !supports("pull_request_capabilities")) {
        invalidateChangedAccounts(scope, after);
        const key = hooks.scopeKey(scope), current = capabilityAccounts.get(key);
        if (current && (!supports("pull_request_capabilities") || current.generation !== hooks.generation(scope) || current.epoch !== hooks.epoch())) {
          capabilityAccounts.delete(key);
        }
        throw new PrActionError({ code: "failed_precondition", reason: "account_changed", message: webT("pullRequestPanel.forgeAccountChangedWhileLoadingPermissions"), retryable: false }, "");
      }
      const accountId = result.value.pullRequestCapabilities.accountId;
      const currentAccount = capabilityAccounts.get(hooks.scopeKey(scope));
      if (currentAccount && currentAccount.accountId !== accountId) {
        capabilityAccounts.delete(hooks.scopeKey(scope)); hooks.invalidate(scope);
        throw new PrActionError({ code: "failed_precondition", reason: "account_changed", message: webT("pullRequestPanel.forgeAccountChanged"), retryable: false }, "");
      }
      for (const [key, entry] of capabilityAccounts) if (entry.epoch !== epoch) capabilityAccounts.delete(key);
      const key = hooks.scopeKey(scope);
      capabilityAccounts.delete(key);
      if (capabilityAccounts.size >= 64) { const oldest = capabilityAccounts.keys().next().value; if (oldest !== undefined) capabilityAccounts.delete(oldest); }
      capabilityAccounts.set(key, { fingerprint: after, generation, epoch, scope, ...(accountId ? { accountId } : {}) });
      return result.value.pullRequestCapabilities;
    },
    runPrAction: (input, id) => mutation(input, "pull_request_run_action", (accountId) => client.pullRequestRunAction(bindAccount(input, accountId), id)),
    updatePr: (input, id) => mutation(input, "pull_request_update", (accountId) => client.pullRequestUpdate(bindAccount(input, accountId), id)),
    commentPr: (input, id) => mutation(input, "pull_request_comment", (accountId) => client.pullRequestComment(bindAccount(input, accountId), id)),
    updatePrComment: (input, id) => mutation(input, "pull_request_update_comment", (accountId) => client.pullRequestUpdateComment(bindAccount(input, accountId), id)),
    replyPrThread: (input, id) => mutation(input, "pull_request_reply_thread", (accountId) => client.pullRequestReplyThread(bindAccount(input, accountId), id)),
    setPrThreadResolution: (input, id) => mutation(input, "pull_request_set_thread_resolution", (accountId) => client.pullRequestSetThreadResolution(bindAccount(input, accountId), id)),
    setPrReaction: (input, id) => mutation(input, "pull_request_set_reaction", (accountId) => client.pullRequestSetReaction(bindAccount(input, accountId), id)),
    setPrFileViewed: (input, id) => mutation(input, "pull_request_set_file_viewed", (accountId) => client.pullRequestSetFileViewed(bindAccount(input, accountId), id)),
    submitPrReview: (input, id) => mutation(input, "pull_request_submit_review", (accountId) => client.pullRequestSubmitReview(bindAccount(input, accountId), id)),
    async getPrReviewerCandidates(input) { const value = await candidateRead(input, "pull_request_reviewer_candidates", () => client.pullRequestReviewerCandidates(input)); if (!value?.pullRequestReviewerCandidates) throw new Error(webT("pullRequestPanel.reviewerCandidatesInvalidResponse")); return value.pullRequestReviewerCandidates; },
    requestPrReviewers: (input, id) => mutation(input, "pull_request_request_reviewers", (accountId) => client.pullRequestRequestReviewers(bindAccount(input, accountId), id)),
    async getPrLabelCandidates(input) { const value = await candidateRead(input, "pull_request_label_candidates", () => client.pullRequestLabelCandidates(input)); if (!value?.pullRequestLabelCandidates) throw new Error(webT("pullRequestPanel.labelCandidatesInvalidResponse")); return value.pullRequestLabelCandidates; },
    async getPrBaseCandidates(input) { const value = await candidateRead(input, "pull_request_base_candidates", () => client.pullRequestBaseCandidates(input)); if (!value?.pullRequestBaseCandidates) throw new Error(webT("pullRequestPanel.baseBranchesUnavailable")); return value.pullRequestBaseCandidates; },
    setPrLabels: (input, id) => mutation(input, "pull_request_set_labels", (accountId) => client.pullRequestSetLabels(bindAccount(input, accountId), id)),
    async getPrAssigneeCandidates(input) {
      const value = await candidateRead(input, "pull_request_assignee_candidates", () => client.pullRequestAssigneeCandidates(input));
      if (!value?.pullRequestAssigneeCandidates) throw new Error(webT("pullRequestPanel.assigneeReadError"));
      return value.pullRequestAssigneeCandidates;
    },
    setPrAssignees: (input, id) => mutation(input, "pull_request_set_assignees", (accountId) => client.pullRequestSetAssignees(bindAccount(input, accountId), id)),
    async getPrMilestoneCandidates(input) {
      const value = await candidateRead(input, "pull_request_milestone_candidates", () => client.pullRequestMilestoneCandidates(input));
      const result = value?.pullRequestMilestoneCandidates;
      if (!result) throw new Error(webT("pullRequestPanel.milestoneReadError"));
      return result;
    },
    setPrMilestone: (input, id) => mutation(input, "pull_request_set_milestone", (accountId) => client.pullRequestSetMilestone(bindAccount(input, accountId), id)),
  };
}
function bindAccount<T extends { input: { expectedAccountId?: string } }>(request: T, accountId: string | undefined): T {
  const { expectedAccountId: _ignored, ...input } = request.input;
  return { ...request, input: { ...input, ...(accountId ? { expectedAccountId: accountId } : {}) } } as T;
}
