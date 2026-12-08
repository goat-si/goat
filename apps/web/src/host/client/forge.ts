// HostClient layer 8: provider commands, git actions, pull requests, issues and forge commands, and close().
import type { ForgeGithubAppAction } from "@goat2/contracts-rs";
import type { CommandBody, CommandResult } from "../wire.ts";
import type { ProviderCommandBody } from "../../providers/wire.ts";
import type { GitActionProgressEvent, MachineRef } from "@goat2/contracts-rs";
import { type CommandOptions, newId } from "./shared.ts";
import { HostClientSettings } from "./settings.ts";

export abstract class HostClientForge extends HostClientSettings {
  /** A provider command (docs/part2/provider-wire.md); resolves with its command_result like command(). */
  providerCommand(
    body: ProviderCommandBody | CommandBody<"delete_provider_instance">,
    clientRequestId = newId(),
  ): Promise<CommandResult> {
    return this.command(body as CommandBody, clientRequestId);
  }

  /** Inspect git branch, ahead/behind, working tree, and optional PR status (P3-G / S12).
   * Retains the pending waiter while connected (like fork_thread, c443bf9c673) so a slow cold-start
   * git status on a large repository is never discarded or duplicated while the host is still working.
   * A thread on another machine is read there through this host, which bounds the peer request: its read is bounded
   * here too (remoteGitStatusTimeoutMs), and no answer in time is a final error naming the machine, so the panel shows
   * it with Retry instead of loading forever. */
  gitStatus(
    input: Omit<CommandBody<"git_status">, "type">,
    clientRequestId = newId(),
    options?: Pick<CommandOptions, "timeoutMs" | "retainWhileConnected">,
  ): Promise<CommandResult> {
    const { threadId, machine, ...rest } = input;
    const scope = this.panelThreadFields(threadId, machine);
    if (scope.machine) {
      const remote = scope.machine;
      const timeoutMs = options?.timeoutMs ?? this.remoteGitStatusTimeoutMs;
      return this.command({ type: "git_status", ...rest, ...scope }, clientRequestId, {
        readOnly: true,
        retainWhileConnected: options?.retainWhileConnected ?? false,
        timeoutMs,
      }).then((result) => result.ok || result.error?.reason !== "no_answer" ? result : {
        ...result,
        error: {
          code: "unavailable",
          reason: "remote_unreachable",
          message: `${remote.name.trim() || remote.nodeId} did not answer in ${Math.ceil(timeoutMs / 1000)} s.`,
          retryable: false,
        },
      });
    }
    return this.command({ type: "git_status", ...rest, ...scope }, clientRequestId, {
      readOnly: true,
      retainWhileConnected: options?.retainWhileConnected ?? true,
      ...(options?.timeoutMs !== undefined ? { timeoutMs: options.timeoutMs } : {}),
    });
  }

  /** Run an explicit non-interactive isolated upstream fetch and return fresh `gitStatus`. */
  vcsRefreshUpstream(
    input: Omit<CommandBody<"vcs_refresh_upstream">, "type">,
    clientRequestId = newId(),
    options?: Pick<CommandOptions, "timeoutMs" | "retainWhileConnected">,
  ): Promise<CommandResult> {
    const { threadId, machine, ...rest } = input;
    return this.command({ type: "vcs_refresh_upstream", ...rest, ...this.panelThreadFields(threadId, machine) }, clientRequestId, {
      readOnly: true,
      retainWhileConnected: options?.retainWhileConnected ?? true,
      ...(options?.timeoutMs !== undefined ? { timeoutMs: options.timeoutMs } : {}),
    });
  }

  /** Run a stacked git commit / push / create-PR action (P3-G / S12), streaming live hook progress. */
  gitRunAction(
    input: Omit<CommandBody<"git_run_action">, "type">,
    clientRequestId?: string,
    options?: { readonly onProgress?: (event: GitActionProgressEvent) => void },
  ): Promise<CommandResult> {
    const { threadId, machine, ...rest } = input;
    return this.trackedMutation(
      { type: "git_run_action", ...rest, ...this.panelThreadFields(threadId, machine) },
      clientRequestId,
      options?.onProgress ? { onGitActionProgress: options.onProgress } : undefined,
    );
  }

  gitPull(input: Omit<CommandBody<"git_pull">, "type">, clientRequestId = newId()): Promise<CommandResult> {
    const { threadId, machine, ...rest } = input;
    return this.command({ type: "git_pull", ...rest, ...this.panelThreadFields(threadId, machine) }, clientRequestId);
  }

  /** Read the pull request linked to a thread (P3-G / S12). */
  threadPullRequest(
    input: Omit<CommandBody<"thread_pull_request">, "type">,
    clientRequestId = newId(),
  ): Promise<CommandResult> {
    const target = this.resolveThreadTarget(input.threadId, input.machine);
    return this.command(
      { type: "thread_pull_request", ...input, threadId: target.threadId, ...(target.machine ? { machine: target.machine } : {}) },
      clientRequestId,
      { readOnly: true },
    );
  }

  /** Link a pull request to a thread (multi-PR link). */
  linkThreadPullRequest(
    input: Omit<CommandBody<"link_thread_pull_request">, "type">,
    clientRequestId = newId(),
  ): Promise<CommandResult> {
    const target = this.resolveThreadTarget(input.threadId, input.machine);
    return this.command(
      { type: "link_thread_pull_request", ...input, threadId: target.threadId, ...(target.machine ? { machine: target.machine } : {}) },
      clientRequestId,
    );
  }

  /** Unlink a pull request from a thread. */
  unlinkThreadPullRequest(
    input: Omit<CommandBody<"unlink_thread_pull_request">, "type">,
    clientRequestId = newId(),
  ): Promise<CommandResult> {
    const target = this.resolveThreadTarget(input.threadId, input.machine);
    return this.command(
      { type: "unlink_thread_pull_request", ...input, threadId: target.threadId, ...(target.machine ? { machine: target.machine } : {}) },
      clientRequestId,
    );
  }

  /** Read a pull request summary and optional detail/checks (P3-G / S12). */
  pullRequestList(input: Omit<CommandBody<"pull_request_list">, "type">, clientRequestId = newId()): Promise<CommandResult> {
    const { threadId, machine, ...rest } = input;
    return this.command({ type: "pull_request_list", ...rest, ...this.panelThreadFields(threadId, machine) }, clientRequestId);
  }

  /** One page of a cross-repository pull request search (lane L5). */
  pullRequestSearch(input: Omit<CommandBody<"pull_request_search">, "type">, clientRequestId = newId()): Promise<CommandResult> {
    const { threadId, machine, ...rest } = input;
    return this.command({ type: "pull_request_search", ...rest, ...this.panelThreadFields(threadId, machine) }, clientRequestId, { readOnly: true });
  }

  pullRequestGet(
    input: Omit<CommandBody<"pull_request_get">, "type">,
    clientRequestId = newId(),
  ): Promise<CommandResult> {
    const { threadId, machine, ...rest } = input;
    return this.command({ type: "pull_request_get", ...rest, ...this.panelThreadFields(threadId, machine) }, clientRequestId, { readOnly: true });
  }

  pullRequestRunAction(input: Omit<CommandBody<"pull_request_run_action">, "type">, clientRequestId = newId()): Promise<CommandResult> {
    const { threadId, machine, ...rest } = input;
    return this.command({ type: "pull_request_run_action", ...rest, ...this.panelThreadFields(threadId, machine) }, clientRequestId);
  }

  pullRequestUpdate(input: Omit<CommandBody<"pull_request_update">, "type">, clientRequestId = newId()): Promise<CommandResult> {
    const { threadId, machine, ...rest } = input;
    return this.command({ type: "pull_request_update", ...rest, ...this.panelThreadFields(threadId, machine) }, clientRequestId);
  }

  pullRequestComment(input: Omit<CommandBody<"pull_request_comment">, "type">, clientRequestId = newId()): Promise<CommandResult> {
    const { threadId, machine, ...rest } = input;
    return this.command({ type: "pull_request_comment", ...rest, ...this.panelThreadFields(threadId, machine) }, clientRequestId);
  }

  pullRequestUpdateComment(input: Omit<CommandBody<"pull_request_update_comment">, "type">, clientRequestId = newId()): Promise<CommandResult> {
    const { threadId, machine, ...rest } = input;
    return this.command({ type: "pull_request_update_comment", ...rest, ...this.panelThreadFields(threadId, machine) }, clientRequestId);
  }

  pullRequestSubmitReview(input: Omit<CommandBody<"pull_request_submit_review">, "type">, clientRequestId = newId()): Promise<CommandResult> {
    const { threadId, machine, ...rest } = input;
    return this.command({ type: "pull_request_submit_review", ...rest, ...this.panelThreadFields(threadId, machine) }, clientRequestId);
  }

  pullRequestReplyThread(input: Omit<CommandBody<"pull_request_reply_thread">, "type">, clientRequestId = newId()): Promise<CommandResult> {
    const { threadId, machine, ...rest } = input;
    return this.command({ type: "pull_request_reply_thread", ...rest, ...this.panelThreadFields(threadId, machine) }, clientRequestId);
  }

  pullRequestSetThreadResolution(input: Omit<CommandBody<"pull_request_set_thread_resolution">, "type">, clientRequestId = newId()): Promise<CommandResult> {
    const { threadId, machine, ...rest } = input;
    return this.command({ type: "pull_request_set_thread_resolution", ...rest, ...this.panelThreadFields(threadId, machine) }, clientRequestId);
  }

  pullRequestSetReaction(input: Omit<CommandBody<"pull_request_set_reaction">, "type">, clientRequestId = newId()): Promise<CommandResult> {
    const { threadId, machine, ...rest } = input;
    return this.command({ type: "pull_request_set_reaction", ...rest, ...this.panelThreadFields(threadId, machine) }, clientRequestId);
  }
  pullRequestSetFileViewed(input: Omit<CommandBody<"pull_request_set_file_viewed">, "type">, clientRequestId = newId()): Promise<CommandResult> {
    const { threadId, machine, ...rest } = input;
    return this.command({ type: "pull_request_set_file_viewed", ...rest, ...this.panelThreadFields(threadId, machine) }, clientRequestId);
  }

  pullRequestRequestReviewers(input: Omit<CommandBody<"pull_request_request_reviewers">, "type">, clientRequestId = newId()): Promise<CommandResult> {
    const { threadId, machine, ...rest } = input;
    return this.command({ type: "pull_request_request_reviewers", ...rest, ...this.panelThreadFields(threadId, machine) }, clientRequestId);
  }

  pullRequestSetLabels(input: Omit<CommandBody<"pull_request_set_labels">, "type">, clientRequestId = newId()): Promise<CommandResult> {
    const { threadId, machine, ...rest } = input;
    return this.command({ type: "pull_request_set_labels", ...rest, ...this.panelThreadFields(threadId, machine) }, clientRequestId);
  }

  pullRequestSetAssignees(input: Omit<CommandBody<"pull_request_set_assignees">, "type">, clientRequestId = newId()): Promise<CommandResult> {
    const { threadId, machine, ...rest } = input;
    return this.command({ type: "pull_request_set_assignees", ...rest, ...this.panelThreadFields(threadId, machine) }, clientRequestId);
  }

  pullRequestAssigneeCandidates(input: Omit<CommandBody<"pull_request_assignee_candidates">, "type">, clientRequestId = newId()): Promise<CommandResult> {
    const { threadId, machine, ...rest } = input;
    return this.command({ type: "pull_request_assignee_candidates", ...rest, ...this.panelThreadFields(threadId, machine) }, clientRequestId, { readOnly: true });
  }

  pullRequestMilestoneCandidates(input: import("../../v1/seam/goat2/forge/forgePrActionsPort.ts").PrActionScope & { input: { query?: string } }, clientRequestId = newId()): Promise<CommandResult> {
    const { threadId, machine, ...rest } = input;
    return this.command({ type: "pull_request_milestone_candidates", ...rest, ...this.panelThreadFields(threadId, machine) } as unknown as CommandBody, clientRequestId, { readOnly: true });
  }

  pullRequestSetMilestone(input: import("../../v1/seam/goat2/forge/forgePrActionsPort.ts").PrActionScope & { input: { milestone: number | null; expectedAccountId?: string } }, clientRequestId = newId()): Promise<CommandResult> {
    const { threadId, machine, ...rest } = input;
    return this.command({ type: "pull_request_set_milestone", ...rest, ...this.panelThreadFields(threadId, machine) } as unknown as CommandBody, clientRequestId);
  }

  pullRequestCapabilities(input: Omit<CommandBody<"pull_request_capabilities">, "type">, clientRequestId = newId()): Promise<CommandResult> {
    const { threadId, machine, ...rest } = input;
    return this.command({ type: "pull_request_capabilities", ...rest, ...this.panelThreadFields(threadId, machine) }, clientRequestId, { readOnly: true });
  }

  pullRequestReviewerCandidates(input: Omit<CommandBody<"pull_request_reviewer_candidates">, "type">, clientRequestId = newId()): Promise<CommandResult> {
    const { threadId, machine, ...rest } = input;
    return this.command({ type: "pull_request_reviewer_candidates", ...rest, ...this.panelThreadFields(threadId, machine) }, clientRequestId, { readOnly: true });
  }

  pullRequestLabelCandidates(input: Omit<CommandBody<"pull_request_label_candidates">, "type">, clientRequestId = newId()): Promise<CommandResult> {
    const { threadId, machine, ...rest } = input;
    return this.command({ type: "pull_request_label_candidates", ...rest, ...this.panelThreadFields(threadId, machine) }, clientRequestId, { readOnly: true });
  }
  pullRequestBaseCandidates(input: Omit<CommandBody<"pull_request_base_candidates">, "type">, clientRequestId = newId()): Promise<CommandResult> {
    const { threadId, machine, ...rest } = input;
    return this.command({ type: "pull_request_base_candidates", ...rest, ...this.panelThreadFields(threadId, machine) }, clientRequestId, { readOnly: true });
  }

  issueGet(input: Omit<CommandBody<"issue_get">, "type">, clientRequestId = newId()): Promise<CommandResult> {
    const { threadId, machine, ...rest } = input;
    return this.command({ type: "issue_get", ...rest, ...this.panelThreadFields(threadId, machine) }, clientRequestId, { readOnly: true });
  }
  issueComments(input: Omit<CommandBody<"issue_comments">, "type">, clientRequestId = newId()): Promise<CommandResult> {
    const { threadId, machine, ...rest } = input;
    return this.command({ type: "issue_comments", ...rest, ...this.panelThreadFields(threadId, machine) }, clientRequestId, { readOnly: true });
  }
  issueSearch(input: Omit<CommandBody<"issue_search">, "type">, clientRequestId = newId()): Promise<CommandResult> {
    const { threadId, machine, ...rest } = input;
    return this.command({ type: "issue_search", ...rest, ...this.panelThreadFields(threadId, machine) }, clientRequestId, { readOnly: true });
  }
  issueWrite(input: Omit<CommandBody<"issue_write">, "type">, clientRequestId = newId()): Promise<CommandResult> {
    const { threadId, machine, ...rest } = input;
    const readOnly = input.input.kind === "capabilities" || input.input.kind === "candidates";
    return this.command({ type: "issue_write", ...rest, ...this.panelThreadFields(threadId, machine) }, clientRequestId, { readOnly });
  }
  pullRequestWorkflowRuns(input: Omit<CommandBody<"pull_request_workflow_runs">, "type">, clientRequestId = newId()): Promise<CommandResult> {
    const { threadId, machine, ...rest } = input;
    return this.command({ type: "pull_request_workflow_runs", ...rest, ...this.panelThreadFields(threadId, machine) }, clientRequestId, { readOnly: true });
  }
  pullRequestDeployments(input: Omit<CommandBody<"pull_request_deployments">, "type">, clientRequestId = newId()): Promise<CommandResult> {
    const { threadId, machine, ...rest } = input;
    return this.command({ type: "pull_request_deployments", ...rest, ...this.panelThreadFields(threadId, machine) }, clientRequestId, { readOnly: true });
  }
  pullRequestCheckLog(input: Omit<CommandBody<"pull_request_check_log">, "type">, clientRequestId = newId()): Promise<CommandResult> {
    const { threadId, machine, ...rest } = input;
    return this.command({ type: "pull_request_check_log", ...rest, ...this.panelThreadFields(threadId, machine) }, clientRequestId, { readOnly: true });
  }

  pullRequestViewedFiles(input: Omit<CommandBody<"pull_request_viewed_files">, "type">, clientRequestId = newId()): Promise<CommandResult> {
    const { threadId, machine, ...rest } = input;
    return this.command({ type: "pull_request_viewed_files", ...rest, ...this.panelThreadFields(threadId, machine) }, clientRequestId, { readOnly: true });
  }
  pullRequestTimeline(input: Omit<CommandBody<"pull_request_timeline">, "type">, clientRequestId = newId()): Promise<CommandResult> {
    const { threadId, machine, ...rest } = input;
    return this.command({ type: "pull_request_timeline", ...rest, ...this.panelThreadFields(threadId, machine) }, clientRequestId, { readOnly: true });
  }

  pullRequestDiff(input: Omit<CommandBody<"pull_request_diff">, "type">, clientRequestId = newId()): Promise<CommandResult> {
    const { threadId, machine, ...rest } = input;
    return this.command({ type: "pull_request_diff", ...rest, ...this.panelThreadFields(threadId, machine) }, clientRequestId, { readOnly: true });
  }

  pullRequestDiffFileContents(input: Omit<CommandBody<"pull_request_diff_file_contents">, "type">, clientRequestId = newId()): Promise<CommandResult> {
    const { threadId, machine, ...rest } = input;
    return this.command({ type: "pull_request_diff_file_contents", ...rest, ...this.panelThreadFields(threadId, machine) }, clientRequestId, { readOnly: true });
  }

  pullRequestLinkedThreads(input: Omit<CommandBody<"pull_request_linked_threads">, "type">, clientRequestId = newId()): Promise<CommandResult> {
    const { threadId, machine, ...rest } = input;
    return this.command({ type: "pull_request_linked_threads", ...rest, ...this.panelThreadFields(threadId, machine) }, clientRequestId, { readOnly: true });
  }

  /** Read discovered forge providers and auth status (P3-G / S12). */
  forgeProviders(
    input: Omit<CommandBody<"forge_providers">, "type"> = {},
    clientRequestId = newId(),
  ): Promise<CommandResult> {
    const { threadId, machine, ...rest } = input;
    return this.command({ type: "forge_providers", ...rest, ...this.panelThreadFields(threadId, machine) }, clientRequestId, { readOnly: true });
  }

  /** GitHub App device sign-in on the connected host (forge lane L2); every action answers the status. */
  forgeGithubApp(
    action: ForgeGithubAppAction,
    host?: string,
    clientRequestId = newId(),
    machine?: MachineRef,
  ): Promise<CommandResult> {
    // Another machine (host_status remoteSourceControl): it signs in and keeps the token; the answer carries states,
    // accounts and the user code and verification URL GitHub shows a person.
    return this.command(
      { type: "forge_github_app", action, ...(host === undefined ? {} : { host }), ...(machine ? { machine } : {}) },
      clientRequestId,
      { readOnly: action === "status" },
    );
  }

  /** Create a local Git branch, optionally checking it out. */
  gitCreateBranch(
    input: Omit<CommandBody<"git_create_branch">, "type">,
    clientRequestId = newId(),
  ): Promise<CommandResult> {
    const { threadId, machine, ...rest } = input;
    return this.command({ type: "git_create_branch", ...rest, ...this.panelThreadFields(threadId, machine) }, clientRequestId);
  }

  /** Switch to a local or remote Git branch. */
  gitCheckoutBranch(
    input: Omit<CommandBody<"git_checkout_branch">, "type">,
    clientRequestId = newId(),
  ): Promise<CommandResult> {
    const { threadId, machine, ...rest } = input;
    return this.command({ type: "git_checkout_branch", ...rest, ...this.panelThreadFields(threadId, machine) }, clientRequestId);
  }

  /** Prepare a pull request checkout for a thread. */
  gitPreparePullRequestThread(
    input: Omit<CommandBody<"git_prepare_pull_request_thread">, "type">,
    clientRequestId = newId(),
  ): Promise<CommandResult> {
    const { threadId, machine, ...rest } = input;
    return this.command({ type: "git_prepare_pull_request_thread", ...rest, ...this.panelThreadFields(threadId, machine) }, clientRequestId);
  }

  /** Initialize a Git repository in the workspace. */
  gitInit(input: Omit<CommandBody<"git_init">, "type">, clientRequestId = newId()): Promise<CommandResult> {
    const { threadId, machine, ...rest } = input;
    return this.command({ type: "git_init", ...rest, ...this.panelThreadFields(threadId, machine) }, clientRequestId);
  }

  publishRepository(input: Omit<CommandBody<"publish_repository">, "type">, clientRequestId = newId()): Promise<CommandResult> {
    const { threadId, machine, ...rest } = input;
    return this.command({ type: "publish_repository", ...rest, ...this.panelThreadFields(threadId, machine) }, clientRequestId);
  }

  /** Delete a local Git branch (safe delete by default, force when requested). */
  gitDeleteBranch(
    input: Omit<CommandBody<"git_delete_branch">, "type">,
    clientRequestId = newId(),
  ): Promise<CommandResult> {
    const { threadId, machine, ...rest } = input;
    return this.command({ type: "git_delete_branch", ...rest, ...this.panelThreadFields(threadId, machine) }, clientRequestId);
  }

  /** Forward an MCP App iframe request to the host. */
  mcpAppRequest(
    input: Omit<CommandBody<"mcp_app_request">, "type">,
    clientRequestId = newId(),
  ): Promise<CommandResult> {
    return this.command({ type: "mcp_app_request", ...input }, clientRequestId);
  }

  /** Answer an open secret request without logging its value to the transcript. */
  answerSecretRequest(
    input: Omit<CommandBody<"answer_secret_request">, "type">,
    clientRequestId = newId(),
  ): Promise<CommandResult> {
    return this.command({ type: "answer_secret_request", ...input }, clientRequestId);
  }

  /** Take over an active handoff target (browser tab or desktop). */
  handoffTakeOver(
    input: Omit<CommandBody<"handoff_take_over">, "type">,
    clientRequestId = newId(),
  ): Promise<CommandResult> {
    return this.command({ type: "handoff_take_over", ...input }, clientRequestId);
  }

  close() {
    this.intentionallyClosed = true;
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
