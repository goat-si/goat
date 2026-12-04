import { RemoteSurfaceNotice } from "../remote/RemoteSurfaceNotice";
import { PublishRepositoryDialog } from "../../../components/PublishRepositoryDialog";
import { useOpenLink } from "../../../browser/useOpenLink";
// GOAT 2 seam (P3-G / S12): lifted from GOAT 1 `apps/web/src/components/GitActionsControl.tsx`
// (:147-1345) @ 916b5ccc1b2, bound 1:1 to `@goat2/contracts-rs` `GitStatusResult`,
// `GitStackedAction`, and `GitActionResult`. Provides the split quick-action button,
// Commit / Push / Create PR dropdown menu, modal dialog, and default-branch confirmation dialog.
// Strictly gated on host forge capability (`host_status.forge === true`, PART1.md rule 6).
import { useEffect, useRef, useState } from "react";
import { GOAT2_NEW_THREAD_DRAFT_ID, useNewThreadDraft } from "../newThreadDraft";
import { useChangesTotals } from "./changesTotals.ts";
import type {
  GitStackedAction,
  GitStatusResult,
  PullRequestSummary,
} from "@goat2/contracts-rs";
import { ArrowDownIcon, ChevronDownIcon } from "../../../components/solar";
import { ThreadDetailsControl } from "../../../components/chat/ThreadDetailsControl";
import {
  THREAD_DETAILS_PANEL_CHEVRON_CLASS,
  THREAD_DETAILS_PANEL_ICON_CLASS,
  THREAD_DETAILS_PANEL_LABEL_CLASS,
  THREAD_DETAILS_PANEL_SPLIT_GROUP_CLASS,
  THREAD_DETAILS_PANEL_SPLIT_SEPARATOR_CLASS,
} from "../../../components/chat/threadDetailsPanelStyles";
import { Button } from "../../../components/ui/button";
import { Checkbox } from "../../../components/ui/checkbox";
import {
  Dialog,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogPanel,
  DialogPopup,
  DialogTitle,
} from "../../../components/ui/dialog";
import { Group, GroupSeparator } from "../../../components/ui/group";
import { Menu, MenuItem, MenuItemLabel, MenuPopup, MenuTrigger } from "../../../components/ui/menu";
import { Popover, PopoverPopup, PopoverTrigger } from "../../../components/ui/popover";
import { ScrollArea } from "../../../components/ui/scroll-area";
import { Spinner } from "../../../components/ui/spinner";
import { Textarea } from "../../../components/ui/textarea";
import { toastManager } from "../../../components/ui/toast";
import { Tooltip, TooltipPopup, TooltipTrigger } from "../../../components/ui/tooltip";
import { cn } from "../../../lib/utils";
import { useOptionalHostClient } from "../../../../host/HostProvider.tsx";
import { findThreadCard } from "../../../../host/threadIdentity.ts";
import { useQuietThreadShell } from "../../state/entities";
import { V1Boundary } from "../../V1Boundary";
import {
  ActionIcon,
  BehindUpstreamHint,
  ChangesAction,
  CommitFileOpenButton,
  GitBranchPrRow,
  InitializeGitRow,
  isBranchToolbarShowingPr,
  QuickActionIcon,
  toScopedThreadRef,
} from "./V1GitActionControlsParts.tsx";
import {
  isRetryableForgeReadError,
  notifyWorkspaceMutation,
  useForgePort,
  useWorkspaceMutationRevision,
} from "./forgePort.ts";
import {
  buildGitActionMenuItems,
  changeRequestShortLabel,
  COMMIT_DIALOG_DESCRIPTION,
  COMMIT_DIALOG_TITLE,
  type DefaultBranchConfirmableAction,
  getGitMenuActionDisabledReason,
  type GitActionMenuItem,
  type GitDialogAction,
  requiresDefaultBranchConfirmation,
  resolveDefaultBranchActionDialogCopy,
  resolveFeatureBranchUnavailableReason,
  resolveGitQuickAction,
} from "./gitActions.logic.ts";
/** Quiet backoff delays (ms) before retrying a retryable startup/timeout `git_status` read. */
export const GIT_STATUS_RETRY_DELAYS_MS: readonly number[] = [1_500, 3_000, 6_000];
export interface V1GitActionsControlProps {
  readonly threadId?: string | null | undefined;
  readonly activeThreadRef?: { readonly environmentId?: string; readonly threadId: string } | null | undefined;
  readonly gitCwd: string | null;
  readonly displayMode?: "toolbar" | "panel" | undefined;
  readonly presentation?: "toolbar" | "menu" | undefined;
  readonly branchToolbarVisible?: boolean | undefined;
  readonly compact?: boolean | undefined;
  readonly draftId?: string | undefined;
  readonly workspaceMutationId?: string | null | undefined;
  readonly onOpenChanges?: (() => void) | undefined;
  readonly onOpenPullRequest?: ((pr: PullRequestSummary) => void) | undefined;
  readonly onStatusChange?: ((snapshot: GitStatusSnapshot) => void) | undefined;
  readonly onOpenProjectSettings?: (() => void) | undefined;
}
export interface GitStatusSnapshot {
  readonly scope: string;
  readonly enabled: boolean;
  readonly status: GitStatusResult | null;
  readonly error: string | null;
  readonly pending: boolean;
}
interface PendingDefaultBranchAction {
  readonly action: DefaultBranchConfirmableAction;
  readonly branchName: string;
  readonly includesCommit: boolean;
  readonly commitMessage?: string;
  readonly filePaths?: ReadonlyArray<string>;
  readonly prDraft?: boolean;
  readonly prTitle?: string;
  readonly prBody?: string;
}
export function V1GitActionsControl(props: V1GitActionsControlProps) {
  const draft = useNewThreadDraft();
  const remoteDraft = props.draftId ? draft.machine : null;
  return remoteDraft ? (props.displayMode === "panel" ? <RemoteSurfaceNotice surface="Version control" machine={remoteDraft} /> : null) : <LocalGitActionsControl {...props} />;
}
function LocalGitActionsControl({
  threadId,
  activeThreadRef,
  gitCwd,
  displayMode = "toolbar",
  presentation = "toolbar",
  branchToolbarVisible = true,
  compact = false,
  draftId,
  workspaceMutationId = null,
  onOpenChanges,
  onOpenPullRequest,
  onStatusChange,
  onOpenProjectSettings,
}: V1GitActionsControlProps) {
  const client = useOptionalHostClient();
  const { port, enabled, version } = useForgePort(client);
  const draftWorkspace = useNewThreadDraft().workspace;
  const serverThread = useQuietThreadShell(toScopedThreadRef(draftId, activeThreadRef));
  const openPublishLink = useOpenLink(toScopedThreadRef(draftId, activeThreadRef));
  const draftWriteBlocked = draftId === GOAT2_NEW_THREAD_DRAFT_ID && draftWorkspace.envMode === "worktree" && !draftWorkspace.worktreePath;
  const draftWriteReason = "Start the worktree thread before changing Git.";
  const resolvedThreadId = draftId ? null : threadId ?? activeThreadRef?.threadId ?? null;
  const scopeMachine = client && resolvedThreadId ? findThreadCard(client.getSnapshot().state.cards, resolvedThreadId)?.machine : undefined;
  const workspaceMutationRevision = useWorkspaceMutationRevision(client, gitCwd, resolvedThreadId);
  const isPanel = displayMode === "panel";
  const panelAnchorRef = useRef<HTMLDivElement | null>(null);
  const currentScope = `${resolvedThreadId ?? ""}\u0000${gitCwd ?? ""}`;
  const [statusEntry, setStatusEntry] = useState<{
    readonly scope: string;
    readonly status: GitStatusResult | null;
    readonly error: string | null;
  }>({ scope: currentScope, status: null, error: null });
  const [prLoadingState, setPrLoadingState] = useState<{
    readonly scope: string;
    readonly loading: boolean;
  }>({ scope: currentScope, loading: false });
  const [isBusy, setIsBusy] = useState(false);
  const actionBusy = useRef(false); // A second click can land before the busy state re-renders; the ref closes that window.
  const [publishOpen, setPublishOpen] = useState(false);
  const [activeDialog, setActiveDialog] = useState<GitDialogAction | null>(null);
  const [commitMessage, setCommitMessage] = useState("");
  const [prTitle, setPrTitle] = useState("");
  const [prBody, setPrBody] = useState("");
  const [isDraftPr, setIsDraftPr] = useState(false);
  const [excludedFiles, setExcludedFiles] = useState<ReadonlySet<string>>(new Set());
  const [isEditingFiles, setIsEditingFiles] = useState(false);
  const [pendingDefaultBranch, setPendingDefaultBranch] = useState<PendingDefaultBranchAction | null>(null);
  const [reloadTick, setReloadTick] = useState(0);
  const scopeRef = useRef(currentScope);
  const prCheckedKeyRef = useRef<string | null>(null);
  const scopeMatches = statusEntry.scope === currentScope;
  const gitStatus = scopeMatches ? statusEntry.status : null;
  const statusError = scopeMatches ? statusEntry.error : null;
  const prLoading = prLoadingState.scope === currentScope && prLoadingState.loading;
  const visibleDialog = scopeMatches ? activeDialog : null;
  const visiblePendingDefaultBranch = scopeMatches ? pendingDefaultBranch : null;
  // v1 GitActionsControl.tsx:289-297 (useChangesTotals): the Changes row compares the branch with its base.
  const changesTotals = useChangesTotals({ client, threadId: resolvedThreadId, gitStatus, isPanel, revision: `${workspaceMutationId ?? ""}\u0000${workspaceMutationRevision}\u0000${reloadTick}\u0000${version}` });
  // ratchet-allow react-effect-hooks -- resets cross-scope git state and loads local git_status first, then PR lookup separately, while capability is enabled
  useEffect(() => {
    if (scopeRef.current !== currentScope) {
      scopeRef.current = currentScope;
      prCheckedKeyRef.current = null;
      setStatusEntry({ scope: currentScope, status: null, error: null });
      setPrLoadingState({ scope: currentScope, loading: false });
      setActiveDialog(null);
      setPublishOpen(false);
      setCommitMessage("");
      setPrTitle("");
      setPrBody("");
      setIsDraftPr(false);
      setExcludedFiles(new Set());
      setIsEditingFiles(false);
      setPendingDefaultBranch(null);
    }
    if (!enabled || !gitCwd) {
      prCheckedKeyRef.current = null;
      setStatusEntry({ scope: currentScope, status: null, error: null });
      setPrLoadingState({ scope: currentScope, loading: false });
      return;
    }
    let cancelled = false;
    let retryTimer: ReturnType<typeof setTimeout> | null = null;
    let prRetryTimer: ReturnType<typeof setTimeout> | null = null;
    const clearRetryTimer = () => {
      if (retryTimer !== null) {
        clearTimeout(retryTimer);
        retryTimer = null;
      }
    };
    const clearPrRetryTimer = () => {
      if (prRetryTimer !== null) {
        clearTimeout(prRetryTimer);
        prRetryTimer = null;
      }
    };
    const baseInput = {
      cwd: gitCwd,
      ...(resolvedThreadId ? { threadId: resolvedThreadId } : {}),
    };
    const loadPrLookup = (branch: string, prKey: string, prAttempt: number) => {
      void port
        .getGitStatus({ ...baseInput, includePr: true })
        .then((nextWithPr) => {
          if (cancelled) return;
          clearPrRetryTimer();
          prCheckedKeyRef.current = prKey;
          setPrLoadingState({ scope: currentScope, loading: false });
          setStatusEntry((prev) => {
            if (prev.scope !== currentScope || prev.status === null) return prev;
            if (prev.status.refName !== branch) return prev;
            return {
              scope: currentScope,
              status: { ...prev.status, pr: nextWithPr.pr },
              error: prev.error,
            };
          });
        })
        .catch((error: unknown) => {
          if (cancelled) return;
          if (isRetryableForgeReadError(error) && prAttempt < GIT_STATUS_RETRY_DELAYS_MS.length) {
            const delayMs = GIT_STATUS_RETRY_DELAYS_MS[prAttempt] ?? 6_000;
            clearPrRetryTimer();
            prRetryTimer = setTimeout(() => {
              prRetryTimer = null;
              if (!cancelled) loadPrLookup(branch, prKey, prAttempt + 1);
            }, delayMs);
            return;
          }
          // PR lookup failure (no network, gh unauthenticated, rate limit) never blanks or delays local status.
          prCheckedKeyRef.current = prKey;
          setPrLoadingState({ scope: currentScope, loading: false });
        });
    };
    const loadLocalStatus = (attempt: number) => {
      void port
        .getGitStatus({ ...baseInput, includePr: false })
        .then((next) => {
          if (cancelled) return;
          clearRetryTimer();
          setStatusEntry((prev) => {
            const preservedPr =
              next.pr ??
              (prev.scope === currentScope && prev.status?.refName === next.refName
                ? prev.status.pr
                : null);
            return {
              scope: currentScope,
              status: preservedPr === next.pr ? next : { ...next, pr: preservedPr },
              error: null,
            };
          });
          const shouldLookupPr =
            next.isRepo &&
            next.refName !== null &&
            (next.hasUpstream || resolvedThreadId !== null) &&
            next.pr === null;
          if (!shouldLookupPr || next.refName === null) {
            setPrLoadingState({ scope: currentScope, loading: false });
            return;
          }
          const prKey = `${currentScope}\u0000${next.refName}\u0000${next.hasUpstream ? "1" : "0"}\u0000${reloadTick}\u0000${version}\u0000${workspaceMutationRevision}\u0000${workspaceMutationId ?? ""}`;
          if (prCheckedKeyRef.current === prKey) {
            setPrLoadingState({ scope: currentScope, loading: false });
            return;
          }
          setPrLoadingState({ scope: currentScope, loading: true });
          loadPrLookup(next.refName, prKey, 0);
        })
        .catch((error: unknown) => {
          if (cancelled) return;
          if (isRetryableForgeReadError(error) && attempt < GIT_STATUS_RETRY_DELAYS_MS.length) {
            const delayMs = GIT_STATUS_RETRY_DELAYS_MS[attempt] ?? 6_000;
            clearRetryTimer();
            retryTimer = setTimeout(() => {
              retryTimer = null;
              if (!cancelled) loadLocalStatus(attempt + 1);
            }, delayMs);
            return;
          }
          setPrLoadingState({ scope: currentScope, loading: false });
          setStatusEntry((prev) => ({
            scope: currentScope,
            status: prev.scope === currentScope ? prev.status : null,
            error: error instanceof Error ? error.message : "Could not load Git status.",
          }));
        });
    };
    loadLocalStatus(0);
    return () => {
      cancelled = true;
      clearRetryTimer();
      clearPrRetryTimer();
    };
  }, [
    enabled,
    gitCwd,
    resolvedThreadId,
    currentScope,
    workspaceMutationId,
    workspaceMutationRevision,
    version,
    reloadTick,
    port,
  ]);
  // ratchet-allow react-effect-hooks -- publish only the status associated with the current thread and cwd
  useEffect(() => {
    onStatusChange?.({ scope: currentScope, enabled, status: enabled ? gitStatus : null,
      error: enabled ? statusError : null, pending: enabled && !!gitCwd && !gitStatus && !statusError });
  }, [onStatusChange, currentScope, enabled, gitCwd, gitStatus, statusError]);
  if (!gitCwd) return null;
  if (!enabled) return isPanel ? <div className="mx-2 my-2 text-xs text-muted-foreground">Version control unavailable</div> : null;
  if (isPanel && statusError === "Workspace folder is unavailable." && onOpenProjectSettings) return <div role="alert" className="my-2 min-w-0 px-2 text-xs text-muted-foreground">
    <p>Workspace folder is unavailable. Restore it at its original location to use this thread. You can also change the project folder or remove the project in settings; existing threads keep their original folder.</p>
    <div className="flex flex-wrap gap-2"><ThreadDetailsControl part="meta" className="w-auto" size="xs" variant="ghost" onClick={onOpenProjectSettings}>Project settings</ThreadDetailsControl><ThreadDetailsControl part="meta" className="w-auto" size="xs" variant="ghost" onClick={() => { setStatusEntry({ scope: currentScope, status: null, error: null }); setReloadTick((tick) => tick + 1); }}>Retry</ThreadDetailsControl></div>
  </div>;
  if (isPanel && statusError) return <div role="alert" className="my-2 flex min-w-0 w-full items-center gap-2 px-2 text-xs text-muted-foreground">
    <span className="min-w-0 flex-1 break-words">{statusError}</span><ThreadDetailsControl part="meta" className="w-auto shrink-0" size="xs" variant="ghost" onClick={() => { setStatusEntry({ scope: currentScope, status: null, error: null }); setReloadTick((tick) => tick + 1); }}>Retry</ThreadDetailsControl>
  </div>;
  if (isPanel && !compact && gitStatus === null) return <div role="status" data-git-status-loading="" className="mx-2 my-2 flex items-center gap-2 text-xs text-muted-foreground">
    <Spinner aria-hidden className="size-3.5 shrink-0" />
    <span>Loading Git status...</span>
  </div>;
  if (gitStatus !== null && !gitStatus.isRepo) return isPanel ? <InitializeGitRow disabled={draftWriteBlocked || (!resolvedThreadId && !draftId)} run={async () => { await port.initGit({ cwd: gitCwd, ...(resolvedThreadId ? { threadId: resolvedThreadId } : { cwdOnlyIntent: "local_draft" as const }) }); notifyWorkspaceMutation(gitCwd, resolvedThreadId && client ? findThreadCard(client.getSnapshot().state.cards, resolvedThreadId)?.machine?.nodeId : undefined); setReloadTick((tick) => tick + 1); }} /> : null;
  if (compact && !isBusy) return null;
  const isDefaultRef = gitStatus?.isDefaultRef ?? false;
  const hasPrimaryRemote = gitStatus?.hasPrimaryRemote ?? false;
  const shortLabel = changeRequestShortLabel(gitStatus?.pr?.host);
  const menuItems = buildGitActionMenuItems(gitStatus, isBusy, hasPrimaryRemote);
  const quickAction = resolveGitQuickAction(gitStatus, isBusy, isDefaultRef, hasPrimaryRemote);
  const quickDisabledReason = draftWriteBlocked ? draftWriteReason : quickAction.disabled
    ? (quickAction.hint ?? "This action is currently unavailable.")
    : null;
  const allFiles = gitStatus?.workingTree.files ?? [];
  const selectedFiles = allFiles.filter((file) => !excludedFiles.has(file.path));
  const allSelected = selectedFiles.length === allFiles.length;
  const noneSelected = selectedFiles.length === 0;
  const resetDialogState = () => {
    setActiveDialog(null);
    setCommitMessage("");
    setPrTitle("");
    setPrBody("");
    setIsDraftPr(false);
    setExcludedFiles(new Set());
    setIsEditingFiles(false);
  };
  async function executeGitAction(input: {
    readonly action: GitStackedAction;
    readonly commitMessage?: string;
    readonly featureBranch?: boolean;
    readonly filePaths?: ReadonlyArray<string>;
    readonly prDraft?: boolean;
    readonly prTitle?: string;
    readonly prBody?: string;
    readonly skipDefaultBranchPrompt?: boolean;
  }) {
    if (!gitCwd || actionBusy.current || draftWriteBlocked) return;
    const actionBranch = gitStatus?.refName ?? null;
    const includesCommit =
      input.action === "commit" || input.action === "commit_push" || input.action === "commit_push_pr";
    if (
      !input.skipDefaultBranchPrompt &&
      !input.featureBranch &&
      actionBranch &&
      requiresDefaultBranchConfirmation(input.action, isDefaultRef)
    ) {
      setPendingDefaultBranch({
        action: input.action,
        branchName: actionBranch,
        includesCommit,
        ...(input.commitMessage !== undefined ? { commitMessage: input.commitMessage } : {}),
        ...(input.filePaths !== undefined ? { filePaths: input.filePaths } : {}),
        ...(input.prDraft !== undefined ? { prDraft: input.prDraft } : {}),
        ...(input.prTitle !== undefined ? { prTitle: input.prTitle } : {}),
        ...(input.prBody !== undefined ? { prBody: input.prBody } : {}),
      });
      return;
    }
    actionBusy.current = true;
    setIsBusy(true);
    try {
      const result = await port.runGitAction({
        cwd: gitCwd,
        action: input.action,
        ...(resolvedThreadId ? { threadId: resolvedThreadId } : {}),
        ...(draftId && !resolvedThreadId ? { cwdOnlyIntent: "local_draft" as const } : {}),
        ...(input.commitMessage?.trim() ? { commitMessage: input.commitMessage.trim() } : {}),
        ...(input.featureBranch ? { featureBranch: true } : {}),
        ...(input.filePaths ? { filePaths: [...input.filePaths] } : {}),
        ...(input.prDraft ? { prDraft: true } : {}),
        ...(input.prTitle?.trim() ? { prTitle: input.prTitle.trim() } : {}),
        ...(input.prBody?.trim() ? { prBody: input.prBody.trim() } : {}),
      });
      if (result.pr.summary) {
        toastManager.add({
          type: "success",
          title:
            result.pr.status === "opened_existing"
              ? `Opened existing ${shortLabel} #${result.pr.summary.number}`
              : `Opened ${shortLabel} #${result.pr.summary.number}`,
          description: result.pr.summary.title,
        });
        onOpenPullRequest?.(result.pr.summary);
      } else if (result.pr.status === "created" || result.pr.status === "opened_existing") {
        toastManager.add({
          type: "success",
          title:
            result.pr.number !== undefined
              ? `Opened ${shortLabel} #${result.pr.number}`
              : `Opened ${shortLabel}`,
          ...(result.pr.title ? { description: result.pr.title } : {}),
        });
      } else if (result.push.status === "pushed") {
        toastManager.add({
          type: "success",
          title: result.push.branch ? `Pushed ${result.push.branch}` : "Pushed commits",
        });
      } else if (result.commit.status === "created") {
        toastManager.add({
          type: "success",
          title: "Changes committed",
          ...(result.commit.subject ? { description: result.commit.subject } : {}),
        });
      } else {
        toastManager.add({ type: "success", title: "Git action completed" });
      }
      notifyWorkspaceMutation(gitCwd, resolvedThreadId && client && typeof client.getSnapshot === "function" ? findThreadCard(client.getSnapshot().state.cards, resolvedThreadId)?.machine?.nodeId : undefined);
      setReloadTick((tick) => tick + 1);
    } catch (error: unknown) {
      toastManager.add({
        type: "error",
        title: "Git action failed",
        description: error instanceof Error ? error.message : "Unable to run Git action.",
      });
    } finally {
      actionBusy.current = false;
      setIsBusy(false);
    }
  }
  function handleQuickActionClick() {
    if (quickAction.disabled || draftWriteBlocked) return;
    if (quickAction.kind === "run_action" && quickAction.action) {
      void executeGitAction({ action: quickAction.action });
    }
  }
  function handleMenuSelect(item: GitActionMenuItem) {
    if (item.disabled || draftWriteBlocked) return;
    setActiveDialog(item.dialogAction);
  }
  function handleDialogSubmit(featureBranch: boolean) {
    if (activeDialog === "commit") {
      const filePaths = !allSelected ? selectedFiles.map((file) => file.path) : undefined;
      const message = commitMessage;
      resetDialogState();
      void executeGitAction({
        action: "commit",
        ...(message.trim() ? { commitMessage: message } : {}),
        ...(featureBranch ? { featureBranch: true } : {}),
        ...(filePaths ? { filePaths } : {}),
      });
      return;
    }
    if (activeDialog === "push") {
      resetDialogState();
      void executeGitAction({ action: "push" });
      return;
    }
    if (activeDialog === "create_pr") {
      const prDraft = isDraftPr;
      const title = prTitle;
      const body = prBody;
      resetDialogState();
      void executeGitAction({
        action: "create_pr",
        ...(prDraft ? { prDraft: true } : {}),
        ...(title.trim() ? { prTitle: title } : {}),
        ...(body.trim() ? { prBody: body } : {}),
      });
    }
  }
  const defaultBranchCopy = visiblePendingDefaultBranch
    ? resolveDefaultBranchActionDialogCopy({
        action: visiblePendingDefaultBranch.action,
        branchName: visiblePendingDefaultBranch.branchName,
        includesCommit: visiblePendingDefaultBranch.includesCommit,
        host: gitStatus?.pr?.host ?? null,
      })
    : null;
  const featureBranchUnavailable = visiblePendingDefaultBranch
    ? resolveFeatureBranchUnavailableReason({
        action: visiblePendingDefaultBranch.action,
        branchName: visiblePendingDefaultBranch.branchName,
        hasWorkingTreeChanges: gitStatus?.hasWorkingTreeChanges ?? true,
      })
    : null;
  const ActionGroup = isPanel ? "div" : Group;
  const pullReason = draftWriteBlocked ? draftWriteReason : isBusy ? "Git action in progress." : quickAction.label === "Pull" && !quickAction.disabled ? null : quickAction.label === "Pull" && quickAction.hint ? quickAction.hint : gitStatus?.behindCount ? "Branch is behind upstream. Pull or rebase in a terminal first." : "Pull is unavailable on this host. Use a terminal.";
  const controls = (
    <>
      {presentation === "menu" && gitStatus?.isRepo ? <>
        <div className="mx-2 my-1 space-y-0.5 text-xs text-muted-foreground" data-git-status-lines="">
          <div>Branch: {gitStatus.refName ?? "(detached HEAD)"}</div>
          <div>{gitStatus.aheadCount} ahead · {gitStatus.behindCount} behind</div>
        </div>
        <div role="group" aria-label="Git actions" data-git-actions-control=""><div>
          <ThreadDetailsControl type="button" variant="ghost" size="sm" part="row" panel disabled={pullReason !== null} onClick={handleQuickActionClick} aria-label={pullReason ? `Pull: ${pullReason}` : "Pull"}><ArrowDownIcon className={THREAD_DETAILS_PANEL_ICON_CLASS} aria-hidden /><span className={THREAD_DETAILS_PANEL_LABEL_CLASS}>Pull</span></ThreadDetailsControl>
          {pullReason && <p className="mx-2 mb-1 text-xs text-muted-foreground">{pullReason}</p>}
        </div>
        {menuItems.map((item) => {
          const reason = draftWriteBlocked ? draftWriteReason : getGitMenuActionDisabledReason({ item, gitStatus, isBusy, hasPrimaryRemote });
          return <div key={item.id}>
            <ThreadDetailsControl type="button" variant="ghost" size="sm" part="row" panel disabled={item.disabled || draftWriteBlocked}
              aria-label={reason ? `${item.label}: ${reason}` : item.label} onClick={() => handleMenuSelect(item)}>
              <ActionIcon icon={item.icon} className={THREAD_DETAILS_PANEL_ICON_CLASS} />
              <span className={THREAD_DETAILS_PANEL_LABEL_CLASS}>{item.label}</span>
            </ThreadDetailsControl>
            {reason && <p className="mx-2 mb-1 text-xs text-muted-foreground">{reason}</p>}
          </div>;
        })}</div>
      </> : null}
      {presentation !== "menu" && <>
      <ActionGroup
        role="group"
        aria-label="Git actions"
        data-git-actions-control=""
        {...(isPanel ? { ref: panelAnchorRef } : {})}
        className={cn("shrink-0", isPanel && THREAD_DETAILS_PANEL_SPLIT_GROUP_CLASS)}
      >
        {quickDisabledReason ? (
          <Popover>
            <PopoverTrigger
              openOnHover
              render={
                <ThreadDetailsControl
                  aria-disabled="true"
                  aria-label={`${quickAction.label}: ${quickDisabledReason}`}
                  part="primary"
                  panel={isPanel}
                  size="xs"
                  variant={isPanel ? "ghost" : "outline"}
                />
              }
            >
              <QuickActionIcon
                quickAction={quickAction}
                isRunning={isBusy}
                className={isPanel ? THREAD_DETAILS_PANEL_ICON_CLASS : undefined}
              />
              <span className={cn("ml-1 truncate", isPanel && THREAD_DETAILS_PANEL_LABEL_CLASS)}>
                {quickAction.label}
              </span>
            </PopoverTrigger>
            <PopoverPopup tooltipStyle side="bottom" align="start">
              {quickDisabledReason}
            </PopoverPopup>
          </Popover>
        ) : (
          <Tooltip>
            <TooltipTrigger
              render={
                <ThreadDetailsControl
                  data-toolbar-control=""
                  variant={isPanel ? "ghost" : "outline"}
                  size="xs"
                  part="primary"
                  panel={isPanel}
                  disabled={isBusy || quickAction.disabled}
                  onClick={handleQuickActionClick}
                />
              }
            >
              <QuickActionIcon
                quickAction={quickAction}
                isRunning={isBusy}
                className={isPanel ? THREAD_DETAILS_PANEL_ICON_CLASS : undefined}
              />
              <span className={cn("ml-1 truncate", isPanel && THREAD_DETAILS_PANEL_LABEL_CLASS)}>
                {quickAction.label}
              </span>
            </TooltipTrigger>
            <TooltipPopup side="bottom">{quickAction.label}</TooltipPopup>
          </Tooltip>
        )}
        {isPanel ? (
          <span aria-hidden="true" className={THREAD_DETAILS_PANEL_SPLIT_SEPARATOR_CLASS} />
        ) : (
          <GroupSeparator />
        )}
        <Menu
          onOpenChange={(open) => {
            if (open) setReloadTick((tick) => tick + 1);
          }}
        >
          <Tooltip>
            <TooltipTrigger
              render={
                <MenuTrigger
                  render={
                    <ThreadDetailsControl
                      aria-label="Git action options"
                      data-toolbar-control=""
                      size={isPanel ? "sm" : "icon-xs"}
                      variant={isPanel ? "ghost" : "outline"}
                      part="secondary"
                      panel={isPanel}
                    />
                  }
                  disabled={isBusy}
                />
              }
            >
              <ChevronDownIcon
                aria-hidden="true"
                className={isPanel ? THREAD_DETAILS_PANEL_CHEVRON_CLASS : "size-3.5"}
              />
            </TooltipTrigger>
            <TooltipPopup side="bottom">Git action options</TooltipPopup>
          </Tooltip>
          <MenuPopup
            align="end"
            {...(isPanel ? { anchor: panelAnchorRef } : {})}
            className={isPanel ? "w-(--anchor-width)" : "min-w-44"}
          >
            {menuItems.map((item) => {
              const disabledReason = draftWriteBlocked ? draftWriteReason : getGitMenuActionDisabledReason({
                item,
                gitStatus,
                isBusy,
                hasPrimaryRemote,
              });
              if ((item.disabled || draftWriteBlocked) && disabledReason) {
                return (
                  <Popover key={item.id}>
                    <PopoverTrigger
                      openOnHover
                      nativeButton={false}
                      render={<span className="block w-full cursor-not-allowed" />}
                    >
                      <MenuItem className="w-full" disabled aria-label={`${item.label}: ${disabledReason}`}>
                        <ActionIcon icon={item.icon} />
                        <MenuItemLabel>{item.label}</MenuItemLabel>
                      </MenuItem>
                    </PopoverTrigger>
                    <PopoverPopup tooltipStyle side="left" align="center">
                      {disabledReason}
                    </PopoverPopup>
                  </Popover>
                );
              }
              return (
                <MenuItem
                  key={item.id}
                  disabled={item.disabled}
                  onClick={() => handleMenuSelect(item)}
                >
                  <ActionIcon icon={item.icon} />
                  <MenuItemLabel>{item.label}</MenuItemLabel>
                </MenuItem>
              );
            })}
            {gitStatus?.isRepo && (!hasPrimaryRemote || gitStatus.publishPending) && <MenuItem disabled={isBusy || draftWriteBlocked || (!resolvedThreadId && !draftId)} onClick={() => setPublishOpen(true)}><MenuItemLabel>{gitStatus.publishPending ? "Resume publishing..." : "Publish repository..."}</MenuItemLabel></MenuItem>}
            <BehindUpstreamHint gitStatus={gitStatus} />
            {gitStatus && gitStatus.refName === null ? (
              <p className="px-2 py-1.5 text-xs text-warning">
                Detached HEAD: check out a branch to push or create a {shortLabel}.
              </p>
            ) : null}
            {statusError ? (
              <p className="px-2 py-1.5 text-xs text-destructive">{statusError}</p>
            ) : null}
          </MenuPopup>
        </Menu>
      </ActionGroup>
      </>}
      {gitStatus !== null &&
      gitStatus.isRepo &&
      (isPanel || gitStatus.hasWorkingTreeChanges || onOpenChanges !== undefined) ? (
        <ChangesAction {...(isPanel ? changesTotals : { insertions: gitStatus.workingTree.insertions, deletions: gitStatus.workingTree.deletions })} isPanel={isPanel} onOpenChanges={onOpenChanges} />
      ) : null}
      {isPanel && !compact && gitStatus !== null && gitStatus.isRepo ? (
        <GitBranchPrRow
          pr={gitStatus.pr}
          prLoading={prLoading}
          branchToolbarShowsPr={branchToolbarVisible && isBranchToolbarShowingPr({
            draftId,
            draftBranch: draftWorkspace.branch,
            refName: gitStatus.refName,
            serverThread,
          })}
          onOpenPullRequest={onOpenPullRequest}
        />
      ) : null}
      {/* Commit / Push / Create PR dialog (v1 GitActionsControl.tsx:1106-1282) */}
      {publishOpen && <PublishRepositoryDialog open={publishOpen} onOpenChange={setPublishOpen} port={port} cwd={gitCwd} threadId={resolvedThreadId} {...(scopeMachine ? { machine: scopeMachine } : {})} {...(gitStatus?.publishPending ? { resume: gitStatus.publishPending } : {})} openLink={openPublishLink} onPublished={() => { notifyWorkspaceMutation(gitCwd, scopeMachine?.nodeId); setReloadTick((tick) => tick + 1); }} />}
      <Dialog
        open={visibleDialog !== null}
        onOpenChange={(open) => {
          if (!open) resetDialogState();
        }}
      >
        <DialogPopup>
          <DialogHeader>
            <DialogTitle>
              {visibleDialog === "push"
                ? "Push commits"
                : visibleDialog === "create_pr"
                  ? `Create ${shortLabel}`
                  : COMMIT_DIALOG_TITLE}
            </DialogTitle>
            <DialogDescription>
              {visibleDialog === "push"
                ? `Push ${gitStatus?.aheadCount ?? 0} local commit(s) from ${gitStatus?.refName ?? "current branch"}.`
                : visibleDialog === "create_pr"
                  ? `Open a ${shortLabel} for ${gitStatus?.refName ?? "current branch"}. Leave fields blank to auto-generate.`
                  : COMMIT_DIALOG_DESCRIPTION}
            </DialogDescription>
          </DialogHeader>
          <DialogPanel>
            <div className="space-y-3 rounded-xl bg-muted/40 p-3 text-sm ring-1 ring-border/60">
              <div className="grid grid-cols-[auto_1fr] items-center gap-x-2 gap-y-1">
                <span className="text-muted-foreground">Branch</span>
                <span className="flex items-center justify-between gap-2">
                  <span className="font-medium font-mono text-xs">
                    {gitStatus?.refName ?? "(detached HEAD)"}
                  </span>
                  {isDefaultRef ? <span className="text-right text-xs text-warning">Default branch</span> : null}
                </span>
              </div>
              {activeDialog === "commit" ? (
                <div className="space-y-1">
                  <div className="flex items-center justify-between">
                    <div className="flex items-center gap-2">
                      {isEditingFiles && allFiles.length > 0 ? (
                        <Checkbox
                          aria-label="Include all files"
                          checked={allSelected}
                          indeterminate={!allSelected && !noneSelected}
                          onCheckedChange={() => {
                            setExcludedFiles(
                              allSelected ? new Set(allFiles.map((file) => file.path)) : new Set(),
                            );
                          }}
                        />
                      ) : null}
                      <span className="text-muted-foreground">Files</span>
                      {!allSelected && !isEditingFiles ? (
                        <span className="text-muted-foreground text-xs">
                          ({selectedFiles.length} of {allFiles.length})
                        </span>
                      ) : null}
                    </div>
                    {allFiles.length > 0 ? (
                      <Button
                        variant="ghost"
                        size="xs"
                        onClick={() => setIsEditingFiles((prev) => !prev)}
                      >
                        {isEditingFiles ? "Done" : "Edit"}
                      </Button>
                    ) : null}
                  </div>
                  {allFiles.length === 0 ? (
                    <p className="font-medium text-xs">none</p>
                  ) : (
                    <div className="space-y-2">
                      <div className="h-40 rounded-lg bg-card ring-1 ring-border/60">
                        <ScrollArea>
                          <div className="space-y-1 p-1">
                            {allFiles.map((file) => {
                              const isExcluded = excludedFiles.has(file.path);
                              return (
                                <div
                                  key={file.path}
                                  className="flex w-full items-center gap-2 rounded-md px-2 py-1 font-mono text-xs hover:bg-accent/50"
                                >
                                  {isEditingFiles ? (
                                    <Checkbox
                                      aria-label={`Include ${file.path}`}
                                      checked={!isExcluded}
                                      onCheckedChange={() => {
                                        setExcludedFiles((prev) => {
                                          const next = new Set(prev);
                                          if (next.has(file.path)) next.delete(file.path);
                                          else next.add(file.path);
                                          return next;
                                        });
                                      }}
                                    />
                                  ) : null}
                                  <CommitFileOpenButton path={file.path} rootPath={gitStatus?.workingTree.rootPath ?? null} threadId={resolvedThreadId} excluded={isExcluded} />
                                  <span className="shrink-0 tabular-nums">
                                    {isExcluded ? (
                                      <span className="text-muted-foreground">Excluded</span>
                                    ) : (
                                      <>
                                        <span className="text-diff-addition">+{file.insertions}</span>
                                        <span className="text-muted-foreground"> / </span>
                                        <span className="text-diff-deletion">-{file.deletions}</span>
                                      </>
                                    )}
                                  </span>
                                </div>
                              );
                            })}
                          </div>
                        </ScrollArea>
                      </div>
                      <div className="flex justify-end font-mono text-xs tabular-nums">
                        <span className="text-diff-addition">
                          +{selectedFiles.reduce((sum, file) => sum + file.insertions, 0)}
                        </span>
                        <span className="text-muted-foreground"> / </span>
                        <span className="text-diff-deletion">
                          -{selectedFiles.reduce((sum, file) => sum + file.deletions, 0)}
                        </span>
                      </div>
                    </div>
                  )}
                </div>
              ) : null}
            </div>
            {activeDialog === "commit" ? (
              <div className="mt-3 space-y-1">
                <p className="text-sm font-medium">Commit message (optional)</p>
                <Textarea
                  aria-label="Commit message"
                  value={commitMessage}
                  onChange={(event) => setCommitMessage(event.target.value)}
                  placeholder="Leave empty to auto-generate"
                  size="sm"
                />
              </div>
            ) : null}
            {activeDialog === "create_pr" ? (
              <div className="mt-3 space-y-3">
                <div className="space-y-1">
                  <p className="text-sm font-medium">Title (optional)</p>
                  <Textarea
                    aria-label="Pull request title"
                    value={prTitle}
                    onChange={(event) => setPrTitle(event.target.value)}
                    placeholder="Leave empty to auto-generate from commits"
                    rows={1}
                    size="sm"
                  />
                </div>
                <div className="space-y-1">
                  <p className="text-sm font-medium">Description (optional)</p>
                  <Textarea
                    aria-label="Pull request description"
                    value={prBody}
                    onChange={(event) => setPrBody(event.target.value)}
                    placeholder="Summarize your changes"
                    size="sm"
                  />
                </div>
                <label className="flex cursor-pointer items-center gap-2 text-xs text-muted-foreground">
                  <Checkbox
                    aria-label="Create as draft"
                    checked={isDraftPr}
                    onCheckedChange={(checked) => setIsDraftPr(checked === true)}
                  />
                  <span>Create as draft {shortLabel}</span>
                </label>
              </div>
            ) : null}
          </DialogPanel>
          <DialogFooter variant="bare">
            <Button variant="outline" size="sm" onClick={resetDialogState}>
              Cancel
            </Button>
            {activeDialog === "commit" ? (
              <>
                <Button
                  variant="outline"
                  size="sm"
                  disabled={noneSelected || isBusy}
                  onClick={() => handleDialogSubmit(true)}
                >
                  Commit on new branch
                </Button>
                <Button
                  size="sm"
                  disabled={noneSelected || isBusy}
                  onClick={() => handleDialogSubmit(false)}
                >
                  Commit
                </Button>
              </>
            ) : activeDialog === "push" ? (
              <Button size="sm" disabled={isBusy} onClick={() => handleDialogSubmit(false)}>
                Push
              </Button>
            ) : (
              <Button size="sm" disabled={isBusy} onClick={() => handleDialogSubmit(false)}>
                {isDraftPr ? `Create draft ${shortLabel}` : `Create ${shortLabel}`}
              </Button>
            )}
          </DialogFooter>
        </DialogPopup>
      </Dialog>
      {/* Default-branch safety prompt (v1 GitActionsControl.tsx:1291-1335) */}
      <Dialog
        open={visiblePendingDefaultBranch !== null}
        onOpenChange={(open) => {
          if (!open) setPendingDefaultBranch(null);
        }}
      >
        <DialogPopup className="max-w-xl">
          <DialogHeader>
            <DialogTitle>{defaultBranchCopy?.title ?? "Run action on default branch?"}</DialogTitle>
            <DialogDescription>{defaultBranchCopy?.description}</DialogDescription>
            {featureBranchUnavailable ? (
              <p className="text-xs text-muted-foreground">{featureBranchUnavailable}</p>
            ) : null}
          </DialogHeader>
          <DialogFooter variant="bare" className="sm:flex-wrap sm:items-center">
            <Button
              className="w-full sm:mr-auto sm:w-auto"
              variant="outline"
              size="sm"
              onClick={() => setPendingDefaultBranch(null)}
            >
              Abort
            </Button>
            <Button
              className="w-full max-w-full sm:w-auto"
              variant="outline"
              size="sm"
              onClick={() => {
                const pending = pendingDefaultBranch;
                setPendingDefaultBranch(null);
                if (!pending) return;
                void executeGitAction({
                  action: pending.action,
                  skipDefaultBranchPrompt: true,
                  ...(pending.commitMessage !== undefined ? { commitMessage: pending.commitMessage } : {}),
                  ...(pending.filePaths !== undefined ? { filePaths: pending.filePaths } : {}),
                  ...(pending.prDraft !== undefined ? { prDraft: pending.prDraft } : {}),
                  ...(pending.prTitle !== undefined ? { prTitle: pending.prTitle } : {}),
                  ...(pending.prBody !== undefined ? { prBody: pending.prBody } : {}),
                });
              }}
            >
              {defaultBranchCopy?.continueLabel ?? "Continue"}
            </Button>
            <Button
              className="w-full max-w-full sm:w-auto"
              size="sm"
              disabled={featureBranchUnavailable !== null}
              onClick={() => {
                const pending = pendingDefaultBranch;
                setPendingDefaultBranch(null);
                if (!pending) return;
                void executeGitAction({
                  action: pending.action,
                  featureBranch: true,
                  skipDefaultBranchPrompt: true,
                  ...(pending.commitMessage !== undefined ? { commitMessage: pending.commitMessage } : {}),
                  ...(pending.filePaths !== undefined ? { filePaths: pending.filePaths } : {}),
                  ...(pending.prDraft !== undefined ? { prDraft: pending.prDraft } : {}),
                  ...(pending.prTitle !== undefined ? { prTitle: pending.prTitle } : {}),
                  ...(pending.prBody !== undefined ? { prBody: pending.prBody } : {}),
                });
              }}
            >
              Check out feature branch &amp; continue
            </Button>
          </DialogFooter>
        </DialogPopup>
      </Dialog>
    </>
  );
  if (isPanel) return controls;
  return (
    <V1Boundary style={{ display: "inline-flex", alignItems: "center", gap: 6, flexShrink: 0 }}>
      {controls}
    </V1Boundary>
  );
}
