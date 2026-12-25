import { localizeHostError } from "../i18n/hostErrors";
import { useWebT, webT } from "../i18n/index";
import { runGitPull } from "./runGitPull";
import { RemoteSurfaceNotice } from "../remote/RemoteSurfaceNotice";
import { GitCommitTextFields, useGitTextGeneration } from "./GitCommitTextFields";
import { PrBasePicker } from "./PrBasePicker";
import { PrTemplatePicker, type PrTemplateChoice } from "./PrTemplatePicker";
import { useMachinePrTemplates } from "./useMachinePrTemplates";
import { buildGitDialogSubmission, type GitActionInput, type PendingDefaultBranchAction } from "./gitDialogSubmission";
import { keepGitDialogText, readGitDialogText } from "./gitDialogText";
import { ForkParentNotice } from "./ForkParentNotice";
import { useMachineRepositoryParent } from "./useMachineRepositoryParent";
import { PublishRepositoryDialog } from "./deferredPublishRepositoryDialog";
import { useOpenLink } from "../browser/useOpenLink";
// GOAT 2 seam (P3-G / S12): lifted from GOAT 1 `apps/web/src/components/GitActionsControl.tsx`
// (:147-1345) @ 916b5ccc1b2, bound 1:1 to `@goat2/contracts-rs` `GitStatusResult`,
// `GitStackedAction`, and `GitActionResult`. Provides the split quick-action button,
// Commit / Push / Create PR dropdown menu, modal dialog, and default-branch confirmation dialog.
// Strictly gated on host forge capability (`host_status.forge === true`, PART1.md rule 6).
import { useEffect, useId, useRef, useState } from "react";
import { GOAT2_NEW_THREAD_DRAFT_ID, useNewThreadDraft } from "../newThreadDraft";
import { useChangesTotals } from "./changesTotals.ts";
import type {
  GitStackedAction,
  GitStatusResult,
  PullRequestSummary,
} from "@goat2/contracts-rs";
import { ChevronDownIcon } from "../components/solar";
import { ThreadDetailsControl } from "../components/chat/ThreadDetailsControl";
import {
  THREAD_DETAILS_PANEL_CHEVRON_CLASS,
  THREAD_DETAILS_PANEL_ICON_CLASS,
  THREAD_DETAILS_PANEL_LABEL_CLASS,
  THREAD_DETAILS_PANEL_SPLIT_GROUP_CLASS,
  THREAD_DETAILS_PANEL_SPLIT_SEPARATOR_CLASS,
} from "../components/chat/threadDetailsPanelStyles";
import { Button } from "../components/ui/button";
import { Checkbox } from "../components/ui/checkbox";
import {
  Dialog,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogPanel,
  DialogPopup,
  DialogTitle,
} from "../components/ui/dialog";
import { Group, GroupSeparator } from "../components/ui/group";
import { Menu, MenuItem, MenuItemLabel, MenuPopup, MenuTrigger } from "../components/ui/menu";
import { Popover, PopoverPopup, PopoverTrigger } from "../components/ui/popover";
import { ScrollArea } from "../components/ui/scroll-area";
import { GitStatusLoadingRow } from "./GitStatusLoadingRow.tsx";
import { Textarea } from "../components/ui/textarea";
import { toastManager } from "../components/ui/toast";
import { Tooltip, TooltipPopup, TooltipTrigger } from "../components/ui/tooltip";
import { cn } from "../lib/utils";
import { useOptionalHostClient } from "../host/HostProvider.tsx";
import { findThreadCard } from "../host/threadIdentity.ts";
import { useQuietThreadShell } from "../state/entities";
import { V1Boundary } from "../V1Boundary";
import {
  ActionIcon,
  BehindUpstreamHint,
  ChangesAction,
  CommitFileOpenButton,
  DefaultBranchActionDialog,
  GitBranchPrRow,
  InitializeGitRow,
  isBranchToolbarShowingPr,
  QuickActionIcon,
  toScopedThreadRef,
} from "./V1GitActionControlsParts.tsx";
import {
  ForgeReadError,
  isRetryableForgeReadError,
  forgeCapabilities,
  notifyWorkspaceMutation,
  useForgePort,
  useWorkspaceMutationRevision,
} from "./forgePort.ts";
import { useScopeMachine } from "./vcsLiveWatch.ts";
import {
  buildGitActionMenuItems,
  changeRequestShortLabel,
  getGitMenuActionDisabledReason,
  type GitActionMenuItem,
  type GitDialogAction,
  requiresDefaultBranchConfirmation,
  resolveChangeRequestHost,
  resolveDefaultBranchActionDialogCopy,
  resolveFeatureBranchUnavailableReason,
  resolveGitActionProgressPresentation,
  resolveGitQuickAction,
} from "./gitActions.logic.ts";
import {
  GitActionElapsedTime,
  GitActionProgressButtonContent,
  GitActionSuccessButtonContent,
  useInlineGitActionSuccess,
} from "./GitActionButtonContent.tsx";
import {
  applyGitActionProgressEvent,
  resolveGitActionOutcomeCopy,
  startGitActionProgressState,
  type LiveGitActionProgressState,
} from "./gitActionProgress.ts";
import { runThenCleanup } from "../lib/runThenCleanup.ts";
/** Quiet backoff delays (ms) before retrying a retryable startup/timeout `git_status` read. */
export const GIT_STATUS_RETRY_DELAYS_MS: readonly number[] = [1_500, 3_000, 6_000];
export interface V1GitActionsControlProps {
  readonly threadId?: string | null | undefined;
  readonly activeThreadRef?: { readonly environmentId?: string; readonly threadId: string } | null | undefined;
  readonly gitCwd: string | null;
  readonly displayMode?: "toolbar" | "panel" | undefined;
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
export function V1GitActionsControl(props: V1GitActionsControlProps) {
  const t = useWebT();
  const draft = useNewThreadDraft();
  const remoteDraft = props.draftId ? draft.machine : null;
  return remoteDraft ? (props.displayMode === "panel" ? <RemoteSurfaceNotice surface={t("forge.versionControl")} machine={remoteDraft} /> : null) : <LocalGitActionsControl {...props} />;
}
function LocalGitActionsControl({
  threadId,
  activeThreadRef,
  gitCwd,
  displayMode = "toolbar",
  branchToolbarVisible = true,
  compact = false,
  draftId,
  workspaceMutationId = null,
  onOpenChanges,
  onOpenPullRequest,
  onStatusChange,
  onOpenProjectSettings,
}: V1GitActionsControlProps) {
  const t = useWebT();
  const client = useOptionalHostClient();
  const gitTextGeneration = useGitTextGeneration(client);
  const { port, enabled, version } = useForgePort(client);
  const { workspace: draftWorkspace, generation: draftGeneration } = useNewThreadDraft();
  const serverThread = useQuietThreadShell(toScopedThreadRef(draftId, activeThreadRef));
  const openPublishLink = useOpenLink(toScopedThreadRef(draftId, activeThreadRef));
  const draftWriteBlocked = draftId === GOAT2_NEW_THREAD_DRAFT_ID && draftWorkspace.envMode === "worktree" && !draftWorkspace.worktreePath;
  const draftWriteReason = t("forge.draftWriteReason");
  const resolvedThreadId = draftId ? null : threadId ?? activeThreadRef?.threadId ?? null;
  const { scopeMachine, remoteNodeId } = useScopeMachine(client, resolvedThreadId);
  const {
    prTemplates: portSupportsPrTemplates,
    forkCreate: portSupportsForkCreate,
    gitPull: portSupportsGitPull,
    prBaseSelection: portSupportsPrBaseSelection,
  } = forgeCapabilities(port, version);
  const isRemoteScope = Boolean(remoteNodeId);
  const remoteTemplates = useMachinePrTemplates(client, remoteNodeId);
  const canUseTemplates = isRemoteScope ? remoteTemplates : portSupportsPrTemplates;
  const [remoteParent, remoteFork] = useMachineRepositoryParent(client, remoteNodeId);
  const canUseFork = isRemoteScope ? remoteFork : portSupportsForkCreate;
  const remoteMachineName = scopeMachine ? scopeMachine.name.trim() || scopeMachine.nodeId : null;
  const workspaceMutationRevision = useWorkspaceMutationRevision(client, gitCwd, resolvedThreadId);
  const isPanel = displayMode === "panel";
  const panelAnchorRef = useRef<HTMLDivElement | null>(null);
  const currentScope = `${resolvedThreadId ?? ""}\u0000${gitCwd ?? ""}`;
  // Every new-thread draft has the same id, so its generation tells one draft's text from the next one's.
  const textScope = draftId ? `${draftId} ${draftGeneration}\u0000${gitCwd ?? ""}` : currentScope;
  const [statusEntry, setStatusEntry] = useState<{
    readonly scope: string;
    readonly status: GitStatusResult | null;
    readonly error: string | null;
    readonly remoteTimeout?: boolean;
  }>({ scope: currentScope, status: null, error: null });
  const [prLoadingState, setPrLoadingState] = useState<{
    readonly scope: string;
    readonly loading: boolean;
  }>({ scope: currentScope, loading: false });
  const [isBusy, setIsBusy] = useState(false);
  const actionBusy = useRef(false); // A second click can land before the busy state re-renders; the ref closes that window.
  const [publishOpen, setPublishOpen] = useState(false);
  const [actionProgress, setActionProgress] = useState<LiveGitActionProgressState | null>(null);
  const { visibleInlineSuccess, setInlineSuccess } = useInlineGitActionSuccess(currentScope);
  const progressLabelId = useId();
  const [activeDialog, setActiveDialog] = useState<GitDialogAction | null>(null);
  const [dialogCommitAction, setDialogCommitAction] = useState<GitStackedAction>("commit");
  const [commitMessage, setCommitMessage] = useState("");
  const [prTitle, setPrTitle] = useState("");
  const [prBody, setPrBody] = useState("");
  const [prBaseBranch, setPrBaseBranch] = useState("");
  const [prTemplate, setPrTemplate] = useState<PrTemplateChoice | null>(null);
  const [prBodyEdited, setPrBodyEdited] = useState(false);
  const [prTargetParent, setPrTargetParent] = useState(false);
  const [isDraftPr, setIsDraftPr] = useState(false);
  const [excludedFiles, setExcludedFiles] = useState<ReadonlySet<string>>(new Set());
  const [isEditingFiles, setIsEditingFiles] = useState(false);
  const [pendingDefaultBranch, setPendingDefaultBranch] = useState<PendingDefaultBranchAction | null>(null);
  const [reloadTick, setReloadTick] = useState(0);
  const scopeRef = useRef(currentScope);
  const prCheckedKeyRef = useRef<string | null>(null);
  const scopeMatches = statusEntry.scope === currentScope;
  const gitStatus = scopeMatches ? statusEntry.status : null;
  const canReadRepositoryParent = !!gitStatus && (!gitStatus.sourceControlProvider || ["github", "unknown"].includes(gitStatus.sourceControlProvider.kind));
  const statusError = scopeMatches ? statusEntry.error : null;
  const remoteTimeoutContext = scopeMatches && statusEntry.remoteTimeout && remoteMachineName ? { remoteMachineName } : undefined;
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
      setDialogCommitAction("commit");
      setPublishOpen(false);
      setCommitMessage("");
      setPrTitle("");
      setPrBody("");
      setPrBaseBranch(""); setPrTargetParent(false);
      setPrTemplate(null);
      setPrBodyEdited(false);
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
        .getGitStatus({ ...baseInput, includePr: false, ...(isPanel ? { includeBranchChanges: true } : {}) })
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
            error: error instanceof Error ? error.message : webT("forge.statusFailed"),
            remoteTimeout: error instanceof ForgeReadError && error.code === "unavailable" && error.reason === "remote_unreachable",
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
  if (!enabled) return isPanel ? <div className="mx-2 my-2 text-xs text-muted-foreground">{t("forge.versionUnavailable")}</div> : null;
  if (isPanel && statusError === "Workspace folder is unavailable." && onOpenProjectSettings) return <div role="alert" className="my-2 min-w-0 px-2 text-xs text-muted-foreground">
    <p>{t("forge.workspaceMissing")}</p>
    <div className="flex flex-wrap gap-2"><ThreadDetailsControl part="meta" className="w-auto" size="xs" variant="ghost" onClick={onOpenProjectSettings}>{t("sidebar.projects.menuProjectSettings")}</ThreadDetailsControl><ThreadDetailsControl part="meta" className="w-auto" size="xs" variant="ghost" onClick={() => { setStatusEntry({ scope: currentScope, status: null, error: null }); setReloadTick((tick) => tick + 1); }}>{t("status.action.retry")}</ThreadDetailsControl></div>
  </div>;
  if (isPanel && statusError) return <div role="alert" className="my-2 flex min-w-0 w-full items-center gap-2 px-2 text-xs text-muted-foreground">
    <span className="min-w-0 flex-1 break-words">{localizeHostError(statusError, undefined, remoteTimeoutContext)}</span><ThreadDetailsControl part="meta" className="w-auto shrink-0" size="xs" variant="ghost" onClick={() => { setStatusEntry({ scope: currentScope, status: null, error: null }); setReloadTick((tick) => tick + 1); }}>{t("status.action.retry")}</ThreadDetailsControl>
  </div>;
  if (isPanel && !compact && gitStatus === null) return <GitStatusLoadingRow />;
  if (gitStatus !== null && !gitStatus.isRepo) return isPanel ? <InitializeGitRow disabled={draftWriteBlocked || (!resolvedThreadId && !draftId)} run={async () => { await port.initGit({ cwd: gitCwd, ...(resolvedThreadId ? { threadId: resolvedThreadId } : { cwdOnlyIntent: "local_draft" as const }) }); notifyWorkspaceMutation(gitCwd, resolvedThreadId && client ? findThreadCard(client.getSnapshot().state.cards, resolvedThreadId)?.machine?.nodeId : undefined); setReloadTick((tick) => tick + 1); }} /> : null;
  const activeActionProgress = actionProgress?.scope === currentScope ? actionProgress : null;
  const gitActionProgress = resolveGitActionProgressPresentation({
    isRunning: isBusy && activeActionProgress !== null,
    operation: activeActionProgress ? "run_change_request" : null,
    currentLabel: activeActionProgress?.hookName ? t("forge.hookRunning", { hook: activeActionProgress.hookName }) : activeActionProgress?.currentLabel ?? null,
    lastOutputLine: activeActionProgress?.lastOutputLine ?? null,
    phaseStartedAtMs: activeActionProgress?.phaseStartedAtMs ?? null,
    hookStartedAtMs: activeActionProgress?.hookStartedAtMs ?? null,
  });
  if (compact && !isBusy && !gitActionProgress && !visibleInlineSuccess) return null;
  const isDefaultRef = gitStatus?.isDefaultRef ?? false;
  const hasPrimaryRemote = gitStatus?.hasPrimaryRemote ?? false;
  const shortLabel = changeRequestShortLabel(resolveChangeRequestHost(gitStatus));
  const menuItems = buildGitActionMenuItems(gitStatus, isBusy, hasPrimaryRemote);
  const quickAction = resolveGitQuickAction(gitStatus, isBusy, isDefaultRef, hasPrimaryRemote, portSupportsGitPull);
  const quickDisabledReason = draftWriteBlocked ? draftWriteReason : quickAction.disabled
    ? (quickAction.hint ?? t("forge.actionUnavailable"))
    : null;
  const allFiles = gitStatus?.workingTree.files ?? [];
  const selectedFiles = allFiles.filter((file) => !excludedFiles.has(file.path));
  const allSelected = selectedFiles.length === allFiles.length;
  const noneSelected = selectedFiles.length === 0;
  const resetDialogState = () => {
    setActiveDialog(null);
    setDialogCommitAction("commit");
    setCommitMessage("");
    setPrTitle("");
    setPrBody("");
    setPrBaseBranch(""); setPrTargetParent(false);
    setPrTemplate(null);
    setPrBodyEdited(false);
    setIsDraftPr(false);
    setExcludedFiles(new Set());
    setIsEditingFiles(false);
  };
  const openDialog = (dialog: GitDialogAction, commitAction: GitStackedAction = "commit") => {
    const text = readGitDialogText(client, textScope);
    setCommitMessage(text.message);
    setPrTitle(text.title);
    setPrBody(text.body);
    setPrBodyEdited(text.body !== "");
    setDialogCommitAction(commitAction);
    setActiveDialog(dialog);
  };
  const typeMessage = (message: string) => { setCommitMessage(message); keepGitDialogText(client, textScope, { message }); };
  const typeTitle = (title: string) => { setPrTitle(title); keepGitDialogText(client, textScope, { title }); };
  const typeBody = (body: string) => { setPrBody(body); setPrBodyEdited(true); keepGitDialogText(client, textScope, { body }); };
  const commitNeedsTitle = !gitTextGeneration && dialogCommitAction === "commit_push_pr";
  // The dialog's title, help and buttons name every step the click runs, in the words of the action that opened it.
  // The help promises to write an empty text only while the host can; without that it says what the person has to type.
  const commitDialogCopy = dialogCommitAction === "commit_push_pr"
    ? { title: t("forge.commitPushKind", { kind: shortLabel }), help: t(gitTextGeneration ? "forge.commitPushKindHelp" : "forge.commitPushKindHelpTyped", { kind: shortLabel }), submit: t("forge.commitPushKind", { kind: shortLabel }), newBranch: t("forge.commitPushKindNewBranch", { kind: shortLabel }) }
    : dialogCommitAction === "commit_push"
      ? { title: t("forge.commitPush"), help: t(gitTextGeneration ? "forge.commitPushHelp" : "forge.commitPushHelpTyped"), submit: t("forge.commitPush"), newBranch: t("forge.commitPushNewBranch") }
      : { title: t("forge.commitChanges"), help: t(gitTextGeneration ? "forge.commitHelp" : "forge.commitHelpTyped"), submit: t("common.developerCommit"), newBranch: t("forge.commitNewBranch") };
  async function executeGitAction(input: GitActionInput) {
    if (!gitCwd || actionBusy.current || draftWriteBlocked) return;
    if (input.prTargetParent && !canUseFork) { toastManager.add({ type: "error", title: t("forge.actionFailed"), description: t("forge.forkParentUnavailable") }); return; }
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
        ...(input.prBaseBranch !== undefined ? { prBaseBranch: input.prBaseBranch } : {}),
        ...(input.prTemplatePath !== undefined ? { prTemplatePath: input.prTemplatePath } : {}),
        ...(input.prTargetParent ? { prTargetParent: true } : {}),
      });
      return;
    }
    const actionScope = currentScope;
    actionBusy.current = true;
    setInlineSuccess(null);
    setActionProgress(startGitActionProgressState(actionScope));
    setIsBusy(true);
    await runThenCleanup(async () => { try {
      const result = await port.runGitAction(
        {
          cwd: gitCwd,
          action: input.action,
          ...(resolvedThreadId ? { threadId: resolvedThreadId } : {}),
          ...(draftId && !resolvedThreadId ? { cwdOnlyIntent: "local_draft" as const } : {}),
          ...(input.commitMessage?.trim() ? { commitMessage: input.commitMessage.trim() } : {}),
          ...(input.featureBranch ? { featureBranch: true } : {}),
          ...(input.filePaths ? { filePaths: [...input.filePaths] } : {}),
          ...(input.prDraft ? { prDraft: true } : {}),
          ...(input.prTitle?.trim() ? { prTitle: input.prTitle.trim() } : {}),
          ...(input.prBody !== undefined ? { prBody: input.prBody } : {}),
          ...(input.prBaseBranch && ((!isRemoteScope && port.supportsPrBaseSelection?.()) || (input.prTargetParent && remoteFork)) ? { prBaseBranch: input.prBaseBranch } : {}),
          ...(input.prTemplatePath && canUseTemplates ? { prTemplatePath: input.prTemplatePath } : {}),
          ...(input.prTargetParent && canUseFork ? { prTargetParent: true } : {}),
        },
        {
          onProgress: (event) => {
            setActionProgress((prev) =>
              prev?.scope === actionScope ? applyGitActionProgressEvent(prev, event) : prev,
            );
          },
        },
      );
      keepGitDialogText(client, textScope, {
        ...(includesCommit ? { message: "" } : {}),
        ...(input.action === "create_pr" || input.action === "commit_push_pr" ? { title: "", body: "" } : {}),
      });
      const outcome = resolveGitActionOutcomeCopy(result, shortLabel);
      if (outcome.openPullRequest) onOpenPullRequest?.(outcome.openPullRequest);
      if (isPanel) {
        setInlineSuccess({ title: outcome.title, description: outcome.description, scopeKey: actionScope });
      } else {
        toastManager.add({
          type: "success",
          title: outcome.title,
          ...(outcome.description ? { description: outcome.description } : {}),
        });
      }
      notifyWorkspaceMutation(gitCwd, resolvedThreadId && client && typeof client.getSnapshot === "function" ? findThreadCard(client.getSnapshot().state.cards, resolvedThreadId)?.machine?.nodeId : undefined);
      setReloadTick((tick) => tick + 1);
    } catch (error: unknown) {
      toastManager.add({
        type: "error",
        title: t("forge.actionFailed"),
        description: error instanceof Error ? localizeHostError(error.message) : t("forge.actionFailedDescription"),
      });
    } }, () => {
      setActionProgress((prev) => (prev?.scope === actionScope ? null : prev));
      actionBusy.current = false;
      setIsBusy(false);
    });
  }
  function handlePull() {
    if (!gitCwd || actionBusy.current || draftWriteBlocked || !port.pullGit || !port.supportsGitPull?.()) return;
    const setPullBusy = (busy: boolean) => { actionBusy.current = busy; setIsBusy(busy); };
    void runGitPull(port.pullGit, { cwd: gitCwd, ...(resolvedThreadId ? { threadId: resolvedThreadId } : { cwdOnlyIntent: draftId ? "local_draft" : "project" }) }, setPullBusy, () => setReloadTick((tick) => tick + 1));
  }
  function handleQuickActionClick() {
    if (!gitCwd || quickAction.disabled || draftWriteBlocked) return;
    if (quickAction.kind === "run_pull") return handlePull();
    if (quickAction.kind === "run_action" && quickAction.action) {
      const canChoosePr = (!isRemoteScope && port.supportsPrBaseSelection?.() === true) || canUseTemplates || remoteParent;
      if (quickAction.action === "create_pr" && (!gitTextGeneration || canChoosePr)) return openDialog("create_pr");
      if ((!gitTextGeneration && (quickAction.action === "commit" || quickAction.action === "commit_push" || quickAction.action === "commit_push_pr")) || (quickAction.action === "commit_push_pr" && canChoosePr)) {
        return openDialog("commit", quickAction.action);
      }
      void executeGitAction({ action: quickAction.action });
    }
  }
  function handleMenuSelect(item: GitActionMenuItem) {
    if (item.disabled || draftWriteBlocked) return;
    openDialog(item.dialogAction);
  }
  function handleDialogSubmit(featureBranch: boolean) {
    const submission = buildGitDialogSubmission({
      dialog: activeDialog, commitAction: dialogCommitAction, generation: gitTextGeneration,
      // A kept title is sent only when the dialog shows its field.
      message: commitMessage, title: activeDialog === "create_pr" || commitNeedsTitle ? prTitle : "", body: prBody, bodyEdited: prBodyEdited,
      base: prBaseBranch, targetParent: prTargetParent, template: canUseTemplates ? prTemplate : null,
      draft: isDraftPr, featureBranch, filePaths: !allSelected ? selectedFiles.map((file) => file.path) : undefined,
    });
    if (!submission) return;
    resetDialogState();
    void executeGitAction(submission);
  }
  const changeBase = (base: string) => {
    setPrBaseBranch(base);
    setPrTemplate(null);
    if (!prBodyEdited) setPrBody("");
  };
  const changeTemplate = (choice: PrTemplateChoice | null) => {
    setPrTemplate(choice);
    if (!prBodyEdited) setPrBody(choice?.body ?? "");
  };
  const defaultBranchCopy = visiblePendingDefaultBranch
    ? resolveDefaultBranchActionDialogCopy({
        action: visiblePendingDefaultBranch.action,
        branchName: visiblePendingDefaultBranch.branchName,
        includesCommit: visiblePendingDefaultBranch.includesCommit,
        host: resolveChangeRequestHost(gitStatus),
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
  const controls = (
    <>
      <ActionGroup
        role="group"
        aria-label={t("forge.actions")}
        data-git-actions-control=""
        {...(isPanel ? { ref: panelAnchorRef } : {})}
        className={cn(
          "shrink-0",
          isPanel && THREAD_DETAILS_PANEL_SPLIT_GROUP_CLASS,
          isPanel && gitActionProgress && "bg-black/[0.035] dark:bg-white/[0.055]",
        )}
      >
        {gitActionProgress ? (
          <ThreadDetailsControl
            aria-labelledby={progressLabelId}
            part="primary"
            panel={isPanel}
            multiline
            className={isPanel ? undefined : "max-w-72"}
            disabled
            size="xs"
            variant={isPanel ? "ghost" : "outline"}
          >
            <GitActionProgressButtonContent id={progressLabelId} isPanel={isPanel} progress={gitActionProgress} />
          </ThreadDetailsControl>
        ) : isPanel && visibleInlineSuccess ? (
          <ThreadDetailsControl part="primary" multiline disabled size="xs" variant="ghost">
            <GitActionSuccessButtonContent success={visibleInlineSuccess} />
          </ThreadDetailsControl>
        ) : quickDisabledReason ? (
          <Popover>
            <PopoverTrigger
              openOnHover
              delay={100}
              render={
                <ThreadDetailsControl
                  aria-disabled="true"
                  aria-label={t("forge.actionWithReason", { action: quickAction.label, reason: quickDisabledReason })}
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
              <span className={cn("truncate", isPanel ? THREAD_DETAILS_PANEL_LABEL_CLASS : "ml-1")}>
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
              <span className={cn("truncate", isPanel ? THREAD_DETAILS_PANEL_LABEL_CLASS : "ml-1")}>
                {quickAction.label}
              </span>
            </TooltipTrigger>
            <TooltipPopup side="bottom">{quickAction.label}</TooltipPopup>
          </Tooltip>
        )}
        {isPanel && gitActionProgress ? (
          <GitActionElapsedTime
            startedAtMs={gitActionProgress.startedAtMs}
            className="flex h-8 shrink-0 items-center self-start pe-2.5 text-[length:max(12px,0.75rem)] font-normal tabular-nums text-muted-foreground"
          />
        ) : (
          <>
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
                          aria-label={t("forge.actionOptions")}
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
                <TooltipPopup side="bottom">{t("forge.actionOptions")}</TooltipPopup>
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
                          delay={100}
                          nativeButton={false}
                          render={<span className="block w-full cursor-not-allowed" />}
                        >
                          <MenuItem className="w-full" disabled aria-label={t("forge.actionWithReason", { action: item.label, reason: disabledReason })}>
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
                {gitStatus?.isRepo && (!hasPrimaryRemote || gitStatus.publishPending) && <MenuItem disabled={isBusy || draftWriteBlocked || (!resolvedThreadId && !draftId)} onClick={() => setPublishOpen(true)}><MenuItemLabel>{gitStatus.publishPending ? t("forge.resumePublishing") : t("forge.publishRepository")}</MenuItemLabel></MenuItem>}
                <BehindUpstreamHint gitStatus={gitStatus} />
                {gitStatus && gitStatus.refName === null ? (
                  <p className="px-2 py-1.5 text-xs text-warning">
                    {t("forge.detachedWarning", { kind: shortLabel })}
                  </p>
                ) : null}
                {statusError ? (
                  <p className="px-2 py-1.5 text-xs text-destructive">{localizeHostError(statusError, undefined, remoteTimeoutContext)}</p>
                ) : null}
              </MenuPopup>
            </Menu>
          </>
        )}
      </ActionGroup>
      {gitStatus !== null &&
      gitStatus.isRepo &&
      (isPanel || gitStatus.hasWorkingTreeChanges || onOpenChanges !== undefined) ? (
        <ChangesAction
          {...(isPanel ? changesTotals : { insertions: gitStatus.workingTree.insertions, deletions: gitStatus.workingTree.deletions })}
          isPanel={isPanel}
          prLoading={isPanel && !compact && prLoading && !gitStatus.pr}
          onOpenChanges={onOpenChanges}
        />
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
                ? t("forge.pushCommits")
                : visibleDialog === "create_pr"
                  ? t("forge.createKind", { kind: shortLabel })
                  : commitDialogCopy.title}
            </DialogTitle>
            <DialogDescription>
              {visibleDialog === "push"
                ? t((gitStatus?.aheadCount ?? 0) === 1 ? "forge.pushDescriptionOne" : "forge.pushDescriptionOther", { count: gitStatus?.aheadCount ?? 0, branch: gitStatus?.refName ?? t("forge.currentBranch") })
                : visibleDialog === "create_pr"
                  ? t(gitTextGeneration ? "forge.createDescription" : "forge.createDescriptionTyped", { kind: shortLabel, branch: gitStatus?.refName ?? t("forge.currentBranch") })
                  : commitDialogCopy.help}
            </DialogDescription>
          </DialogHeader>
          <DialogPanel>
            <div className="space-y-3 rounded-xl bg-muted/40 p-3 text-sm ring-1 ring-border/60">
              <div className="grid grid-cols-[auto_1fr] items-center gap-x-2 gap-y-1">
                <span className="text-muted-foreground">{t("common.developerBranch")}</span>
                <span className="flex items-center justify-between gap-2">
                  <span className="font-medium font-mono text-xs">
                    {gitStatus?.refName ?? t("forge.detachedHead")}
                  </span>
                  {isDefaultRef ? <span className="text-right text-xs text-warning">{t("forge.defaultBranch")}</span> : null}
                </span>
              </div>
              {activeDialog === "commit" ? (
                <div className="space-y-1">
                  <div className="flex items-center justify-between">
                    <div className="flex items-center gap-2">
                      {isEditingFiles && allFiles.length > 0 ? (
                        <Checkbox
                          aria-label={t("forge.includeAll")}
                          checked={allSelected}
                          indeterminate={!allSelected && !noneSelected}
                          onCheckedChange={() => {
                            setExcludedFiles(
                              allSelected ? new Set(allFiles.map((file) => file.path)) : new Set(),
                            );
                          }}
                        />
                      ) : null}
                      <span className="text-muted-foreground">{t("botSidebar.libraryFiles")}</span>
                      {!allSelected && !isEditingFiles ? (
                        <span className="text-muted-foreground text-xs">
                          {t("forge.selectedCount", { selected: selectedFiles.length, total: allFiles.length })}
                        </span>
                      ) : null}
                    </div>
                    {allFiles.length > 0 ? (
                      <Button
                        variant="ghost"
                        size="xs"
                        onClick={() => setIsEditingFiles((prev) => !prev)}
                      >
                        {isEditingFiles ? t("devImport.done") : t("common.memoryFileEdit")}
                      </Button>
                    ) : null}
                  </div>
                  {allFiles.length === 0 ? (
                    <p className="font-medium text-xs">{t("forge.none")}</p>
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
                                      aria-label={t("forge.includeFile", { path: file.path })}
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
                                      <span className="text-muted-foreground">{t("common.memoryPromptExcluded")}</span>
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
              <>
                <GitCommitTextFields enabled={gitTextGeneration} message={commitMessage} onMessage={typeMessage} title={prTitle} onTitle={typeTitle} needsTitle={commitNeedsTitle} />
                {dialogCommitAction === "commit_push_pr" && gitCwd && remoteParent && !remoteFork && canReadRepositoryParent && port.getRepositoryParent ? <ForkParentNotice cwd={gitCwd} threadId={resolvedThreadId} load={port.getRepositoryParent} /> : null}
                {dialogCommitAction === "commit_push_pr" && client && gitCwd && ((!isRemoteScope && portSupportsPrBaseSelection) || remoteFork) ? <PrBasePicker client={client} cwd={gitCwd} threadId={resolvedThreadId} head={gitStatus?.refName ?? null} value={prBaseBranch} onChange={changeBase} loadParent={canReadRepositoryParent && (isRemoteScope ? remoteParent : port.supportsRepositoryParent?.()) ? port.getRepositoryParent : undefined} targetParent={prTargetParent} onTargetParent={canUseFork ? setPrTargetParent : undefined} /> : null}
                {dialogCommitAction === "commit_push_pr" && gitCwd && canUseTemplates && (!prTargetParent || canUseFork) && port.getPrTemplates ? <PrTemplatePicker base={prBaseBranch} targetParent={prTargetParent} cwd={gitCwd} threadId={resolvedThreadId} load={port.getPrTemplates} value={prTemplate?.path ?? ""} onChange={changeTemplate} /> : null}
                {dialogCommitAction === "commit_push_pr" && (prTemplate || prBodyEdited) ? <Textarea aria-label={t("forge.prDescription")} value={prBody} onChange={(event) => typeBody(event.target.value)} placeholder={t("forge.summarizeChanges")} size="sm" /> : null}
              </>
            ) : null}
            {activeDialog === "create_pr" ? (
              <div className="mt-3 space-y-3">
                {gitCwd && remoteParent && !remoteFork && canReadRepositoryParent && port.getRepositoryParent ? <ForkParentNotice cwd={gitCwd} threadId={resolvedThreadId} load={port.getRepositoryParent} /> : null}
                {client && gitCwd && ((!isRemoteScope && portSupportsPrBaseSelection) || remoteFork) ? <PrBasePicker client={client} cwd={gitCwd} threadId={resolvedThreadId} head={gitStatus?.refName ?? null} value={prBaseBranch} onChange={changeBase} loadParent={canReadRepositoryParent && (isRemoteScope ? remoteParent : port.supportsRepositoryParent?.()) ? port.getRepositoryParent : undefined} targetParent={prTargetParent} onTargetParent={canUseFork ? setPrTargetParent : undefined} /> : null}
                {gitCwd && canUseTemplates && (!prTargetParent || canUseFork) && port.getPrTemplates ? <PrTemplatePicker base={prBaseBranch} targetParent={prTargetParent} cwd={gitCwd} threadId={resolvedThreadId} load={port.getPrTemplates} value={prTemplate?.path ?? ""} onChange={changeTemplate} /> : null}
                <div className="space-y-1">
                  <p className="text-sm font-medium">{gitTextGeneration ? t("forge.titleOptional") : t("forge.title")}</p>
                  <Textarea aria-label={t("forge.pullRequestTitle")} value={prTitle} onChange={(event) => typeTitle(event.target.value)} placeholder={gitTextGeneration ? t("forge.autoFromCommits") : t("forge.describeChanges")} rows={1} size="sm" />
                </div>
                <div className="space-y-1">
                  <p className="text-sm font-medium">{t("common.secretsDescriptionLabel")}</p>
                  <Textarea aria-label={t("forge.prDescription")} value={prBody} onChange={(event) => typeBody(event.target.value)} placeholder={t("forge.summarizeChanges")} size="sm" />
                </div>
                <label className="flex cursor-pointer items-center gap-2 text-xs text-muted-foreground">
                  <Checkbox
                    aria-label={t("forge.createDraft")}
                    checked={isDraftPr}
                    onCheckedChange={(checked) => setIsDraftPr(checked === true)}
                  />
                  <span>{t("forge.createDraftKind", { kind: shortLabel })}</span>
                </label>
              </div>
            ) : null}
          </DialogPanel>
          <DialogFooter variant="bare">
            <Button variant="outline" size="sm" onClick={resetDialogState}>
              {t("settings.archived.cancel")}
            </Button>
            {activeDialog === "commit" ? (
              <>
                <Button
                  variant="outline"
                  size="sm"
                  disabled={noneSelected || isBusy || (!gitTextGeneration && (!commitMessage.trim() || (dialogCommitAction === "commit_push_pr" && !prTitle.trim())))}
                  onClick={() => handleDialogSubmit(true)}
                >
                  {commitDialogCopy.newBranch}
                </Button>
                <Button
                  size="sm"
                  disabled={noneSelected || isBusy || (!gitTextGeneration && (!commitMessage.trim() || (dialogCommitAction === "commit_push_pr" && !prTitle.trim())))}
                  onClick={() => handleDialogSubmit(false)}
                >
                  {commitDialogCopy.submit}
                </Button>
              </>
            ) : activeDialog === "push" ? (
              <Button size="sm" disabled={isBusy} onClick={() => handleDialogSubmit(false)}>
                {t("forge.push")}
              </Button>
            ) : (
              <Button size="sm" disabled={isBusy || (!gitTextGeneration && !prTitle.trim())} onClick={() => handleDialogSubmit(false)}>
                {isDraftPr ? t("forge.createDraftButton", { kind: shortLabel }) : t("forge.createKind", { kind: shortLabel })}
              </Button>
            )}
          </DialogFooter>
        </DialogPopup>
      </Dialog>
      <DefaultBranchActionDialog
        open={visiblePendingDefaultBranch !== null}
        copy={defaultBranchCopy}
        featureBranchUnavailable={featureBranchUnavailable}
        onClose={() => setPendingDefaultBranch(null)}
        onContinue={() => {
          const p = pendingDefaultBranch;
          setPendingDefaultBranch(null);
          if (p) void executeGitAction({ ...p, skipDefaultBranchPrompt: true });
        }}
        onFeatureBranch={() => {
          const p = pendingDefaultBranch;
          setPendingDefaultBranch(null);
          if (p) void executeGitAction({ ...p, featureBranch: true, skipDefaultBranchPrompt: true });
        }}
      />
    </>
  );
  if (isPanel) return controls;
  return (
    <V1Boundary style={{ display: "inline-flex", alignItems: "center", gap: 6, flexShrink: 0 }}>
      {controls}
    </V1Boundary>
  );
}
