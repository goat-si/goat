import "../i18n/groups/providers.ts";
import { useLatestRef } from "../lib/useLatest";
// GOAT 2 seam: Right panel `Pull Request` detail tab (`surface.kind === "pull-request"`).
// Bound 1:1 to `@goat2/contracts-rs` `pull_request_get` and live `subscribe_pull_request` /
// `pull_request_changed`. Renders Summary, Timeline, and Code tabs.
import { lazy, Suspense, useEffect, useRef, useState, type ReactNode } from "react";
import { parsePullRequestAnchor } from "@goat2/client/pull-request-anchor";
import type {
  PullRequestDetail,
  PullRequestDetailTab,
  PullRequestMergeMethod,
  PullRequestRef,
} from "@goat2/contracts-rs";
import {
  ArrowLeftIcon,
  ExternalLinkIcon,
  FileDiffIcon,
  RefreshCwIcon,
  TagIcon,
  GitBranchIcon,
} from "../components/solar";
import ChatMarkdown from "../components/ChatMarkdown";
import { Badge } from "../components/ui/badge";
import { Button } from "../components/ui/button";
import { ScrollArea } from "../components/ui/scroll-area";
import { Tooltip, TooltipPopup, TooltipTrigger } from "../components/ui/tooltip";
import { cn } from "../lib/utils";
import { useOptionalCardsSelector, useOptionalHostClient } from "../host/HostProvider.tsx";
import { findThreadCard, machineForNode, threadKeyParts } from "../host/threadIdentity.ts";
import { useMainComposer } from "../threads/mainComposer.ts";
import { GOAT2_ENVIRONMENT_ID } from "../environment";
import { safeHttpUrl } from "../safeHttpUrl.ts";
import { getWebLocale, useWebLocale, useWebT, webT as translate, type WebTranslationKey } from "../i18n/index.ts";
import { PullRequestTitleEditor } from "../components/pullRequest/PullRequestTitleEditor";
import { PullRequestComposer } from "../components/pullRequest/PullRequestComposer";
import { PullRequestDiscussionContext, type PullRequestDiscussionControls } from "../components/pullRequest/PullRequestDiscussionContext";
import { PullRequestReviewContext } from "../components/pullRequest/PullRequestReviewContext";
import { PullRequestPeopleContext, type PullRequestPeopleControls } from "../components/pullRequest/PullRequestPeopleContext";
import { PullRequestReviewerPicker } from "../components/pullRequest/PullRequestReviewerPicker";
import { PullRequestLabelPicker } from "../components/pullRequest/PullRequestLabelPicker";
import { PullRequestThreadDialog } from "../components/PullRequestThreadDialog";
import { AuthOrchestrationOperateScope, AuthSourceControlWriteScope } from "@goat2/contracts";
import { useEnvironmentScope } from "../state/session";
import { PullRequestMarkdownContext } from "../components/pullRequest/PullRequestMarkdown";
import { pullRequestMarkdownPlugins } from "../components/pullRequest/pullRequestMarkdown.logic";
import { PullRequestCodePanelHost } from "./PullRequestCodePanelHost";
import { sourceControlClients } from "@goat2/client/runtime/sourceControlClients";
import { usePrActions } from "./usePrActions.ts";
import { usePrDiscussion } from "./usePrDiscussion.ts";
import { usePrReview } from "./usePrReview.ts";
import { usePrPeople } from "./usePrPeople.ts";
import { PrAssignees } from "./PrAssignees.tsx";
import { PrMilestone } from "./PrMilestone.tsx";
import type { Milestone } from "./forgePrActionsPort.ts";
import { usePrCheckout } from "./usePrCheckout.ts";
import { useMachinePrWorktree } from "./useMachinePrWorktree.ts";
import { useViewedFiles } from "./useViewedFiles.ts";
import type { PrActionMethod } from "./forgePrActionsPort.ts";
import type { ForgePort } from "./forgePort.ts";
import { localizeForgeError } from "./localizeForgeError.ts";
import { actionPolicy, PrActionMenu, PrApproveWorkflows, PrAutoMergeStatus, PrChangeBase, PrDeleteConfirmation, PrDescriptionEditor, type PrDescriptionDraft, PrMergeBox, PrRerunFailedChecks, PrRerunAllChecks, PrMergeQueue } from "./V1PullRequestActions.tsx";
import { V1PullRequestDescriptionReactions } from "./V1PullRequestDescriptionReactions.tsx";
// Lazy: the Code tab pulls in the diff worker pool (a Vite ?worker import), which must not load with the panel.
const V1PullRequestCode = lazy(() => import("./V1PullRequestCode.tsx").then((m) => ({ default: m.V1PullRequestCode })));
import { V1PullRequestTimeline } from "./V1PullRequestTimeline.tsx";
import { keptPlace, useKeptText } from "../ui-state/keptText.ts";
import { V1IssueDetailSurface } from "./V1IssueDetailSurface.tsx";
import { WorkflowRuns } from "./WorkflowRuns.tsx";
import { Deployments } from "./Deployments.tsx";
import { pullRequestKey, resolveScopeMachineNodeId, summaryToRef, useForgePort, usePortSupport } from "./forgePort.ts";
import {
  PullRequestLabelChip,
  V1PullRequestDetailMenu,
  V1PullRequestDetailMeta,
  V1PullRequestReviewersRow,
} from "./V1PullRequestDetailHeader.tsx";
import type { PullRequestLabel } from "./pullRequestsScreen.logic.ts";
import {
  deriveChecksState,
  mergeRequiredContexts,
  formatShortRelativeTime,
  PullRequestChecksList,
  pullRequestChecksStatePresentation,
  PullRequestConflictGlyph,
  PullRequestDiffStat,
  PullRequestReviewDecisionGlyph,
  resolvePrStatePresentation,
  summarizePullRequestChecks,
} from "./pullRequestPresentation.tsx";

export interface V1PullRequestDetailSurfaceProps {
  readonly surfaceId?: string | undefined;
  readonly threadId: string | null;
  readonly cwd: string | null;
  readonly reference: PullRequestRef;
  readonly detailTab: PullRequestDetailTab;
  readonly visible: boolean;
  readonly onChangeDetailTab: (tab: PullRequestDetailTab) => void;
  readonly onBackToList: () => void;
  readonly onOpenDiffTab?: (() => void) | undefined;
  readonly revealUrl?: string | undefined;
  readonly onRevealSettled?: ((url: string) => void) | undefined;
  readonly onOpenThread?: ((threadId: string) => void) | undefined;
  readonly onDetailLoaded?: ((detail: PullRequestDetail) => void) | undefined;
  readonly fallbackLabels?: ReadonlyArray<PullRequestLabel> | undefined;
  /** Controls of the pane that hosts the surface (maximize, close), placed at the end of the header row. */
  readonly paneControls?: ReactNode;
  /**
   * `page` drops the header row to the page top inset (WorkspacePageContainer `pt-5`, a 28px row) so it shares a
   * horizon with the Pulls list toolbar beside it; `panel` (default) keeps the compact right panel header.
   */
  readonly headerInset?: "panel" | "page" | undefined;
}

const DETAIL_TABS: ReadonlyArray<{ readonly id: PullRequestDetailTab; readonly labelKey: WebTranslationKey }> = [
  { id: "summary", labelKey: "threadPr.tab.summary" },
  { id: "timeline", labelKey: "threadPr.tab.timeline" },
  { id: "code", labelKey: "threadPr.tab.code" },
];
function supportsAtVersion(port: ForgePort, version: number, method: PrActionMethod): boolean {
  return Number.isFinite(version) && port.supportsPrMethod?.(method) === true;
}

const MERGE_STATE_LABELS: Readonly<Record<string, WebTranslationKey>> = {
  CLEAN: "pullRequest.mergeState.clean",
  BEHIND: "pullRequest.mergeState.behind",
  DIRTY: "pullRequest.mergeState.dirty",
  BLOCKED: "pullRequest.mergeState.blocked",
  UNSTABLE: "pullRequest.mergeState.unstable",
  DRAFT: "pullRequest.mergeState.draft",
  HAS_HOOKS: "pullRequest.mergeState.hasHooks",
};

function PullRequestMergeState({ detail }: { readonly detail: PullRequestDetail }) {
  const t = useWebT();
  const { mergeStateStatus, behindBy } = detail;
  const locale = getWebLocale();
  const count = typeof behindBy === "number" && Number.isSafeInteger(behindBy) && behindBy > 0 ? behindBy : undefined;
  const plural = count === undefined ? "other" : new Intl.PluralRules(locale).select(count);
  const countLabel = plural === "one" ? "pullRequest.mergeState.behindOne" : plural === "few" ? "pullRequest.mergeState.behindFew" : plural === "many" ? "pullRequest.mergeState.behindMany" : "pullRequest.mergeState.behindOther";
  const status = typeof mergeStateStatus === "string" ? mergeStateStatus.toUpperCase() : undefined;
  // A known behind count already says what BEHIND says, so the panel shows only the count.
  const label = status !== undefined && Object.hasOwn(MERGE_STATE_LABELS, status) && !(status === "BEHIND" && count !== undefined) ? MERGE_STATE_LABELS[status] : undefined;
  if (!label && count === undefined) return null;
  return <div data-pr-merge-state="" className="flex flex-wrap items-center gap-x-2 gap-y-1 text-xs text-muted-foreground">
    {label ? <span>{t(label, { base: detail.summary.baseBranch })}</span> : null}
    {count !== undefined ? <span>{t(countLabel, { count, base: detail.summary.baseBranch })}</span> : null}
  </div>;
}

export function V1PullRequestDetailSurface({
  surfaceId,
  threadId,
  cwd,
  reference,
  detailTab,
  visible,
  onChangeDetailTab,
  onBackToList,
  onOpenDiffTab,
  revealUrl,
  onRevealSettled,
  onOpenThread,
  onDetailLoaded,
  fallbackLabels,
  paneControls,
  headerInset = "panel",
}: V1PullRequestDetailSurfaceProps) {
  const webT = useWebT();
  const locale = useWebLocale();
  const client = useOptionalHostClient();
  const mainComposer = useMainComposer(threadId);
  const { port, enabled, reconnecting, version } = useForgePort(client);
  const [detail, setDetail] = useState<{ scope: string; value: PullRequestDetail } | null>(null);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [refreshTick, setRefreshTick] = useState(0);
  const [selectedCommit, setSelectedCommit] = useState<string | null>(null);
  const [mergeSelection, setMergeSelection] = useState<{ scope: string; method: PullRequestMergeMethod } | null>(null);
  const [deleteScope, setDeleteScope] = useState<string | null>(null);
  const [checkoutScope, setCheckoutScope] = useState<string | null>(null);
  const [selectedIssue, setSelectedIssue] = useState<{ scope: string; issue: { host: string; repository: string; number: number } } | null>(null);
  const refKey = pullRequestKey(reference);
  // Cards and capabilities are read through their stores: plain reads in render would be cached by the client's and the
  // port's identity once compiled, so a card that arrives later or a capability the host adds would never show.
  const threadMachine = useOptionalCardsSelector(client, (snapshot) => (threadId ? findThreadCard(snapshot.state.cards, threadId)?.machine : undefined), undefined);
  const resolvedMachine = resolveScopeMachineNodeId(client, threadId && threadMachine ? { threadId, machine: threadMachine } : threadId);
  const machineNodeId = resolvedMachine.machineNodeId ?? null;
  const nodeMachine = useOptionalCardsSelector(client, (snapshot) => (machineNodeId ? machineForNode(snapshot.state.cards, machineNodeId) : undefined), undefined);
  const machine = resolvedMachine.scopeObj?.machine ?? nodeMachine;
  const supportsViewedFiles = usePortSupport(port, (current) => current.supportsPrMethod?.("pull_request_viewed_files"));
  const supportsCapabilities = usePortSupport(port, (current) => current.supportsPrMethod?.("pull_request_capabilities"));
  const supportsRunAction = usePortSupport(port, (current) => current.supportsPrMethod?.("pull_request_run_action"));
  const supportsUpdate = usePortSupport(port, (current) => current.supportsPrMethod?.("pull_request_update"));
  const supportsDiff = usePortSupport(port, (current) => current.supportsPullRequestDiff?.());
  const supportsTimeline = usePortSupport(port, (current) => current.supportsPullRequestTimeline?.());
  const supportsWorkflowRuns = usePortSupport(port, (current) => current.supportsPullRequestWorkflowRuns?.());
  const supportsDeployments = usePortSupport(port, (current) => current.supportsPullRequestDeployments?.());
  const supportsIssueGet = usePortSupport(port, (current) => current.supportsIssueGet?.());
  const actionScopeKey = JSON.stringify([machineNodeId, threadId, cwd, refKey]);
  const [descriptionDraft, setDescriptionDraft] = useKeptText<PrDescriptionDraft>(keptPlace("pr-description", actionScopeKey));
  const mergeMethod = mergeSelection?.scope === actionScopeKey ? mergeSelection.method : "merge";
  const discussion = usePrDiscussion(port, { cwd: cwd ?? "", pullRequest: reference, ...(threadId ? { threadId } : {}), ...(machine ? { machine } : {}) }, actionScopeKey);
  const people = usePrPeople(port, { cwd: cwd ?? "", pullRequest: reference, ...(threadId ? { threadId } : {}), ...(machine ? { machine } : {}) }, actionScopeKey, discussion);
  const prActions = usePrActions({ port, enabled, visible, version, refreshTick, cwd, threadId, reference, machineNodeId, machine, externalPending: discussion.pending });
  const confirmScopeKey = `${actionScopeKey}:${version}`;
  const lastRefKeyRef = useRef(refKey);
  const blockedScope = useRef<string | null>(null);
  const lastForcedRefreshRef = useRef(0);
  const onDetailLoadedRef = useLatestRef(onDetailLoaded);

  // ratchet-allow react-effect-hooks -- opens the Code tab when the right-panel store delivers a linked diff destination.
  useEffect(() => {
    const anchor = parsePullRequestAnchor(revealUrl);
    if (anchor?.kind === "diff" || anchor?.kind === "code") onChangeDetailTab("code");
  }, [revealUrl]);

  // ratchet-allow react-effect-hooks -- clears stale detail on reference change and fetches via pull_request_get only while visible and forge enabled
  useEffect(() => {
    const forceRefresh = refreshTick !== lastForcedRefreshRef.current;
    lastForcedRefreshRef.current = refreshTick;
    if (lastRefKeyRef.current !== refKey) {
      lastRefKeyRef.current = refKey;
      setDetail(null);
      setError(null);
      setSelectedCommit(null);
    }
    if (!enabled || !visible) {
      setLoading(false);
      return;
    }
    if (!cwd) {
      setError(translate("pullRequest.workspaceRequired"));
      setLoading(false);
      return;
    }
    let cancelled = false;
    setLoading(true);
    setError(null);
    void port
      .getPullRequest({
        cwd,
        pullRequest: reference,
        includeDetail: true,
        ...(threadId ? { threadId } : {}),
        ...(forceRefresh ? { refresh: true } : {}),
      })
      .then((loaded) => {
        if (cancelled) return;
        const resolvedDetail: PullRequestDetail = loaded.detail ?? { summary: loaded.summary };
        if (pullRequestKey(summaryToRef(resolvedDetail.summary)) !== refKey) return;
        blockedScope.current = null;
        setDetail({ scope: actionScopeKey, value: resolvedDetail });
        onDetailLoadedRef.current?.(resolvedDetail);
      })
      .catch((err: unknown) => {
        if (cancelled) return;
        blockedScope.current = actionScopeKey;
        setDetail(null);
        setSelectedCommit(null);
        setError(err instanceof Error ? err.message : translate("pullRequest.detailLoadFailed"));
      })
      .finally(() => {
        if (!cancelled) setLoading(false);
      });
    return () => {
      cancelled = true;
    };
  }, [
    enabled,
    visible,
    cwd,
    threadId,
    refKey,
    actionScopeKey,
    reference.host,
    reference.repository,
    reference.number,
    version,
    refreshTick,
    port,
  ]);

  // ratchet-allow react-effect-hooks -- subscribes to live pull_request_changed frames while detail tab is visible
  useEffect(() => {
    if (!enabled || !visible || !cwd) return;
    return port.subscribePullRequest(
      {
        cwd,
        pullRequest: reference,
        ...(threadId ? { threadId } : {}),
      },
      (nextDetail) => {
        if (blockedScope.current === actionScopeKey || pullRequestKey(summaryToRef(nextDetail.summary)) !== refKey) return;
        setDetail({ scope: actionScopeKey, value: nextDetail });
        onDetailLoadedRef.current?.(nextDetail);
      },
    );
  }, [enabled, visible, cwd, threadId, refKey, actionScopeKey, reference.host, reference.repository, reference.number, port]);

  const activeDetail =
    (enabled || reconnecting) && detail?.scope === actionScopeKey ? detail.value : null;
  const summary = activeDetail?.summary ?? null;
  const canWriteSource = useEnvironmentScope(GOAT2_ENVIRONMENT_ID, AuthSourceControlWriteScope);
  const canOperate = useEnvironmentScope(GOAT2_ENVIRONMENT_ID, AuthOrchestrationOperateScope);
  // Asked only while the Check out dialog is open: whether the owning machine prepares PR worktrees.
  const machineWorktree = useMachinePrWorktree(client, checkoutScope === actionScopeKey ? machine : null);
  const checkout = usePrCheckout(client, port, actionScopeKey, cwd, threadId, machine, summary, onOpenThread, machineWorktree === "yes");
  const review = usePrReview({ port, scopeKey: actionScopeKey, cwd, threadId, reference, headSha: activeDetail?.headSha, summaryUrl: summary?.url, permissions: prActions.permissions, visible: visible && !!activeDetail, version, discussion });
  const statePresentation = summary
    ? resolvePrStatePresentation({ state: summary.state, isDraft: summary.isDraft })
    : null;
  const provider = summary ? sourceControlClients.findByChangeRequestUrl(summary.url)?.kind : undefined;
  const requiredChecksUnknown = !!activeDetail && (provider === "github" || activeDetail.summary.host.toLowerCase() === "github.com" || activeDetail.requiredPolicy !== undefined) && activeDetail.requiredPolicy?.state !== "complete";
  const effectiveChecks = activeDetail ? mergeRequiredContexts(activeDetail.checks ?? [], activeDetail.requiredContexts, activeDetail.requiredPolicy) : [];
  const checksState =
    (effectiveChecks.length ? deriveChecksState(effectiveChecks) : null) ??
    summary?.checksState ??
    null;
  const checksPresentation = checksState ? pullRequestChecksStatePresentation(checksState) : null;
  const effectiveTab: PullRequestDetailTab = detailTab === "guide" ? "summary" : detailTab;
  const capabilities = prActions.permissions?.capabilities, viewer = prActions.permissions?.viewerPermissions;
  const viewedEnabled = visible && !!cwd && capabilities?.viewedFiles === "host" && supportsViewedFiles;
  const viewed = useViewedFiles(port, { cwd: cwd ?? "", pullRequest: reference, ...(threadId ? { threadId } : {}), ...(machine ? { machine } : {}) }, actionScopeKey, prActions.permissions?.accountId, viewedEnabled, version, refreshTick);
  const localViewedKey = activeDetail?.headSha && (capabilities?.viewedFiles === undefined || capabilities.viewedFiles === "environment") && (prActions.permissions !== null || !prActions.canLoad) && supportsDiff ? JSON.stringify([machineNodeId, reference.host ?? null, reference.repository, reference.number, activeDetail.headSha]) : null;
  const markdownDefinition = summary ? sourceControlClients.findByChangeRequestUrl(summary.url) : undefined;
  const markdownContext = { remarkPlugins: pullRequestMarkdownPlugins(markdownDefinition && summary ? { provider: markdownDefinition.kind, url: summary.url } : null), lineBreaks: markdownDefinition?.hardLineBreaks ?? false, threadRef: null, repository: reference.repository };
  const available = (method: PrActionMethod) => supportsAtVersion(port, version, method) && !discussion.unavailable.includes(method);
  const reviewerAllowed = available("pull_request_reviewer_candidates") && available("pull_request_request_reviewers") && !!port.getPrReviewerCandidates && !!port.requestPrReviewers && capabilities?.reviewers.request === true && capabilities.reviewers.listCandidates === true && viewer?.requestReviewers === true;
  const labelAllowed = available("pull_request_label_candidates") && available("pull_request_set_labels") && !!port.getPrLabelCandidates && !!port.setPrLabels && capabilities?.labels === true && viewer?.labels === true;
  const assigneesSupported = capabilities?.assignees === true;
  const assigneesAllowed = !!cwd && assigneesSupported && viewer?.assignees === true && available("pull_request_assignee_candidates") && available("pull_request_set_assignees") && !!port.getPrAssigneeCandidates && !!port.setPrAssignees;
  const milestoneSupported = (capabilities as typeof capabilities & { milestone?: boolean })?.milestone === true;
  const milestoneAllowed = !!cwd && milestoneSupported && (viewer as typeof viewer & { milestone?: boolean })?.milestone === true && available("pull_request_milestone_candidates") && available("pull_request_set_milestone") && !!port.getPrMilestoneCandidates && !!port.setPrMilestone;
  const peopleControls: PullRequestPeopleControls = { ...people, reviewerAllowed, reviewerSearchable: capabilities?.reviewers.searchCandidates === true, reviewerDisabledReason: people.reviewerError ?? people.searchError ?? (!available("pull_request_reviewer_candidates") || !available("pull_request_request_reviewers") ? webT("pullRequestPanel.reviewersUnavailable") : webT("pullRequestPanel.reviewersNeedWriteAccess")), labelAllowed, labelDisabledReason: people.labelError ?? (!available("pull_request_label_candidates") || !available("pull_request_set_labels") ? webT("pullRequestPanel.labelsUnavailable") : webT("pullRequestPanel.labelsNeedTriageAccess")), version, scopeKey: actionScopeKey, pending: discussion.pending || prActions.pending, blocked: discussion.uncertain };
  // ratchet-allow react-effect-hooks -- v1 refreshes labels with detail; GOAT 2 reads applied state from candidate results.
  useEffect(() => { if (enabled && visible && summary && cwd && labelAllowed && !people.labelUnavailable && !people.uncertain) void people.loadLabels(); }, [enabled, visible, actionScopeKey, version, labelAllowed, !!summary]);
  const controls: PullRequestDiscussionControls = {
    pending: discussion.pending || prActions.pending,
    blocked: discussion.uncertain,
    canEdit: (comment) => available("pull_request_update_comment") && capabilities?.edit?.comment === true && (comment.kind === "issue-comment" || comment.kind === "review-comment") && comment.canEdit === true,
    canDelete: (comment) => available("pull_request_update_comment") && capabilities?.deleteComment === true && viewer?.comment === true && (comment.kind === "issue-comment" || comment.kind === "review-comment") && comment.canEdit === true,
    canDismissReview: available("pull_request_run_action") && capabilities?.actions.includes("dismiss-review") === true && viewer?.actions.includes("dismiss-review") === true && viewer?.requestReviewers === true,
    canReact: (comment) => available("pull_request_set_reaction") && capabilities?.reactions === true && !(comment?.kind === "review" && (!provider || provider === "gitcafe")),
    canReply: available("pull_request_reply_thread") && capabilities?.review.reply === true && viewer?.comment === true,
    canResolve: (canResolve) => available("pull_request_set_thread_resolution") && capabilities?.review.resolve === true && viewer?.resolve === true && canResolve === true,
    draft: discussion.draft,
    setDraft: discussion.setDraft,
    ...(mainComposer && summary ? { onAddToChat: (comment, replies) => mainComposer.insert(`Pull request #${summary.number}: ${summary.title}\n${comment.url ?? summary.url}\n${[comment, ...replies].map((entry) => `@${entry.author?.login ?? "ghost"}:\n${entry.body}`).join("\n\n")}`) } : {}),
    edit: (comment, body) => comment.kind === "issue-comment" || comment.kind === "review-comment" ? discussion.edit({ commentId: comment.id, kind: comment.kind, body }) : Promise.resolve(false),
    deleteComment: (comment) => comment.kind === "issue-comment" || comment.kind === "review-comment" ? discussion.deleteComment({ commentId: comment.id, kind: comment.kind === "issue-comment" ? "delete-issue-comment" : "delete-review-comment", body: "" }) : Promise.resolve(false),
    dismissReview: (id, reason) => discussion.dismissReview({ action: "dismiss-review", reviewId: id, message: reason }),
    react: (subjectId, content, reacted) => discussion.react({ ...(subjectId ? { subjectId } : {}), content, reacted }),
    reply: (threadId, body) => discussion.reply({ threadId, body }),
    resolve: (threadId, resolved) => discussion.resolve({ threadId, resolved }),
  };

  const safeSummaryUrl = summary ? safeHttpUrl(summary.url) : null;

  if (selectedIssue?.scope === actionScopeKey && cwd && visible && enabled) {
    return <V1IssueDetailSurface key={JSON.stringify(selectedIssue.issue)} port={port} cwd={cwd} issue={selectedIssue.issue} threadId={threadId} machine={machine} onBack={() => setSelectedIssue(null)} paneControls={paneControls} headerInset={headerInset} />;
  }

  return (
    <PullRequestDiscussionContext value={controls}>
    <PullRequestReviewContext value={review}>
    <PullRequestPeopleContext value={peopleControls}>
    <div
      data-right-panel="pull-request"
      inert={reconnecting || undefined}
      data-pr-number={reference.number}
      className="relative flex min-h-0 min-w-0 flex-1 flex-col bg-background text-foreground"
    >
      {/* Header */}
      <div className={cn("border-b border-border/60 px-3", headerInset === "page" ? "space-y-2 pt-5 pb-2.5" : "space-y-1.5 py-1.5")}>
        <div data-pr-detail-header-row="" className={cn("flex items-center justify-between gap-2", headerInset === "page" && "min-h-7")}>
          <div className="flex min-w-0 items-center gap-1.5">
            <Tooltip>
              <TooltipTrigger
                render={
                  <Button
                    size="icon-xs"
                    variant="ghost"
                    aria-label={webT("pullRequest.backToList")}
                    onClick={onBackToList}
                  />
                }
              >
                <ArrowLeftIcon aria-hidden className="size-3.5" />
              </TooltipTrigger>
              <TooltipPopup side="bottom">{webT("pullRequest.all")}</TooltipPopup>
            </Tooltip>
            <span className="truncate font-mono text-xs text-muted-foreground">
              {reference.repository}#{reference.number}
            </span>
          </div>

          <div className="flex shrink-0 items-center gap-1">
            {summary ? <Tooltip><TooltipTrigger render={<Button size="xs" variant="outline" aria-label={webT("pullRequestPanel.checkout")} disabled={!available("git_prepare_pull_request_thread") || !cwd || !threadId || !canWriteSource || !checkout.canStart} onClick={() => setCheckoutScope(actionScopeKey)} />}><GitBranchIcon aria-hidden className="size-3.5" /><span>{webT("pullRequestPanel.checkout")}</span></TooltipTrigger><TooltipPopup>{!available("git_prepare_pull_request_thread") ? webT("pullRequestPanel.checkoutUnavailable") : !checkout.canStart ? webT("pullRequestPanel.modelUnavailable") : webT("pullRequestPanel.checkoutPr")}</TooltipPopup></Tooltip> : null}
            {activeDetail ? <PrMergeBox key={confirmScopeKey} detail={activeDetail} state={prActions} port={port} selected={mergeMethod} setSelected={(method) => setMergeSelection({ scope: actionScopeKey, method })} github={provider === "github" || activeDetail.summary.host.toLowerCase() === "github.com"} /> : null}
            {summary && safeSummaryUrl ? (
              <a
                data-pr-detail-open-external=""
                href={safeSummaryUrl}
                target="_blank"
                rel="noopener noreferrer"
                aria-label={webT("pulls.openExternalAria", { number: reference.number, host: reference.host })}
                className="inline-flex size-6 items-center justify-center rounded-md text-muted-foreground hover:bg-accent hover:text-foreground"
              >
                <ExternalLinkIcon aria-hidden className="size-3.5" />
                <span className="sr-only">{webT("threadPr.openOnHost", { host: summary.host })}</span>
              </a>
            ) : null}
            {summary ? <V1PullRequestDetailMenu summary={summary} actions={activeDetail && prActions.permissions ? <PrActionMenu key={confirmScopeKey} detail={activeDetail} state={prActions} port={port} selected={mergeMethod} onDelete={() => setDeleteScope(confirmScopeKey)} canWrite={canWriteSource} onRefresh={() => setRefreshTick((value) => value + 1)} /> : undefined} /> : null}
            <Tooltip>
              <TooltipTrigger
                render={
                  <Button
                    size="icon-xs"
                    variant="ghost"
                    aria-label={webT("pullRequest.refresh")}
                    disabled={loading}
                    onClick={() => setRefreshTick((tick) => tick + 1)}
                  />
                }
              >
                <RefreshCwIcon aria-hidden className={cn("size-3.5", loading && "motion-safe:animate-spin")} />
              </TooltipTrigger>
              <TooltipPopup side="bottom">{webT("pullRequest.refresh")}</TooltipPopup>
            </Tooltip>
            {paneControls ? <>
              <span aria-hidden className="mx-0.5 h-4 w-px bg-border/70" />
              {paneControls}
            </> : null}
          </div>
        </div>

        {summary && statePresentation ? (
          <>
            <div className="flex items-start gap-2">
              <statePresentation.Icon
                aria-hidden
                className={cn("mt-0.5 size-4 shrink-0", statePresentation.toneClassName)}
              />
              {activeDetail ? <PullRequestTitleEditor key={actionScopeKey} title={summary.title} canEdit={actionPolicy(activeDetail, prActions, port).edit} pending={prActions.pending} onSave={(title) => prActions.perform("update", { title })} /> : <h3 className="min-w-0 flex-1 font-medium text-sm leading-snug">{summary.title}</h3>}
            </div>

            <V1PullRequestDetailMeta summary={summary} status={
              <div className="flex flex-wrap items-center gap-2 text-[length:max(12px,0.75rem)] text-muted-foreground">
                <Badge variant="secondary" className="text-[length:max(12px,0.75rem)] sm:text-[length:max(12px,0.75rem)]">
                  {statePresentation.label}
                </Badge>
                {summary.reviewDecision ? (
                  <PullRequestReviewDecisionGlyph decision={summary.reviewDecision} />
                ) : null}
                <PullRequestConflictGlyph
                  state={summary.state}
                  isDraft={summary.isDraft}
                  mergeability={summary.mergeability}
                  baseBranch={summary.baseBranch}
                />
              </div>
            } />
            {activeDetail ? <PrChangeBase key={confirmScopeKey} detail={activeDetail} state={prActions} port={port} canWrite={canWriteSource} github={provider === "github"} scope={cwd ? { cwd, pullRequest: reference, ...(threadId ? { threadId } : {}), ...(machine ? { machine } : {}) } : null} onRefresh={() => setRefreshTick((value) => value + 1)} /> : null}

          </>
        ) : null}

        {prActions.uncertain ? <p role="alert" className="text-xs text-warning-foreground">{prActions.uncertain}</p> : null}
        {discussion.message ? <p role="alert" className="text-xs text-destructive">{discussion.message}</p> : null}
        {people.message ? <div role="alert" className="text-xs text-destructive">{people.message} {people.uncertain ? <Button size="xs" variant="outline" disabled={people.running || !labelAllowed} onClick={() => void people.acknowledgeLabels()}>{webT("pullRequestPanel.checkedPr")}</Button> : null}</div> : null}
        {people.reviewerUnavailable && (people.reviewerError || people.searchError) ? <p role="alert" className="text-xs text-destructive">{people.reviewerError ?? people.searchError}</p> : null}
        {people.labelError ? <div role="alert" className="text-xs text-destructive">{people.labelError} {!people.labelUnavailable ? <Button size="xs" variant="outline" onClick={() => void people.retryLabels()}>{webT("pullRequestPanel.retryLabels")}</Button> : null}</div> : null}
        {prActions.message ? <p role="alert" className="text-xs text-destructive">{prActions.message}</p> : null}
        {prActions.permissionError ? <div role="alert" className="text-xs text-destructive">{prActions.permissionError} {prActions.ownerUnavailable !== "permissions" ? <Button size="xs" variant="outline" onClick={prActions.retryPermissions}>{webT("pullRequestPanel.retryPermissions")}</Button> : null}</div> : null}
        {activeDetail && (!supportsCapabilities || !supportsRunAction || !supportsUpdate) ? (
          <div className="flex flex-wrap gap-x-2 text-xs text-muted-foreground">
            {!supportsCapabilities ? <span>{webT("pullRequestPanel.permissionsUnavailable")}</span> : null}
            {!supportsRunAction ? <span>{webT("pullRequestPanel.actionsUnavailable")}</span> : null}
            {!supportsUpdate ? <span>{webT("pullRequestPanel.editingUnavailable")}</span> : null}
          </div>
        ) : null}
        {activeDetail ? <PrDeleteConfirmation key={confirmScopeKey} open={deleteScope === confirmScopeKey} setOpen={(open) => setDeleteScope(open ? confirmScopeKey : null)} detail={activeDetail} state={prActions} port={port} /> : null}
        {summary && checkoutScope === actionScopeKey ? <PullRequestThreadDialog key={actionScopeKey} open onOpenChange={(open) => setCheckoutScope(open ? actionScopeKey : null)} summary={summary} canLocal={available("git_prepare_pull_request_thread") && !!cwd && !!threadId && canWriteSource && checkout.canStart && !checkout.uncertain && !checkout.unavailable} canWorktree={available("git_prepare_pull_request_thread") && !!cwd && !!threadId && canWriteSource && canOperate && checkout.canStart && (!machine || machineWorktree === "yes") && !checkout.worktreeUnavailable && !checkout.uncertain && !checkout.unavailable} pending={checkout.pending} mode={checkout.mode} message={checkout.message} prepared={!!checkout.prepared} started={!!checkout.startedThreadId} onPrepare={(mode) => void checkout.prepare(mode)} onOpenStarted={checkout.openStarted} onCheckoutAgain={checkout.checkoutAgain} worktreeUnavailableOn={machine && (machineWorktree === "no" || checkout.worktreeUnavailable) ? machine.name || machine.nodeId : undefined} /> : null}
        {/* Detail tab strip: Summary / Timeline / Code */}
        <div className="flex items-center gap-1 overflow-x-auto" role="tablist" aria-label={webT("pullRequest.sections")}>
          {DETAIL_TABS.map((tab) => {
            const active = effectiveTab === tab.id;
            return (
              <button
                key={tab.id}
                type="button"
                role="tab"
                aria-selected={active}
                onClick={() => onChangeDetailTab(tab.id)}
                className={cn(
                  "cursor-pointer rounded-md px-2 py-1 text-xs transition-colors",
                  active
                    ? "bg-accent font-medium text-foreground"
                    : "text-muted-foreground hover:bg-accent/50 hover:text-foreground",
                )}
              >
                {webT(tab.labelKey)}
              </button>
            );
          })}
        </div>
      </div>

      {/* Tab Body */}
      <PullRequestCodePanelHost scopeKey={actionScopeKey} active={effectiveTab === "code"} canRender={Boolean(activeDetail && !error && enabled && supportsDiff && port.getPullRequestDiff)} visible={visible} cwd={cwd} renderCode={(activeCwd) => <PullRequestMarkdownContext value={markdownContext}><Suspense fallback={null}><V1PullRequestCode key={`${actionScopeKey}:${localViewedKey ?? ""}`} initialCommit={selectedCommit} onSelectedCommitChange={setSelectedCommit} revealUrl={revealUrl} onRevealSettled={onRevealSettled} port={port} cwd={activeCwd} threadId={threadId} reference={reference} version={version} refreshTick={refreshTick} viewedEnabled={viewedEnabled} viewedState={viewed} localViewedKey={localViewedKey} /></Suspense></PullRequestMarkdownContext>}><ScrollArea className="min-h-0 flex-1">
        <div className="min-w-0 space-y-4 p-3 text-sm">
          {error ? (
            <div className="flex flex-col items-center gap-2 py-6 text-center">
              <p className="text-destructive text-xs">{localizeForgeError(error)}</p>
              <Button size="xs" variant="outline" onClick={() => setRefreshTick((tick) => tick + 1)}>
                {webT("status.action.retry")}
              </Button>
            </div>
          ) : loading && !activeDetail ? (
            <div
              role="status"
              aria-label={webT("pullRequest.loading")}
              data-pr-detail-skeleton=""
              className="motion-safe:animate-skeleton space-y-4 py-1"
            >
              <span className="sr-only">{webT("pullRequest.loadingProgress")}</span>
              <div className="space-y-2 rounded-xl border border-border bg-background p-3">
                <div className="flex items-center justify-between gap-2">
                  <span aria-hidden="true" className="h-3.5 w-20 rounded-sm bg-muted" />
                  <span aria-hidden="true" className="h-3 w-24 rounded-sm bg-muted" />
                </div>
                <div className="space-y-1.5 pt-1">
                  <span aria-hidden="true" className="block h-3 w-full rounded-sm bg-muted" />
                  <span aria-hidden="true" className="block h-3 w-4/5 rounded-sm bg-muted" />
                </div>
              </div>
              <div className="space-y-2">
                <span aria-hidden="true" className="block h-3 w-24 rounded-sm bg-muted" />
                <span aria-hidden="true" className="block h-3 w-full rounded-sm bg-muted" />
                <span aria-hidden="true" className="block h-3 w-5/6 rounded-sm bg-muted" />
                <span aria-hidden="true" className="block h-3 w-2/3 rounded-sm bg-muted" />
              </div>
            </div>
          ) : !activeDetail ? (
            <p className="py-8 text-center text-muted-foreground text-xs">{webT("pullRequest.unavailable")}</p>
          ) : effectiveTab === "summary" ? (
            <>
              <section data-pr-detail-description-section="" className="min-w-0 space-y-2">
                <h4 className="font-medium text-xs text-muted-foreground">{webT("pullRequest.description")}</h4>
                {activeDetail.body && activeDetail.body.trim().length > 0 ? (
                  <div data-pr-detail-body="">
                    <ChatMarkdown
                      text={activeDetail.body}
                      cwd={undefined}
                      environmentId={GOAT2_ENVIRONMENT_ID}
                      fileActions={false}
                      lineBreaks
                      headingLevelOffset={3}
                      className="text-xs leading-relaxed"
                      visualScopeKey={`pr:${surfaceId ?? "main"}:${actionScopeKey}`}
                    />
                  </div>
                ) : (
                  <p className="text-muted-foreground text-xs">{webT("pullRequest.noDescription")}</p>
                )}
                <PrDescriptionEditor body={activeDetail.body} canEdit={actionPolicy(activeDetail, prActions, port).edit} state={prActions} draft={descriptionDraft} setDraft={setDescriptionDraft} />
                {enabled && visible && cwd && supportsTimeline ? <V1PullRequestDescriptionReactions key={actionScopeKey} port={port} cwd={cwd} threadId={threadId} reference={reference} version={version} refreshTick={refreshTick} /> : null}
              </section>

              <div className="space-y-2 border-t border-border/60 pt-3">
                {activeDetail.reviewers || (capabilities?.reviewers.request && capabilities.reviewers.listCandidates) ? <V1PullRequestReviewersRow reviewers={activeDetail.reviewers} picker={capabilities?.reviewers.request && capabilities.reviewers.listCandidates ? <PullRequestReviewerPicker /> : undefined} /> : null}
                {assigneesSupported || activeDetail.assignees !== undefined ? <PrAssignees key={`assignees:${actionScopeKey}`} port={port} scope={{ cwd: cwd ?? "", pullRequest: reference, ...(threadId ? { threadId } : {}), ...(machine ? { machine } : {}) }} scopeKey={actionScopeKey} version={version} allowed={assigneesAllowed} blocked={discussion.uncertain || discussion.pending || prActions.pending} assignees={activeDetail.assignees} /> : null}
                {milestoneSupported || (activeDetail as typeof activeDetail & { milestone?: unknown }).milestone !== undefined ? <PrMilestone key={`milestone:${actionScopeKey}`} port={port} scope={{ cwd: cwd ?? "", pullRequest: reference, ...(threadId ? { threadId } : {}), ...(machine ? { machine } : {}) }} scopeKey={actionScopeKey} allowed={milestoneAllowed} blocked={discussion.uncertain || discussion.pending || prActions.pending} detail={activeDetail} current={(activeDetail as typeof activeDetail & { milestone?: { current: Milestone | null } }).milestone?.current} /> : null}
                {activeDetail.closingIssues && activeDetail.closingIssues.issues.length > 0 && (provider === undefined || provider === "github") ? (
                  <div data-closing-issues="" className="grid min-w-0 grid-cols-[6rem_minmax(0,1fr)] gap-2 text-xs">
                    <span className="text-muted-foreground">{webT("pullRequestPanel.closingIssues")}</span>
                    <div className="min-w-0 space-y-1">
                      {activeDetail.closingIssues.issues.map((issue) => {
                        const url = safeHttpUrl(issue.url);
                        const label = `${issue.repository.toLowerCase() === reference.repository.toLowerCase() ? "" : `${issue.repository} `}#${issue.number} ${issue.title}`;
                        return <div key={`${issue.repository}#${issue.number}`}>
                          {url && supportsIssueGet && port.getIssue && cwd ? <button type="button" className="text-left text-foreground underline" onClick={() => setSelectedIssue({ scope: actionScopeKey, issue: { host: reference.host, repository: issue.repository, number: issue.number } })}>{label}</button> : url ? <a href={url} target="_blank" rel="noopener noreferrer" className="text-foreground underline">{label}</a> : <span>{label}</span>}
                          <span className="text-muted-foreground"> {webT(issue.state === "open" ? "pullRequestPanel.issueOpen" : "pullRequestPanel.issueClosed")}</span>
                        </div>;
                      })}
                      {activeDetail.closingIssues.totalCount > 10 ? <span className="text-muted-foreground">{webT("pullRequestPanel.issuesMore", { count: activeDetail.closingIssues.totalCount - activeDetail.closingIssues.issues.length })}</span> : null}
                    </div>
                  </div>
                ) : null}
                {capabilities?.labels === true ? (
                  <div className="grid min-h-7 min-w-0 grid-cols-[6rem_minmax(0,1fr)] items-center gap-2 text-xs sm:min-h-6">
                    <span className="flex items-center gap-1.5 text-muted-foreground">
                      <TagIcon className="size-3.5" />
                      {webT("pullRequestPanel.labels")}
                    </span>
                    <span className="flex min-w-0 flex-wrap items-center gap-1">
                      {people.labels ? (
                        people.labels.candidates
                          .filter((entry) => people.overlays[entry.name] ?? entry.isApplied)
                          .map((entry) => (
                            <PullRequestLabelChip
                              key={entry.name}
                              label={{
                                name: `${entry.name}${people.uncertain && people.overlays[entry.name] !== undefined ? ` ${webT("pullRequestPanel.outcomeUncertain")}` : ""}`,
                                color: entry.color,
                              }}
                            />
                          ))
                      ) : (
                        <span className="text-muted-foreground">{webT("providers.state.unavailable")}</span>
                      )}
                      {people.labels &&
                      !people.labels.candidates.some((entry) => people.overlays[entry.name] ?? entry.isApplied) ? (
                        <span className="text-muted-foreground">
                          {people.labels.truncated ? webT("pullRequestPanel.labelsPartial") : webT("providers.details.none")}
                        </span>
                      ) : null}
                      <PullRequestLabelPicker />
                    </span>
                  </div>
                ) : fallbackLabels && fallbackLabels.length > 0 ? (
                  <div
                    data-pr-detail-labels=""
                    className="grid min-h-7 min-w-0 grid-cols-[6rem_minmax(0,1fr)] items-center gap-2 text-xs sm:min-h-6"
                  >
                    <span className="flex items-center gap-1.5 text-muted-foreground">
                      <TagIcon className="size-3.5" />
                      {webT("pullRequestPanel.labels")}
                    </span>
                    <span className="flex min-w-0 flex-wrap items-center gap-1">
                      {fallbackLabels.map((label) => (
                        <PullRequestLabelChip key={label.name} label={label} />
                      ))}
                    </span>
                  </div>
                ) : null}
              </div>

              <section data-pr-detail-checks-section="" className="space-y-2 rounded-xl border border-border bg-card p-3">
                <PullRequestMergeState detail={activeDetail} />
                {requiredChecksUnknown ? <p className="text-xs text-muted-foreground">{webT("pullRequest.requiredChecksUnknown")}</p> : null}
                <div className="flex items-center justify-between gap-2">
                  <h4 className="font-semibold text-[length:max(12px,0.75rem)]">
                    {requiredChecksUnknown ? webT("pullRequest.checksUnknown") : checksPresentation?.label ?? webT("threadPr.checks.heading")}
                  </h4>
                  {activeDetail.checks || activeDetail.requiredContexts?.length ? (
                    <span className="text-[length:max(12px,0.75rem)] text-muted-foreground">
                      {summarizePullRequestChecks(effectiveChecks)}
                    </span>
                  ) : null}
                </div>
                <PullRequestChecksList checks={effectiveChecks} onLoadLog={cwd && port.getPullRequestCheckLog ? (checkUrl) => port.getPullRequestCheckLog?.({ cwd, pullRequest: reference, checkUrl, ...(threadId ? { threadId } : {}), ...(machine ? { machine } : {}) }) ?? Promise.reject(new Error("unavailable")) : undefined} />
                {cwd && capabilities?.workflowRuns === true && supportsWorkflowRuns && port.getPullRequestWorkflowRuns ? <WorkflowRuns key={`${actionScopeKey}:${activeDetail.headSha ?? ""}:${actionPolicy(activeDetail, prActions, port).action("cancel-workflow-run")}`} load={(runId) => port.getPullRequestWorkflowRuns?.({ cwd, pullRequest: reference, ...(runId === undefined ? {} : { runId }), ...(threadId ? { threadId } : {}), ...(machine ? { machine } : {}) }) ?? Promise.reject(new Error("unavailable"))} disabled={prActions.pending || !!prActions.uncertain} loadWorkflows={async () => { const result = await port.getPullRequestWorkflowRuns?.({ cwd, pullRequest: reference, includeWorkflows: true, ...(threadId ? { threadId } : {}), ...(machine ? { machine } : {}) }); if (!result?.workflows) throw new Error("Workflow definitions unavailable"); return { workflows: result.workflows, truncated: result.truncated }; }} dispatch={activeDetail.headSha && actionPolicy(activeDetail, prActions, port).action("dispatch-workflow") ? (workflowId, workflowInputs) => prActions.perform("action", { action: "dispatch-workflow", headSha: activeDetail.headSha ?? "", workflowId, workflowInputs }) : undefined} cancel={activeDetail.headSha && actionPolicy(activeDetail, prActions, port).action("cancel-workflow-run") ? (runId) => prActions.perform("action", { action: "cancel-workflow-run", headSha: activeDetail.headSha ?? "", runId }) : undefined} /> : null}
                {cwd && (provider === "github" || activeDetail.summary.host.toLowerCase() === "github.com") && supportsDeployments && port.getPullRequestDeployments ? <Deployments place={actionScopeKey} key={`deployments:${actionScopeKey}:${activeDetail.headSha ?? ""}:${refreshTick}`} load={async () => { const result = await port.getPullRequestDeployments?.({ cwd, pullRequest: reference, ...(threadId ? { threadId } : {}), ...(machine ? { machine } : {}) }); if (!result || !activeDetail.headSha || result.headSha !== activeDetail.headSha) throw new Error("stale deployment data"); return result; }} disabled={prActions.pending} uncertain={prActions.uncertain} message={prActions.message} review={activeDetail.headSha && actionPolicy(activeDetail, prActions, port).action("approve-deployment") && actionPolicy(activeDetail, prActions, port).action("reject-deployment") ? (runId, environmentIds, state, message) => prActions.perform("action", { action: state === "approved" ? "approve-deployment" : "reject-deployment", headSha: activeDetail.headSha ?? "", runId, environmentIds, message }) : undefined} /> : null}
                <PrAutoMergeStatus detail={activeDetail} state={prActions} port={port} />
                <PrMergeQueue key={`queue:${confirmScopeKey}:${activeDetail.headSha ?? ""}:${activeDetail.mergeQueue?.entryState ?? ""}`} detail={activeDetail} state={prActions} port={port} onRefresh={() => setRefreshTick((value) => value + 1)} />
                <PrApproveWorkflows key={confirmScopeKey} detail={activeDetail} state={prActions} port={port} />
                <div className="flex flex-wrap justify-end gap-2">
                  <PrRerunFailedChecks key={`rerun:${confirmScopeKey}:${activeDetail.headSha ?? ""}`} detail={activeDetail} state={prActions} port={port} />
                  <PrRerunAllChecks key={`rerun-all:${confirmScopeKey}:${activeDetail.headSha ?? ""}`} detail={activeDetail} state={prActions} port={port} />
                </div>
              </section>
            </>
          ) : effectiveTab === "timeline" && supportsTimeline && port.getPullRequestTimeline && cwd ? (
            <V1PullRequestTimeline key={actionScopeKey} port={port} cwd={cwd} threadId={threadId} reference={reference} detail={activeDetail} refreshTick={refreshTick} version={version} onOpenCommit={supportsDiff ? (oid) => { setSelectedCommit(oid); onChangeDetailTab("code"); } : undefined} />
          ) : effectiveTab === "timeline" ? (
            <div className="space-y-2 text-xs">
              <div className="rounded-xl border border-border bg-card p-2.5">
                <p className="font-semibold text-foreground">
                  {webT("pullRequest.openedBy", { author: activeDetail.summary.author ? `@${activeDetail.summary.author.login}` : webT("pulls.filter.author"), number: activeDetail.summary.number })}
                </p>
                <p className="text-muted-foreground">
                  {activeDetail.summary.headBranch} → {activeDetail.summary.baseBranch}
                  {activeDetail.headSha ? ` · ${activeDetail.headSha.slice(0, 7)}` : ""}
                </p>
              </div>
              {activeDetail.summary.updatedAt ? (
                <div className="rounded-xl border border-border bg-card p-2.5 text-muted-foreground">
                  {webT("pullRequest.lastUpdated", { time: formatShortRelativeTime(activeDetail.summary.updatedAt, locale) })}
                </div>
              ) : null}
            </div>
          ) : (
            <div className="space-y-3">
              <div className="flex items-center justify-between rounded-xl border border-border bg-card p-3">
                <div className="space-y-0.5">
                  <p className="font-semibold text-[length:max(12px,0.75rem)]">
                    {activeDetail.summary.changedFiles !== undefined
                      ? webT(activeDetail.summary.changedFiles === 1 ? "pullRequest.changedFileOne" : "pullRequest.changedFileOther", { count: activeDetail.summary.changedFiles })
                      : webT("pullRequest.changedFiles")}
                  </p>
                  <p className="font-mono text-[length:max(12px,0.75rem)] text-muted-foreground">
                    {activeDetail.summary.headBranch} → {activeDetail.summary.baseBranch}
                  </p>
                </div>
                {activeDetail.summary.additions !== undefined && activeDetail.summary.deletions !== undefined ? (
                  <PullRequestDiffStat
                    additions={activeDetail.summary.additions}
                    deletions={activeDetail.summary.deletions}
                  />
                ) : null}
              </div>
              {onOpenDiffTab ? (
                <Button size="xs" variant="outline" onClick={onOpenDiffTab}>
                  <FileDiffIcon aria-hidden className="size-3.5" />
                  <span>{webT("pullRequest.openChangesTab")}</span>
                </Button>
              ) : null}
            </div>
          )}
        </div>
      </ScrollArea></PullRequestCodePanelHost>
      {activeDetail && cwd ? <div className="absolute right-4 bottom-3 z-20"><PullRequestComposer key={actionScopeKey} body={discussion.draft("composer", "")} setBody={(body) => discussion.setDraft("composer", body)} canComment={available("pull_request_comment") && prActions.permissions?.capabilities.comment === true && prActions.permissions.viewerPermissions.comment === true} followUp={available("pull_request_run_action") && actionPolicy(activeDetail, prActions, port).action(activeDetail.summary.state === "open" ? "close" : "reopen") ? activeDetail.summary.state === "open" ? "close" : activeDetail.summary.state === "closed" ? "reopen" : null : null} disabled={discussion.pending || prActions.pending} uncertain={discussion.uncertain} onSubmit={discussion.comment} /></div> : null}
    </div>
    </PullRequestPeopleContext>
    </PullRequestReviewContext>
    </PullRequestDiscussionContext>
  );
}
