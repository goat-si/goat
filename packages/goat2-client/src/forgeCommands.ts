// Forge and git command core, shared by the Web host client and the phone runtime: provider commands, git status and
// actions, pull requests, issues, forge sign-in and the few unscoped commands beside them. Every command goes through a
// small CommandDispatcher port, so each platform plugs in its own transport, request ids and thread resolution.
import type { ClientFrame, ForgeGithubAppAction, GitActionProgressEvent, IssueWriteInput, MachineRef } from "@goat2/contracts-rs";
import type { CommandResult, FrameOf } from "./wire.ts";

type ClientFrameType = ClientFrame["type"];
/** A client frame without its correlation ids: the dispatcher adds reqId and clientRequestId. */
export type HostCommandBody<T extends ClientFrameType = ClientFrameType> = T extends ClientFrameType
  ? Omit<FrameOf<ClientFrame, T>, "reqId" | "clientRequestId">
  : never;
/** A command's own fields, without its type. */
export type HostCommandInput<T extends ClientFrameType> = Omit<HostCommandBody<T>, "type">;

/** How the dispatcher waits for a command's answer (the Web client's CommandOptions). */
export interface CommandDispatchOptions {
  /** Timeout for this command's answer. */
  readonly timeoutMs?: number;
  /** A read: a timeout or disconnect reports a retryable read error instead of an unknown write outcome. */
  readonly readOnly?: boolean;
  /** Keep waiting while connected, so a slow host answer is never discarded. */
  readonly retainWhileConnected?: boolean;
  /** Live git_action_progress frames for this command's request. */
  readonly onGitActionProgress?: (event: GitActionProgressEvent) => void;
}

export type CommandWaitOptions = Pick<CommandDispatchOptions, "timeoutMs" | "retainWhileConnected">;
/** The thread fields a scoped command carries: a raw thread id and, for another machine's thread, that machine. */
export type ThreadFields = { readonly threadId?: string; readonly machine?: MachineRef };
import type { ThreadTarget } from "./threadCommands.ts";
export type { ThreadTarget };

/** Sends one command and resolves with its command_result; mints client request ids. */
export interface CommandDispatcher {
  readonly sendCommand: (body: HostCommandBody, clientRequestId?: string, options?: CommandDispatchOptions) => Promise<CommandResult>;
  readonly newId: () => string;
  /** Resolves a thread key (raw id or machine-scoped store key) to the thread's raw id and machine. */
  readonly resolveThreadTarget: (threadId: string, machine?: MachineRef) => ThreadTarget;
  /** A panel's optional thread scope: the resolved target, the bare machine, or nothing. */
  readonly panelThreadFields: (threadId?: string, machine?: MachineRef) => ThreadFields;
}

export interface ForgeCommandPort extends CommandDispatcher {
  /** A write the platform tracks until its outcome is known (git_run_action). */
  readonly trackedMutation: (body: HostCommandBody, clientRequestId?: string, options?: CommandDispatchOptions) => Promise<CommandResult>;
  /** How long a git status read on another machine may take. */
  readonly remoteGitStatusTimeoutMs: () => number;
}

/**
 * The thread-scoped forge and git commands that only differ by frame type and whether they read: each sends its named
 * fields plus the resolved panel scope. A read is sent with { readOnly: true }; a write with no options.
 */
export const FORGE_PANEL_COMMANDS = {
  gitPull: { type: "git_pull" },
  pullRequestList: { type: "pull_request_list" },
  pullRequestSearch: { type: "pull_request_search", readOnly: true },
  pullRequestGet: { type: "pull_request_get", readOnly: true },
  pullRequestRunAction: { type: "pull_request_run_action" },
  pullRequestUpdate: { type: "pull_request_update" },
  pullRequestComment: { type: "pull_request_comment" },
  pullRequestUpdateComment: { type: "pull_request_update_comment" },
  pullRequestSubmitReview: { type: "pull_request_submit_review" },
  pullRequestReplyThread: { type: "pull_request_reply_thread" },
  pullRequestSetThreadResolution: { type: "pull_request_set_thread_resolution" },
  pullRequestSetReaction: { type: "pull_request_set_reaction" },
  pullRequestSetFileViewed: { type: "pull_request_set_file_viewed" },
  pullRequestRequestReviewers: { type: "pull_request_request_reviewers" },
  pullRequestSetLabels: { type: "pull_request_set_labels" },
  pullRequestSetAssignees: { type: "pull_request_set_assignees" },
  pullRequestAssigneeCandidates: { type: "pull_request_assignee_candidates", readOnly: true },
  pullRequestMilestoneCandidates: { type: "pull_request_milestone_candidates", readOnly: true },
  pullRequestSetMilestone: { type: "pull_request_set_milestone" },
  pullRequestCapabilities: { type: "pull_request_capabilities", readOnly: true },
  pullRequestReviewerCandidates: { type: "pull_request_reviewer_candidates", readOnly: true },
  pullRequestLabelCandidates: { type: "pull_request_label_candidates", readOnly: true },
  pullRequestBaseCandidates: { type: "pull_request_base_candidates", readOnly: true },
  issueGet: { type: "issue_get", readOnly: true },
  issueComments: { type: "issue_comments", readOnly: true },
  issueSearch: { type: "issue_search", readOnly: true },
  pullRequestWorkflowRuns: { type: "pull_request_workflow_runs", readOnly: true },
  pullRequestDeployments: { type: "pull_request_deployments", readOnly: true },
  pullRequestCheckLog: { type: "pull_request_check_log", readOnly: true },
  pullRequestViewedFiles: { type: "pull_request_viewed_files", readOnly: true },
  pullRequestTimeline: { type: "pull_request_timeline", readOnly: true },
  pullRequestDiff: { type: "pull_request_diff", readOnly: true },
  pullRequestDiffFileContents: { type: "pull_request_diff_file_contents", readOnly: true },
  pullRequestLinkedThreads: { type: "pull_request_linked_threads", readOnly: true },
  gitCreateBranch: { type: "git_create_branch" },
  gitCheckoutBranch: { type: "git_checkout_branch" },
  gitPreparePullRequestThread: { type: "git_prepare_pull_request_thread" },
  gitInit: { type: "git_init" },
  /** One hunk's patch staged, unstaged, reverted or reapplied (the Changes panel's hunk actions). */
  gitApplyPatch: { type: "git_apply_patch" },
  publishRepository: { type: "publish_repository" },
  gitDeleteBranch: { type: "git_delete_branch" },
} as const satisfies Readonly<Record<string, { readonly type: ClientFrameType; readonly readOnly?: true }>>;

type PanelSpecs = typeof FORGE_PANEL_COMMANDS;
export type ForgePanelCommandName = keyof PanelSpecs;
export type ForgePanelCommands = {
  readonly [K in ForgePanelCommandName]: (input: HostCommandInput<PanelSpecs[K]["type"]>, clientRequestId?: string) => Promise<CommandResult>;
};

/** The commands a thread's pull request link panel sends to the thread's own id and machine. */
const THREAD_TARGET_COMMANDS = {
  threadPullRequest: { type: "thread_pull_request", readOnly: true },
  linkThreadPullRequest: { type: "link_thread_pull_request" },
  unlinkThreadPullRequest: { type: "unlink_thread_pull_request" },
  /** The person's explicit watch on a linked pull request (watching true starts it, false stops it). */
  setThreadPullRequestWatch: { type: "watch_thread_pull_request" },
} as const satisfies Readonly<Record<string, { readonly type: ClientFrameType; readonly readOnly?: true }>>;
type TargetSpecs = typeof THREAD_TARGET_COMMANDS;
type ThreadTargetCommands = {
  readonly [K in keyof TargetSpecs]: (input: HostCommandInput<TargetSpecs[K]["type"]>, clientRequestId?: string) => Promise<CommandResult>;
};

/** Commands sent as the caller built them. The dispatcher's preflight (planCommand) turns a thread key into the raw id. */
const UNSCOPED_COMMANDS = {
  mcpAppRequest: "mcp_app_request",
  answerSecretRequest: "answer_secret_request",
  handoffTakeOver: "handoff_take_over",
} as const satisfies Readonly<Record<string, ClientFrameType>>;
type UnscopedSpecs = typeof UNSCOPED_COMMANDS;
type UnscopedCommands = {
  readonly [K in keyof UnscopedSpecs]: (input: HostCommandInput<UnscopedSpecs[K]>, clientRequestId?: string) => Promise<CommandResult>;
};

export type ForgeCommands = ForgePanelCommands &
  ThreadTargetCommands &
  UnscopedCommands & {
    /** A provider command (docs/part2/provider-wire.md), sent as built. */
    readonly providerCommand: (body: HostCommandBody, clientRequestId?: string) => Promise<CommandResult>;
    readonly gitStatus: (input: HostCommandInput<"git_status">, clientRequestId?: string, options?: CommandWaitOptions) => Promise<CommandResult>;
    readonly vcsRefreshUpstream: (
      input: HostCommandInput<"vcs_refresh_upstream">,
      clientRequestId?: string,
      options?: CommandWaitOptions,
    ) => Promise<CommandResult>;
    readonly gitRunAction: (
      input: HostCommandInput<"git_run_action">,
      clientRequestId?: string,
      options?: { readonly onProgress?: (event: GitActionProgressEvent) => void },
    ) => Promise<CommandResult>;
    readonly issueWrite: (input: HostCommandInput<"issue_write">, clientRequestId?: string) => Promise<CommandResult>;
    readonly forgeProviders: (input?: HostCommandInput<"forge_providers">, clientRequestId?: string) => Promise<CommandResult>;
    readonly forgeGithubApp: (
      action: ForgeGithubAppAction,
      host?: string,
      clientRequestId?: string,
      machine?: MachineRef,
    ) => Promise<CommandResult>;
  };

/** A thread-scoped command: its named fields (the caller's threadId and machine dropped) plus the resolved scope. */
export function panelCommandBody<T extends ClientFrameType, I extends ThreadFields>(
  type: T,
  input: I,
  scope: ThreadFields,
): HostCommandBody<T> {
  const { threadId: _threadId, machine: _machine, ...rest } = input;
  return { type, ...rest, ...scope } as unknown as HostCommandBody<T>;
}

/** issue_write only reads when it asks for capabilities or candidates. */
export function issueWriteIsReadOnly(input: IssueWriteInput): boolean {
  return input.kind === "capabilities" || input.kind === "candidates";
}

/**
 * Another machine's git status that did not answer in time becomes a final error naming the machine (the panel shows it
 * with Retry instead of loading forever); every other answer stays as the host sent it.
 */
export function remoteGitStatusResult(result: CommandResult, machine: MachineRef, timeoutMs: number): CommandResult {
  if (result.ok || result.error?.reason !== "no_answer") return result;
  return {
    ...result,
    error: {
      code: "unavailable",
      reason: "remote_unreachable",
      message: (machine.name.trim() || machine.nodeId) + " did not answer in " + Math.ceil(timeoutMs / 1000) + " s.",
      retryable: false,
    },
  };
}

function waitOptions(options: CommandWaitOptions | undefined, retainByDefault: boolean): CommandDispatchOptions {
  return {
    readOnly: true,
    retainWhileConnected: options?.retainWhileConnected ?? retainByDefault,
    ...(options?.timeoutMs !== undefined ? { timeoutMs: options.timeoutMs } : {}),
  };
}

/**
 * Sends with the same arity the Web client always used: a command with no options is sent as (body, id) or (body), so a
 * platform that tells an omitted argument from undefined sees the call it always saw.
 */
export function dispatchCommand(
  port: Pick<CommandDispatcher, "sendCommand">,
  body: HostCommandBody,
  clientRequestId?: string,
  options?: CommandDispatchOptions,
): Promise<CommandResult> {
  if (options !== undefined) return port.sendCommand(body, clientRequestId, options);
  return clientRequestId === undefined ? port.sendCommand(body) : port.sendCommand(body, clientRequestId);
}

export function createForgeCommands(port: ForgeCommandPort): ForgeCommands {
  const id = (clientRequestId: string | undefined) => clientRequestId ?? port.newId();
  const scoped = (type: ClientFrameType, input: ThreadFields) =>
    panelCommandBody(type, input, port.panelThreadFields(input.threadId, input.machine));

  const panel = Object.fromEntries(
    Object.entries(FORGE_PANEL_COMMANDS).map(([name, spec]) => [
      name,
      (input: ThreadFields, clientRequestId?: string) =>
        dispatchCommand(port, scoped(spec.type, input), id(clientRequestId), "readOnly" in spec ? { readOnly: true } : undefined),
    ]),
  ) as unknown as ForgePanelCommands;

  const targets = Object.fromEntries(
    Object.entries(THREAD_TARGET_COMMANDS).map(([name, spec]) => [
      name,
      (input: ThreadTarget, clientRequestId?: string) => {
        const target = port.resolveThreadTarget(input.threadId, input.machine);
        const body = { type: spec.type, ...input, threadId: target.threadId, ...(target.machine ? { machine: target.machine } : {}) };
        return dispatchCommand(port, body as HostCommandBody, id(clientRequestId), "readOnly" in spec ? { readOnly: true } : undefined);
      },
    ]),
  ) as unknown as ThreadTargetCommands;

  const unscoped = Object.fromEntries(
    Object.entries(UNSCOPED_COMMANDS).map(([name, type]) => [
      name,
      (input: object, clientRequestId?: string) => dispatchCommand(port, { type, ...input } as HostCommandBody, id(clientRequestId)),
    ]),
  ) as unknown as UnscopedCommands;

  return {
    ...panel,
    ...targets,
    ...unscoped,
    providerCommand: (body, clientRequestId) => dispatchCommand(port, body, id(clientRequestId)),
    gitStatus: (input, clientRequestId, options) => {
      const scope = port.panelThreadFields(input.threadId, input.machine);
      const body = panelCommandBody("git_status", input, scope);
      if (!scope.machine) return port.sendCommand(body, id(clientRequestId), waitOptions(options, true));
      // Another machine's read is bounded here too: the host bounds its peer request, and no answer in time is final.
      const remote = scope.machine;
      const timeoutMs = options?.timeoutMs ?? port.remoteGitStatusTimeoutMs();
      return port
        .sendCommand(body, id(clientRequestId), { readOnly: true, retainWhileConnected: options?.retainWhileConnected ?? false, timeoutMs })
        .then((result) => remoteGitStatusResult(result, remote, timeoutMs));
    },
    vcsRefreshUpstream: (input, clientRequestId, options) =>
      port.sendCommand(scoped("vcs_refresh_upstream", input), id(clientRequestId), waitOptions(options, true)),
    gitRunAction: (input, clientRequestId, options) =>
      port.trackedMutation(
        scoped("git_run_action", input),
        clientRequestId,
        options?.onProgress ? { onGitActionProgress: options.onProgress } : undefined,
      ),
    issueWrite: (input, clientRequestId) =>
      port.sendCommand(scoped("issue_write", input), id(clientRequestId), { readOnly: issueWriteIsReadOnly(input.input) }),
    forgeProviders: (input = {}, clientRequestId) => port.sendCommand(scoped("forge_providers", input), id(clientRequestId), { readOnly: true }),
    // Another machine (host_status remoteSourceControl) signs in and keeps the token; the answer carries states,
    // accounts and the user code and verification URL GitHub shows a person.
    forgeGithubApp: (action, host, clientRequestId, machine) =>
      port.sendCommand(
        { type: "forge_github_app", action, ...(host === undefined ? {} : { host }), ...(machine ? { machine } : {}) },
        id(clientRequestId),
        { readOnly: action === "status" },
      ),
  };
}

