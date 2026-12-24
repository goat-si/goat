import { GitCommandError } from "@goat2/contracts";
import * as Schema from "effect/Schema";
import { sourceControlClients } from "@goat2/client/runtime/sourceControlClients";
import { ThreadDetailsControl } from "./chat/ThreadDetailsControl";
import { ComposerContextLabel } from "./ComposerContextLabel";
import { useSupportsMultiplePullRequests } from "~/hooks/useSupportsMultiplePullRequests";
import { resolveThreadCurrentPullRequestLink } from "@goat2/client/runtime/threadPullRequests";
import { useRightPanelStore } from "../rightPanelStore";
import { scopeProjectRef, scopeThreadRef } from "@goat2/client/scoped-refs";
import {
  isAtomCommandInterrupted,
  squashAtomCommandFailure,
} from "~/lib/atomCommands.ts";
import {
  AuthOrchestrationOperateScope,
  AuthSourceControlWriteScope,
  type ContextMenuItem,
  type EnvironmentId,
  type VcsRef,
  type ThreadId,
} from "@goat2/contracts";
import { ChevronDownIcon, GitBranchIcon } from "~/components/solar";
import {
  useEffect,
  useEffectEvent,
  useImperativeHandle,
  useLayoutEffect,
  useOptimistic,
  useRef,
  useState,
  useTransition,
  type MouseEvent as ReactMouseEvent,
  type Ref,
} from "react";

import { useComposerDraftStore, useDraftWebT, type DraftId } from "../composerDraftStore";
import { writeTextToClipboard } from "../hooks/useCopyToClipboard";
import { readLocalApi } from "../localApi";
import { useOpenPrLink } from "../forge/openPullRequestLink";
import { useProjectClone } from "../state/projectClones";
import { usePaginatedBranches } from "../state/queries";
import { readThreadShell, useProject, useQuietThreadShell } from "../state/entities";
import { useEnvironmentQuery } from "../state/query";
import { readEnvironmentScope, useEnvironmentScope } from "~/state/session";
import { threadEnvironment } from "../state/threads";
import { useAtomCommand } from "../state/use-atom-command";
import { BranchPickerDeletableItem } from "../palette/branchDelete";
import { vcsEnvironment } from "../state/vcs";
import { cn } from "../lib/utils";
import { THREAD_DETAILS_PANEL_ICON_CLASS } from "./chat/threadDetailsPanelStyles";
import { ThreadDetailsPrRows } from "./chat/ThreadDetailsPrRows";
import { parsePullRequestReference } from "@goat2/client/runtime/pullRequestLinkInput";
import { getSourceControlPresentation } from "../sourceControlPresentation";
import { useComposerMenuProps } from "./chat/composerEventScope";
import {
  type BranchHold,
  changeRequestNoun,
  deriveLocalBranchNameFromRemoteRef,
  isBranchHoldCurrent,
  isWorktreeChangeBlocked,
  resolveBranchTriggerLabel,
  resolveBranchToolbarPrBranch,
  resolveBranchSelectionTarget,
  resolveDefaultWorktreeBaseBranch,
  shouldReuseSelectedWorktree,
  resolveBranchToolbarValue,
  resolveDraftEnvModeAfterBranchChange,
  resolveEffectiveEnvMode,
  sanitizeNewRefName,
  shouldIncludeBranchPickerItem,
} from "./BranchToolbar.logic";
import {
  ThreadPullRequestBadgeControl,
  prStatusIndicator,
  resolveDisplayedThreadPr,
  resolveThreadPullRequestBadge,
  useLinkedThreadPullRequest,
} from "./ThreadStatusIndicators";

import { ComboboxItem, ComboboxTrigger } from "./ui/combobox";
import { ComposerControl } from "./chat/ComposerControl";
import { MiddleTruncate } from "./ui/middle-truncate";
import { Tooltip, TooltipPopup, TooltipTrigger } from "./ui/tooltip";
import { BranchPicker } from "./BranchPicker";
import { stackedThreadToast, toastManager } from "./ui/toast";
import { noteDraftWorkspacePick } from "../lib/draftWorkspacePicks";
import "../i18n/groups/composerView.ts";

export interface BranchToolbarBranchSelectorHandle {
  open: () => void;
}

interface BranchToolbarBranchSelectorProps {
  forceNewWorktree?: boolean;
  ref?: Ref<BranchToolbarBranchSelectorHandle>;
  className?: string;
  displayMode?: "toolbar" | "panel";
  environmentId: EnvironmentId;
  threadId: ThreadId;
  draftId?: DraftId;
  envLocked: boolean;
  effectiveEnvModeOverride?: "local" | "worktree";
  activeThreadBranchOverride?: string | null;
  onActiveThreadBranchOverrideChange?: (refName: string | null) => void;
  startFromOrigin: boolean;
  onStartFromOriginChange: (startFromOrigin: boolean) => void;
  onCheckoutPullRequestRequest?: (reference: string) => void;
  onComposerFocusRequest?: () => void;
}

const isGitCommandError = Schema.is(GitCommandError);

function toBranchActionErrorMessage(error: unknown, t: ReturnType<typeof useDraftWebT>): string {
  if (isGitCommandError(error))
    return error.reason === undefined ? error.detail : `${error.detail} (${error.reason})`;
  return error instanceof Error ? error.message : t("branchDelete.genericError");
}

// Picker checkouts by environment and checkout: null while in flight, then the branch it landed
// on. Shared because a draft thread mounts two selectors on one checkout, and the switch's own
// settle reloads refs for both.
const pickerCheckouts = new Map<string, string | null>();
const pickerCheckoutKey = (environmentId: string, cwd: string) => `${environmentId}\u0000${cwd}`;

export function BranchToolbarBranchSelector({
  forceNewWorktree = false,
  ref,
  className,
  displayMode = "toolbar",
  environmentId,
  threadId,
  draftId,
  envLocked,
  effectiveEnvModeOverride,
  activeThreadBranchOverride,
  onActiveThreadBranchOverrideChange,
  startFromOrigin,
  onStartFromOriginChange,
  onCheckoutPullRequestRequest,
  onComposerFocusRequest,
}: BranchToolbarBranchSelectorProps) {
  const webT = useDraftWebT();
  const composerFloatingLayerProps = useComposerMenuProps();
  const canWriteSourceControl = useEnvironmentScope(environmentId, AuthSourceControlWriteScope);
  const canOperateThread = useEnvironmentScope(environmentId, AuthOrchestrationOperateScope);
  const stopThreadSession = useAtomCommand(threadEnvironment.stopSession, "thread session stop");
  const updateThreadMetadata = useAtomCommand(
    threadEnvironment.updateMetadata,
    "thread metadata update",
  );
  const updateEmptyThreadMetadata = useAtomCommand(threadEnvironment.updateMetadata, {
    reportFailure: false,
  });
  const switchRef = useAtomCommand(vcsEnvironment.switchRef, {
    reportFailure: false,
  });
  const readRefs = useAtomCommand(vcsEnvironment.readRefs, { reportFailure: false });
  const refreshLocalStatusForPicker = useAtomCommand(vcsEnvironment.refreshLocalStatusForPicker, {
    reportFailure: false,
  });
  const createRefMutation = useAtomCommand(vcsEnvironment.createRef, {
    reportFailure: false,
  });
  const threadRef = scopeThreadRef(environmentId, threadId);
  const serverThread = useQuietThreadShell(threadRef);
  const serverSession = serverThread?.runtime ?? null;
  const draftThread = useComposerDraftStore((store) =>
    draftId ? store.getDraftSession(draftId) : store.getDraftThreadByRef(threadRef),
  );
  const sshSelected = draftThread?.sshDestination != null;
  const setDraftThreadContext = useComposerDraftStore((store) => store.setDraftThreadContext);

  const activeProjectRef = serverThread
    ? scopeProjectRef(serverThread.environmentId, serverThread.projectId)
    : draftThread
      ? scopeProjectRef(draftThread.environmentId, draftThread.projectId)
      : null;
  const activeProject = useProject(activeProjectRef);

  const activeThreadId = serverThread?.id ?? (draftThread ? threadId : undefined);
  const activeThreadBranch =
    activeThreadBranchOverride !== undefined
      ? activeThreadBranchOverride
      : (serverThread?.branch ?? draftThread?.branch ?? null);
  const activeWorktreePath = forceNewWorktree
    ? null
    : serverThread
      ? serverThread.worktreePath
      : (draftThread?.worktreePath ?? null);
  const activeProjectCwd = activeProject?.workspaceRoot ?? null;
  const branchCwd = activeWorktreePath ?? activeProjectCwd;
  const hasServerThread = serverThread !== null;
  const canUpdateThreadBranch = !hasServerThread || canOperateThread;
  const canChangeThreadBranch = !sshSelected && canWriteSourceControl && canUpdateThreadBranch;
  const effectiveEnvMode =
    effectiveEnvModeOverride ??
    resolveEffectiveEnvMode({
      activeWorktreePath,
      hasServerThread,
      draftThreadEnvMode: draftThread?.envMode,
    });

  const readLatestThreadState = () =>
    readThreadShell(threadRef) ??
    serverThread ?? { runtime: null, worktreePath: activeWorktreePath };

  const setThreadBranch = (
    branch: string | null,
    worktreePath: string | null,
    automatic = false,
    onMetadataFailure?: () => void,
  ) => {
    if (sshSelected) return false;
    if (
      !activeThreadId ||
      !activeProject ||
      (hasServerThread && !readEnvironmentScope(environmentId, AuthOrchestrationOperateScope))
    )
      return false;
    const latest = readLatestThreadState();
    if (automatic && (latest.runtime || latest.worktreePath)) return false;
    if (
      isWorktreeChangeBlocked({
        runtime: latest.runtime,
        currentWorktreePath: latest.worktreePath,
        nextWorktreePath: worktreePath,
      })
    ) {
      toastManager.add(
        stackedThreadToast({ type: "warning", title: webT("composerView.stopTurnToSwitch") }),
      );
      return false;
    }
    if (latest.runtime && worktreePath !== latest.worktreePath) {
      void stopThreadSession({
        environmentId,
        input: { threadId: activeThreadId },
      });
    }
    if (hasServerThread) {
      void (automatic ? updateEmptyThreadMetadata : updateThreadMetadata)({
        environmentId,
        input: {
          threadId: activeThreadId,
          branch,
          worktreePath,
          ...(automatic ? { expectedEmpty: true } : {}),
        },
      }).then((result) => {
        if (result._tag !== "Success") onMetadataFailure?.();
      });
    }
    if (hasServerThread) {
      onActiveThreadBranchOverrideChange?.(branch);
      return true;
    }
    const nextDraftEnvMode = resolveDraftEnvModeAfterBranchChange({
      nextWorktreePath: worktreePath,
      currentWorktreePath: activeWorktreePath,
      effectiveEnvMode,
    });
    if (!automatic && draftId) noteDraftWorkspacePick(draftId);
    setDraftThreadContext(draftId ?? threadRef, {
      branch,
      worktreePath,
      envMode: nextDraftEnvMode,
      environmentSelection: automatic ? (draftThread?.environmentSelection ?? "auto") : "manual",
      projectRef: scopeProjectRef(environmentId, activeProject.id),
    });
    return true;
  };

  const [isBranchMenuOpen, setIsBranchMenuOpen] = useState(false);
  const [branchQuery, setBranchQuery] = useState("");

  const branchStatusQuery = useEnvironmentQuery(
    branchCwd === null
      ? null
      : vcsEnvironment.status({
          environmentId,
          input: { cwd: branchCwd },
        }),
  );
  const projectStatusQuery = useEnvironmentQuery(
    activeProjectCwd === null
      ? null
      : vcsEnvironment.status({ environmentId, input: { cwd: activeProjectCwd } }),
  );
  const activeProjectCheckoutRoot = projectStatusQuery.data?.workingTree?.rootPath;
  const trimmedBranchQuery = branchQuery.trim();
  const branchRefState = usePaginatedBranches({
    environmentId,
    cwd: branchCwd,
    // Substring search needs sanitized names to detect new-branch collisions; refs cannot contain ASCII
    // spaces.
    query: sanitizeNewRefName(trimmedBranchQuery),
  });
  const refs = branchRefState.refs;
  const branchByName = new Map(refs.map((refName) => [refName.name, refName] as const));
  const normalizedBranchQuery = trimmedBranchQuery.toLowerCase();
  const prReference = parsePullRequestReference(
    trimmedBranchQuery,
    branchStatusQuery.data?.sourceControlProvider,
  );
  const isSelectingWorktreeBase =
    effectiveEnvMode === "worktree" && (!envLocked || !!draftId) && !activeWorktreePath;
  const draftWriteBlocked = !!draftId && effectiveEnvMode === "worktree" && !activeWorktreePath;
  const isWorktreeChangeBlockedForRef = (refName: VcsRef) =>
    activeProjectCwd !== null &&
    isWorktreeChangeBlocked({
      runtime: serverSession,
      currentWorktreePath: serverThread ? serverThread.worktreePath : activeWorktreePath,
      nextWorktreePath: isSelectingWorktreeBase
        ? null
        : resolveBranchSelectionTarget({
            activeProjectCwd,
            activeProjectCheckoutRoot,
            activeWorktreePath,
            refName,
          }).nextWorktreePath,
    });
  const checkoutPullRequestItemValue =
    canChangeThreadBranch && !draftWriteBlocked && prReference && onCheckoutPullRequestRequest
      ? `__checkout_pull_request__:${prReference}`
      : null;
  const canCreateBranch =
    canChangeThreadBranch && !isSelectingWorktreeBase && trimmedBranchQuery.length > 0;
  const newRefName = sanitizeNewRefName(trimmedBranchQuery);
  const hasExactBranchMatch = branchByName.has(newRefName);
  const createBranchItemValue = canCreateBranch
    ? `__create_new_branch__:${trimmedBranchQuery}`
    : null;
  const pickerCreateBranchItemValue = hasExactBranchMatch ? null : createBranchItemValue;
  const branchPickerItems = [
    ...(checkoutPullRequestItemValue ? [checkoutPullRequestItemValue] : []),
    ...refs.map((refName) => refName.name),
    ...(pickerCreateBranchItemValue ? [pickerCreateBranchItemValue] : []),
  ];
  const filteredBranchPickerItems =
    normalizedBranchQuery.length === 0
      ? branchPickerItems
      : branchPickerItems.filter((itemValue) =>
          shouldIncludeBranchPickerItem({
            itemValue,
            normalizedQuery: normalizedBranchQuery,
            createBranchItemValue: pickerCreateBranchItemValue,
            checkoutPullRequestItemValue,
          }),
        );
  const hasNextPage =
    branchRefState.data?.nextCursor !== null && branchRefState.data?.nextCursor !== undefined;
  const isFetchingNextPage = branchRefState.isFetchingNextPage;
  const isInitialBranchesLoadPending = branchRefState.isPending && branchRefState.data === null;
  const currentGitBranch =
    branchStatusQuery.data?.refName ?? refs.find((refName) => refName.current)?.name ?? null;
  const sourceControlPresentation = getSourceControlPresentation(
    branchStatusQuery.data?.sourceControlProvider,
  );
  const SourceControlIcon = sourceControlPresentation.Icon;
  const canonicalActiveBranch = resolveBranchToolbarValue({
    envMode: effectiveEnvMode,
    activeWorktreePath,
    activeThreadBranch,
    // A new draft's base is seeded from listed refs below; until then, do not display an unsent checkout branch.
    currentGitBranch: draftId && effectiveEnvMode === "worktree" && !activeWorktreePath ? null : currentGitBranch,
  });
  const [branchHold, setBranchHold] = useState<BranchHold | null>(null);
  const branchHoldCurrent =
    branchHold !== null &&
    isBranchHoldCurrent(branchHold, {
      canonicalBranch: canonicalActiveBranch,
      environmentId,
      cwd: branchCwd,
    });
  if (branchHold !== null && !branchHoldCurrent) setBranchHold(null);
  const [resolvedActiveBranch, setOptimisticBranch] = useOptimistic(
    branchHoldCurrent ? branchHold.branch : canonicalActiveBranch,
    (_currentBranch: string | null, optimisticBranch: string | null) => optimisticBranch,
  );
  const listedActiveBranch =
    resolvedActiveBranch === null ? null : (branchByName.get(resolvedActiveBranch) ?? null);
  const activeBranchRefQuery = useEnvironmentQuery(
    branchCwd !== null && resolvedActiveBranch !== null
      ? vcsEnvironment.listRefs({
          environmentId,
          input: {
            cwd: branchCwd,
            query: resolvedActiveBranch,
            limit: 10,
          },
        })
      : null,
  );
  const queriedActiveBranch = activeBranchRefQuery.data?.refs.find(
    (refName) => refName.name === resolvedActiveBranch,
  );
  const resolvedActiveBranchIsRemote =
    listedActiveBranch !== null
      ? listedActiveBranch.isRemote === true
      : queriedActiveBranch
        ? queriedActiveBranch.isRemote === true
        : null;
  const [isBranchActionPending, startBranchActionTransition] = useTransition();
  const selectionId = useRef(0);
  const selectionContext = useRef("");
  const contextKey = JSON.stringify([
    environmentId,
    threadId,
    draftId,
    activeProjectCwd,
    branchCwd,
  ]);
  // oxlint-disable-next-line goat/react-effect-budget -- cancel pending ref reads when the selection context changes.
  useLayoutEffect(() => {
    selectionContext.current = contextKey;
    return () => {
      selectionId.current++;
      selectionContext.current = "";
    };
  }, [contextKey]);
  const totalBranchCount = branchRefState.data?.totalCount ?? 0;
  const branchStatusText = isInitialBranchesLoadPending
    ? webT("composerView.loadingRefs")
    : isFetchingNextPage
      ? webT("composerView.loadingMoreRefs")
      : hasNextPage
        ? webT("composerView.showingRefs", { shown: refs.length, total: totalBranchCount })
        : null;

  const copyBranchName = (branchName: string) => {
    void writeTextToClipboard(branchName, "branch name").then(
      (didCopy) => {
        if (!didCopy) return;
        toastManager.add({
          type: "success",
          title: webT("pullRequest.branchCopied"),
          description: branchName,
        });
      },
      (error: unknown) => {
        toastManager.add(
          stackedThreadToast({
            type: "error",
            title: webT("composerView.copyBranchFailed"),
            description: toBranchActionErrorMessage(error, webT),
          }),
        );
      },
    );
  };

  const handleBranchContextMenu = (event: ReactMouseEvent, branchName: string | null) => {
    if (!branchName) return;
    const api = readLocalApi();
    if (!api) return;
    event.preventDefault();
    event.stopPropagation();
    const items: ContextMenuItem<"copy-branch-name">[] = [
      { id: "copy-branch-name", label: webT("composerView.copyBranchName"), icon: "copy" },
    ];
    void api.contextMenu.show(items, { x: event.clientX, y: event.clientY }).then((action) => {
      if (action === "copy-branch-name") copyBranchName(branchName);
    });
  };

  const runBranchAction = (action: () => Promise<void>) => {
    if (sshSelected) return;
    if (
      !readEnvironmentScope(environmentId, AuthSourceControlWriteScope) ||
      (hasServerThread && !readEnvironmentScope(environmentId, AuthOrchestrationOperateScope))
    ) {
      toastManager.add(
        stackedThreadToast({
          type: "error",
          title: webT("composerView.actionUnavailable"),
          description: webT("composerView.branchScopeMissing"),
        }),
      );
      return;
    }
    startBranchActionTransition(async () => {
      await action();
      branchRefState.refresh();
    });
  };

  const selectBranch = async (listedRef: VcsRef) => {
    if (sshSelected) return;
    if (!canUpdateThreadBranch || !branchCwd || !activeProjectCwd || isBranchActionPending) return;

    const id = ++selectionId.current;
    const context = selectionContext.current;
    let latest = readLatestThreadState();
    if (isSelectingWorktreeBase) {
      if (latest.worktreePath) return;
      setThreadBranch(listedRef.name, null);
      setIsBranchMenuOpen(false);
      onComposerFocusRequest?.();
      return;
    }
    if (draftWriteBlocked) return;
    setIsBranchMenuOpen(false);
    onComposerFocusRequest?.();
    let refName = listedRef;
    if (listedRef.worktreePath) {
      const result = await readRefs({
        environmentId,
        input: { cwd: listedRef.worktreePath, query: listedRef.name, refKind: "local", limit: 1 },
      });
      if (id !== selectionId.current || context !== selectionContext.current) return;
      const confirmed =
        result._tag === "Success" &&
        result.value.refs.some(
          (ref) => ref.name === listedRef.name && !ref.isRemote && ref.current,
        );
      if (!confirmed) refName = { ...listedRef, worktreePath: null };
      latest = readLatestThreadState();
    }
    const selectionTarget = resolveBranchSelectionTarget({
      activeProjectCwd,
      activeProjectCheckoutRoot,
      activeWorktreePath: latest.worktreePath,
      refName,
    });

    if (
      isWorktreeChangeBlocked({
        runtime: latest.runtime,
        currentWorktreePath: latest.worktreePath,
        nextWorktreePath: selectionTarget.nextWorktreePath,
      })
    ) {
      toastManager.add(stackedThreadToast({ type: "warning", title: webT("composerView.stopTurnToSwitch") }));
      return;
    }

    if (shouldReuseSelectedWorktree(selectionTarget, canWriteSourceControl)) {
      let hold: BranchHold | null = null;
      const applied = setThreadBranch(refName.name, selectionTarget.nextWorktreePath, false, () => {
        setBranchHold((current) => (current === hold ? null : current));
        toastManager.add(stackedThreadToast({ type: "error", title: webT("composerView.switchWorktreeFailed") }));
      });
      if (applied && branchCwd) {
        hold = { branch: refName.name, environmentId,
          checkouts: [{ cwd: branchCwd, replaces: canonicalActiveBranch },
            { cwd: selectionTarget.checkoutCwd, replaces: projectStatusQuery.data?.refName ?? null }] };
        setBranchHold(hold);
      }
      return;
    }

    const selectedBranchName = refName.isRemote
      ? deriveLocalBranchNameFromRemoteRef(refName.name)
      : refName.name;

    runBranchAction(async () => {
      const previousBranch = resolvedActiveBranch;
      setOptimisticBranch(selectedBranchName);
      const checkoutKey = pickerCheckoutKey(environmentId, selectionTarget.checkoutCwd);
      pickerCheckouts.set(checkoutKey, null);
      const checkoutResult = await switchRef({
        environmentId,
        input: {
          cwd: selectionTarget.checkoutCwd,
          refName: refName.name,
          ...(serverThread ? { threadId: serverThread.id } : draftId ? { cwdOnlyIntent: "local_draft" as const } : {}),
        },
      });
      if (checkoutResult._tag === "Success") {
        const nextBranchName = refName.isRemote
          ? (checkoutResult.value.refName ?? selectedBranchName)
          : selectedBranchName;
        pickerCheckouts.set(checkoutKey, nextBranchName);
        const movesCheckout = selectionTarget.checkoutCwd !== branchCwd;
        let hold: BranchHold | null = null;
        const applied = setThreadBranch(
          nextBranchName,
          selectionTarget.nextWorktreePath,
          false,
          // A failed move leaves the thread in its old checkout, which never had the new branch.
          movesCheckout
            ? () => setBranchHold((current) => (current === hold ? null : current))
            : undefined,
        );
        if (applied) {
          hold = {
            branch: nextBranchName,
            environmentId,
            // The thread keeps its old checkout until the metadata update moves it to the new one.
            checkouts: [
              { cwd: branchCwd, replaces: canonicalActiveBranch },
              ...(movesCheckout
                ? [
                    {
                      cwd: selectionTarget.checkoutCwd,
                      replaces: projectStatusQuery.data?.refName ?? null,
                    },
                  ]
                : []),
            ],
          };
          setBranchHold(hold);
        }
        setOptimisticBranch(applied ? nextBranchName : previousBranch);
        return;
      }
      pickerCheckouts.delete(checkoutKey);
      setOptimisticBranch(previousBranch);
      if (!isAtomCommandInterrupted(checkoutResult)) {
        toastManager.add(
          stackedThreadToast({
            type: "error",
            title: webT("composerView.switchRefFailed"),
            description: toBranchActionErrorMessage(squashAtomCommandFailure(checkoutResult), webT),
          }),
        );
      }
    });
  };

  const createRef = (rawName: string) => {
    if (!canChangeThreadBranch || draftWriteBlocked) return;
    const name = sanitizeNewRefName(rawName);
    if (!branchCwd || !name || isBranchActionPending) return;
    selectionId.current++;

    setIsBranchMenuOpen(false);
    onComposerFocusRequest?.();

    runBranchAction(async () => {
      const previousBranch = resolvedActiveBranch;
      setOptimisticBranch(name);
      const checkoutKey = pickerCheckoutKey(environmentId, branchCwd);
      pickerCheckouts.set(checkoutKey, null);
      const createBranchResult = await createRefMutation({
        environmentId,
        input: {
          cwd: branchCwd,
          refName: name,
          switchRef: true,
          ...(serverThread ? { threadId: serverThread.id } : draftId ? { cwdOnlyIntent: "local_draft" as const } : {}),
        },
      });
      if (createBranchResult._tag === "Success") {
        const nextBranchName = createBranchResult.value.refName;
        pickerCheckouts.set(checkoutKey, nextBranchName);
        const applied = setThreadBranch(nextBranchName, activeWorktreePath);
        if (applied) {
          setBranchHold({
            branch: nextBranchName,
            environmentId,
            checkouts: [{ cwd: branchCwd, replaces: canonicalActiveBranch }],
          });
        }
        setOptimisticBranch(applied ? nextBranchName : previousBranch);
        return;
      }
      pickerCheckouts.delete(checkoutKey);
      setOptimisticBranch(previousBranch);
      if (!isAtomCommandInterrupted(createBranchResult)) {
        toastManager.add(
          stackedThreadToast({
            type: "error",
            title: webT("composerView.createRefFailed"),
            description: toBranchActionErrorMessage(squashAtomCommandFailure(createBranchResult), webT),
          }),
        );
      }
    });
  };

  const worktreeBaseBranchCandidate = isInitialBranchesLoadPending
    ? null
    : resolveDefaultWorktreeBaseBranch(refs);
  const cloneDone = useProjectClone(activeProjectRef)?.phase === "done";
  const statusBranch = branchStatusQuery.data?.refName ?? null;
  const refreshStaleRefs = useEffectEvent(
    (cwd: string | null, environment: EnvironmentId, cloneDone: boolean, branch: string | null) => {
      if (
        cwd === null ||
        (!cloneDone && (branch === null || branchByName.get(branch)?.current === true))
      )
        return;
      if (!cloneDone && cwd !== null && branch !== null) {
        const checkoutKey = pickerCheckoutKey(environment, cwd);
        if (pickerCheckouts.has(checkoutKey)) {
          const pickerBranch = pickerCheckouts.get(checkoutKey);
          if (pickerBranch === null || pickerBranch === branch) return;
          pickerCheckouts.delete(checkoutKey);
        }
      }
      void refreshLocalStatusForPicker({
        environmentId: environment,
        input: { cwd, localOnly: true },
      });
    },
  );
  // oxlint-disable-next-line goat/react-effect-budget -- refresh refs left stale by a clone or external checkout
  useEffect(() => {
    refreshStaleRefs(branchCwd, environmentId, cloneDone, statusBranch);
  }, [branchCwd, environmentId, cloneDone, statusBranch]);

  // The server sets started threads' branches; defaulting here would detach the agent from its worktree.
  const threadStarted = serverSession !== null;
  useEffect(() => {
    if (
      sshSelected ||
      threadStarted ||
      effectiveEnvMode !== "worktree" ||
      activeWorktreePath ||
      activeThreadBranch ||
      !worktreeBaseBranchCandidate
    ) {
      return;
    }
    setThreadBranch(worktreeBaseBranchCandidate, null, true);
  }, [
    activeThreadBranch,
    activeWorktreePath,
    effectiveEnvMode,
    setThreadBranch,
    threadStarted,
    worktreeBaseBranchCandidate,
    sshSelected,
  ]);

  const handleOpenChange = (open: boolean) => {
    if (open && sshSelected) return;
    setIsBranchMenuOpen(open);
    if (open && !isBranchMenuOpen && branchCwd !== null) {
      void refreshLocalStatusForPicker({
        environmentId,
        input: { cwd: branchCwd, localOnly: true },
      });
    }
    if (!open) {
      setBranchQuery("");
    }
  };

  useImperativeHandle(
    ref,
    () => ({
      open: () => {
        if (sshSelected || isInitialBranchesLoadPending || isBranchActionPending) return;
        handleOpenChange(true);
      },
    }),
    [handleOpenChange, isBranchActionPending, isInitialBranchesLoadPending, sshSelected],
  );

  const triggerLabel = draftId && effectiveEnvMode === "worktree" && !activeWorktreePath && !resolvedActiveBranch
    ? webT("thread.worktreeCurrentBranch")
    : resolveBranchTriggerLabel({
    activeWorktreePath,
    effectiveEnvMode,
    resolvedActiveBranch,
    resolvedActiveBranchIsRemote,
    startFromOrigin,
  }, webT);

  const branchPrBranch = resolveBranchToolbarPrBranch({
    activeThreadBranch,
    resolvedActiveBranch,
  });
  const branchPr = resolveDisplayedThreadPr({
    threadBranch: branchPrBranch,
    gitStatus: branchStatusQuery.data,
  });
  const supportsMultiplePullRequests = useSupportsMultiplePullRequests(environmentId);
  const linkedStatus = useLinkedThreadPullRequest(
    environmentId,
    serverThread?.linkedPullRequest,
    true,
    serverThread?.pullRequests,
    serverThread?.branchPullRequest,
  );
  const currentLinkedPr = supportsMultiplePullRequests
    ? resolveThreadCurrentPullRequestLink(serverThread?.pullRequests ?? [])
    : null;
  const prBadge = supportsMultiplePullRequests
    ? resolveThreadPullRequestBadge(serverThread?.pullRequests)
    : null;
  const displayedPr = linkedStatus?.pr ?? (currentLinkedPr === null ? branchPr : null);
  const displayedPrStatus = prStatusIndicator(
    displayedPr,
    linkedStatus?.sourceControlProvider ?? branchStatusQuery.data?.sourceControlProvider,
  );
  const prNumber = currentLinkedPr?.number ?? displayedPr?.number;
  const prUrl = currentLinkedPr?.url ?? displayedPr?.url;
  const storedReference =
    currentLinkedPr ??
    (!supportsMultiplePullRequests ? serverThread?.linkedPullRequest : null) ??
    serverThread?.branchPullRequest;
  const storedLink = storedReference
    ? sourceControlClients.parseChangeRequestUrl(storedReference.url)?.link
    : undefined;
  const storedHost = storedLink?.authority ?? storedLink?.host;
  const rowReference =
    prUrl && storedReference && sourceControlClients.isSameChangeRequest(prUrl, storedReference.url)
      ? {
          ...storedReference,
          ...(storedHost === undefined ? {} : { host: storedHost }),
        }
      : null;
  const openPrLink = useOpenPrLink(threadRef);
  const panelPrLabel =
    prNumber === undefined
      ? ""
      : `#${prNumber}${displayedPr?.title.trim() ? `: ${displayedPr.title}` : ""}`;

  const changeRequestKind = changeRequestNoun(sourceControlPresentation.terminology.singular, webT);

  function selectPickerItem(itemValue: string) {
    if (sshSelected) return;
    if (itemValue === checkoutPullRequestItemValue && prReference && onCheckoutPullRequestRequest) {
      if (draftWriteBlocked) return;
      selectionId.current++;
      handleOpenChange(false);
      onComposerFocusRequest?.();
      onCheckoutPullRequestRequest(prReference);
    } else if (itemValue === createBranchItemValue) {
      createRef(trimmedBranchQuery);
    } else {
      const refName = branchByName.get(itemValue);
      if (refName) void selectBranch(refName);
    }
  }

  function renderPickerItem(itemValue: string, index: number) {
    if (checkoutPullRequestItemValue && itemValue === checkoutPullRequestItemValue) {
      return (
        <ComboboxItem
          hideIndicator
          key={itemValue}
          index={index}
          value={itemValue}
          onClick={() => selectPickerItem(itemValue)}
        >
          <div className="flex min-w-0 items-center gap-2 py-1">
            <SourceControlIcon className="size-3.5 shrink-0 text-muted-foreground" />
            <span className="flex min-w-0 flex-col items-start">
              <span className="truncate font-medium">
                {webT("composerView.checkoutRequest", { kind: changeRequestKind })}
              </span>
              <span className="truncate text-muted-foreground text-xs">{prReference}</span>
            </span>
          </div>
        </ComboboxItem>
      );
    }
    if (createBranchItemValue && itemValue === createBranchItemValue) {
      return (
        <ComboboxItem
          hideIndicator
          key={itemValue}
          index={index}
          value={itemValue}
          onClick={() => selectPickerItem(itemValue)}
        >
          <span className="truncate">{webT("composerView.createRef", { name: newRefName })}</span>
        </ComboboxItem>
      );
    }

    const refName = branchByName.get(itemValue);
    if (!refName) return null;

    return (
      <BranchPickerDeletableItem
        branch={refName}
        projectCwd={activeProjectCwd}
        branchCwd={branchCwd}
        currentBranch={resolvedActiveBranch ?? currentGitBranch}
        threadId={serverThread?.id ?? null}
        cwdOnlyIntent={draftId ? "local_draft" : "project"}
        canWriteSourceControl={canWriteSourceControl && !sshSelected && !draftWriteBlocked && (!!serverThread || !!draftId)}
        index={index}
        value={itemValue}
        disabled={
          !canUpdateThreadBranch ||
          (!canWriteSourceControl &&
            !isSelectingWorktreeBase &&
            (!activeProjectCwd ||
              !resolveBranchSelectionTarget({
                activeProjectCwd,
                activeProjectCheckoutRoot,
                activeWorktreePath,
                refName,
              }).reuseExistingWorktree))
        }
        onClick={() => selectPickerItem(itemValue)}
        onContextMenu={(event) => handleBranchContextMenu(event, itemValue)}
        onDeleted={() => branchRefState.refresh()}
      />
    );
  }

  return (
    <BranchPicker
      items={branchPickerItems}
      filteredItems={filteredBranchPickerItems}
      open={isBranchMenuOpen}
      onOpenChange={handleOpenChange}
      onSelectItem={selectPickerItem}
      value={resolvedActiveBranch}
      query={branchQuery}
      resultsQuery={trimmedBranchQuery}
      onQueryChange={setBranchQuery}
      hasNextPage={hasNextPage}
      isFetchingNextPage={isFetchingNextPage}
      onLoadNext={branchRefState.loadNext}
      statusText={branchStatusText}
      notice={
        draftWriteBlocked ? webT("forge.draftWriteReason") : refs.some((refName) => isWorktreeChangeBlockedForRef(refName))
          ? webT("composerView.stopTurnToSwitch")
          : null
      }
      renderItem={renderPickerItem}
      getItemType={(item) =>
        item === checkoutPullRequestItemValue
          ? "checkout-pull-request"
          : item === createBranchItemValue
            ? "create-branch"
            : "branch"
      }
      originControl={
        isSelectingWorktreeBase
          ? { checked: startFromOrigin, onCheckedChange: onStartFromOriginChange }
          : undefined
      }
      popupProps={{
        align: displayMode === "panel" ? "start" : "end",
        side: displayMode === "panel" ? "bottom" : "top",
        className: cn("flex flex-col", displayMode === "panel" ? "w-(--anchor-width)" : "w-80"),
        ...(displayMode === "toolbar" ? composerFloatingLayerProps : {}),
      }}
    >
      <div
        className={cn(
          "flex min-w-0",
          displayMode === "panel" ? "w-full flex-col items-stretch" : "items-center gap-1",
          className,
        )}
      >
        {displayMode !== "panel" ? (
          <ThreadPullRequestBadgeControl
            render={<ComposerControl size="xs" />}
            badge={prBadge}
            pullRequests={serverThread?.pullRequests ?? []}
            number={prNumber}
            url={prUrl}
            status={displayedPrStatus}
            onOpenList={() => useRightPanelStore.getState().open(threadRef, "pull-requests")}
            onOpenPullRequest={(event, targetUrl = prUrl) => {
              if (targetUrl) openPrLink(event, targetUrl);
            }}
          />
        ) : null}
        <span
          className="flex min-w-0"
          onMouseDownCapture={(event) => {
            if (event.button !== 0 || event.ctrlKey) {
              event.stopPropagation();
            }
          }}
          onContextMenu={(event) => handleBranchContextMenu(event, resolvedActiveBranch)}
        >
          <ComboboxTrigger
            render={
              displayMode === "panel" ? (
                <ThreadDetailsControl part="select" />
              ) : (
                <ComposerControl size="xs" />
              )
            }
            className="min-w-0 max-w-full active:scale-100"
            disabled={isInitialBranchesLoadPending || isBranchActionPending}
            // NVDA browse mode re-reads a combobox when its attributes change, not when its text does.
            aria-label={webT("composerView.branchAria", { branch: triggerLabel })}
          >
            <GitBranchIcon
              className={cn(
                "size-3 shrink-0",
                displayMode === "panel" && THREAD_DETAILS_PANEL_ICON_CLASS,
              )}
            />
            {displayMode === "panel" ? (
              <ComposerContextLabel displayMode={displayMode}>
                <MiddleTruncate value={triggerLabel} variant="cap-aligned" className="w-full" aria-hidden />
              </ComposerContextLabel>
            ) : (
              // The strip cuts this label when it is short of room, so hovering it shows the whole text.
              <Tooltip>
                <TooltipTrigger render={<span className="inline-flex min-w-0" />}>
                  <ComposerContextLabel>
                    <MiddleTruncate value={triggerLabel} showTitle={false} className="w-full" aria-hidden />
                  </ComposerContextLabel>
                </TooltipTrigger>
                <TooltipPopup side="top">{triggerLabel}</TooltipPopup>
              </Tooltip>
            )}
            {displayMode !== "panel" ? <ChevronDownIcon className="size-3 shrink-0" /> : null}
          </ComboboxTrigger>
        </span>
        {displayMode === "panel" && prNumber !== undefined && prUrl !== undefined ? (
          <ThreadDetailsPrRows
            threadRef={threadRef}
            links={serverThread?.pullRequests ?? []}
            currentLink={currentLinkedPr}
            onOpenLink={openPrLink}
            environmentId={environmentId}
            pr={displayedPr}
            number={prNumber}
            reference={rowReference}
            status={displayedPrStatus}
            project={activeProject}
            label={panelPrLabel}
            openAriaLabel={prUrl ?? webT("chat.openNamed", { name: changeRequestKind })}
            onOpen={(event) => openPrLink(event, prUrl)}
            onActed={() => branchStatusQuery.refresh()}
          />
        ) : null}
      </div>
    </BranchPicker>
  );
}
