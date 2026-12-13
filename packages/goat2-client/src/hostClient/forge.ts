// HostClient layer 8: provider commands, git actions, pull requests, issues and forge commands, and close(). The commands
// are built by the shared core (@goat2/client forgeCommands.ts); this layer only plugs in this client's dispatch.
import { createForgeCommands, type ForgeCommands, type HostCommandBody } from "../forgeCommands.ts";
import type { CommandBody, CommandResult } from "../wire.ts";
import type { ClientFrame } from "@goat2/contracts-rs";
import { newId } from "../clientSharedTypes.ts";
import { HostClientSettings } from "./settings.ts";

type Forge<K extends keyof ForgeCommands> = Parameters<ForgeCommands[K]>;
type ProviderCommandType =
  | "refresh_providers" | "provider_install_start" | "provider_install_cancel" | "provider_auth_start" | "provider_auth_cancel"
  | "provider_auth_logout" | "provider_auth_respond" | "accept_acp_registry_url_auth" | "search_acp_registry" | "prepare_acp_registry_agent"
  | "list_acp_registry_sessions" | "set_provider_instance" | "update_provider" | "provider_install_remove" | "provider_auth_complete"
  | "uninstall_acp_registry_managed_binary";
/** The provider commands (ClientFrame variants) without reqId / clientRequestId (Web: providers/wire.ts). */
export type ProviderCommandBody = ClientFrame extends infer F
  ? F extends { type: ProviderCommandType } ? Omit<F, "reqId" | "clientRequestId"> : never
  : never;

export abstract class HostClientForge extends HostClientSettings {
  private forgeCore: ForgeCommands | undefined;

  /** The shared forge command core, dispatching through this client (remote git status bound, tracked git actions). */
  private get forgeCommands(): ForgeCommands {
    return (this.forgeCore ??= createForgeCommands({
      sendCommand: (body, ...rest) => this.command(body as CommandBody, ...rest),
      trackedMutation: (body, id, options) => this.trackedMutation(body as CommandBody, id, options),
      newId,
      resolveThreadTarget: (threadId, machine) => this.resolveThreadTarget(threadId, machine),
      panelThreadFields: (threadId, machine) => this.panelThreadFields(threadId, machine),
      remoteGitStatusTimeoutMs: () => this.remoteGitStatusTimeoutMs,
    }));
  }

  /** A provider command (docs/part2/provider-wire.md); resolves with its command_result like command(). */
  providerCommand(body: ProviderCommandBody | CommandBody<"delete_provider_instance">, clientRequestId?: string): Promise<CommandResult> {
    return this.forgeCommands.providerCommand(body as HostCommandBody, clientRequestId);
  }

  gitStatus(...a: Forge<"gitStatus">) { return this.forgeCommands.gitStatus(...a); }
  vcsRefreshUpstream(...a: Forge<"vcsRefreshUpstream">) { return this.forgeCommands.vcsRefreshUpstream(...a); }
  gitRunAction(...a: Forge<"gitRunAction">) { return this.forgeCommands.gitRunAction(...a); }
  gitPull(...a: Forge<"gitPull">) { return this.forgeCommands.gitPull(...a); }
  threadPullRequest(...a: Forge<"threadPullRequest">) { return this.forgeCommands.threadPullRequest(...a); }
  linkThreadPullRequest(...a: Forge<"linkThreadPullRequest">) { return this.forgeCommands.linkThreadPullRequest(...a); }
  unlinkThreadPullRequest(...a: Forge<"unlinkThreadPullRequest">) { return this.forgeCommands.unlinkThreadPullRequest(...a); }
  setThreadPullRequestWatch(...a: Forge<"setThreadPullRequestWatch">) { return this.forgeCommands.setThreadPullRequestWatch(...a); }
  pullRequestList(...a: Forge<"pullRequestList">) { return this.forgeCommands.pullRequestList(...a); }
  pullRequestSearch(...a: Forge<"pullRequestSearch">) { return this.forgeCommands.pullRequestSearch(...a); }
  pullRequestGet(...a: Forge<"pullRequestGet">) { return this.forgeCommands.pullRequestGet(...a); }
  pullRequestRunAction(...a: Forge<"pullRequestRunAction">) { return this.forgeCommands.pullRequestRunAction(...a); }
  pullRequestUpdate(...a: Forge<"pullRequestUpdate">) { return this.forgeCommands.pullRequestUpdate(...a); }
  pullRequestComment(...a: Forge<"pullRequestComment">) { return this.forgeCommands.pullRequestComment(...a); }
  pullRequestUpdateComment(...a: Forge<"pullRequestUpdateComment">) { return this.forgeCommands.pullRequestUpdateComment(...a); }
  pullRequestSubmitReview(...a: Forge<"pullRequestSubmitReview">) { return this.forgeCommands.pullRequestSubmitReview(...a); }
  pullRequestReplyThread(...a: Forge<"pullRequestReplyThread">) { return this.forgeCommands.pullRequestReplyThread(...a); }
  pullRequestSetThreadResolution(...a: Forge<"pullRequestSetThreadResolution">) { return this.forgeCommands.pullRequestSetThreadResolution(...a); }
  pullRequestSetReaction(...a: Forge<"pullRequestSetReaction">) { return this.forgeCommands.pullRequestSetReaction(...a); }
  pullRequestSetFileViewed(...a: Forge<"pullRequestSetFileViewed">) { return this.forgeCommands.pullRequestSetFileViewed(...a); }
  pullRequestRequestReviewers(...a: Forge<"pullRequestRequestReviewers">) { return this.forgeCommands.pullRequestRequestReviewers(...a); }
  pullRequestSetLabels(...a: Forge<"pullRequestSetLabels">) { return this.forgeCommands.pullRequestSetLabels(...a); }
  pullRequestSetAssignees(...a: Forge<"pullRequestSetAssignees">) { return this.forgeCommands.pullRequestSetAssignees(...a); }
  pullRequestAssigneeCandidates(...a: Forge<"pullRequestAssigneeCandidates">) { return this.forgeCommands.pullRequestAssigneeCandidates(...a); }
  pullRequestMilestoneCandidates(...a: Forge<"pullRequestMilestoneCandidates">) { return this.forgeCommands.pullRequestMilestoneCandidates(...a); }
  pullRequestSetMilestone(...a: Forge<"pullRequestSetMilestone">) { return this.forgeCommands.pullRequestSetMilestone(...a); }
  pullRequestCapabilities(...a: Forge<"pullRequestCapabilities">) { return this.forgeCommands.pullRequestCapabilities(...a); }
  pullRequestReviewerCandidates(...a: Forge<"pullRequestReviewerCandidates">) { return this.forgeCommands.pullRequestReviewerCandidates(...a); }
  pullRequestLabelCandidates(...a: Forge<"pullRequestLabelCandidates">) { return this.forgeCommands.pullRequestLabelCandidates(...a); }
  pullRequestBaseCandidates(...a: Forge<"pullRequestBaseCandidates">) { return this.forgeCommands.pullRequestBaseCandidates(...a); }
  issueGet(...a: Forge<"issueGet">) { return this.forgeCommands.issueGet(...a); }
  issueComments(...a: Forge<"issueComments">) { return this.forgeCommands.issueComments(...a); }
  issueSearch(...a: Forge<"issueSearch">) { return this.forgeCommands.issueSearch(...a); }
  issueWrite(...a: Forge<"issueWrite">) { return this.forgeCommands.issueWrite(...a); }
  pullRequestWorkflowRuns(...a: Forge<"pullRequestWorkflowRuns">) { return this.forgeCommands.pullRequestWorkflowRuns(...a); }
  pullRequestDeployments(...a: Forge<"pullRequestDeployments">) { return this.forgeCommands.pullRequestDeployments(...a); }
  pullRequestCheckLog(...a: Forge<"pullRequestCheckLog">) { return this.forgeCommands.pullRequestCheckLog(...a); }
  pullRequestViewedFiles(...a: Forge<"pullRequestViewedFiles">) { return this.forgeCommands.pullRequestViewedFiles(...a); }
  pullRequestTimeline(...a: Forge<"pullRequestTimeline">) { return this.forgeCommands.pullRequestTimeline(...a); }
  pullRequestDiff(...a: Forge<"pullRequestDiff">) { return this.forgeCommands.pullRequestDiff(...a); }
  pullRequestDiffFileContents(...a: Forge<"pullRequestDiffFileContents">) { return this.forgeCommands.pullRequestDiffFileContents(...a); }
  pullRequestLinkedThreads(...a: Forge<"pullRequestLinkedThreads">) { return this.forgeCommands.pullRequestLinkedThreads(...a); }
  forgeProviders(...a: Forge<"forgeProviders">) { return this.forgeCommands.forgeProviders(...a); }
  forgeGithubApp(...a: Forge<"forgeGithubApp">) { return this.forgeCommands.forgeGithubApp(...a); }
  gitCreateBranch(...a: Forge<"gitCreateBranch">) { return this.forgeCommands.gitCreateBranch(...a); }
  gitCheckoutBranch(...a: Forge<"gitCheckoutBranch">) { return this.forgeCommands.gitCheckoutBranch(...a); }
  gitPreparePullRequestThread(...a: Forge<"gitPreparePullRequestThread">) { return this.forgeCommands.gitPreparePullRequestThread(...a); }
  gitInit(...a: Forge<"gitInit">) { return this.forgeCommands.gitInit(...a); }
  gitApplyPatch(...a: Forge<"gitApplyPatch">) { return this.forgeCommands.gitApplyPatch(...a); }
  publishRepository(...a: Forge<"publishRepository">) { return this.forgeCommands.publishRepository(...a); }
  gitDeleteBranch(...a: Forge<"gitDeleteBranch">) { return this.forgeCommands.gitDeleteBranch(...a); }
  mcpAppRequest(...a: Forge<"mcpAppRequest">) { return this.forgeCommands.mcpAppRequest(...a); }
  answerSecretRequest(...a: Forge<"answerSecretRequest">) { return this.forgeCommands.answerSecretRequest(...a); }
  handoffTakeOver(...a: Forge<"handoffTakeOver">) { return this.forgeCommands.handoffTakeOver(...a); }

  close() {
    this.intentionallyClosed = true;
    this.discardStreamDrafts();
    this.clearInboxResyncTimer();
    this.clearInboxPartial();
    this.inboxSubId = null;
    this.clearAllAgentCursorsInternal();
    this.clearBrowserOwners(null);
    if (this.snapshot.intentionallyClosed !== true) {
      this.set({ intentionallyClosed: true });
    }
    this.transport.close();
  }
}
