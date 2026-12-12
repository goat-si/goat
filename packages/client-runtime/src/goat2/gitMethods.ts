import {
  GitCommandError,
  GitManagerError,
  ORCHESTRATION_V2_WS_METHODS,
  OrchestrationGetFullThreadDiffError,
  OrchestrationGetTurnDiffError,
  SourceControlProviderKind,
  WS_METHODS,
  type GitActionProgressEvent,
  type GitActionProgressPhase,
  type GitRunStackedActionInput,
  type GitRunStackedActionResult,
  type OrchestrationGetFullThreadDiffInput,
  type OrchestrationGetFullThreadDiffResult,
  type OrchestrationGetTurnDiffInput,
  type OrchestrationGetTurnDiffResult,
  type VcsBranchStatus,
  type VcsCreateRefInput,
  type VcsCreateRefResult,
  type VcsListRefsInput,
  type VcsListRefsResult,
  type VcsPullInput,
  type VcsPullResult,
  type VcsRefreshStatusResult,
  type VcsRemoveWorktreeInput,
  type VcsStatusInput,
  type VcsStatusLocalResult,
  type VcsStatusRemoteResult,
  type VcsStatusStreamEvent,
  type VcsStatusSubscriptionInput,
  type VcsSwitchRefInput,
  type VcsSwitchRefResult,
} from "@goat2/contracts";
import type {
  GitActionResult,
  GitStatusResult,
  MachineRef,
  PullRequestSummary,
} from "@goat2/contracts-rs";
import { normalizePullRequestState } from "@goat2/client";
import * as Cause from "effect/Cause";
import * as Duration from "effect/Duration";
import * as Effect from "effect/Effect";
import * as Option from "effect/Option";
import * as Queue from "effect/Queue";
import * as Stream from "effect/Stream";
import {
  Goat2CommandError,
  Goat2ReadError,
  Goat2ResultUnknownError,
  Goat2WireClosedError,
  Goat2WireError,
  type makeGoat2Wire,
} from "./wire.ts";
import { decodeRemoteMachineThreadId } from "./remoteThreadIdentity.ts";

type Wire = Effect.Success<ReturnType<typeof makeGoat2Wire>>;
type GitStatusListener = (status: GitStatusResult) => void;

const gitStatusListeners = new WeakMap<Wire, Map<string, Set<GitStatusListener>>>();

function addGitStatusListener(wire: Wire, cwd: string, listener: GitStatusListener): () => void {
  let byCwd = gitStatusListeners.get(wire);
  if (!byCwd) { byCwd = new Map(); gitStatusListeners.set(wire, byCwd); }
  let listeners = byCwd.get(cwd);
  if (!listeners) { listeners = new Set(); byCwd.set(cwd, listeners); }
  listeners.add(listener);
  return () => {
    const currentByCwd = gitStatusListeners.get(wire);
    const currentListeners = currentByCwd?.get(cwd);
    if (!currentListeners) return;
    currentListeners.delete(listener);
    if (currentListeners.size === 0) currentByCwd?.delete(cwd);
  };
}

function publishGitStatus(wire: Wire, cwd: string, status: GitStatusResult): void {
  const listeners = gitStatusListeners.get(wire)?.get(cwd);
  if (!listeners || listeners.size === 0) return;
  for (const listener of [...listeners]) listener(status);
}

function toStatusSnapshot(status: GitStatusResult, includeRemote: boolean): VcsStatusStreamEvent {
  const { local, remote } = splitGitStatus(status);
  return { _tag: "snapshot", local, remote: includeRemote ? remote : null };
}

function wireDetail(error: unknown, fallback: string): string {
  if (error instanceof Goat2CommandError) {
    if (error.code === "not_allowed" || error.code === "unsupported" || error.reason === "not_allowed" || error.reason === "not_available") {
      return error.message || "This operation is not supported on this connection";
    }
    return error.message || fallback;
  }
  if (error instanceof Goat2ReadError || error instanceof Goat2WireError) return error.message || fallback;
  if (error instanceof Goat2WireClosedError || error instanceof Goat2ResultUnknownError) return error.reason || fallback;
  return error instanceof Error && error.message.trim().length > 0 ? error.message : fallback;
}

function mapBranchStepStatus(
  status: GitActionResult["branch"]["status"],
): GitRunStackedActionResult["branch"]["status"] {
  return status === "created" ? "created" : "skipped_not_requested";
}

function mapCommitStepStatus(
  status: GitActionResult["commit"]["status"],
): GitRunStackedActionResult["commit"]["status"] {
  if (status === "created") return "created";
  if (status === "skipped_no_changes") return "skipped_no_changes";
  return "skipped_not_requested";
}

function mapPushStepStatus(
  status: GitActionResult["push"]["status"],
): GitRunStackedActionResult["push"]["status"] {
  if (status === "pushed") return "pushed";
  if (status === "skipped_up_to_date") return "skipped_up_to_date";
  return "skipped_not_requested";
}

function mapPrStepStatus(
  status: GitActionResult["pr"]["status"],
): GitRunStackedActionResult["pr"]["status"] {
  if (status === "created") return "created";
  if (status === "opened_existing") return "opened_existing";
  return "skipped_not_requested";
}

function splitGitStatus(status: GitStatusResult): {
  readonly local: VcsStatusLocalResult;
  readonly remote: VcsStatusRemoteResult;
} {
  const local: VcsStatusLocalResult = {
    isRepo: status.isRepo,
    ...(status.sourceControlProvider !== undefined
      ? {
          sourceControlProvider: {
            kind: SourceControlProviderKind.make(status.sourceControlProvider.kind),
            name: status.sourceControlProvider.name,
            baseUrl: status.sourceControlProvider.baseUrl,
          },
        }
      : {}),
    hasPrimaryRemote: status.hasPrimaryRemote,
    isDefaultRef: status.isDefaultRef,
    refName: status.refName,
    hasWorkingTreeChanges: status.hasWorkingTreeChanges,
    workingTree: {
      ...(status.workingTree.rootPath !== undefined ? { rootPath: status.workingTree.rootPath } : {}),
      files: status.workingTree.files.map((file) => ({
        path: file.path,
        insertions: file.insertions,
        deletions: file.deletions,
      })),
      insertions: status.workingTree.insertions,
      deletions: status.workingTree.deletions,
    },
    ...(status.branchChanges !== undefined ? { branchChanges: status.branchChanges } : {}),
  };
  const remote: VcsStatusRemoteResult = {
    hasUpstream: status.hasUpstream,
    aheadCount: status.aheadCount,
    behindCount: status.behindCount,
    aheadOfDefaultCount: status.aheadOfDefaultCount,
    pr: status.pr
      ? {
          number: status.pr.number,
          title: status.pr.title,
          url: status.pr.url,
          baseRef: status.pr.baseBranch,
          headRef: status.pr.headBranch,
          state: normalizePullRequestState(status.pr.state),
          isDraft: status.pr.isDraft,
          updatedAt: status.pr.updatedAt,
        }
      : null,
  };
  return { local, remote };
}

function phasesForAction(input: GitRunStackedActionInput): Array<GitActionProgressPhase> {
  const phases: Array<GitActionProgressPhase> = [];
  if (input.featureBranch) phases.push("branch");
  if (input.action === "commit" || input.action === "commit_push" || input.action === "commit_push_pr") {
    phases.push("commit");
  }
  if (input.action === "push" || input.action === "commit_push" || input.action === "commit_push_pr") {
    phases.push("push");
  }
  if (input.action === "create_pr" || input.action === "commit_push_pr") {
    phases.push("pr");
  }
  return phases;
}

function toStackedActionResult(result: GitActionResult): GitRunStackedActionResult {
  const prUrl = result.pr.url ?? result.pr.summary?.url;
  const prTitle = result.pr.title ?? result.pr.summary?.title;
  const title =
    result.pr.status === "created"
      ? "Pull request created"
      : result.pr.status === "opened_existing"
        ? "Pull request updated"
        : result.push.status === "pushed"
          ? "Changes pushed"
          : result.commit.status === "created"
            ? "Changes committed"
            : "Git action completed";
  return {
    action: result.action,
    branch: {
      status: mapBranchStepStatus(result.branch.status),
      ...(result.branch.name !== undefined ? { name: result.branch.name } : {}),
    },
    commit: {
      status: mapCommitStepStatus(result.commit.status),
      ...(result.commit.commitSha !== undefined ? { commitSha: result.commit.commitSha } : {}),
      ...(result.commit.subject !== undefined ? { subject: result.commit.subject } : {}),
    },
    push: {
      status: mapPushStepStatus(result.push.status),
      ...(result.push.branch !== undefined ? { branch: result.push.branch } : {}),
      ...(result.push.upstreamBranch !== undefined ? { upstreamBranch: result.push.upstreamBranch } : {}),
      ...(result.push.setUpstream !== undefined ? { setUpstream: result.push.setUpstream } : {}),
    },
    pr: {
      status: mapPrStepStatus(result.pr.status),
      ...(prUrl !== undefined ? { url: prUrl } : {}),
      ...(result.pr.number !== undefined ? { number: result.pr.number } : {}),
      ...(result.pr.baseBranch !== undefined ? { baseBranch: result.pr.baseBranch } : {}),
      ...(result.pr.headBranch !== undefined ? { headBranch: result.pr.headBranch } : {}),
      ...(prTitle !== undefined ? { title: prTitle } : {}),
    },
    toast: {
      title,
      ...(result.commit.subject ? { description: result.commit.subject } : {}),
      cta: prUrl ? { kind: "open_pr", label: "Open PR", url: prUrl } : { kind: "none" },
    },
  };
}

export function listGoat2VcsRefs(
  wire: Wire,
  // machine: a project of another machine of the paired host's fleet, before any thread runs there (New Thread on a
  // fleet machine). The host lists its refs through the peer (ui_list_refs); the phone socket allows list_refs.
  input: VcsListRefsInput & { readonly threadId?: string; readonly machine?: MachineRef },
): Effect.Effect<VcsListRefsResult, GitCommandError> {
  return wire
    .command({
      type: "list_refs",
      cwd: input.cwd,
      ...(input.threadId ? { threadId: input.threadId } : {}),
      ...(input.machine && !input.threadId ? { machine: input.machine } : {}),
      ...(input.query !== undefined ? { query: input.query } : {}),
      ...(input.cursor !== undefined ? { cursor: input.cursor } : {}),
      ...(input.includeMatchingRemoteRefs !== undefined
        ? { includeMatchingRemoteRefs: input.includeMatchingRemoteRefs }
        : {}),
      ...(input.refKind !== undefined ? { refKind: input.refKind } : {}),
      ...(input.refresh !== undefined ? { refresh: input.refresh } : {}),
      ...(input.limit !== undefined ? { limit: input.limit } : {}),
    })
    .pipe(
      Effect.flatMap((value) => {
        const refs = value?.listRefs;
        if (!refs) {
          return Effect.fail(
            new GitCommandError({
              operation: "list_refs",
              command: "git for-each-ref",
              cwd: input.cwd,
              detail: "Host did not return refs",
            }),
          );
        }
        return Effect.succeed<VcsListRefsResult>({
          ...(refs.isAtRepositoryRoot !== undefined ? { isAtRepositoryRoot: refs.isAtRepositoryRoot } : {}),
          refs: refs.refs.map((ref) => ({
            name: ref.name,
            ...(ref.isRemote !== undefined ? { isRemote: ref.isRemote } : {}),
            ...(ref.remoteName !== undefined ? { remoteName: ref.remoteName } : {}),
            ...(ref.upstreamRef !== undefined ? { upstreamRef: ref.upstreamRef } : {}),
            current: ref.current,
            isDefault: ref.isDefault,
            worktreePath: ref.worktreePath,
          })),
          isRepo: refs.isRepo,
          hasPrimaryRemote: refs.hasPrimaryRemote,
          nextCursor: refs.nextCursor,
          totalCount: refs.totalCount,
        });
      }),
      Effect.mapError((error) =>
        error instanceof GitCommandError
          ? error
          : new GitCommandError({
              operation: "list_refs",
              command: "git for-each-ref",
              cwd: input.cwd,
              detail: wireDetail(error, "Failed to list git refs"),
              cause: error,
            }),
      ),
    );
}

function readGitStatus(
  wire: Wire,
  cwd: string,
  includePr: boolean,
  threadId?: string,
  options?: { readonly includeBranchChanges?: boolean; readonly refreshUpstream?: boolean },
): Effect.Effect<GitStatusResult, GitManagerError> {
  const read = wire
    .command({
      type: "git_status",
      cwd,
      includePr,
      ...(threadId ? { threadId } : {}),
      ...(options?.includeBranchChanges ? { includeBranchChanges: true } : {}),
      ...(options?.refreshUpstream ? { refreshUpstream: true } : {}),
    })
    .pipe(
      Effect.flatMap((value) =>
        value?.gitStatus
          ? Effect.succeed(value.gitStatus)
          : Effect.fail(new GitManagerError({ operation: "git_status", cwd, detail: "Host did not return git status" })),
      ),
      Effect.mapError((error) =>
        error instanceof GitManagerError
          ? error
          : new GitManagerError({ operation: "git_status", cwd, detail: wireDetail(error, "Failed to read git status"), cause: error }),
      ),
    );
  const remote = threadId === undefined ? null : decodeRemoteMachineThreadId(threadId);
  if (remote === null) return read;
  // A thread on another machine is read there through the host: its read is bounded here, so the phone shows an error
  // with Retry instead of loading forever when that request is never answered (web: client.ts gitStatus).
  const seconds = Math.ceil(remoteGitStatusBound.ms / 1000);
  return read.pipe(
    Effect.timeoutOption(Duration.millis(remoteGitStatusBound.ms)),
    Effect.flatMap((answer) =>
      Option.isSome(answer)
        ? Effect.succeed(answer.value)
        : Effect.fail(new GitManagerError({ operation: "git_status", cwd, detail: `The machine running this thread did not answer in ${seconds} s.` })),
    ),
  );
}

/** How long a git_status of a thread on another machine may take (above the host's 30 s bound on a peer request,
 * DEFAULT_PEER_RPC_TIMEOUT in goat2-host-core remote_dispatch.rs:68). Tests shorten it. */
export const remoteGitStatusBound = { ms: 40_000 };

export function refreshGoat2VcsStatus(
  wire: Wire,
  input: VcsStatusInput & { readonly localOnly?: boolean; readonly threadId?: string },
): Effect.Effect<VcsRefreshStatusResult, GitManagerError> {
  const fetchRemote = input.localOnly !== true;
  const readEffect =
    fetchRemote && wire.vcsLiveStatus?.() === true
      ? wire
          .command({
            type: "vcs_refresh_upstream",
            cwd: input.cwd,
            includePr: true,
            includeBranchChanges: true,
            ...(input.threadId ? { threadId: input.threadId } : {}),
          })
          .pipe(
            Effect.flatMap((value) =>
              value?.gitStatus
                ? Effect.succeed(value.gitStatus)
                : Effect.fail(
                    new GitManagerError({
                      operation: "vcs_refresh_upstream",
                      cwd: input.cwd,
                      detail: "Host did not return git status",
                    }),
                  ),
            ),
            Effect.mapError((error) =>
              error instanceof GitManagerError
                ? error
                : new GitManagerError({
                    operation: "vcs_refresh_upstream",
                    cwd: input.cwd,
                    detail: wireDetail(error, "Failed to refresh upstream git status"),
                    cause: error,
                  }),
            ),
          )
      : readGitStatus(wire, input.cwd, fetchRemote, input.threadId, {
          includeBranchChanges: true,
          refreshUpstream: fetchRemote,
        });
  return readEffect.pipe(
    Effect.tap((status) =>
      Effect.sync(() => publishGitStatus(wire, JSON.stringify([input.cwd, input.threadId ?? null]), status)),
    ),
    Effect.map((status) => {
      const { local, remote } = splitGitStatus(status);
      return { ...local, ...remote };
    }),
  );
}

export function subscribeGoat2VcsStatus(
  wire: Wire,
  input: VcsStatusSubscriptionInput & { readonly threadId?: string },
): Stream.Stream<VcsStatusStreamEvent, GitManagerError> {
  const includeRemote = input.includeRemote !== false;
  if (wire.vcsLiveStatus?.() === true) {
    let sawInitial = false;
    return wire
      .subscribe({
        type: "subscribe_vcs_status",
        cwd: input.cwd,
        includePr: includeRemote,
        includeBranchChanges: true,
        ...(input.threadId ? { threadId: input.threadId } : {}),
      })
      .pipe(
        Stream.filter(
          (frame): frame is Extract<typeof frame, { readonly type: "vcs_status_changed" }> =>
            frame.type === "vcs_status_changed",
        ),
        Stream.flatMap((frame) => {
          publishGitStatus(wire, JSON.stringify([input.cwd, input.threadId ?? null]), frame.status);
          if (!sawInitial || frame.updateKind === "snapshot") {
            sawInitial = true;
            return Stream.fromIterable<VcsStatusStreamEvent>([toStatusSnapshot(frame.status, includeRemote)]);
          }
          const { local, remote } = splitGitStatus(frame.status);
          if (frame.updateKind === "remote") {
            return Stream.fromIterable<VcsStatusStreamEvent>(
              includeRemote
                ? [
                    { _tag: "remoteUpdated", remote },
                    { _tag: "localUpdated", local },
                  ]
                : [{ _tag: "localUpdated", local }],
            );
          }
          const events: Array<VcsStatusStreamEvent> = [{ _tag: "localUpdated", local }];
          if (includeRemote) {
            events.push({ _tag: "remoteUpdated", remote });
          }
          return Stream.fromIterable<VcsStatusStreamEvent>(events);
        }),
        Stream.mapError(
          (error) =>
            new GitManagerError({
              operation: "subscribe_vcs_status",
              cwd: input.cwd,
              detail: wireDetail(error, "Live VCS status subscription failed"),
              cause: error,
            }),
        ),
      );
  }
  return Stream.callback<VcsStatusStreamEvent, GitManagerError>(
    (queue) =>
      Effect.gen(function* () {
        const initial = yield* readGitStatus(wire, input.cwd, includeRemote, input.threadId, {
          includeBranchChanges: true,
        });
        Queue.offerUnsafe(queue, toStatusSnapshot(initial, includeRemote));
        const unregister = yield* Effect.acquireRelease(
          Effect.sync(() =>
            addGitStatusListener(wire, JSON.stringify([input.cwd, input.threadId ?? null]), (nextStatus) => {
              Queue.offerUnsafe(queue, toStatusSnapshot(nextStatus, includeRemote));
            }),
          ),
          (release) => Effect.sync(release),
        );
        yield* Effect.forkScoped(
          wire.closed.pipe(
            Effect.catch((error) =>
              Effect.sync(() => {
                unregister();
                Queue.failCauseUnsafe(
                  queue,
                  Cause.fail(
                    new GitManagerError({
                      operation: "subscribe_vcs_status",
                      cwd: input.cwd,
                      detail: wireDetail(error, "GOAT 2 wire closed"),
                      cause: error,
                    }),
                  ),
                );
              }),
            ),
          ),
        );
      }),
    { bufferSize: Infinity },
  );
}

export function subscribeGoat2VcsBranch(
  wire: Wire,
  input: VcsStatusInput & { readonly threadId?: string },
): Stream.Stream<VcsBranchStatus, GitManagerError> {
  if (wire.vcsLiveStatus?.() === true) {
    let lastKey: string | null = null;
    return wire
      .subscribe({
        type: "subscribe_vcs_branch",
        cwd: input.cwd,
        ...(input.threadId ? { threadId: input.threadId } : {}),
      })
      .pipe(
        Stream.filter(
          (frame): frame is Extract<typeof frame, { readonly type: "vcs_branch_changed" }> =>
            frame.type === "vcs_branch_changed",
        ),
        Stream.flatMap((frame) => {
          const key = `${frame.isRepo ? "1" : "0"}\u0000${frame.refName ?? ""}`;
          if (key === lastKey) return Stream.fromIterable<VcsBranchStatus>([]);
          lastKey = key;
          return Stream.fromIterable<VcsBranchStatus>([{ refName: frame.refName, isRepo: frame.isRepo }]);
        }),
        Stream.mapError(
          (error) =>
            new GitManagerError({
              operation: "subscribe_vcs_branch",
              cwd: input.cwd,
              detail: wireDetail(error, "Live VCS branch subscription failed"),
              cause: error,
            }),
        ),
      );
  }
  return Stream.callback<VcsBranchStatus, GitManagerError>(
    (queue) =>
      Effect.gen(function* () {
        const initial = yield* readGitStatus(wire, input.cwd, false, input.threadId);
        let lastRefName = initial.refName;
        let lastIsRepo = initial.isRepo;
        Queue.offerUnsafe(queue, { refName: lastRefName, isRepo: lastIsRepo });
        const unregister = yield* Effect.acquireRelease(
          Effect.sync(() =>
            addGitStatusListener(wire, JSON.stringify([input.cwd, input.threadId ?? null]), (nextStatus) => {
              if (nextStatus.refName === lastRefName && nextStatus.isRepo === lastIsRepo) {
                return;
              }
              lastRefName = nextStatus.refName;
              lastIsRepo = nextStatus.isRepo;
              Queue.offerUnsafe(queue, { refName: lastRefName, isRepo: lastIsRepo });
            }),
          ),
          (release) => Effect.sync(release),
        );
        yield* Effect.forkScoped(
          wire.closed.pipe(
            Effect.catch((error) =>
              Effect.sync(() => {
                unregister();
                Queue.failCauseUnsafe(
                  queue,
                  Cause.fail(
                    new GitManagerError({
                      operation: "subscribe_vcs_branch",
                      cwd: input.cwd,
                      detail: wireDetail(error, "GOAT 2 wire closed"),
                      cause: error,
                    }),
                  ),
                );
              }),
            ),
          ),
        );
      }),
    { bufferSize: Infinity },
  );
}

export function refreshGoat2VcsBranch(
  wire: Wire,
  input: VcsStatusInput & { readonly threadId?: string },
): Effect.Effect<void, GitManagerError> {
  return readGitStatus(wire, input.cwd, false, input.threadId).pipe(
    Effect.tap((status) => Effect.sync(() => publishGitStatus(wire, JSON.stringify([input.cwd, input.threadId ?? null]), status))),
    Effect.asVoid,
  );
}

export function runGoat2GitStackedAction(
  wire: Wire,
  input: GitRunStackedActionInput & {
    cwdOnlyIntent?: "local_draft";
    branchName?: string;
    prTitle?: string;
    prBody?: string;
    prBaseBranch?: string;
    prDraft?: boolean;
  },
): Stream.Stream<GitActionProgressEvent, GitManagerError> {
  return Stream.callback<GitActionProgressEvent, GitManagerError>(
    (queue) =>
      Effect.gen(function* () {
        Queue.offerUnsafe(queue, {
          actionId: input.actionId,
          cwd: input.cwd,
          action: input.action,
          kind: "action_started",
          phases: phasesForAction(input),
        });
        yield* Effect.forkScoped(
          wire
            .command(
              {
                type: "git_run_action",
                cwd: input.cwd,
                action: input.action,
                ...(input.commitMessage !== undefined ? { commitMessage: input.commitMessage } : {}),
                ...(input.featureBranch !== undefined ? { featureBranch: input.featureBranch } : {}),
                ...(input.branchName !== undefined ? { branchName: input.branchName } : {}),
                ...(input.prTitle !== undefined ? { prTitle: input.prTitle } : {}),
                ...(input.prBody !== undefined ? { prBody: input.prBody } : {}),
                ...(input.prBaseBranch !== undefined ? { prBaseBranch: input.prBaseBranch } : {}),
                ...(input.prDraft !== undefined ? { prDraft: input.prDraft } : {}),
                ...(input.filePaths !== undefined ? { filePaths: [...input.filePaths] } : {}),
                ...(input.threadId !== undefined ? { threadId: input.threadId } : {}),
                ...(input.cwdOnlyIntent !== undefined ? { cwdOnlyIntent: input.cwdOnlyIntent } : {}),
              },
              {
                clientRequestId: input.actionId,
                onProgress: (frame) => {
                  const ev = frame.event;
                  if (ev.kind === "action_started") return;
                  Queue.offerUnsafe(queue, {
                    actionId: input.actionId,
                    cwd: input.cwd,
                    action: input.action,
                    ...ev,
                  });
                },
              },
            )
            .pipe(
              Effect.flatMap((value) => {
                const result = value?.gitAction;
                if (!result) {
                  return Effect.fail(
                    new GitManagerError({
                      operation: input.action,
                      cwd: input.cwd,
                      detail: "Host did not return a git action result",
                    }),
                  );
                }
                return readGitStatus(wire, input.cwd, true, input.threadId).pipe(
                  Effect.tap((status) =>
                    Effect.sync(() =>
                      publishGitStatus(wire, JSON.stringify([input.cwd, input.threadId ?? null]), status),
                    ),
                  ),
                  Effect.ignore,
                  Effect.tap(() =>
                    Effect.sync(() => {
                      Queue.offerUnsafe(queue, {
                        actionId: input.actionId,
                        cwd: input.cwd,
                        action: input.action,
                        kind: "action_finished",
                        result: toStackedActionResult(result),
                      });
                      Queue.endUnsafe(queue);
                    }),
                  ),
                );
              }),
              Effect.catch((error) =>
                Effect.sync(() => {
                  Queue.failCauseUnsafe(
                    queue,
                    Cause.fail(
                      error instanceof GitManagerError
                        ? error
                        : new GitManagerError({
                            operation: input.action,
                            cwd: input.cwd,
                            detail: wireDetail(error, "Git action failed"),
                            cause: error,
                          }),
                    ),
                  );
                }),
              ),
            ),
        );
      }),
    { bufferSize: Infinity },
  );
}

function readThreadPatch(
  wire: Wire,
  input: {
    readonly threadId: string;
    readonly scope: "thread" | "turn";
    readonly runId?: string;
    readonly ignoreWhitespace?: boolean;
  },
) {
  return Effect.gen(function* () {
    const diffFrame = yield* wire.read({
      type: "vcs_diff",
      threadId: input.threadId,
      scope: input.scope,
      ...(input.runId !== undefined ? { runId: input.runId } : {}),
      ...(input.ignoreWhitespace !== undefined ? { ignoreWhitespace: input.ignoreWhitespace } : {}),
    });
    if (diffFrame.type !== "vcs_diff") return "";
    const { diff } = diffFrame;
    if (diff.files.length === 0 || !diff.from || !diff.to) return "";
    const patchFrame = yield* wire.read({
      type: "vcs_patch",
      threadId: input.threadId,
      from: diff.from,
      to: diff.to,
      paths: diff.files.map((file) => file.path),
      ...(input.ignoreWhitespace !== undefined ? { ignoreWhitespace: input.ignoreWhitespace } : {}),
    });
    return patchFrame.type === "vcs_patch" ? patchFrame.patch.patch : "";
  });
}

export function getGoat2FullThreadDiff(
  wire: Wire,
  input: OrchestrationGetFullThreadDiffInput,
): Effect.Effect<OrchestrationGetFullThreadDiffResult, OrchestrationGetFullThreadDiffError> {
  return readThreadPatch(wire, {
    threadId: input.threadId,
    scope: "thread",
    ...(input.ignoreWhitespace !== undefined ? { ignoreWhitespace: input.ignoreWhitespace } : {}),
  }).pipe(
    Effect.map((diff): OrchestrationGetFullThreadDiffResult => ({
      threadId: input.threadId,
      fromTurnCount: 0,
      toTurnCount: input.toTurnCount,
      diff,
    })),
    Effect.mapError(
      (error) =>
        new OrchestrationGetFullThreadDiffError({
          message: wireDetail(error, "Failed to read thread diff"),
          cause: error,
        }),
    ),
  );
}

export function getGoat2TurnDiff(
  wire: Wire,
  input: OrchestrationGetTurnDiffInput,
): Effect.Effect<OrchestrationGetTurnDiffResult, OrchestrationGetTurnDiffError> {
  return Effect.gen(function* () {
    const threadDiff = yield* wire.read({
      type: "vcs_diff",
      threadId: input.threadId,
      scope: "thread",
      ...(input.ignoreWhitespace !== undefined ? { ignoreWhitespace: input.ignoreWhitespace } : {}),
    });
    if (threadDiff.type !== "vcs_diff") {
      return {
        threadId: input.threadId,
        fromTurnCount: input.fromTurnCount,
        toTurnCount: input.toTurnCount,
        diff: "",
      };
    }
    const targetTurn = threadDiff.diff.turns.find((t) => t.turn === input.toTurnCount);
    const runId = targetTurn?.runId ?? undefined;
    const isSingleTurn = input.toTurnCount - input.fromTurnCount === 1;
    const scope: "thread" | "turn" =
      (isSingleTurn && runId !== undefined) || input.fromTurnCount > 0 ? "turn" : "thread";
    const diff = yield* readThreadPatch(wire, {
      threadId: input.threadId,
      scope,
      ...(scope === "turn" && runId !== undefined ? { runId } : {}),
      ...(input.ignoreWhitespace !== undefined ? { ignoreWhitespace: input.ignoreWhitespace } : {}),
    });
    return {
      threadId: input.threadId,
      fromTurnCount: input.fromTurnCount,
      toTurnCount: input.toTurnCount,
      diff,
    };
  }).pipe(
    Effect.mapError(
      (error) =>
        new OrchestrationGetTurnDiffError({
          message: wireDetail(error, "Failed to read turn diff"),
          cause: error,
        }),
    ),
  );
}

export function createGoat2VcsRef(
  wire: Wire,
  input: VcsCreateRefInput,
): Effect.Effect<VcsCreateRefResult, GitCommandError> {
  return wire
    .command({
      type: "git_create_branch",
      cwd: input.cwd,
      ...(input.threadId ? { threadId: input.threadId } : {}),
      branch: input.refName,
      ...(input.switchRef !== undefined ? { checkout: input.switchRef } : {}),
    })
    .pipe(
      Effect.flatMap((value) => {
        const refName = value?.gitCreateBranch?.branch ?? input.refName;
        return readGitStatus(wire, input.cwd, false, input.threadId).pipe(
          Effect.tap((status) => Effect.sync(() => publishGitStatus(wire, JSON.stringify([input.cwd, input.threadId ?? null]), status))),
          Effect.ignore,
          Effect.as<VcsCreateRefResult>({ refName }),
        );
      }),
      Effect.mapError(
        (error) =>
          new GitCommandError({
            operation: "create_branch",
            command: "git branch",
            cwd: input.cwd,
            detail: wireDetail(error, "Failed to create git branch"),
            cause: error,
          }),
      ),
    );
}

export function switchGoat2VcsRef(
  wire: Wire,
  input: VcsSwitchRefInput,
): Effect.Effect<VcsSwitchRefResult, GitCommandError> {
  return wire
    .command({
      type: "git_checkout_branch",
      cwd: input.cwd,
      ...(input.threadId ? { threadId: input.threadId } : {}),
      branch: input.refName,
    })
    .pipe(
      Effect.flatMap((value) => {
        const refName = value?.gitCheckoutBranch?.branch ?? input.refName;
        return readGitStatus(wire, input.cwd, false, input.threadId).pipe(
          Effect.tap((status) => Effect.sync(() => publishGitStatus(wire, JSON.stringify([input.cwd, input.threadId ?? null]), status))),
          Effect.ignore,
          Effect.as<VcsSwitchRefResult>({ refName }),
        );
      }),
      Effect.mapError(
        (error) =>
          new GitCommandError({
            operation: "checkout_branch",
            command: "git checkout",
            cwd: input.cwd,
            detail: wireDetail(error, "Failed to switch git branch"),
            cause: error,
          }),
      ),
    );
}

export function deleteGoat2GitBranch(
  wire: Wire,
  input: { readonly cwd: string; readonly branch: string; readonly force?: boolean; readonly threadId?: string },
): Effect.Effect<void, GitCommandError> {
  return wire
    .command({
      type: "git_delete_branch",
      cwd: input.cwd,
      branch: input.branch,
      ...(input.force !== undefined ? { force: input.force } : {}),
      ...(input.threadId !== undefined ? { threadId: input.threadId } : {}),
    })
    .pipe(
      Effect.asVoid,
      Effect.mapError(
        (error) =>
          new GitCommandError({
            operation: "delete_branch",
            command: "git branch -d",
            cwd: input.cwd,
            detail: wireDetail(error, "Failed to delete git branch"),
            cause: error,
          }),
      ),
    );
}

export function removeGoat2VcsWorktree(
  wire: Wire,
  input: VcsRemoveWorktreeInput,
): Effect.Effect<void, GitCommandError> {
  return wire
    .command({
      type: "remove_worktree",
      path: input.path,
      ...(input.force !== undefined ? { force: input.force } : {}),
    })
    .pipe(
      Effect.asVoid,
      Effect.mapError(
        (error) =>
          new GitCommandError({
            operation: "remove_worktree",
            command: "git worktree remove",
            cwd: input.cwd,
            detail: wireDetail(error, "Failed to remove worktree"),
            cause: error,
          }),
      ),
    );
}

/** A host must explicitly opt in; missing or malformed capability fails closed. */
export function hostSupportsGitPull(frame: Extract<import("./frames.ts").HostFrame, { type: "host_status" }>): boolean {
  return frame.gitPull === true;
}

function parseGitPullResult(value: unknown): VcsPullResult | null {
  if (typeof value !== "object" || value === null || !("gitPull" in value)) return null;
  const result = value.gitPull;
  if (
    typeof result !== "object" || result === null || !("status" in result) ||
    !("refName" in result) || !("upstreamRef" in result)
  ) return null;
  if (
    (result.status !== "pulled" && result.status !== "skipped_up_to_date") ||
    typeof result.refName !== "string" || /^[\t\n\v\f\r ]*$/.test(result.refName) ||
    (result.upstreamRef !== null &&
      (typeof result.upstreamRef !== "string" || /^[\t\n\v\f\r ]*$/.test(result.upstreamRef)))
  ) return null;
  return { status: result.status, refName: result.refName, upstreamRef: result.upstreamRef };
}

export function pullGoat2VcsBranch(
  wire: Wire,
  input: VcsPullInput & { readonly threadId?: string },
): Effect.Effect<VcsPullResult, GitCommandError> {
  return Effect.gen(function* () {
    const status = yield* wire.subscribe({ type: "subscribe_host_status" }).pipe(Stream.runHead);
    if (Option.isNone(status) || status.value.type !== "host_status" || !hostSupportsGitPull(status.value)) {
      return yield* Effect.fail(
        new Error("Branch is behind upstream. Pull or rebase in a terminal first."),
      );
    }
    // A remote thread's pull leaves with its own id and machine (wire scopeRemoteThreadCommand, git_pull OWNER).
    const value = yield* wire.command({ type: "git_pull", cwd: input.cwd, ...(input.threadId ? { threadId: input.threadId } : { cwdOnlyIntent: "project" as const }) });
    const result = parseGitPullResult(value);
    if (!result) return yield* Effect.fail(new Error("Invalid git pull response from host."));
    return result;
  }).pipe(
    Effect.mapError((error) => new GitCommandError({
      operation: "pull_current_branch",
      command: "git pull --ff-only",
      cwd: input.cwd,
      detail: wireDetail(error, "Failed to pull git branch"),
      cause: error,
    })),
  );
}

export const registerGoat2GitMethods = () => ({
  [WS_METHODS.vcsPull]: (wire: Wire, input: unknown) =>
    pullGoat2VcsBranch(wire, input as VcsPullInput),
  [WS_METHODS.vcsListRefs]: (wire: Wire, input: unknown) =>
    listGoat2VcsRefs(wire, input as VcsListRefsInput),
  [WS_METHODS.vcsCreateRef]: (wire: Wire, input: unknown) =>
    createGoat2VcsRef(wire, input as VcsCreateRefInput),
  [WS_METHODS.vcsSwitchRef]: (wire: Wire, input: unknown) =>
    switchGoat2VcsRef(wire, input as VcsSwitchRefInput),
  [WS_METHODS.vcsRemoveWorktree]: (wire: Wire, input: unknown) =>
    removeGoat2VcsWorktree(wire, input as VcsRemoveWorktreeInput),
  [WS_METHODS.vcsRefreshStatus]: (wire: Wire, input: unknown) =>
    refreshGoat2VcsStatus(wire, input as VcsStatusInput & { readonly localOnly?: boolean }),
  [WS_METHODS.subscribeVcsStatus]: (wire: Wire, input: unknown) =>
    subscribeGoat2VcsStatus(wire, input as VcsStatusSubscriptionInput),
  [WS_METHODS.subscribeVcsBranch]: (wire: Wire, input: unknown) =>
    subscribeGoat2VcsBranch(wire, input as VcsStatusInput),
  [WS_METHODS.vcsRefreshBranch]: (wire: Wire, input: unknown) =>
    refreshGoat2VcsBranch(wire, input as VcsStatusInput),
  [WS_METHODS.gitRunStackedAction]: (wire: Wire, input: unknown) =>
    runGoat2GitStackedAction(wire, input as GitRunStackedActionInput),
  [ORCHESTRATION_V2_WS_METHODS.getFullThreadDiff]: (wire: Wire, input: unknown) =>
    getGoat2FullThreadDiff(wire, input as OrchestrationGetFullThreadDiffInput),
  [ORCHESTRATION_V2_WS_METHODS.getTurnDiff]: (wire: Wire, input: unknown) =>
    getGoat2TurnDiff(wire, input as OrchestrationGetTurnDiffInput),
});
