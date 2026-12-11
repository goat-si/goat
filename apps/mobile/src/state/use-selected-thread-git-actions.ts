import { useAtomMount } from "@effect/atom-react";
import { useCallback, useMemo } from "react";

import { EnvironmentProject, EnvironmentThreadShell } from "@goat2/client-runtime/state/shell";
import type { AtomCommandResult } from "@goat2/client-runtime/state/runtime";
import { threadRuntimeHasInterruptibleRun } from "@goat2/client-runtime/state/thread-execution";
import {
  createVcsStatusRevalidationAtomFamily,
  type GitActionRequestInput,
  type VcsActionOperation,
  type VcsRef,
} from "@goat2/client-runtime/state/vcs";
import {
  AuthOrchestrationOperateScope,
  AuthSourceControlWriteScope,
  EnvironmentAuthorizationError,
  type GitRunStackedActionResult,
} from "@goat2/contracts";
import { dedupeRemoteBranchesWithLocalMatches, sanitizeFeatureBranchName } from "@goat2/shared/git";
import * as Cause from "effect/Cause";
import { AsyncResult } from "effect/reactivity";

import { useBranches } from "../state/queries";
import { threadEnvironment } from "../state/threads";
import { vcsActionManager, vcsEnvironment } from "../state/vcs";
import { uuidv4 } from "../lib/uuid";
import { appAtomRegistry } from "./atom-registry";
import { readEnvironmentScope, useEnvironmentIsGoat2Pen, useEnvironmentScope } from "./session";
import {
  environmentConnectedAtom,
  setPendingConnectionError,
} from "./use-remote-environment-registry";
import { useAtomCommand } from "./use-atom-command";
import { dismissThreadGitActionResult, showGitActionResult } from "./use-vcs-action-state";
import { useThreadSelection } from "./use-thread-selection";
import { useSelectedThreadWorktree } from "./use-selected-thread-worktree";

function refreshFailureMessage(cause: Cause.Cause<unknown>): string {
  const error = Cause.squash(cause);
  return error instanceof Error ? error.message : "Failed to refresh git status.";
}

const resultThread = (thread: EnvironmentThreadShell) => ({
  environmentId: thread.environmentId,
  threadId: thread.id,
});

/**
 * The server refuses to move a thread with a running turn to another worktree, so the phone checks first: a refused
 * move would leave the new folder and branch behind. The same rule as the web's isWorktreeChangeBlocked.
 */
function turnBlocksWorktreeMove(runtime: EnvironmentThreadShell["runtime"]) {
  return (
    runtime?.status === "running" ||
    runtime?.status === "waiting" ||
    threadRuntimeHasInterruptibleRun(runtime)
  );
}

const worktreeMoveBusy =
  "This thread has a turn running, and moving it to another worktree would end it. Wait for the turn to finish, or press Stop, then try again.";

// Selecting a thread or reconnecting its environment refreshes the checkout's
// status once, shared by every sheet that shows it.
const selectedThreadStatusRevalidation = createVcsStatusRevalidationAtomFamily({
  refreshStatus: vcsEnvironment.refreshStatus,
  connected: environmentConnectedAtom,
  onRefreshed: (result) =>
    setPendingConnectionError(
      AsyncResult.isFailure(result) ? refreshFailureMessage(result.cause) : null,
    ),
});

export function useSelectedThreadGitActions(options?: { readonly enabled?: boolean }) {
  const enabled = options?.enabled !== false;
  const updateThreadMetadata = useAtomCommand(threadEnvironment.updateMetadata, {
    reportFailure: false,
  });
  const readRefs = useAtomCommand(vcsEnvironment.readRefs, { reportFailure: false });
  const refreshStatus = useAtomCommand(vcsEnvironment.refreshStatus, { reportFailure: false });
  const switchRef = useAtomCommand(vcsEnvironment.switchRef, { reportFailure: false });
  const createRef = useAtomCommand(vcsEnvironment.createRef, { reportFailure: false });
  const createWorktree = useAtomCommand(vcsEnvironment.createWorktree, { reportFailure: false });
  const pull = useAtomCommand(vcsEnvironment.pull, { reportFailure: false });
  const { selectedThread, selectedThreadProject } = useThreadSelection();
  const canWriteSourceControl = useEnvironmentScope(
    selectedThread?.environmentId ?? null,
    AuthSourceControlWriteScope,
  );
  const canOperateThread = useEnvironmentScope(
    selectedThread?.environmentId ?? null,
    AuthOrchestrationOperateScope,
  );
  const isGoat2Pen = useEnvironmentIsGoat2Pen(selectedThread?.environmentId ?? null);
  const canChangeThreadBranch = canWriteSourceControl && (isGoat2Pen || canOperateThread);
  const canManageBranchRefs = canChangeThreadBranch;
  const canCreateWorktree = canWriteSourceControl && canOperateThread && !isGoat2Pen;
  const { selectedThreadCwd, selectedThreadWorktreePath } = useSelectedThreadWorktree();
  const runStackedAction = useAtomCommand(
    vcsActionManager.runStackedAction({
      environmentId: selectedThread?.environmentId ?? null,
      cwd: selectedThreadCwd,
    }),
    { reportFailure: false },
  );

  const selectedThreadGitRootCwd = selectedThread?.id?.startsWith("goat2-remote:")
    ? selectedThreadCwd
    : selectedThreadProject?.workspaceRoot ?? null;
  const branchEnvironmentId = selectedThread?.environmentId ?? null;
  const remoteThreadId = selectedThread?.id?.startsWith("goat2-remote:") ? selectedThread.id : null;
  const branchTarget = useMemo(
    () => ({
      environmentId: enabled ? branchEnvironmentId : null,
      cwd: enabled ? selectedThreadGitRootCwd : null,
      query: null,
      ...(remoteThreadId !== null ? { threadId: remoteThreadId } : {}),
    }),
    [enabled, branchEnvironmentId, remoteThreadId, selectedThreadGitRootCwd],
  );
  const branchState = useBranches(branchTarget);
  const updateThreadGitContext = useCallback(
    async (
      thread: NonNullable<typeof selectedThread>,
      nextState: {
        readonly branch?: string | null;
        readonly worktreePath?: string | null;
      },
    ) => {
      if (!readEnvironmentScope(thread.environmentId, AuthOrchestrationOperateScope)) {
        return AsyncResult.failure<never, EnvironmentAuthorizationError>(
          Cause.fail(
            new EnvironmentAuthorizationError({
              requiredScope: AuthOrchestrationOperateScope,
              message: "This connection cannot update the thread's branch.",
            }),
          ),
        );
      }
      return updateThreadMetadata({
        environmentId: thread.environmentId,
        input: {
          threadId: thread.id,
          ...(nextState.branch !== undefined ? { branch: nextState.branch } : {}),
          ...(nextState.worktreePath !== undefined ? { worktreePath: nextState.worktreePath } : {}),
        },
      });
    },
    [updateThreadMetadata],
  );

  const refreshSelectedThreadGitStatus = useCallback(
    async (options?: { readonly quiet?: boolean; readonly cwd?: string | null }) => {
      if (!selectedThread || !selectedThreadProject) {
        return null;
      }

      const cwd = options?.cwd ?? selectedThreadCwd;
      if (!cwd) {
        return null;
      }

      const target = { environmentId: selectedThread.environmentId, cwd };
      const execute = () =>
        refreshStatus({
          environmentId: selectedThread.environmentId,
          input: { cwd, ...(selectedThread.id?.startsWith("goat2-remote:") ? { threadId: selectedThread.id } : {}) },
        });
      const result = options?.quiet
        ? await execute()
        : await vcsActionManager.track(
            appAtomRegistry,
            target,
            {
              operation: "refresh_status",
              label: "Refreshing source control status",
            },
            execute,
          );
      if (AsyncResult.isFailure(result)) {
        setPendingConnectionError(refreshFailureMessage(result.cause));
        return null;
      }
      setPendingConnectionError(null);
      return result.value;
    },
    [refreshStatus, selectedThread, selectedThreadCwd, selectedThreadProject],
  );

  useAtomMount(
    selectedThreadStatusRevalidation(
      enabled && selectedThread && selectedThreadProject && selectedThreadCwd
        ? { environmentId: selectedThread.environmentId, cwd: selectedThreadCwd, ...(selectedThread.id?.startsWith("goat2-remote:") ? { threadId: selectedThread.id } : {}) }
        : null,
    ),
  );

  const runSelectedThreadGitMutation = useCallback(
    async <T, E>(
      operation: VcsActionOperation,
      label: string,
      execute: (input: {
        readonly thread: EnvironmentThreadShell;
        readonly project: EnvironmentProject;
        readonly cwd: string;
      }) => Promise<AtomCommandResult<T, E>>,
      options?: { readonly managedExternally?: boolean; readonly changesThreadBranch?: boolean },
    ): Promise<T | null> => {
      if (
        !selectedThread ||
        !selectedThreadProject ||
        !selectedThreadCwd ||
        !readEnvironmentScope(selectedThread.environmentId, AuthSourceControlWriteScope) ||
        (options?.changesThreadBranch === true &&
          !isGoat2Pen &&
          !readEnvironmentScope(selectedThread.environmentId, AuthOrchestrationOperateScope))
      ) {
        return null;
      }

      const target = {
        environmentId: selectedThread.environmentId,
        cwd: selectedThreadCwd,
      };
      setPendingConnectionError(null);
      // This thread's previous failure stays until dismissed or replaced; another thread's stays.
      dismissThreadGitActionResult(resultThread(selectedThread));
      const run = () =>
        execute({
          thread: selectedThread,
          project: selectedThreadProject,
          cwd: selectedThreadCwd,
        });
      const result =
        options?.managedExternally === true
          ? await run()
          : await vcsActionManager.track(appAtomRegistry, target, { operation, label }, run);
      if (AsyncResult.isFailure(result)) {
        const error = Cause.squash(result.cause);
        const message = error instanceof Error ? error.message : "Git action failed.";
        setPendingConnectionError(message);
        showGitActionResult(
          { type: "error", title: "Git action failed", description: message },
          resultThread(selectedThread),
        );
        return null;
      }
      return result.value;
    },
    [selectedThread, selectedThreadCwd, selectedThreadProject, isGoat2Pen],
  );

  const refreshSelectedThreadBranches =
    useCallback(async (): Promise<ReadonlyArray<VcsRef> | null> => {
      if (
        selectedThread === null ||
        branchTarget.environmentId === null ||
        branchTarget.cwd === null
      )
        return null;
      const result = await readRefs({
        environmentId: branchTarget.environmentId,
        input: { cwd: branchTarget.cwd, limit: 100, refresh: true, ...(branchTarget.threadId?.startsWith("goat2-remote:") ? { threadId: branchTarget.threadId } : {}) },
      });
      if (AsyncResult.isFailure(result)) {
        const error = Cause.squash(result.cause);
        const message = error instanceof Error ? error.message : "Failed to refresh branches.";
        setPendingConnectionError(message);
        showGitActionResult(
          { type: "error", title: "Git action failed", description: message },
          resultThread(selectedThread),
        );
        return null;
      }
      setPendingConnectionError(null);
      return dedupeRemoteBranchesWithLocalMatches(result.value.refs).filter(
        (branch) => !branch.isRemote,
      );
    }, [branchTarget, readRefs, selectedThread]);

  const syncSelectedThreadBranchState = useCallback(
    async (input: {
      readonly thread: EnvironmentThreadShell;
      readonly cwd: string;
      readonly nextThreadState?: {
        readonly branch?: string | null;
        readonly worktreePath?: string | null;
      };
    }): Promise<AtomCommandResult<void, unknown>> => {
      // Git already changed; refresh even if metadata updates fail so the sheet shows the current branch.
      const updateResult = input.nextThreadState && !isGoat2Pen
        ? await updateThreadGitContext(input.thread, input.nextThreadState)
        : AsyncResult.success(undefined);
      branchState.refresh();
      await refreshSelectedThreadGitStatus({ quiet: true, cwd: input.cwd });
      return AsyncResult.isFailure(updateResult)
        ? AsyncResult.failure(updateResult.cause)
        : AsyncResult.success(undefined);
    },
    [branchState, refreshSelectedThreadGitStatus, updateThreadGitContext, isGoat2Pen],
  );

  const onCheckoutSelectedThreadBranch = useCallback(
    async (branch: string) => {
      return runSelectedThreadGitMutation(
        "switch_ref",
        "Switching branch",
        async ({ thread, cwd }) => {
          const result = await switchRef({
            environmentId: thread.environmentId,
            input: { cwd, refName: branch, ...((isGoat2Pen || thread.id?.startsWith("goat2-remote:")) ? { threadId: thread.id } : {}) },
          });
          if (AsyncResult.isFailure(result)) {
            return result;
          }
          const syncResult = await syncSelectedThreadBranchState({
            thread,
            cwd,
            nextThreadState: {
              branch: result.value.refName ?? thread.branch,
              worktreePath: selectedThreadWorktreePath,
            },
          });
          return AsyncResult.isFailure(syncResult) ? AsyncResult.failure(syncResult.cause) : result;
        },
        { changesThreadBranch: true },
      );
    },
    [
      runSelectedThreadGitMutation,
      selectedThreadWorktreePath,
      syncSelectedThreadBranchState,
      switchRef,
      isGoat2Pen,
    ],
  );

  const onCreateSelectedThreadBranch = useCallback(
    async (branch: string) => {
      return runSelectedThreadGitMutation(
        "create_ref",
        "Creating branch",
        async ({ thread, cwd }) => {
          const result = await createRef({
            environmentId: thread.environmentId,
            input: { cwd, refName: branch, switchRef: true, ...((isGoat2Pen || thread.id?.startsWith("goat2-remote:")) ? { threadId: thread.id } : {}) },
          });
          if (AsyncResult.isFailure(result)) {
            return result;
          }
          const syncResult = await syncSelectedThreadBranchState({
            thread,
            cwd,
            nextThreadState: {
              branch: result.value.refName ?? thread.branch,
              worktreePath: selectedThreadWorktreePath,
            },
          });
          return AsyncResult.isFailure(syncResult) ? AsyncResult.failure(syncResult.cause) : result;
        },
        { changesThreadBranch: true },
      );
    },
    [
      runSelectedThreadGitMutation,
      selectedThreadWorktreePath,
      syncSelectedThreadBranchState,
      createRef,
      isGoat2Pen,
    ],
  );

  const onCreateSelectedThreadWorktree = useCallback(
    async (nextWorktree: { readonly baseBranch: string; readonly newBranch: string }) => {
      if (isGoat2Pen) return null;
      return runSelectedThreadGitMutation(
        "create_worktree",
        "Creating worktree",
        async ({ thread, project }) => {
          if (turnBlocksWorktreeMove(thread.runtime))
            return AsyncResult.failure<never, Error>(Cause.fail(new Error(worktreeMoveBusy)));
          const result = await createWorktree({
            environmentId: thread.environmentId,
            input: {
              cwd: project.workspaceRoot,
              refName: nextWorktree.baseBranch,
              newRefName: sanitizeFeatureBranchName(nextWorktree.newBranch),
              path: null,
            },
          });
          if (AsyncResult.isFailure(result)) {
            return result;
          }
          const syncResult = await syncSelectedThreadBranchState({
            thread,
            cwd: result.value.worktree.path,
            nextThreadState: {
              branch: result.value.worktree.refName,
              worktreePath: result.value.worktree.path,
            },
          });
          return AsyncResult.isFailure(syncResult) ? AsyncResult.failure(syncResult.cause) : result;
        },
        { changesThreadBranch: true },
      );
    },
    [createWorktree, isGoat2Pen, runSelectedThreadGitMutation, syncSelectedThreadBranchState],
  );

  const onPullSelectedThreadBranch = useCallback(async () => {
    await runSelectedThreadGitMutation(
      "pull",
      "Pulling latest changes",
      async ({ thread, cwd }) => {
        const result = await pull({
          environmentId: thread.environmentId,
          input: { cwd, ...(thread.id?.startsWith("goat2-remote:") ? { threadId: thread.id } : {}) },
        });
        if (AsyncResult.isFailure(result)) {
          return result;
        }
        await refreshSelectedThreadGitStatus({ quiet: true, cwd });
        showGitActionResult(
          {
            type: "success",
            title:
              result.value.status === "skipped_up_to_date"
                ? "Already up to date"
                : `Pulled latest on ${result.value.refName}`,
          },
          resultThread(thread),
        );
        return result;
      },
    );
  }, [pull, refreshSelectedThreadGitStatus, runSelectedThreadGitMutation]);

  const onRunSelectedThreadGitAction = useCallback(
    async (input: GitActionRequestInput): Promise<GitRunStackedActionResult | null> => {
      const actionId = uuidv4();
      return await runSelectedThreadGitMutation(
        "run_change_request",
        "Running source control action",
        async ({ thread, cwd }) => {
          const result = await runStackedAction({
            actionId,
            action: input.action,
            ...(input.commitMessage ? { commitMessage: input.commitMessage } : {}),
            ...(input.featureBranch ? { featureBranch: input.featureBranch } : {}),
            ...(input.filePaths?.length ? { filePaths: [...input.filePaths] } : {}),
            threadId: thread.id,
          });
          if (AsyncResult.isFailure(result)) {
            return result;
          }

          if (result.value.branch.status === "created" && result.value.branch.name) {
            const syncResult = await syncSelectedThreadBranchState({
              thread,
              cwd,
              nextThreadState: {
                branch: result.value.branch.name,
                worktreePath: selectedThreadWorktreePath,
              },
            });
            if (AsyncResult.isFailure(syncResult)) {
              return AsyncResult.failure(syncResult.cause);
            }
          } else {
            await refreshSelectedThreadGitStatus({ quiet: true, cwd });
          }
          showGitActionResult(
            {
              type: "success",
              title: result.value.toast.title,
              description: result.value.toast.description,
              prUrl:
                result.value.toast.cta.kind === "open_pr" ? result.value.toast.cta.url : undefined,
            },
            resultThread(thread),
          );
          return result;
        },
        { managedExternally: true, changesThreadBranch: input.featureBranch === true },
      );
    },
    [
      runStackedAction,
      refreshSelectedThreadGitStatus,
      runSelectedThreadGitMutation,
      selectedThreadWorktreePath,
      syncSelectedThreadBranchState,
    ],
  );

  return {
    canWriteSourceControl,
    canChangeThreadBranch,
    canManageBranchRefs,
    canCreateWorktree,
    refreshSelectedThreadGitStatus,
    refreshSelectedThreadBranches,
    onCheckoutSelectedThreadBranch,
    onCreateSelectedThreadBranch,
    onCreateSelectedThreadWorktree,
    onPullSelectedThreadBranch,
    onRunSelectedThreadGitAction,
  };
}
