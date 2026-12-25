import { webT } from "../i18n/index";
// GOAT 2 Forge client port (P3-G / S12 Web UI half).
// Bound 1:1 to generated `@goat2/contracts-rs` frames and result types:
//   - `host_status.forge === true` capability gate (PART1.md rule 6: no lying controls)
//   - `git_status` -> `CommandValue.gitStatus` (`GitStatusResult`)
//   - `git_run_action` -> `CommandValue.gitAction` (`GitActionResult`)
//   - `thread_pull_request` -> `CommandValue.threadPullRequest` (`ThreadPullRequestStatus`)
//   - `pull_request_get` -> `CommandValue.pullRequest` + `CommandValue.pullRequestDetail`
//   - `subscribe_pull_request` -> `HostFrame` `pull_request_changed` (`PullRequestDetail`)
//   - `forge_providers` -> `CommandValue.forgeProviders` (`ForgeProviderStatus[]`)
// Slice 2 operations not yet served by Host Slice 1 (`git_pull`, `pr_list`, `pr_action`) are
// excluded from the transport so zero unknown frames can ever be sent.
// Cache TTLs follow v1 PullRequestService.ts:159-173 @ 916b5ccc1b2 (detail 60s / merged 10m,
// thread PR / checks 15s), with in-flight coalescing and invalidation on git push/PR actions
// or `pull_request_changed` frames.
import { useSyncExternalStore } from "react";
import { readFreshLru, writeLru, type CacheEntry } from "./forgeCache.ts";
import { createPrActionsPort, type PrActionsPort, type PrActionMethod, type PrActionScope } from "./forgePrActionsPort.ts";
import { dispatchIssueWrite } from "./issueWriteDispatch.ts";
import { mergeSummaryIntoThreadStatus, pullRequestKey, resolveThreadPullRequests, summaryToRef } from "./forgeThreadPullRequests.ts";
import { OwedRefreshes, watchPullRequestRefreshRevision } from "./pullRequestRefreshRevision.ts";
import type { PrTemplateChoice } from "./PrTemplatePicker.tsx";
import type {
  ForgeProviderStatus,
  GitActionProgressEvent,
  GitActionResult,
  GitInitResult,
  GitPullResult,
  PublishRepositoryResult,
  GitStackedAction,
  GitStatusResult,
  MachineRef,
  PullRequestDetail,
  PullRequestActivity,
  PullRequestDiffResult,
  PullRequestDiffFileContentsResult,
  PullRequestDiffRevision,
  PullRequestRef,
  PullRequestSummary,
  PullRequestListResult,
  PullRequestSearchResult,
  ThreadId,
  ThreadPullRequestStatus,
} from "@goat2/contracts-rs";
import type { HostClient, WorkspaceFileScope } from "../host/client.ts";
import { findThreadCard } from "../host/threadIdentity.ts";
import type { CommandBody, CommandError } from "../host/wire.ts";
import {
  clearCachedLiveGitStatus,
  getCachedLiveGitStatus,
  getWorkspaceMutationRevision,
  normalizeWorkspaceKey,
  notifyWorkspaceMutation,
  resolveScopeMachineNodeId,
  subscribeWorkspaceMutation,
  useWorkspaceMutationRevision,
  WORKSPACE_MUTATION_DEBOUNCE_MS,
} from "./vcsLiveWatch.ts";

export {
  getCachedLiveGitStatus,
  getWorkspaceMutationRevision,
  notifyWorkspaceMutation,
  pullRequestKey,
  resolveScopeMachineNodeId,
  resolveThreadPullRequests,
  subscribeWorkspaceMutation,
  summaryToRef,
  useWorkspaceMutationRevision,
  WORKSPACE_MUTATION_DEBOUNCE_MS,
};

export type {
  ForgeProviderStatus,
  GitActionResult,
  GitStackedAction,
  GitStatusResult,
  PullRequestDetail,
  PullRequestRef,
  PullRequestSummary,
  ThreadPullRequestStatus,
};

export const PR_DETAIL_CACHE_TTL_MS = 60_000;
export const PR_MERGED_DETAIL_CACHE_TTL_MS = 10 * 60_000;
export const PR_CHECKS_CACHE_TTL_MS = 15_000;

export type ForgeGitStatusInput = Omit<CommandBody<"git_status">, "type">;
export type ForgeGitActionInput = Omit<CommandBody<"git_run_action">, "type">;
export type ForgeThreadPrInput = Omit<CommandBody<"thread_pull_request">, "type">;
export type ForgePullRequestGetInput = Omit<CommandBody<"pull_request_get">, "type">;

export interface ForgePullRequestGetResult {
  readonly summary: PullRequestSummary;
  readonly detail?: PullRequestDetail;
}

export interface ForgePullRequestSubscribeInput {
  readonly cwd: string;
  readonly pullRequest: PullRequestRef;
  readonly threadId?: ThreadId;
  readonly machine?: MachineRef;
}

/** Structured error for read-only forge/Git queries, distinguishing retryable startup/timeout delays from true failures. */
export class ForgeReadError extends Error {
  readonly code: string;
  readonly reason: string;
  readonly retryable: boolean;

  constructor(
    message: string,
    opts: { readonly code: string; readonly reason: string; readonly retryable: boolean },
  ) {
    super(message);
    this.name = "ForgeReadError";
    this.code = opts.code;
    this.reason = opts.reason;
    this.retryable = opts.retryable;
  }
}

export function isRetryableForgeReadError(error: unknown): boolean {
  return error instanceof ForgeReadError && error.retryable;
}

export function toForgeReadError(
  error: CommandError | undefined,
  fallbackMessage: string,
): ForgeReadError {
  const code = error?.code ?? "internal";
  const reason = error?.reason ?? "internal";
  if (reason === "no_answer" || code === "timeout") {
    return new ForgeReadError(webT("forge.hostTimeout", { message: fallbackMessage.replace(/[.。]$/, "") }), {
      code,
      reason,
      retryable: true,
    });
  }
  const retryable =
    reason !== "remote_unreachable" &&
    (error?.retryable === true ||
      reason === "not_connected" ||
      reason === "disconnected" ||
      reason === "busy" ||
      code === "resource_exhausted");
  return new ForgeReadError(error?.message || fallbackMessage, { code, reason, retryable });
}

export interface ForgePort extends PrActionsPort {
  /** True only when the host has advertised `host_status.forge === true`. */
  isEnabled(): boolean;
  /** Keep mounted display rows only. Never authorizes a read or mutation. */
  isReconnecting?(): boolean;
  /** False until the host has said whether it has forge (host_status); absent reads as known. */
  isKnown?(): boolean;
  supportsGitPull?(): boolean;
  supportsPrBaseSelection?(): boolean;
  supportsPrTemplates?(): boolean;
  getPrTemplates?(input: { cwd: string; baseBranch?: string; threadId?: string; targetParent?: boolean }): Promise<ReadonlyArray<PrTemplateChoice>>;
  supportsRepositoryParent?(): boolean;
  supportsForkCreate?(): boolean;
  getRepositoryParent?: import("./forkParentTypes").ForkParentReader;
  /** Subscribe to capability changes or cache invalidations (git action / `pull_request_changed`). */
  subscribe(listener: () => void): () => void;
  /** Monotonic version counter bumped on capability changes and PR updates. */
  getVersion(): number;
  /** Like getVersion, but a `pull_request_changed` push leaves it alone: list screens key refetches on it. */
  getListVersion?(): number;
  /** Every `pull_request_changed` detail any subscription of this port receives, for updating listed rows in place. */
  subscribePullRequestChanges?(listener: (detail: PullRequestDetail) => void): () => void;
  getGitStatus(input: ForgeGitStatusInput): Promise<GitStatusResult>;
  initGit(input: Omit<CommandBody<"git_init">, "type">): Promise<GitInitResult>;
  publishRepository?(input: Omit<CommandBody<"publish_repository">, "type">, clientRequestId?: string): Promise<PublishRepositoryResult>;
  runGitAction(
    input: ForgeGitActionInput,
    options?: { readonly onProgress?: (event: GitActionProgressEvent) => void },
  ): Promise<GitActionResult>;
  pullGit?(input: Omit<CommandBody<"git_pull">, "type">): Promise<GitPullResult>;
  getThreadPullRequest(input: ForgeThreadPrInput): Promise<ThreadPullRequestStatus>;
  /** Drops the cached linked PRs of one thread and notifies, after a link or unlink changed them on the host. */
  invalidateThreadPullRequest?(input: { readonly threadId: ThreadId; readonly machine?: MachineRef }): void;
  getPullRequest(input: ForgePullRequestGetInput): Promise<ForgePullRequestGetResult>;
  supportsIssueGet?(): boolean;
  getIssue?(input: Omit<CommandBody<"issue_get">, "type">): Promise<import("@goat2/contracts-rs").IssueDetail>;
  supportsIssueComments?(): boolean;
  getIssueComments?(input: Omit<CommandBody<"issue_comments">, "type">): Promise<import("@goat2/contracts-rs").IssueCommentPage>;
  supportsIssueSearch?(): boolean;
  searchIssues?(input: Omit<CommandBody<"issue_search">, "type">): Promise<import("@goat2/contracts-rs").IssueSearchPage>;
  supportsIssueWrite?(): boolean;
  issueWrite?(input: Omit<CommandBody<"issue_write">, "type">): Promise<import("@goat2/contracts-rs").IssueWriteResult>;
  supportsPullRequestTimeline?(): boolean;
  supportsPullRequestWorkflowRuns?(): boolean;
  supportsPullRequestDeployments?(): boolean;
  getPullRequestViewedFiles?(input: ForgePullRequestGetInput): Promise<{ files: ReadonlyArray<{ path: string; state: "viewed" | "unviewed" | "dismissed" }>; truncated: boolean }>;
  getPullRequestCheckLog?(input: ForgePullRequestGetInput & { checkUrl: string }): Promise<{ log: string | null; detail: string | null }>;
  getPullRequestWorkflowRuns?(input: ForgePullRequestGetInput & { runId?: number; includeWorkflows?: boolean }): Promise<import("@goat2/contracts-rs").PullRequestWorkflowRuns>;
  getPullRequestDeployments?(input: ForgePullRequestGetInput): Promise<import("@goat2/contracts-rs").PullRequestDeployments>;
  getPullRequestTimeline?(input: ForgePullRequestGetInput): Promise<PullRequestActivity>;
  supportsPullRequestLabels?(): boolean;
  supportsPullRequestListFilters?(): boolean;
  supportsPullRequestAdvancedListFilters?(): boolean;
  supportsPullRequestListInvolvement?(): boolean;
  listPullRequestLabels?(input: {
    readonly cwd: string;
    readonly pullRequest: PullRequestRef;
    readonly threadId?: ThreadId;
    readonly machine?: MachineRef;
  }): Promise<ReadonlyArray<{ readonly name: string; readonly color: string | null }>>;
  supportsPullRequestDiff?(): boolean;
  supportsPullRequestDiffFileContents?(): boolean;
  getPullRequestDiff?(input: Omit<CommandBody<"pull_request_diff">, "type"> & { refresh?: boolean }): Promise<PullRequestDiffResult>;
  getPullRequestDiffFileContents?(input: Omit<CommandBody<"pull_request_diff_file_contents">, "type"> & { refresh?: boolean; cacheRevision?: PullRequestDiffRevision }): Promise<PullRequestDiffFileContentsResult>;
  listPullRequests?(input: Omit<CommandBody<"pull_request_list">, "type">): Promise<PullRequestListResult>;
  /** Cross-repository search (GitHub); the host caches each page for 30 s per credential. */
  searchPullRequests?(input: Omit<CommandBody<"pull_request_search">, "type">): Promise<PullRequestSearchResult>;
  subscribePullRequest(
    input: ForgePullRequestSubscribeInput,
    cb: (detail: PullRequestDetail) => void,
    onError?: (error: Error) => void,
  ): () => void;
  listProviders?(cwd?: string, scope?: WorkspaceFileScope): Promise<ReadonlyArray<ForgeProviderStatus>>;
}

/** Reads the current branch recorded on a thread's workspace card, if available. */
export function resolveThreadCurrentBranch(
  client: HostClient | null,
  threadId: string | null | undefined,
): string | null {
  if (!client || !threadId || typeof client.getSnapshot !== "function") return null;
  const branch = findThreadCard(client.getSnapshot().state.cards, threadId)?.workspace?.branch;
  return typeof branch === "string" && branch.trim().length > 0 ? branch.trim() : null;
}

function unavailableError(): Error {
  return new Error(webT("pulls.unavailableDescription"));
}

/** Host-backed ForgePort bound 1:1 to typed `HostClient` commands and `subscribe_pull_request`. */
export function createHostForgePort(client: HostClient): ForgePort & Required<Pick<ForgePort, "listPullRequests">> {
  let enabled = false;
  let reconnecting = false;
  let known = false;
  let gitPullSupported = false;
  let prWriteMethods = new Set<string>();
  let prWriteEpoch = 0;
  let version = 0;
  let listVersion = 0;
  const listeners = new Set<() => void>();
  const changeListeners = new Set<(detail: PullRequestDetail) => void>();
  const threadCache = new Map<string, CacheEntry<ThreadPullRequestStatus>>();
  // Bumped per thread by invalidateThreadPullRequest: a read started before a link change neither joins a later
  // read nor fills the cache with the old answer.
  const threadGeneration = new Map<string, number>();
  const prCache = new Map<string, CacheEntry<ForgePullRequestGetResult>>();
  const inflight = new Map<string, Promise<unknown>>();
  const timelineCache = new Map<string, CacheEntry<PullRequestActivity>>();
  const labelCache = new Map<string, CacheEntry<ReadonlyArray<{ readonly name: string; readonly color: string | null }>>>();
  const timelineGeneration = new Map<string, number>();
  let timelineEpoch = 0;
  let timelineSupported = false;
  let diffSupported = false;
  let contentsSupported = false;
  let diffEpoch = 0;
  const diffCache = new Map<string, CacheEntry<PullRequestDiffResult>>();
  const contentsCache = new Map<string, CacheEntry<PullRequestDiffFileContentsResult>>();
  let stopStatus: (() => void) | null = null;
  let stopCapability: (() => void) | null = null;
  let stopPullCapability: (() => void) | null = null;
  // C-4: host pull request refresh epochs. A moved epoch drops what the port holds and owes each reference one read
  // with refresh (v1 prMethods.ts hostRefreshes); reads started before it never fill a cache.
  const owedRefreshes = new OwedRefreshes();
  let refreshEpoch = 0;
  let stopRefreshes: (() => void) | null = null;

  const notify = (listChanged = true) => {
    version += 1;
    if (listChanged) listVersion += 1;
    for (const listener of listeners) listener();
  };

  const startWatching = () => {
    if (stopCapability !== null) return;
    if (typeof client.watchHostStatus === "function") stopStatus = client.watchHostStatus((status, event) => {
      const interrupted = event === "reset" && (enabled || reconnecting) && !client.getSnapshot().accessRefused;
      if (interrupted !== reconnecting) { reconnecting = interrupted; notify(); }
      const nextKnown = status !== null || event === "error" || Boolean(client.getSnapshot().accessRefused);
      if (nextKnown !== known) { known = nextKnown; notify(); }
      const nextMethods = new Set(status?.pullRequestMethods ?? []);
      const methodsChanged = nextMethods.size !== prWriteMethods.size || [...nextMethods].some((name) => !prWriteMethods.has(name));
      prWriteMethods = nextMethods;
      if (methodsChanged) { prWriteEpoch++; notify(); }
      const nextDiff = status?.pullRequestMethods?.includes("pull_request_diff") === true;
      const nextContents = status?.pullRequestMethods?.includes("pull_request_diff_file_contents") === true;
      if (diffSupported !== nextDiff || contentsSupported !== nextContents) {
        diffSupported = nextDiff; contentsSupported = nextContents; diffEpoch++;
        diffCache.clear(); contentsCache.clear(); notify();
      }
      const next = status?.pullRequestMethods?.includes("pull_request_timeline") === true;
      if (timelineSupported !== next) { timelineSupported = next; timelineCache.clear(); timelineEpoch++; notify(); }
    });
    if (typeof client.watchHostStatus === "function") {
      stopPullCapability = client.watchHostStatus((status) => {
        const next = status?.gitPull === true;
        if (next !== gitPullSupported) { gitPullSupported = next; notify(); }
      });
    }
    stopRefreshes = watchPullRequestRefreshRevision(client, () => {
      refreshEpoch++; owedRefreshes.oweAll(); timelineEpoch++; diffEpoch++;
      threadCache.clear(); prCache.clear(); timelineCache.clear(); labelCache.clear();
      diffCache.clear(); contentsCache.clear();
      notify();
    });
    stopCapability = client.watchForgeCapability((flag) => {
      const next = flag === true;
      if (next !== enabled) {
        enabled = next;
        prWriteEpoch++;
        if (!next) {
          refreshEpoch++; inflight.clear(); threadCache.clear(); prCache.clear();
          timelineCache.clear();
          labelCache.clear();
          timelineEpoch++; diffEpoch++; diffCache.clear(); contentsCache.clear();
        }
        notify();
      }
    });
  };

  const stopWatching = () => {
    stopStatus?.();
    stopStatus = null;
    stopRefreshes?.();
    stopRefreshes = null;
    owedRefreshes.clear();
    timelineSupported = false;
    timelineCache.clear();
    labelCache.clear();
    timelineEpoch++; diffEpoch++; diffSupported = false; contentsSupported = false; diffCache.clear(); contentsCache.clear();
    stopPullCapability?.();
    stopPullCapability = null;
    gitPullSupported = false;
    stopCapability?.();
    stopCapability = null;
    enabled = false;
    reconnecting = false;
    known = false;
    prWriteMethods.clear(); prWriteEpoch++;
    threadCache.clear();
    prCache.clear();
  };

  async function coalesced<T>(flightKey: string, run: () => Promise<T>): Promise<T> {
    const existing = inflight.get(flightKey);
    if (existing !== undefined) return existing as Promise<T>;
    const promise = run().finally(() => {
      if (inflight.get(flightKey) === promise) inflight.delete(flightKey);
    });
    inflight.set(flightKey, promise);
    return promise;
  }

  function scopedPrCacheKey(refKey: string, machineNodeId?: string): string {
    return `${machineNodeId ?? "local"}\u0000${refKey}`;
  }

  function scopedThreadCacheKey(threadId: ThreadId, machineNodeId?: string): string {
    return `${machineNodeId ?? "local"}\u0000${threadId}`;
  }

  function updateCachedThreadsForSummary(
    summary: PullRequestSummary,
    detail?: PullRequestDetail,
    explicitThreadCacheKey?: string,
    machineNodeId?: string,
  ) {
    const key = pullRequestKey(summaryToRef(summary));
    const scopePrefix = `${machineNodeId ?? "local"}\u0000`;
    const now = Date.now();
    if (explicitThreadCacheKey !== undefined) {
      const existing = threadCache.get(explicitThreadCacheKey)?.value;
      threadCache.set(explicitThreadCacheKey, {
        value: mergeSummaryIntoThreadStatus(existing, summary, detail),
        expiresAt: now + PR_CHECKS_CACHE_TTL_MS,
      });
    }
    for (const [cachedThreadId, entry] of threadCache.entries()) {
      if (cachedThreadId === explicitThreadCacheKey) continue;
      if (!cachedThreadId.startsWith(scopePrefix)) continue;
      const list = resolveThreadPullRequests(entry.value);
      if (!list.some((item) => pullRequestKey(summaryToRef(item)) === key)) continue;
      threadCache.set(cachedThreadId, {
        value: mergeSummaryIntoThreadStatus(entry.value, summary, detail),
        expiresAt: Math.max(entry.expiresAt, now + PR_CHECKS_CACHE_TTL_MS),
      });
    }
  }

  function cachePrDetail(detail: PullRequestDetail, explicitThreadCacheKey?: string, machineNodeId?: string) {
    const key = scopedPrCacheKey(pullRequestKey(summaryToRef(detail.summary)), machineNodeId);
    const ttl =
      detail.summary.state === "merged" ? PR_MERGED_DETAIL_CACHE_TTL_MS : PR_DETAIL_CACHE_TTL_MS;
    prCache.set(key, {
      value: { summary: detail.summary, detail },
      expiresAt: Date.now() + ttl,
    });
    updateCachedThreadsForSummary(detail.summary, detail, explicitThreadCacheKey, machineNodeId);
  }

  const actionPrKey = (scope: PrActionScope) => scopedPrCacheKey(pullRequestKey(scope.pullRequest), resolveScopeMachineNodeId(client, scope).machineNodeId);
  const actionScopeKey = (scope: PrActionScope) => JSON.stringify([actionPrKey(scope), scope.cwd, scope.threadId ?? null]);
  const actions = createPrActionsPort(client, {
    enabled: () => enabled,
    supports: (method: PrActionMethod) => prWriteMethods.has(method),
    epoch: () => prWriteEpoch,
    scopeKey: actionScopeKey,
    workspaceKey: (scope) => JSON.stringify([resolveScopeMachineNodeId(client, scope).machineNodeId ?? "local", scope.cwd ?? null]),
    machineKey: (scope) => resolveScopeMachineNodeId(client, scope).machineNodeId ?? "local",
    machineLabel: (scope) => { const resolved = resolveScopeMachineNodeId(client, scope); return resolved.scopeObj?.machine?.name || resolved.machineNodeId; },
    generation: (scope) => timelineGeneration.get(actionPrKey(scope)) ?? 0,
    invalidate: (scope) => {
      const key = actionPrKey(scope), machine = resolveScopeMachineNodeId(client, scope).machineNodeId;
      timelineGeneration.set(key, (timelineGeneration.get(key) ?? 0) + 1);
      prCache.delete(key); timelineCache.delete(key); labelCache.delete(key); diffCache.clear(); contentsCache.clear();
      const prefix = `${machine ?? "local"}\u0000`;
      const threadKeys = new Set([...threadCache.keys(), ...threadGeneration.keys(), ...(scope.threadId ? [scopedThreadCacheKey(scope.threadId, machine)] : [])]);
      for (const threadKey of threadKeys) if (threadKey.startsWith(prefix)) { threadCache.delete(threadKey); threadGeneration.set(threadKey, (threadGeneration.get(threadKey) ?? 0) + 1); }
      notify();
    },
  });
  return {
    ...actions,
    isEnabled: () => enabled,
    isReconnecting: () => reconnecting,
    isKnown: () => known,
    getVersion: () => version,
    getListVersion: () => listVersion,
    subscribePullRequestChanges(listener) {
      changeListeners.add(listener);
      return () => { changeListeners.delete(listener); };
    },
    subscribe(listener) {
      listeners.add(listener);
      if (listeners.size === 1) startWatching();
      return () => {
        listeners.delete(listener);
        if (listeners.size === 0) stopWatching();
      };
    },
    async getGitStatus(input) {
      if (!enabled) throw unavailableError();
      const { machineNodeId } = resolveScopeMachineNodeId(client, input);
      if (input.includePr !== true && input.refreshUpstream !== true) {
        const cachedLive = getCachedLiveGitStatus(
          client,
          input.cwd,
          machineNodeId,
          input.includeBranchChanges === true,
        );
        if (cachedLive !== null) {
          return cachedLive;
        }
      }
      // Include the cwd's mutation revision so a post-mutation refresh never joins a stale
      // pre-mutation in-flight read; omit threadId on local-only reads so panel + toolbar coalesce.
      const mutRev = getWorkspaceMutationRevision(input.cwd, machineNodeId);
      const scopeThread = machineNodeId || input.includePr ? (input.threadId ?? "") : "";
      const key = `git_status:${machineNodeId ?? "local"}:${input.cwd}:${scopeThread}:${input.includePr ? "1" : "0"}:${input.includeBranchChanges ? "1" : "0"}:${input.refreshUpstream ? "1" : "0"}:m${mutRev}`;
      return coalesced(key, async () => {
        const useUpstreamRpc =
          input.refreshUpstream === true &&
          typeof client.vcsRefreshUpstream === "function" &&
          client.hasVcsLiveStatusCapability?.() === true;
        const result = useUpstreamRpc
          ? await client.vcsRefreshUpstream({
              cwd: input.cwd,
              ...(input.threadId !== undefined ? { threadId: input.threadId } : {}),
              ...(input.includePr !== undefined ? { includePr: input.includePr } : {}),
              ...(input.includeBranchChanges !== undefined
                ? { includeBranchChanges: input.includeBranchChanges }
                : {}),
              ...(input.machine !== undefined ? { machine: input.machine } : {}),
            })
          : await client.gitStatus(input);
        if (!result.ok) {
          throw toForgeReadError(result.error, webT("forge.statusFailed"));
        }
        const parsed = result.value?.gitStatus;
        if (!parsed) {
          throw new ForgeReadError(webT("forge.invalidResponse", { operation: "git_status" }), {
            code: "internal",
            reason: "invalid_response",
            retryable: false,
          });
        }
        return parsed;
      });
    },
    async initGit(input) {
      if (!enabled) throw unavailableError();
      const result = await client.gitInit(input);
      if (!result.ok) throw new Error(result.error?.message ?? webT("forge.initializationError"));
      if (!result.value?.gitInit) throw new Error(webT("forge.invalidResponse", { operation: "git_init" }));
      clearCachedLiveGitStatus(client, normalizeWorkspaceKey(input.cwd, resolveScopeMachineNodeId(client, input).machineNodeId));
      return result.value.gitInit;
    },
    async publishRepository(input, clientRequestId) {
      if (!enabled) throw unavailableError();
      try {
        const result = await client.publishRepository(input, clientRequestId);
        if (!result.ok) throw new Error(result.error?.message ?? webT("forge.publishError"));
        if (!result.value?.publishRepository) throw new Error(webT("forge.invalidResponse", { operation: "publish_repository" }));
        return result.value.publishRepository;
      } finally { clearCachedLiveGitStatus(client, normalizeWorkspaceKey(input.cwd, resolveScopeMachineNodeId(client, input).machineNodeId)); }
    },
    async runGitAction(input, options) {
      if (!enabled) throw unavailableError();
      const { machineNodeId } = resolveScopeMachineNodeId(client, input);
      const result = await client.gitRunAction(input, undefined, options);
      if (!result.ok) throw new Error(result.error?.message ?? webT("forge.gitActionError"));
      const gitAction = result.value?.gitAction;
      if (!gitAction) throw new Error(webT("forge.invalidResponse", { operation: "git_run_action" }));
      if (input.action !== "commit") {
        if (input.threadId !== undefined) {
          threadCache.delete(scopedThreadCacheKey(input.threadId, machineNodeId));
        } else {
          const scopePrefix = `${machineNodeId ?? "local"}\u0000`;
          for (const cachedKey of [...threadCache.keys()]) {
            if (cachedKey.startsWith(scopePrefix)) threadCache.delete(cachedKey);
          }
        }
        if (gitAction.pr.summary) {
          prCache.delete(scopedPrCacheKey(pullRequestKey(summaryToRef(gitAction.pr.summary)), machineNodeId));
        }
      }
      clearCachedLiveGitStatus(client, normalizeWorkspaceKey(input.cwd, machineNodeId));
      notify();
      notifyWorkspaceMutation(input.cwd, machineNodeId);
      return gitAction;
    },
    supportsGitPull: () => gitPullSupported,
    supportsPrBaseSelection: () => prWriteMethods.has("git_create_pr_base"),
    supportsPrTemplates: () => prWriteMethods.has("git_create_pr_templates"),
    async getPrTemplates(input) {
      const remote = resolveScopeMachineNodeId(client, input).machineNodeId;
      if (!enabled || (!remote && (!prWriteMethods.has("git_create_pr_templates") || (input.targetParent && !prWriteMethods.has("git_create_pr_fork"))))) throw unavailableError();
      const request = { cwd: input.cwd, ...(input.threadId ? { threadId: input.threadId } : {}), prTemplatesBase: input.baseBranch ?? "", ...(input.targetParent ? { prTemplatesTargetParent: true } : {}) };
      const result = await client.gitStatus(request);
      if (!result.ok) throw new Error(result.error?.message ?? webT("forge.templatesUnavailable"));
      const status = result.value?.gitStatus;
      if (!status?.prTemplates) throw new Error(webT("forge.templatesUnavailable"));
      return status.prTemplates.map(([path, body]) => ({ path, body }));
    },
    supportsRepositoryParent: () => prWriteMethods.has("git_repository_parent"),
    supportsForkCreate: () => prWriteMethods.has("git_create_pr_fork"),
    async getRepositoryParent(input) {
      if (!enabled || (!resolveScopeMachineNodeId(client, input).machineNodeId && !prWriteMethods.has("git_repository_parent"))) throw unavailableError();
      const result = await client.gitStatus({ ...input, includeRepositoryParent: true });
      if (!result.ok) throw new Error(result.error?.message ?? webT("forge.forkParentUnavailable"));
      const parent = result.value?.gitStatus?.repositoryParent;
      if (!parent) throw new Error(webT("forge.forkParentUnavailable"));
      return { repository: parent[0], parent: parent[1], ...(result.value?.gitStatus?.repositoryParentRemote ? { parentRemote: result.value.gitStatus.repositoryParentRemote } : {}) };
    },
    async pullGit(input) {
      if (!enabled || !gitPullSupported) throw unavailableError();
      const { machineNodeId } = resolveScopeMachineNodeId(client, input);
      const result = await client.gitPull(input);
      if (!result.ok) throw new Error(result.error?.message ?? webT("forge.gitPullError"));
      if (!result.value?.gitPull) throw new Error(webT("forge.invalidResponse", { operation: "git_pull" }));
      threadCache.clear();
      prCache.clear();
      clearCachedLiveGitStatus(client, normalizeWorkspaceKey(input.cwd, machineNodeId));
      notify();
      notifyWorkspaceMutation(input.cwd, machineNodeId);
      return result.value.gitPull;
    },
    async getThreadPullRequest(input) {
      if (!enabled) return { pullRequest: null };
      const { machineNodeId } = resolveScopeMachineNodeId(client, input);
      const cacheKey = scopedThreadCacheKey(input.threadId, machineNodeId);
      const now = Date.now();
      const cached = threadCache.get(cacheKey);
      if (!input.refresh && cached && cached.expiresAt > now) {
        return cached.value;
      }
      const generation = threadGeneration.get(cacheKey) ?? 0;
      if (!threadGeneration.has(cacheKey)) threadGeneration.set(cacheKey, generation);
      const epoch = refreshEpoch;
      const flightKey = `thread_pull_request:${cacheKey}:g${generation}:e${epoch}:${input.refresh ? "1" : "0"}`;
      return coalesced(flightKey, async () => {
        const result = await client.threadPullRequest(input);
        if (!result.ok) {
          throw new Error(result.error?.message ?? webT("forge.threadPrLoadFailed"));
        }
        const rawStatus: ThreadPullRequestStatus = result.value?.threadPullRequest ?? {
          pullRequest: null,
        };
        const mergedList = resolveThreadPullRequests(rawStatus);
        const status: ThreadPullRequestStatus = {
          pullRequest: rawStatus.pullRequest ?? mergedList[0] ?? null,
          ...(rawStatus.detail !== undefined ? { detail: rawStatus.detail } : {}),
          ...(mergedList.length > 0 ? { pullRequests: mergedList } : {}),
        };
        if ((threadGeneration.get(cacheKey) ?? 0) !== generation || epoch !== refreshEpoch) return status;
        threadCache.set(cacheKey, {
          value: status,
          expiresAt: Date.now() + PR_CHECKS_CACHE_TTL_MS,
        });
        if (status.detail) {
          cachePrDetail(status.detail, cacheKey, machineNodeId);
        }
        return status;
      });
    },
    invalidateThreadPullRequest(input) {
      const { machineNodeId } = resolveScopeMachineNodeId(client, input);
      const cacheKey = scopedThreadCacheKey(input.threadId, machineNodeId);
      threadCache.delete(cacheKey);
      threadGeneration.set(cacheKey, (threadGeneration.get(cacheKey) ?? 0) + 1);
      notify();
    },
    async listPullRequests(input) {
      if (!enabled) throw unavailableError();
      const { machineNodeId } = resolveScopeMachineNodeId(client, input);
      if ((input.involvement === "assigned" || input.involvement === "mentions") && (machineNodeId !== undefined || !prWriteMethods.has("pull_request_list_involvement"))) throw unavailableError();
      // Host status describes the connected host, not an independently versioned peer.
      const { author, draft, review, checks, labels, ...base } = input;
      const forwardFilters = machineNodeId === undefined && prWriteMethods.has("pull_request_list_filters");
      const forwardAdvanced = machineNodeId === undefined && prWriteMethods.has("pull_request_list_advanced_filters_v2");
      const wireInput = { ...base, ...(forwardAdvanced && review !== undefined ? { review } : {}), ...(forwardAdvanced && checks !== undefined ? { checks } : {}), ...(forwardAdvanced && labels !== undefined ? { labels } : {}), ...(forwardFilters && author !== undefined ? { author } : {}),
        ...(forwardFilters && draft !== undefined ? { draft } : {}) };
      const cursor = wireInput.cursor;
      const key = JSON.stringify([machineNodeId ?? null, wireInput.threadId ?? null, wireInput.cwd, wireInput.host ?? null, wireInput.repository ?? null, wireInput.query ?? null,
        wireInput.author ?? null, wireInput.draft ?? null, wireInput.review ?? null, wireInput.checks ?? null, wireInput.labels ?? null, wireInput.state, wireInput.involvement, wireInput.limit, cursor ? [cursor.updatedBefore, cursor.delivered, cursor.seenAt ?? null, cursor.resumeAfter ?? null, cursor.scopeHash] : null]);
      return coalesced(`pull_request_list:${key}:e${refreshEpoch}`, async () => {
        const result = await client.pullRequestList(wireInput);
        if (!result.ok) throw Object.assign(new Error(result.error?.message ?? webT("pullRequest.loadFailed")), result.error);
        if (!result.value?.pullRequestList) throw new Error(webT("forge.invalidResponse", { operation: "pull_request_list" }));
        return result.value.pullRequestList;
      });
    },
    async searchPullRequests(input) {
      if (!enabled) throw unavailableError();
      const { machineNodeId } = resolveScopeMachineNodeId(client, input);
      const key = JSON.stringify([machineNodeId ?? null, input]);
      return coalesced(`pull_request_search:${key}:e${refreshEpoch}`, async () => {
        const result = await client.pullRequestSearch(input);
        if (!result.ok) throw Object.assign(new Error(result.error?.message ?? webT("pullRequest.loadFailed")), result.error);
        if (!result.value?.pullRequestSearch) throw new Error(webT("forge.invalidResponse", { operation: "pull_request_search" }));
        return result.value.pullRequestSearch;
      });
    },
    supportsPullRequestDiff: () => enabled && diffSupported,
    supportsPullRequestDiffFileContents: () => enabled && contentsSupported,
    async getPullRequestDiff(input) {
      if (!enabled || !diffSupported) throw unavailableError();
      const { machineNodeId } = resolveScopeMachineNodeId(client, input);
      const scope = scopedPrCacheKey(pullRequestKey(input.pullRequest), machineNodeId);
      // The merge hazard report goes only to this machine's host when it advertises it: a host older than the field
      // decodes the diff frame with closed fields and refuses the whole read, and another machine's host may be older.
      const mergeProof = input.mergeProof === true && machineNodeId === undefined && prWriteMethods.has("pull_request_diff_merge_proof");
      const key = JSON.stringify([scope, input.cwd, input.cursor ?? null, input.commit ?? null, input.path ?? null, mergeProof, input.revision?.baseSha ?? null, input.revision?.headSha ?? null]);
      if (!input.refresh) {
        const cached = readFreshLru(diffCache, key);
        if (cached !== undefined) return cached;
      }
      const generation = timelineGeneration.get(scope) ?? 0, epoch = diffEpoch;
      return coalesced(`pull_request_diff:${key}:${generation}:${epoch}:${input.refresh ? 1 : 0}`, async () => {
        const { refresh: _refresh, mergeProof: _mergeProof, ...request } = input;
        const result = await client.pullRequestDiff(mergeProof ? { ...request, mergeProof } : request);
        if (!result.ok) throw toForgeReadError(result.error, webT("pullRequestPanel.diffLoadFailed"));
        const value = result.value?.pullRequestDiff;
        if (!value) throw new Error(webT("forge.invalidResponse", { operation: "pull_request_diff" }));
        if (diffEpoch === epoch && (timelineGeneration.get(scope) ?? 0) === generation) writeLru(diffCache, key, value, 64);
        return value;
      });
    },
    async getPullRequestDiffFileContents(input) {
      if (!enabled || !contentsSupported) throw unavailableError();
      const { machineNodeId } = resolveScopeMachineNodeId(client, input);
      const scope = scopedPrCacheKey(pullRequestKey(input.pullRequest), machineNodeId);
      const key = JSON.stringify([scope, input.cwd, input.commit ?? null, input.changeType, input.oldPath, input.newPath, input.cacheRevision?.baseSha ?? null, input.cacheRevision?.headSha ?? null]);
      if (!input.refresh && (input.commit || input.cacheRevision)) {
        const cached = readFreshLru(contentsCache, key);
        if (cached !== undefined) return cached;
      }
      const generation = timelineGeneration.get(scope) ?? 0, epoch = diffEpoch;
      return coalesced(`pull_request_diff_file_contents:${key}:${generation}:${epoch}:${input.refresh ? 1 : 0}`, async () => {
        const { refresh: _refresh, cacheRevision: _cacheRevision, ...request } = input;
        const result = await client.pullRequestDiffFileContents(request);
        if (!result.ok) throw toForgeReadError(result.error, "Could not load pull request file contents.");
        const value = result.value?.pullRequestDiffFileContents;
        if (!value) throw new Error(webT("forge.invalidResponse", { operation: "pull_request_diff_file_contents" }));
        if ((input.commit || input.cacheRevision) && diffEpoch === epoch && (timelineGeneration.get(scope) ?? 0) === generation) writeLru(contentsCache, key, value, 256);
        return value;
      });
    },
    supportsPullRequestTimeline: () => enabled && timelineSupported,
    supportsPullRequestLabels: () => enabled && prWriteMethods.has("pull_request_label_candidates"),
    supportsPullRequestListFilters: () => enabled && prWriteMethods.has("pull_request_list_filters"),
    supportsPullRequestAdvancedListFilters: () => enabled && prWriteMethods.has("pull_request_list_advanced_filters_v2"),
    supportsPullRequestListInvolvement: () => enabled && prWriteMethods.has("pull_request_list_involvement"),
    async listPullRequestLabels(input) {
      if (!enabled || !prWriteMethods.has("pull_request_label_candidates")) return [];
      const { machineNodeId } = resolveScopeMachineNodeId(client, input);
      const key = scopedPrCacheKey(pullRequestKey(input.pullRequest), machineNodeId);
      const cached = readFreshLru(labelCache, key);
      if (cached !== undefined) return cached;
      const generation = timelineGeneration.get(key) ?? 0;
      const epoch = prWriteEpoch, moved = refreshEpoch;
      return coalesced(`pull_request_labels:${key}:${epoch}:${generation}:e${moved}`, async () => {
        const result = await client.pullRequestLabelCandidates({ ...input, input: {} });
        if (!result.ok || !result.value?.pullRequestLabelCandidates) return [];
        const applied = result.value.pullRequestLabelCandidates.candidates
          .filter((candidate) => candidate.isApplied)
          .map((candidate) => ({ name: candidate.name, color: candidate.color }));
        if (prWriteEpoch === epoch && moved === refreshEpoch && (timelineGeneration.get(key) ?? 0) === generation) {
          writeLru(labelCache, key, applied, 256);
        }
        return applied;
      });
    },
    supportsIssueGet: () => enabled && prWriteMethods.has("issue_get"),
    supportsIssueWrite: () => enabled && prWriteMethods.has("issue_write"),
    async issueWrite(input) { if (!enabled || !prWriteMethods.has("issue_write")) throw unavailableError(); return dispatchIssueWrite(client, input, toForgeReadError); },
    async getIssue(input) {
      if (!enabled || !prWriteMethods.has("issue_get")) throw unavailableError();
      const result = await client.issueGet(input);
      if (!result.ok) throw toForgeReadError(result.error, webT("pulls.unavailableDescription"));
      if (!result.value?.issue) throw new Error(webT("forge.invalidResponse", { operation: "issue_get" }));
      return result.value.issue;
    },
    supportsIssueComments: () => enabled && prWriteMethods.has("issue_comments"),
    async getIssueComments(input) {
      if (!enabled || !prWriteMethods.has("issue_comments")) throw unavailableError();
      const result = await client.issueComments(input);
      if (!result.ok) throw toForgeReadError(result.error, webT("pulls.unavailableDescription"));
      if (!result.value?.issueComments) throw new Error(webT("forge.invalidResponse", { operation: "issue_comments" }));
      return result.value.issueComments;
    },
    supportsIssueSearch: () => enabled && prWriteMethods.has("issue_search"),
    async searchIssues(input) {
      if (!enabled || !prWriteMethods.has("issue_search")) throw unavailableError();
      const result = await client.issueSearch(input);
      if (!result.ok) throw toForgeReadError(result.error, webT("pulls.unavailableDescription"));
      if (!result.value?.issueSearch) throw new Error(webT("forge.invalidResponse", { operation: "issue_search" }));
      return result.value.issueSearch;
    },
    supportsPullRequestWorkflowRuns: () => enabled && prWriteMethods.has("pull_request_workflow_runs"),
    supportsPullRequestDeployments: () => enabled && prWriteMethods.has("pull_request_deployments"),
    async getPullRequestDeployments(input) {
      if (!enabled || !prWriteMethods.has("pull_request_deployments")) throw unavailableError();
      const { refresh: _refresh, includeDetail: _includeDetail, ...request } = input;
      const result = await client.pullRequestDeployments(request);
      if (!result.ok) throw toForgeReadError(result.error, webT("pullRequestPanel.deploymentsError"));
      if (!result.value?.pullRequestDeployments) throw new Error("Invalid deployments response from host.");
      return result.value.pullRequestDeployments;
    },
    async getPullRequestWorkflowRuns(input) {
      if (!enabled || !prWriteMethods.has("pull_request_workflow_runs")) throw unavailableError();
      const { refresh: _refresh, includeDetail: _includeDetail, ...request } = input;
      const result = await client.pullRequestWorkflowRuns(request);
      if (!result.ok) throw toForgeReadError(result.error, "Could not load workflow runs.");
      if (!result.value?.pullRequestWorkflowRuns) throw new Error("Invalid workflow runs response from host.");
      return result.value.pullRequestWorkflowRuns;
    },
    async getPullRequestCheckLog(input) {
      if (!enabled) throw unavailableError();
      const { refresh: _refresh, includeDetail: _includeDetail, ...request } = input;
      const result = await client.pullRequestCheckLog(request);
      if (!result.ok) throw toForgeReadError(result.error, "Could not load check log.");
      const log = result.value?.pullRequestCheckLog;
      if (!log) throw new Error("Invalid check log response from host.");
      return log;
    },
    async getPullRequestViewedFiles(input) {
      if (!enabled || !prWriteMethods.has("pull_request_viewed_files")) throw unavailableError();
      const { refresh: _refresh, includeDetail: _includeDetail, ...request } = input;
      const result = await client.pullRequestViewedFiles(request);
      if (!result.ok) throw toForgeReadError(result.error, "Could not load viewed files.");
      const value = result.value?.pullRequestViewedFiles;
      if (!value) throw new Error(webT("forge.invalidResponse", { operation: "pull_request_viewed_files" }));
      return value;
    },
    async getPullRequestTimeline(input) {
      if (!enabled || !timelineSupported) throw unavailableError();
      const { machineNodeId } = resolveScopeMachineNodeId(client, input);
      const key = scopedPrCacheKey(pullRequestKey(input.pullRequest), machineNodeId);
      const cached = timelineCache.get(key);
      if (!input.refresh && cached && cached.expiresAt > Date.now()) return cached.value;
      const generation = timelineGeneration.get(key) ?? 0;
      const epoch = timelineEpoch;
      return coalesced(`pull_request_timeline:${key}:${epoch}:${generation}:${input.refresh ? 1 : 0}`, async () => {
        const { refresh: _refresh, includeDetail: _includeDetail, ...request } = input;
        const result = await client.pullRequestTimeline(request);
        if (!result.ok) throw toForgeReadError(result.error, "Could not load pull request timeline.");
        const activity = result.value?.pullRequestTimeline;
        if (!activity) throw new Error(webT("forge.invalidResponse", { operation: "pull_request_timeline" }));
        if (timelineEpoch === epoch && (timelineGeneration.get(key) ?? 0) === generation) {
          timelineCache.set(key, { value: activity, expiresAt: Date.now() + PR_DETAIL_CACHE_TTL_MS });
        }
        return activity;
      });
    },
    async getPullRequest(input) {
      if (!enabled) throw unavailableError();
      const { machineNodeId } = resolveScopeMachineNodeId(client, input);
      const key = scopedPrCacheKey(pullRequestKey(input.pullRequest), machineNodeId);
      const now = Date.now();
      const cached = prCache.get(key);
      if (!input.refresh && cached && cached.expiresAt > now &&
          (!input.includeDetail || cached.value.detail !== undefined)) {
        return cached.value;
      }
      const generation = timelineGeneration.get(key) ?? 0;
      const owed = owedRefreshes.take(key), refresh = input.refresh === true || owed, epoch = refreshEpoch;
      const flightKey = `pull_request_get:${key}:${generation}:e${epoch}:${input.includeDetail ? "1" : "0"}:${refresh ? "1" : "0"}`;
      return coalesced(flightKey, async () => {
        const result = await client.pullRequestGet(refresh ? { ...input, refresh: true } : input);
        if (!result.ok) {
          if (epoch === refreshEpoch && (timelineGeneration.get(key) ?? 0) === generation) {
            timelineGeneration.set(key, generation + 1);
            prCache.delete(key); threadCache.clear(); timelineCache.delete(key); labelCache.delete(key);
          }
          throw Object.assign(new Error(result.error?.message ?? webT("forge.prLoadFailed")), result.error);
        }
        const detail = result.value?.pullRequestDetail;
        const summary = result.value?.pullRequest ?? detail?.summary;
        if (!summary) {
          throw new Error(webT("forge.invalidResponse", { operation: "pull_request_get" }));
        }
        const answer: ForgePullRequestGetResult = {
          summary,
          ...(detail !== undefined ? { detail } : {}),
        };
        const ttl =
          summary.state === "merged" ? PR_MERGED_DETAIL_CACHE_TTL_MS : PR_DETAIL_CACHE_TTL_MS;
        if ((timelineGeneration.get(key) ?? 0) !== generation) throw new Error("Pull request changed while loading. Refresh and try again.");
        if (epoch !== refreshEpoch) return answer;
        prCache.set(key, { value: answer, expiresAt: Date.now() + ttl });
        updateCachedThreadsForSummary(summary, detail, undefined, machineNodeId);
        return answer;
      }).catch((error: unknown) => {
        // A later move already owes every key again: giving this one back would spend that read twice.
        if (owed && epoch === refreshEpoch) owedRefreshes.restore(key);
        throw error;
      });
    },
    subscribePullRequest(input, cb, onError) {
      if (!enabled) return () => {};
      const { machineNodeId } = resolveScopeMachineNodeId(client, input);
      return client.subscribePullRequest(
        input,
        (detail) => {
          const key = scopedPrCacheKey(pullRequestKey(summaryToRef(detail.summary)), machineNodeId);
          timelineCache.delete(key);
          labelCache.delete(key);
          diffCache.clear(); contentsCache.clear();
          timelineGeneration.set(key, (timelineGeneration.get(key) ?? 0) + 1);
          cachePrDetail(detail, undefined, machineNodeId);
          cb(detail);
          for (const listener of [...changeListeners]) listener(detail);
          notify(false);
        },
        (error) => {
          onError?.(new Error(error.message || error.code));
        },
      );
    },
    async listProviders(cwd, scope) {
      if (!enabled) return [];
      const result = await client.forgeProviders({
        ...(cwd ? { cwd } : {}),
        ...(scope?.threadId ? { threadId: scope.threadId } : {}),
        ...(scope?.machine ? { machine: scope.machine } : {}),
      });
      if (!result.ok) {
        throw new Error(result.error?.message ?? webT("forge.providersLoadFailed"));
      }
      const providers = result.value?.forgeProviders ?? [];
      actions.observePrProviders?.({ ...(cwd ? { cwd } : {}), ...(scope?.threadId ? { threadId: scope.threadId } : {}), ...(scope?.machine ? { machine: scope.machine } : {}) }, providers);
      return providers;
    },
  };
}

const DISABLED_PORT: ForgePort = {
  isEnabled: () => false,
  getVersion: () => 0,
  subscribe: () => () => {},
  getGitStatus: async () => { throw unavailableError(); },
  initGit: async () => { throw unavailableError(); },
  runGitAction: async () => { throw unavailableError(); },
  getThreadPullRequest: async () => ({ pullRequest: null }),
  getPullRequest: async () => { throw unavailableError(); },
  subscribePullRequest: () => () => {},
  listProviders: async () => [],
};

const hostPorts = new WeakMap<HostClient, ForgePort>();
const hostSubscribers = new WeakMap<HostClient, (onStoreChange: () => void) => () => void>();
let overridePort: ForgePort | null = null;
let overrideEpoch = 0;
const overrideListeners = new Set<() => void>();

/** Installs a custom ForgePort (for tests or preview harnesses); pass null to restore host binding. */
export function installForgePort(port: ForgePort | null): void {
  overridePort = port;
  overrideEpoch += 1;
  for (const listener of overrideListeners) listener();
}

function resolvePort(client: HostClient | null): ForgePort {
  if (overridePort !== null) return overridePort;
  if (client === null) return DISABLED_PORT;
  const existing = hostPorts.get(client);
  if (existing !== undefined) return existing;
  const created = createHostForgePort(client);
  hostPorts.set(client, created);
  return created;
}

/** Returns the shared ForgePort bound to `client` (or active test override) for cross-seam coalescing. */
export function getForgePort(client: HostClient | null): ForgePort {
  return resolvePort(client);
}

function subscribeToResolvedPort(client: HostClient | null, onStoreChange: () => void): () => void {
  let activeUnsub = resolvePort(client).subscribe(onStoreChange);
  const onOverride = () => {
    activeUnsub();
    activeUnsub = resolvePort(client).subscribe(onStoreChange);
    onStoreChange();
  };
  overrideListeners.add(onOverride);
  return () => {
    overrideListeners.delete(onOverride);
    activeUnsub();
  };
}

function subscribeNullClient(onStoreChange: () => void): () => void {
  return subscribeToResolvedPort(null, onStoreChange);
}

/** Stable per-client subscribe callback for useSyncExternalStore (avoids re-subscribing on every render). */
function subscriberForClient(client: HostClient | null): (onStoreChange: () => void) => () => void {
  if (client === null) return subscribeNullClient;
  const existing = hostSubscribers.get(client);
  if (existing !== undefined) return existing;
  const subscribe = (onStoreChange: () => void) => subscribeToResolvedPort(client, onStoreChange);
  hostSubscribers.set(client, subscribe);
  return subscribe;
}

const NO_FORGE_SUB = () => () => {}, FALSE_FORGE = () => false, NULL_FORGE = () => null;
/** Reactive boolean: true only when forge capability is advertised by the host (or installed override). */
export function useForgeCapability(client: HostClient | null, enabled = true): boolean {
  return useSyncExternalStore(enabled ? subscriberForClient(client) : NO_FORGE_SUB, enabled ? () => resolvePort(client).isEnabled() : FALSE_FORGE, FALSE_FORGE);
}
/** Reactive enabled ForgePort identity (ignores version bumps; updates on enabled flip or override swap). */
export function useEnabledForgePort(client: HostClient | null, enabled = true): ForgePort | null {
  return useSyncExternalStore(enabled ? subscriberForClient(client) : NO_FORGE_SUB, enabled ? () => { const p = resolvePort(client); return p.isEnabled() ? p : null; } : NULL_FORGE, NULL_FORGE);
}

/**
 * A port capability read during render. The port is one long-lived object whose answers change with the host's status;
 * React Compiler caches a call on it by the port's identity, so a compiled component would keep its first answer. This
 * reads it again on every render and on every port change.
 */
export function usePortSupport(port: ForgePort, read: (port: ForgePort) => boolean | undefined): boolean {
  return useSyncExternalStore(port.subscribe, () => read(port) === true, () => false);
}

/** Reactive ForgePort handle and monotonic versions (re-renders on capability or `pull_request_changed` updates);
 * `listVersion` skips pushes and falls back to `version` for ports without getListVersion. */
/** The port's write capabilities. The port keeps one identity while they change, but useForgePort's version moves on
 * every change, so a caller passes it and React Compiler caches this on (port, version). */
export function forgeCapabilities(port: ForgePort, _version: number) {
  return {
    prTemplates: port.supportsPrTemplates?.() === true,
    forkCreate: port.supportsForkCreate?.() === true,
    gitPull: port.supportsGitPull?.() === true,
    prBaseSelection: port.supportsPrBaseSelection?.() === true,
  };
}

export function useForgePort(client: HostClient | null): {
  readonly port: ForgePort;
  readonly enabled: boolean;
  readonly reconnecting: boolean;
  readonly known: boolean;
  readonly version: number;
  readonly listVersion: number;
} {
  const snapshot = useSyncExternalStore(
    subscriberForClient(client),
    () => {
      const port = resolvePort(client);
      return `${overrideEpoch}:${port.isEnabled() ? 1 : 0}:${port.getVersion()}:${port.getListVersion?.() ?? port.getVersion()}`;
    },
    () => "0:0:0:0",
  );
  const port = resolvePort(client);
  const [, , numericVersion = "0", numericListVersion = "0"] = snapshot.split(":");
  return { port, enabled: port.isEnabled(), reconnecting: port.isReconnecting?.() === true, known: port.isKnown?.() !== false, version: Number(numericVersion), listVersion: Number(numericListVersion) };
}
