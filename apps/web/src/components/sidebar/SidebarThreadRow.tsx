import { observeSidebarSpinner } from "./sidebarSpinner";
import { useSidebarBranch, withoutRemovedCheckout } from "./useSidebarBranch";
import { JumpHintBadge } from "./SidebarJumpHintBadge";
import { sidebarWorkingLabel } from "./sidebarWorkingLabel";
import { ThreadHoverCard, ThreadHoverCardPopup } from "../ThreadHoverCard";
import { ThreadTerminalStatusButton } from "../ThreadStatusIndicators";
import { discardComposerDraft } from "../../lib/discardComposerDraft";
import { useSupportsMultiplePullRequests } from "~/hooks/useSupportsMultiplePullRequests";
import { useDeadlinePassed } from "~/hooks/useDeadline";
import { resolveThreadCurrentPullRequestLink } from "@goat2/client-runtime/thread-pull-requests";
import { threadOriginLabel } from "@goat2/client-runtime/state/models";
import { animateSidebarLayoutChanges } from "../../sidebar/animateSidebarLayoutChanges";
import { useSortable } from "@dnd-kit/sortable";
import { useGT } from "gt-react";
import { CSS } from "@dnd-kit/utilities";
import {
  canSnooze,
  hasQueuedTurnStart,
  QUEUED_TURN_START_GRACE_MS,
} from "@goat2/client-runtime/state/thread-settled";
import {
  resolveSettledThreadTimestamp,
  resolveThreadActivityTimestamp,
} from "@goat2/client-runtime/state/thread-sort";
import { type EnvironmentThreadSearchMatch } from "@goat2/client-runtime/state/thread-search";
import { scopeThreadRef, scopedThreadKey } from "@goat2/client/scoped-refs";
import {
  AuthOrchestrationOperateScope,
  type EnvironmentMachineKind,
  type ScopedThreadRef,
} from "@goat2/contracts";

import type { TimestampFormat } from "@goat2/contracts/settings";
import {
  AlarmClockIcon,
  AlarmClockOffIcon,
  ArrowRightLeftIcon,
  CheckIcon,
  CircleAlertIcon,
  CircleCheckIcon,
  CircleDashedIcon,
  CircleDotIcon,
  GitBranchIcon,
  GlobeIcon,
  MessageCircleQuestionIcon,
  PinIcon,
  PinOffIcon,
  ShieldQuestionIcon,
  SquarePenIcon,
  TerminalIcon,
  UndoIcon as Undo2Icon,
  UserRoundIcon,
  XIcon,
} from "~/components/solar";
import {
  memo,
  useRef,
  useState,
  type KeyboardEvent as ReactKeyboardEvent,
  type MouseEvent as ReactMouseEvent,
  type PointerEvent as ReactPointerEvent,
  type ReactNode,
} from "react";

import { useRightPanelStore } from "../../rightPanelStore";
import { useOpenPrLink } from "../../lib/openPullRequestLink";
import { useUiStateStore } from "../../uiStateStore";
import { useThreadSelectionStore } from "../../threadSelectionStore";
import { readEnvironmentScope, useEnvironmentScope } from "../../state/session";

import { RelativeTimeLabel } from "../RelativeTimeLabel";
import type { SidebarThreadSummary } from "../../types";
import type { EnvironmentProject } from "@goat2/client-runtime/state/models";
import { cn } from "~/lib/utils";
import { isImeComposingEvent } from "~/ui-state/ime";
import { textDirection } from "~/textDirection";
import { EnvironmentMachineIcon } from "../EnvironmentMachineIcon";
import { ThreadHistoryArchiveHint } from "../ThreadHistoryArchiveHint";
import { SidebarOpenSubagent } from "./SidebarOpenSubagent";
import { useSidebarHoverPreviewOwnsRow } from "./sidebarHoverSurface";
import { useThreadContextDragHandle } from "./useThreadContextDrag";
import {
  SidebarEnvironmentConnectionDot,
  SidebarEnvironmentConnectionStatus,
} from "./SidebarEnvironmentConnection";
import type { EnvironmentThreadShell } from "@goat2/client-runtime/state/models";
import {
  hasUnseenCompletion,
  resolveSidebarRowAccessibility,
  type SidebarDropVerb,
  resolveSidebarRowStatus,
  resolveThreadLastVisitedAt,
  shouldRecedeSidebarThread,
  isSidebarThreadWoke,
  resolveSidebarThreadDragMode,
  sidebarFolderName,
  sidebarShortDeviceName,
  type SidebarChildAttention,
  type SidebarSection,
  withSidebarChildRequest,
  useSidebarRowSubscriptionLease,
  setFileDragActive,
} from "../Sidebar.logic";
import { resolveLocalCheckoutBranchMismatch } from "../BranchToolbar.logic";
import {
  ThreadPullRequestBadgeControl,
  ThreadPullRequestsMiniList,
  ThreadWorktreeIndicator,
  prStatusIndicator,
  resolveThreadPullRequestBadge,
  terminalStatusFromRunningIds,
  type TerminalStatusIndicator,
  useLinkedThreadPullRequest,
  ThreadSearchPullRequestNumber,
} from "../ThreadStatusIndicators";
import type { SnoozePreset } from "../Sidebar.snooze";
import { SnoozeMenuButton } from "./SidebarSnoozeMenuButton";
import { useThreadShell } from "../../state/entities";
import { rowThreadWithLaunch } from "./launchingThreads";
import { ProjectFavicon, type ProjectFaviconProject } from "../ProjectFavicon";
import { ThreadSearchMatchExcerpt } from "../ThreadSearchMatch";
import { makeWorkspaceFileDropHandlers } from "../chat/workspaceFileDrop";
import { ProviderInstanceIcon } from "../chat/ProviderInstanceIcon";
import { getTriggerDisplayModelName } from "../chat/providerIconUtils";
import { shouldShowInstanceBadge, type ProviderInstanceEntry } from "../../providerInstances";
import { useThreadRunningTerminalIds } from "../../state/terminalSessions";
import { InlineButton } from "../ui/button";
import { Tooltip, TooltipPopup, TooltipTrigger } from "../ui/tooltip";
import { MiddleTruncate } from "../ui/middle-truncate";
import { useThreadHasUnsentDraft } from "../../composerDraftStore";
import { PersistenceIcon } from "../../providers/PersistenceToggle.tsx";
import { useWebT, type WebTranslationKey } from "../../i18n/index.ts";

// Retain each trigger's Base UI root; keep a popup mounted after its first open for exit transitions.
function RowTooltip({ children, popup, disabled }: {
  children: ReactNode;
  popup: ReactNode;
  disabled?: boolean | undefined;
}) {
  const [opened, setOpened] = useState(false);
  return (
    <Tooltip disabled={disabled} onOpenChange={(open) => {
      if (open) setOpened(true);
    }}>
      {children}
      {opened ? popup : null}
    </Tooltip>
  );
}

// The fields thread rows show. Provider status pushes refresh `checkedAt`,
// status and auth on every provider; leaving those out keeps each
// environment's map, and every memoized row, stable across them.
export type SidebarProviderEntry = Pick<
  ProviderInstanceEntry,
  | "instanceId"
  | "driverKind"
  | "enabled"
  | "displayName"
  | "accentColor"
  | "acpRegistryAgentId"
  | "acpRegistryIconUrl"
  | "models"
>;

export function SidebarThreadTooltip({
  thread,
  project,
  projectDisplayName,
  environmentLabel,
  environmentMachine,
  providerEntry,
  providerEntryByInstanceId,
  showInstanceBadge,
  modelInstanceId,
  modelLabel,
  branchMismatch,
  terminalStatus,
  terminalProcessCount,
}: {
  thread: SidebarThreadSummary;
  project: ProjectFaviconProject | null;
  projectDisplayName: string | null;
  environmentLabel: string | null;
  environmentMachine: EnvironmentMachineKind;
  providerEntry: SidebarProviderEntry | null;
  providerEntryByInstanceId: ReadonlyMap<string, SidebarProviderEntry>;
  showInstanceBadge: boolean;
  modelInstanceId: string;
  modelLabel: string;
  branchMismatch: {
    threadBranch: string;
    currentBranch: string;
  } | null;
  terminalStatus: TerminalStatusIndicator | null;
  terminalProcessCount: number;
}) {
  const driverKind = providerEntry?.driverKind ?? null;
  const t = useWebT();
  const previousProviderNames = thread.providerInstanceHistory
    .filter((instanceId) => instanceId !== modelInstanceId)
    .map((instanceId) => providerEntryByInstanceId.get(instanceId)?.displayName ?? instanceId);
  const supportsMultiplePullRequests = useSupportsMultiplePullRequests(thread.environmentId);
  return (
    <ThreadHoverCardPopup side="right" align="start" sideOffset={4}>
      <ThreadHoverCard
        title={thread.title}
        footer={
          supportsMultiplePullRequests && thread.pullRequests.length > 0 ? (
            <div className="border-t border-border/60 pt-2 pl-0.5 text-xs text-muted-foreground">
              <ThreadPullRequestsMiniList pullRequests={thread.pullRequests} />
            </div>
          ) : null
        }
      >
        {projectDisplayName ? (
          <div className="flex min-w-0 items-center gap-2">
            {project ? <ProjectFavicon project={project} className="size-3 shrink-0" /> : null}
            <div className="min-w-0 truncate text-foreground/75">{projectDisplayName}</div>
          </div>
        ) : null}
        {environmentLabel ? (
          <div className="flex min-w-0 items-center gap-2">
            <EnvironmentMachineIcon
              kind={environmentMachine}
              className="size-3 shrink-0 stroke-muted-foreground"
            />
            <div className="min-w-0 truncate text-foreground/75">{environmentLabel}</div>
            <SidebarEnvironmentConnectionStatus environmentId={thread.environmentId} />
          </div>
        ) : null}
        {thread.branch ? (
          <div className="flex min-w-0 items-center gap-2">
            <GitBranchIcon className="size-3 shrink-0 stroke-muted-foreground" />
            <MiddleTruncate value={thread.branch} className="flex" />
          </div>
        ) : null}
        {branchMismatch ? (
          <div className="flex min-w-0 items-start gap-2 text-warning">
            <CircleAlertIcon aria-hidden className="mt-0.5 size-3 shrink-0 stroke-current" />
            <div className="min-w-0 flex-1 wrap-break-word">
              {t("sidebar.rowTooltip.branchMismatch")}
            </div>
          </div>
        ) : null}
        {driverKind ? (
          <div className="flex min-w-0 items-center gap-2">
            <ProviderInstanceIcon
              driverKind={driverKind}
              displayName={
                providerEntry?.displayName ?? thread.runtime?.providerName ?? modelInstanceId
              }
              accentColor={providerEntry?.accentColor}
              acpRegistryAgentId={providerEntry?.acpRegistryAgentId}
              acpRegistryIconUrl={providerEntry?.acpRegistryIconUrl}
              showBadge={showInstanceBadge && providerEntry?.accentColor !== undefined}
              badgeContent="none"
              badgeClassName="h-2 min-w-2 px-0"
              iconClassName="size-3 shrink-0 grayscale opacity-60"
            />
            <div className="min-w-0 truncate text-foreground/75">
              {showInstanceBadge && providerEntry
                ? `${modelLabel} · ${providerEntry.displayName}`
                : modelLabel}
            </div>
          </div>
        ) : null}
        {previousProviderNames.length > 0 ? (
          <div className="flex min-w-0 items-center gap-2">
            <ArrowRightLeftIcon className="size-3 shrink-0 stroke-muted-foreground" />
            <div className="min-w-0 truncate text-foreground/75">
              {t("sidebar.rowTooltip.handedOffFrom", { providers: previousProviderNames.join(", ") })}
            </div>
          </div>
        ) : null}
        {terminalStatus ? (
          <div className="flex min-w-0 items-center gap-2">
            <TerminalIcon
              aria-hidden
              className={cn("size-3 shrink-0", terminalStatus.colorClass)}
            />
            <div className="min-w-0 truncate text-foreground/75">
              {t(
                terminalProcessCount === 1
                  ? "sidebar.rowTooltip.terminalOne"
                  : "sidebar.rowTooltip.terminalOther",
                { count: terminalProcessCount },
              )}
            </div>
          </div>
        ) : null}
        {thread.runtime?.lastError ? (
          <div
            className={cn(
              "flex min-w-0 items-center gap-2",
              thread.runtime.lastErrorClass === "usage_limit" ? "text-warning" : "text-error",
            )}
          >
            <CircleAlertIcon className="size-3 shrink-0 stroke-current" />
            <div className="min-w-0 truncate">
              {thread.runtime.lastErrorClass === "usage_limit"
                ? t("sidebar.rowTooltip.usageLimit")
                : t("sidebar.rowTooltip.error")}
            </div>
          </div>
        ) : null}
      </ThreadHoverCard>
    </ThreadHoverCardPopup>
  );
}

type SortableThreadRowBag = Pick<
  ReturnType<typeof useSortable>,
  "listeners" | "setNodeRef" | "transform" | "transition" | "isDragging"
>;

export const draftSurfaceClassName = "bg-warning/4 hover:bg-warning/8";
export const draftPenClassName = "size-3 shrink-0 text-warning-foreground";

// useSortable memoizes on its `disabled` object, so a fresh one per render
// re-renders every row and marker on each sidebar update.
export const SIDEBAR_SORTABLE_DRAG_DISABLED = { draggable: true } as const;
const SIDEBAR_SORTABLE_DRAG_ENABLED = { draggable: false } as const;

// Takes the row's props rather than a render function: a closure from the
// sidebar body is new on every sidebar render, which rebuilt the bag and
// re-rendered every memoized row with it.
export function SortableThreadRow(
  props: Omit<SidebarThreadRowProps, "sortable"> & {
    sortableId: string;
    onThreadParentDrag?: Parameters<typeof useThreadContextDragHandle>[0]["onThreadParentDrag"];
    sortableDisabled: boolean;
    contextDrag: boolean;
    section: SidebarSection;
    reorderable: boolean;
    dropPending: boolean;
  },
) {
  const { sortableId, sortableDisabled, contextDrag, onThreadParentDrag, ...rowProps } = props;
  const section = rowProps.section;

  const canOperateThread = useEnvironmentScope(
    rowProps.thread.environmentId,
    AuthOrchestrationOperateScope,
  );
  const dragMode = resolveSidebarThreadDragMode({
    section,
    reorderable: rowProps.reorderable,
    renaming: rowProps.isRenaming,
    dropPending: rowProps.dropPending,
    canOperate: canOperateThread,
  });
  const { listeners, setNodeRef, transform, transition, isDragging } = useSortable({
    id: sortableId,
    disabled:
      sortableDisabled || dragMode !== "sort"
        ? SIDEBAR_SORTABLE_DRAG_DISABLED
        : SIDEBAR_SORTABLE_DRAG_ENABLED,
    animateLayoutChanges: animateSidebarLayoutChanges,
  });
  const contextDragListeners = useThreadContextDragHandle({
    threadKey: sortableId,
    onThreadParentDrag,
    title: rowProps.thread.title,
    disabled: dragMode !== "context",
  });
  // dnd-kit memoizes each field but not the bag, so the memoized row would
  // rerender on every shell update without this.
  const bag = {
    listeners: dragMode === "sort" ? listeners : contextDragListeners,
    setNodeRef,
    transform: contextDrag ? null : transform,
    transition: contextDrag && isDragging ? "transform 150ms ease-out" : transition,
    isDragging: isDragging && !contextDrag,
  };
  // The sidebar arranges rows from quiet shells, which hold still while a
  // thread streams; reading the live shell here re-renders only this row.
  const live = useThreadShell(scopeThreadRef(rowProps.thread.environmentId, rowProps.thread.id));
  const thread = rowThreadWithLaunch(rowProps.thread, live);
  // Keyed by variant so a card/slim switch remounts the row.
  return <SidebarThreadRow key={rowProps.variant} {...rowProps} thread={thread} sortable={bag} />;
}
export type SidebarSweepAction = "settle" | "unsettle" | "unsnooze";
// The drop or sweep destination badge: an icon and the verb in the person's language.
const dropVerbBadge: Record<SidebarDropVerb, { readonly icon: ReactNode; readonly label: WebTranslationKey }> = {
  pin: { icon: <PinIcon aria-hidden className="size-3" />, label: "sidebar.row.pin" },
  unpin: { icon: <PinOffIcon aria-hidden className="size-3" />, label: "sidebar.row.unpin" },
  settle: { icon: <CircleCheckIcon aria-hidden className="size-3" />, label: "sidebar.row.markDone" },
  unsettle: { icon: <Undo2Icon aria-hidden className="size-3" />, label: "sidebar.row.reopen" },
  wake: { icon: <AlarmClockOffIcon aria-hidden className="size-3" />, label: "sidebar.row.wake" },
};

type SidebarThreadRowProps = {
  thread: SidebarThreadSummary;
  // The open subagent this row owns; subagents never get rows of their own.
  openSubagent: EnvironmentThreadShell | null;
  // A pending approval or question from one of this row's subagents.
  childAttention: SidebarChildAttention | undefined;
  // Threads this row launched, folded under it (SidebarLaunchGroup).
  launchGroup?: ReactNode;
  onOpenDelegatedChild: (threadRef: ScopedThreadRef) => void;
  onStopDelegatedChild: (threadRef: ScopedThreadRef) => void;
  onDelegatedChildContextMenu: (
    threadRef: ScopedThreadRef,
    position: { x: number; y: number },
  ) => void;
  isStoppingOpenSubagent: boolean;
  variant: "card" | "slim";
  // GOAT 2 appearance layout.sidebarRowLayout "card": a card row gets a third line (branch and model).
  detailLine?: boolean | undefined;
  navigationParent?: string | undefined;
  variantAction: SidebarSweepAction;
  settlementSupported: boolean;
  snoozeSupported: boolean;
  pinningSupported: boolean;
  isPinned: boolean;
  sortable?: SortableThreadRowBag | undefined;
  dropVerb: SidebarDropVerb | null;
  dragOverPinned: boolean;
  sweepAction: SidebarSweepAction | null;
  snoozeWakeLabelText: string | null;
  wokeAt: string | null;
  /** Explicit host run outcome when available (cardShell folds non-empty excerpts on idle rows to "completed"). */
  latestRunOutcome?: string | null | undefined;
  persistence?: "on" | "paused" | null;
  isActive: boolean;
  // Set on the active row only; scrolls it into view when a reveal is owed.
  revealRef?: ((row: HTMLElement, threadKey: string) => (() => void) | undefined) | undefined;
  // Unlike isActive, never true for the ancestor standing in for an open
  // subagent: drafts and PR clicks care about which composer is on screen.
  isRouteThread: boolean;
  readOpensPullRequestsInRightPanel: () => boolean;
  jumpLabel: string | null;
  currentEnvironmentId: string | null;
  environmentLabel: string | null;
  // Globe hue for remote rows; distinct per known device.
  environmentHueClassName: string;
  environmentMachine: EnvironmentMachineKind;
  project: EnvironmentProject | null;
  projectDisplayName: string | null;
  providerEntryByInstanceId: ReadonlyMap<string, SidebarProviderEntry>;
  timestampFormat: TimestampFormat;
  onThreadClick: (event: ReactMouseEvent, threadRef: ScopedThreadRef) => void;
  onThreadActivate: (threadRef: ScopedThreadRef) => void;
  onStartRename: (threadRef: ScopedThreadRef, title: string) => void;
  onRenameTitleChange: (title: string) => void;
  onCommitRename: (threadRef: ScopedThreadRef, title: string) => void;
  onCancelRename: () => void;
  isRenaming: boolean;
  renamingTitle: string;
  onContextMenu: (threadRef: ScopedThreadRef, position: { x: number; y: number }) => void;
  onSettle: (threadRef: ScopedThreadRef) => void;
  onActionSweepStart: (
    threadRef: ScopedThreadRef,
    action: SidebarSweepAction,
    event: PointerEvent,
  ) => void;
  onUnsettle: (threadRef: ScopedThreadRef) => void;
  onSnooze: (threadRef: ScopedThreadRef, preset: Pick<SnoozePreset, "snoozedUntil">) => void;
  onUnsnooze: (threadRef: ScopedThreadRef) => void;
  onUnpin: (threadRef: ScopedThreadRef) => void;
  onAcknowledgeWoke: (threadRef: ScopedThreadRef, visitedAt: string) => void;
  onFileDropThreads?: ((threadRef: ScopedThreadRef, files: File[]) => void) | undefined;
};

// Mounted only while renaming, so each rename starts uncommitted (also the top sections' rows, #6109).
export function ThreadRenameInput(props: {
  title: string;
  onTitleChange: (title: string) => void;
  onCommit: () => void;
  onCancel: () => void;
}) {
  const translate = useWebT();
  // Enter and Escape blur the input as it unmounts; that blur must not commit again.
  const settledRef = useRef(false);
  const handleKeyDown = (event: ReactKeyboardEvent<HTMLInputElement>) => {
    event.stopPropagation();
    if (event.nativeEvent.isComposing || event.keyCode === 229) return;
    if (event.key === "Enter") {
      event.preventDefault();
      settledRef.current = true;
      props.onCommit();
    } else if (event.key === "Escape") {
      event.preventDefault();
      settledRef.current = true;
      props.onCancel();
    }
  };
  return (
    <input
      autoFocus
      value={props.title}
      dir="auto"
      aria-label={translate("thread.rename.label")}
      onChange={(event) => props.onTitleChange(event.target.value)}
      onFocus={(event) => event.currentTarget.select()}
      onKeyDown={handleKeyDown}
      onBlur={() => {
        if (!settledRef.current) props.onCommit();
      }}
      onClick={(event) => event.stopPropagation()}
      onDoubleClick={(event) => event.stopPropagation()}
      className="-mx-1 min-w-0 flex-1 rounded-sm bg-card px-1 text-sm font-medium text-card-foreground outline-none ring-1 ring-inset ring-input focus:ring-foreground"
    />
  );
}

export const SidebarThreadRow = memo(function SidebarThreadRow(props: SidebarThreadRowProps) {
  const gt = useGT();
  const translate = useWebT();
  const {
    isRenaming,
    onCancelRename,
    onCommitRename,
    onContextMenu,
    onAcknowledgeWoke,
    onFileDropThreads,
    onRenameTitleChange,
    onSettle,
    onActionSweepStart,
    onSnooze,
    onStartRename,
    onThreadActivate,
    onThreadClick,
    onUnsettle,
    onUnsnooze,
    onUnpin,
    readOpensPullRequestsInRightPanel,
    renamingTitle,
    thread,
    variant,
    variantAction,
  } = props;
  const threadRef = scopeThreadRef(thread.environmentId, thread.id);
  const threadKey = scopedThreadKey(threadRef);
  const delegatedChildrenGroup = props.openSubagent ? (
    <SidebarOpenSubagent
      thread={props.openSubagent}
      onOpen={props.onOpenDelegatedChild}
      onStop={props.onStopDelegatedChild}
      onContextMenu={props.onDelegatedChildContextMenu}
      isStopping={props.isStoppingOpenSubagent}
    />
  ) : null;
  const canOperateThread = useEnvironmentScope(thread.environmentId, AuthOrchestrationOperateScope);
  const { leaseLiveStatus, rowRef: leaseRowRef } = useSidebarRowSubscriptionLease(props.isActive);
  const { revealRef } = props;
  const rowRef = (row: HTMLElement | null) => {
    const stopReveal = row === null ? undefined : revealRef?.(row, threadKey);
    const releaseLease = leaseRowRef(row);
    if (!stopReveal) return releaseLease;
    return () => {
      stopReveal();
      releaseLease?.();
    };
  };
  const isRegeneratingTitle = thread.titleRegeneration != null;
  // GOAT 2: while this row's space preview card is open or about to open it is the row's one hover surface.
  const hoverPreviewOwnsRow = useSidebarHoverPreviewOwnsRow(threadKey);
  const localLastVisitedAt = useUiStateStore((state) => state.threadLastVisitedAtById[threadKey]);
  const lastVisitedAt = resolveThreadLastVisitedAt(thread.lastVisitedAt, localLastVisitedAt);
  const isSelected = useThreadSelectionStore((state) => state.selectedThreadKeys.has(threadKey));
  const openPrLink = useOpenPrLink();
  const runningTerminalIds = useThreadRunningTerminalIds({
    environmentId: thread.environmentId,
    threadId: thread.id,
  });
  const terminalStatus = terminalStatusFromRunningIds(runningTerminalIds);
  const hasUnsentDraft = useThreadHasUnsentDraft(threadRef) && !props.isRouteThread;
  const handleDiscardDraftClick = (event: ReactMouseEvent) => {
    event.preventDefault();
    event.stopPropagation();
    discardComposerDraft(threadRef);
  };

  const gitCwd = thread.worktreePath ?? props.project?.workspaceRoot ?? null;
  const linkedPullRequestStatus = useLinkedThreadPullRequest(
    thread.environmentId,
    thread.linkedPullRequest,
    leaseLiveStatus,
    thread.pullRequests,
    thread.branchPullRequest,
  );
  const visibleGitStatus = useSidebarBranch(thread, gitCwd, leaseLiveStatus);
  const checkoutThread = withoutRemovedCheckout(thread, visibleGitStatus);
  const pr = linkedPullRequestStatus?.pr ?? null;
  const supportsMultiplePullRequests = useSupportsMultiplePullRequests(thread.environmentId);
  const currentLinkedPr = supportsMultiplePullRequests
    ? resolveThreadCurrentPullRequestLink(thread.pullRequests)
    : null;

  const isUnread = hasUnseenCompletion({ ...thread, lastVisitedAt });
  const status = resolveSidebarRowStatus({
    ...withSidebarChildRequest(thread, props.childAttention),
    lastVisitedAt,
  });
  // Wake attention is independent of lifecycle and clears at its visited
  // watermark. A malformed visit cannot silently acknowledge a wake.
  const isWoke = isSidebarThreadWoke(props.wokeAt, lastVisitedAt);
  // Background work always recedes when it is not selected: an unread parent
  // completion must not pull a still-working thread back into the foreground.
  // Ready and action-required rows keep their unread and wake prominence.
  const shouldRecede = shouldRecedeSidebarThread({
    status,
    isUnread,
    isWoke,
    isActive: props.isActive,
    isSelected,
  });
  const isNeedsYou = status === "approval" || status === "input" || status === "request";
  const isRunning = status === "working" || status === "waiting";
  const isFailed = status === "failed" || status === "limited";
  const hasCompletedOutcome =
    props.latestRunOutcome != null
      ? props.latestRunOutcome === "completed"
      : thread.latestRun?.status === "completed";
  const isCompletedDone =
    status === "ready" &&
    !isUnread &&
    !isWoke &&
    hasCompletedOutcome;
  const rowStatus = isNeedsYou
    ? "needs-you"
    : isRunning
      ? "running"
      : isFailed
        ? "failed"
        : isWoke
          ? "woke"
          : isUnread
            ? "unread"
            : isCompletedDone
              ? "done"
              : undefined;
  const topStatus =
    status === "working"
      ? {
          label: sidebarWorkingLabel(thread.runtime?.status, thread.goal?.status === "active"),
          icon: "working" as const,
          className: "text-muted-foreground",
        }
      : status === "waiting"
        ? {
            label: "Waiting",
            icon: "waiting" as const,
            className: "text-muted-foreground",
          }
        : status === "approval"
          ? {
              label: "Approval",
              icon: "approval" as const,
              className: "text-(--fg-primary)",
            }
          : status === "input"
            ? {
                label: "Input",
                icon: "input" as const,
                className: "text-(--fg-primary)",
              }
            : status === "request"
              ? {
                  label: "Request",
                  icon: "request" as const,
                  className: "text-(--fg-primary)",
                }
              : status === "limited"
                ? {
                    label: "Limited",
                    icon: "failed" as const,
                    className: "text-muted-foreground",
                  }
                : status === "failed"
                  ? {
                      label: "Failed",
                      icon: "failed" as const,
                      className: "text-muted-foreground",
                    }
                  : isWoke
                    ? {
                        label: "Woke",
                        icon: "woke" as const,
                        className: "text-warning-foreground",
                      }
                    : null;
  const isWokeStatus = topStatus?.icon === "woke";
  const needsYouDot = isNeedsYou ? (
    <span
      aria-hidden
      data-row-status-dot="needs-you"
      className="size-1.5 shrink-0 rounded-full bg-(--signal-needs)"
    />
  ) : null;

  const branchMismatch = resolveLocalCheckoutBranchMismatch({
    effectiveEnvMode: thread.worktreePath === null ? "local" : "worktree",
    activeWorktreePath: thread.worktreePath,
    activeThreadBranch: thread.branch,
    currentGitBranch: visibleGitStatus?.refName ?? null,
  });
  const prStatus = prStatusIndicator(pr, linkedPullRequestStatus?.sourceControlProvider);

  const modelInstanceId = thread.runtime?.providerInstanceId ?? thread.modelSelection.instanceId;
  const providerEntry = props.providerEntryByInstanceId.get(modelInstanceId) ?? null;
  const showInstanceBadge =
    providerEntry !== null &&
    shouldShowInstanceBadge(providerEntry, props.providerEntryByInstanceId.values());
  const selectedModel = providerEntry?.models.find(
    (model) => model.slug === thread.modelSelection.model,
  );
  const modelLabel = selectedModel
    ? getTriggerDisplayModelName(selectedModel, providerEntry?.driverKind)
    : thread.modelSelection.model;

  const isRemote = thread.environmentId !== props.currentEnvironmentId;

  const detailsTooltip = (
    <SidebarThreadTooltip
      thread={checkoutThread}
      project={props.project}
      projectDisplayName={props.projectDisplayName}
      environmentLabel={props.environmentLabel}
      environmentMachine={props.environmentMachine}
      providerEntry={providerEntry}
      providerEntryByInstanceId={props.providerEntryByInstanceId}
      showInstanceBadge={showInstanceBadge}
      modelInstanceId={modelInstanceId}
      modelLabel={modelLabel}
      branchMismatch={branchMismatch}
      terminalStatus={terminalStatus}
      terminalProcessCount={runningTerminalIds.length}
    />
  );

  const handleClick = (event: ReactMouseEvent) => {
    onThreadClick(event, threadRef);
  };
  const handleAcknowledgeWokeClick = (event: ReactMouseEvent) => {
    event.preventDefault();
    event.stopPropagation();
    if (props.wokeAt === null) return;
    onAcknowledgeWoke(threadRef, props.wokeAt);
  };
  const handleContextMenu = (event: ReactMouseEvent) => {
    event.preventDefault();
    onContextMenu(threadRef, { x: event.clientX, y: event.clientY });
  };
  const handleKeyDown = (event: ReactKeyboardEvent) => {
    if (event.target !== event.currentTarget || isImeComposingEvent(event)) return;
    if (
      event.key === "F2" &&
      !isRenaming &&
      readEnvironmentScope(threadRef.environmentId, AuthOrchestrationOperateScope)
    ) {
      event.preventDefault();
      onStartRename(threadRef, thread.title);
      return;
    }
    if (event.key !== "Enter" && event.key !== " ") return;
    event.preventDefault();
    onThreadActivate(threadRef);
  };
  const handleDoubleClick = (event: ReactMouseEvent) => {
    if (
      !readEnvironmentScope(threadRef.environmentId, AuthOrchestrationOperateScope) ||
      isRenaming ||
      event.metaKey ||
      event.ctrlKey ||
      event.shiftKey ||
      event.altKey
    ) {
      return;
    }
    if ((event.target as HTMLElement).closest("button, a, input")) return;
    event.preventDefault();
    onStartRename(threadRef, thread.title);
  };
  const [isFileDragOver, setIsFileDragOver] = useState(false);
  const fileDropHandlers = onFileDropThreads
    ? makeWorkspaceFileDropHandlers({
        setDragActive: (active) => setFileDragActive(setIsFileDragOver, active),
        addFiles: (files) => {
          onFileDropThreads(threadRef, files);
        },
        addFolders: () => {},
      })
    : null;
  const handleSettleClick = (event: ReactMouseEvent) => {
    event.preventDefault();
    event.stopPropagation();
    onSettle(threadRef);
  };
  const handleActionPointerDown = (event: ReactPointerEvent) => {
    if (!event.isPrimary || event.button !== 0) return;
    event.stopPropagation();
    onActionSweepStart(threadRef, variantAction, event.nativeEvent);
  };
  const handleUnsettleClick = (event: ReactMouseEvent) => {
    event.preventDefault();
    event.stopPropagation();
    onUnsettle(threadRef);
  };
  const handleUnsnoozeClick = (event: ReactMouseEvent) => {
    event.preventDefault();
    event.stopPropagation();
    onUnsnooze(threadRef);
  };
  const handleUnpinClick = (event: ReactMouseEvent) => {
    event.preventDefault();
    event.stopPropagation();
    onUnpin(threadRef);
  };
  const handleSnoozePreset = (preset: Pick<SnoozePreset, "snoozedUntil">) => {
    onSnooze(threadRef, preset);
  };
  const [snoozeMenuOpenRaw, setSnoozeMenuOpen] = useState(false);
  // The React Compiler caches render results on their inputs, so a clock read
  // here would stay frozen until `thread` changes and a queued-turn gate would
  // never reopen. The gate's clock is state, reset with the thread.
  const [snoozeGateClock, setSnoozeGateClock] = useState(() => ({
    thread,
    now: new Date().toISOString(),
  }));
  if (snoozeGateClock.thread !== thread) {
    // oxlint-disable-next-line react/purity -- Reseeds the snooze gate clock only in the render-phase adjustment that runs when the thread changes.
    setSnoozeGateClock({ thread, now: new Date().toISOString() });
  }
  const snoozeGateNow = snoozeGateClock.now;
  const snoozeGateExpiryMs = hasQueuedTurnStart(thread, { now: snoozeGateNow })
    ? Date.parse(thread.latestUserMessageAt ?? "") + QUEUED_TURN_START_GRACE_MS
    : Number.NaN;
  // A gate still closed past its expiry is held by runtime status, not time,
  // so no clock tick can open it.
  const snoozeGateOpensAt =
    Number.isFinite(snoozeGateExpiryMs) && snoozeGateExpiryMs > Date.parse(snoozeGateNow)
      ? snoozeGateExpiryMs + 50
      : null;
  const snoozeGateOpened = useDeadlinePassed(snoozeGateOpensAt);
  if (snoozeGateOpened && snoozeGateOpensAt !== null) {
    setSnoozeGateClock({ thread, now: new Date(snoozeGateOpensAt).toISOString() });
  }
  const showSnoozeButton =
    canOperateThread && props.snoozeSupported && canSnooze(thread, { now: snoozeGateNow });
  // Closing here, not just masking, keeps the menu from reopening when the button returns.
  if (snoozeMenuOpenRaw && !showSnoozeButton) setSnoozeMenuOpen(false);
  const snoozeMenuOpen = snoozeMenuOpenRaw && showSnoozeButton;
  const handlePrClick = (event: ReactMouseEvent<HTMLElement>, targetUrl?: string) => {
    const url = targetUrl ?? pr?.url ?? currentLinkedPr?.url;
    if (!url) return;
    const showInRightPanel = targetUrl !== undefined || readOpensPullRequestsInRightPanel();
    const openedInRightPanel = openPrLink(event, url, showInRightPanel ? threadRef : undefined);
    if (openedInRightPanel && showInRightPanel && !props.isRouteThread) {
      onThreadActivate(threadRef);
    }
  };

  // GOAT 2 PERF-P0-04 (docs/parity/sidebar-row-recede.md): v1 dims a receding working row with one opacity on the whole
  // row. Its spinner is a composited animation, so that opacity made the compositor draw every such row through an
  // offscreen surface each frame (5 rows: 20 of the threads screen's 83 GPU IOSurfaces on macOS). A card row whose
  // drawn parts are only its text lines and status icons dims those parts instead (the first line's leading cluster,
  // the spinner, the worktree mark, the second line), which draws the same pixels on its transparent surface. Rows that
  // also draw something else (draft tint, file drop ring, jump hint, drag badges, a regenerating title, a snoozed row's
  // wake label in the status slot) keep v1's.
  const recedesWorking = shouldRecede && status === "working";
  const recedeByParts =
    recedesWorking &&
    variant === "card" &&
    variantAction !== "unsnooze" &&
    !hasUnsentDraft &&
    !isFileDragOver &&
    !isRegeneratingTitle &&
    !props.jumpLabel &&
    props.sweepAction === null &&
    !props.sortable?.isDragging;
  const recedePartClassName = recedeByParts
    ? "opacity-(--sidebar-row-recede) transition-opacity motion-reduce:transition-none"
    : undefined;
  const isRowSelected = isSelected || props.sweepAction !== null;
  const rowSurfaceClassName = cn(
    "group/sidebar-row @container/sidebar-row relative w-full cursor-pointer overflow-hidden rounded-lg text-left outline-none select-none focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring",
    variantAction === "unsettle" &&
      !props.isActive &&
      "[&:not(:hover):not(:focus-within)_*]:text-secondary-label/70 redesign:[&:not(:hover):not(:focus-within)_*]:text-secondary-label",
    props.isActive
      ? "bg-sidebar-row-active text-sidebar-foreground"
      : isRowSelected
        ? "bg-sidebar-row-selected text-sidebar-foreground"
        : hasUnsentDraft
          ? cn(draftSurfaceClassName, "text-sidebar-foreground")
          : shouldRecede
            ? "text-sidebar-muted-foreground/75 hover:bg-sidebar-row-hover hover:text-sidebar-foreground"
            : "bg-transparent text-sidebar-foreground hover:bg-sidebar-row-hover",
    recedesWorking &&
      !recedeByParts &&
      "opacity-70 transition-opacity hover:opacity-100 focus-within:opacity-100 motion-reduce:transition-none",
    recedeByParts &&
      "[--sidebar-row-recede:0.7] hover:[--sidebar-row-recede:1] focus-within:[--sidebar-row-recede:1]",
    "data-[thread-parent-over]:outline-2 data-[thread-parent-over]:-outline-offset-2 data-[thread-parent-over]:outline-(--fg-primary) data-[thread-parent-over]:bg-sidebar-row-selected",
    isFileDragOver && "ring-1 ring-inset ring-primary/70",
    isFileDragOver && !props.isActive && !isSelected && "bg-sidebar-row-hover",
    props.sortable?.isDragging &&
      "bg-sidebar-row-active text-sidebar-foreground opacity-100 shadow-lg",
  );
  const sortable = props.sortable;
  const sortableRootProps = sortable
    ? {
        ref: sortable.setNodeRef,
        style: {
          transform: CSS.Translate.toString(sortable.transform),
          transition: sortable.transition,
          // A zero-height boundary also makes dnd-kit scale the source to
          // zero. Only projected peers use scaleY as a visibility sentinel.
          visibility:
            !sortable.isDragging && sortable.transform?.scaleY === 0
              ? ("hidden" as const)
              : undefined,
        },
        ...sortable.listeners,
      }
    : {};
  const destinationVerb = sortable?.isDragging
    ? props.dropVerb
    : props.sweepAction === "unsnooze"
      ? "wake"
      : props.sweepAction;
  const dragDestination =
    destinationVerb !== null ? (
      <span
        role="status"
        className="pointer-events-none ml-auto inline-flex h-5 shrink-0 items-center gap-1 rounded-sm border border-primary/40 bg-primary/10 px-1.5 text-2xs font-medium text-primary"
        data-sidebar-drop-verb={destinationVerb}
      >
        {dropVerbBadge[destinationVerb].icon}
        {translate(dropVerbBadge[destinationVerb].label)}
      </span>
    ) : null;

  const accessibility = resolveSidebarRowAccessibility({
    title: thread.title,
    statusLabel: topStatus?.label ?? (isUnread ? "Unread" : isCompletedDone ? "Done" : null),
    projectDisplayName: props.projectDisplayName,
    isActive: props.isActive,
  });

  const title = isRenaming ? (
    <ThreadRenameInput
      title={renamingTitle}
      onTitleChange={onRenameTitleChange}
      onCommit={() => onCommitRename(threadRef, renamingTitle)}
      onCancel={onCancelRename}
    />
  ) : (
    <span
      className={cn(
        "min-w-0 flex-1 text-start text-sm transition-opacity motion-reduce:transition-none",
        isUnread ? "font-semibold" : shouldRecede ? "font-normal" : "font-medium",
        variant === "card"
          ? cn(
              "truncate",
              shouldRecede
                ? "text-secondary-label redesign:text-foreground/75 redesign:group-hover/sidebar-row:text-foreground redesign:group-focus-visible/sidebar-row:text-foreground"
                : isUnread || isWoke || status === "input" || status === "request"
                  ? "text-foreground"
                  : status === "failed"
                    ? "text-foreground/95"
                    : "text-foreground/90 redesign:text-foreground",
            )
          : cn(
              "truncate group-focus-within/sidebar-row:text-foreground group-hover/sidebar-row:text-foreground",
              shouldRecede
                ? "text-secondary-label/70 redesign:text-secondary-label"
                : props.isActive || isWoke || status === "input" || status === "request"
                  ? "text-foreground"
                  : isUnread
                    ? "text-muted-foreground"
                    : "text-secondary-label/70",
            ),
        isRegeneratingTitle && "opacity-55",
      )}
      dir={textDirection(thread.title)}
    >
      {thread.title}
    </span>
  );
  // A cloud run names the outside agent that launched it; GOAT Bot marks the coding it sent.
  const originLabel = threadOriginLabel(thread.source);
  const externalLauncherBadge = originLabel ? (
    <span className="max-w-24 shrink-0 truncate text-xs text-muted-foreground">{originLabel}</span>
  ) : null;
  const historyArchiveHint = (
    <ThreadHistoryArchiveHint
      state={thread.source.historyArchive}
      variant="icon"
      className="inline-flex shrink-0 items-center text-muted-foreground/65"
    />
  );

  const prBadgeShape = supportsMultiplePullRequests
    ? resolveThreadPullRequestBadge(thread.pullRequests)
    : null;
  const handlePrListClick = () => {
    useRightPanelStore.getState().open(threadRef, "pull-requests");
    if (!props.isRouteThread) onThreadActivate(threadRef);
  };
  const prBadge =
    prBadgeShape?.kind === "stack" || pr || currentLinkedPr ? (
      <ThreadPullRequestBadgeControl
        render={<InlineButton />}
        badge={prBadgeShape}
        pullRequests={thread.pullRequests}
        number={pr?.number ?? currentLinkedPr?.number}
        url={pr?.url ?? currentLinkedPr?.url}
        status={prStatus}
        onOpenList={handlePrListClick}
        onOpenPullRequest={handlePrClick}
        side="right"
      />
    ) : null;
  const terminalStatusIcon = (
    <ThreadTerminalStatusButton
      threadRef={threadRef}
      terminalIds={runningTerminalIds}
      onThreadActivate={onThreadActivate}
    />
  );
  const persistenceLabel = props.persistence
    ? `${translate("thread.persistence.mode")} · ${props.persistence === "paused" ? translate("thread.persistence.paused") : translate("thread.persistence.on")}`
    : undefined;
  const persistenceIndicator = props.persistence && (
    <span data-persistence-indicator={props.persistence} className="inline-flex shrink-0 text-muted-foreground" aria-hidden="true">
      <PersistenceIcon paused={props.persistence === "paused"} />
    </span>
  );
  const draftIndicator = hasUnsentDraft ? (
    <RowTooltip popup={<TooltipPopup side="top">{translate("sidebar.row.unsentDraft")}</TooltipPopup>}>
      <TooltipTrigger
        render={
          <span
            role="img"
            aria-label={translate("sidebar.row.unsentDraft")}
            data-testid={`sidebar-draft-indicator-${thread.id}`}
            className="inline-flex shrink-0 items-center"
          />
        }
      >
        <SquarePenIcon aria-hidden className={draftPenClassName} />
      </TooltipTrigger>
    </RowTooltip>
  ) : null;
  const showPin =
    props.isPinned && (!sortable?.isDragging || (props.dragOverPinned && props.dropVerb === null));
  const pinIndicator = showPin ? (
    props.pinningSupported && canOperateThread && !sortable?.isDragging ? (
      <RowTooltip popup={<TooltipPopup>{translate("sidebar.row.unpinThread")}</TooltipPopup>}>
        <TooltipTrigger
          render={
            <button
              type="button"
              aria-label={translate("sidebar.row.unpinThread")}
              onClick={handleUnpinClick}
              className="group/unpin inline-flex cursor-pointer items-center rounded-sm text-muted-foreground/65 outline-none transition-colors hover:text-foreground focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring"
            />
          }
        >
          <PinIcon
            aria-hidden
            className="size-3 shrink-0 group-hover/unpin:hidden group-focus-visible/unpin:hidden"
          />
          <PinOffIcon
            aria-hidden
            className="hidden size-3 shrink-0 group-hover/unpin:block group-focus-visible/unpin:block"
          />
        </TooltipTrigger>
      </RowTooltip>
    ) : (
      <PinIcon
        aria-label={translate("sidebar.list.pinned")}
        role="img"
        className="size-3 shrink-0 text-muted-foreground/65"
      />
    )
  ) : null;

  if (variant === "slim") {
    return (
      <li
        data-thread-item={threadKey}
        {...sortableRootProps}
        {...(fileDropHandlers ?? {})}
        className={cn("list-none", sortable?.isDragging && "relative z-20")}
      >
        <RowTooltip disabled={isRenaming || sortable?.isDragging || hoverPreviewOwnsRow} popup={detailsTooltip}>
          <TooltipTrigger
            render={
              <div
                ref={rowRef}
                role="button"
                tabIndex={0}
                data-sidebar-row={threadKey}
                data-sidebar-parent={props.navigationParent}
                data-row-status={rowStatus}
                data-row-selected={isRowSelected ? "true" : undefined}
                aria-label={accessibility.label}
                aria-description={persistenceLabel}
                aria-current={accessibility.current}
                data-testid="sidebar-row-slim"
                aria-busy={isRegeneratingTitle || undefined}
                className={cn(
                  rowSurfaceClassName,
                  "flex h-9 items-center gap-2.5 px-2.5 [content-visibility:auto] [contain-intrinsic-size:auto_36px]",
                )}
                onClick={handleClick}
                onDoubleClick={handleDoubleClick}
                onKeyDown={handleKeyDown}
                onContextMenu={handleContextMenu}
              />
            }
          >
            <span
              className={cn(
                "flex shrink-0 items-center transition-opacity",
                (!props.isActive || variantAction === "unsettle") &&
                  "opacity-40 grayscale group-focus-within/sidebar-row:opacity-100 group-focus-within/sidebar-row:grayscale-0 group-hover/sidebar-row:opacity-100 group-hover/sidebar-row:grayscale-0",
              )}
            >
              {props.project ? <ProjectFavicon project={props.project} className="size-4" /> : null}
            </span>
            {draftIndicator}
            {persistenceIndicator}
            {title}
            {externalLauncherBadge}
            {historyArchiveHint}
            {pinIndicator}
            {terminalStatusIcon}
            {isRegeneratingTitle ? (
              <span role="status" className="sr-only">
                {translate("sidebar.row.regeneratingTitle")}
              </span>
            ) : null}
            {/* Shelf rows are one line; the New design gives the title the room a PR number takes. */}
            {prBadge ? <span className="contents redesign:hidden">{prBadge}</span> : null}
            {needsYouDot}
            {sortable?.isDragging ? (
              dragDestination
            ) : (
              <span
                className={cn(
                  "relative ml-auto flex h-6 min-w-8 shrink-0 items-center justify-end",
                  props.sweepAction !== null && "hidden",
                )}
              >
                <span
                  className={cn(
                    "inline-flex justify-end tabular-nums text-secondary-label transition-opacity",
                    !isWoke && "group-any-hover/sidebar-row:opacity-0",
                  )}
                >
                  {variantAction === "unsnooze" && props.snoozeWakeLabelText !== null ? (
                    <span className="inline-flex items-center gap-1 text-xs text-info-foreground tabular-nums">
                      {/* The clock tells a wake time from an age at a glance. */}
                      <AlarmClockIcon aria-hidden className="hidden size-3 redesign:block" />
                      {props.snoozeWakeLabelText}
                    </span>
                  ) : isWoke ? (
                    <RowTooltip popup={<TooltipPopup side="top">{translate("sidebar.row.dismissWoke")}</TooltipPopup>}>
                      <TooltipTrigger
                        render={
                          <button
                            type="button"
                            aria-label={translate("sidebar.row.dismissWoke")}
                            onClick={handleAcknowledgeWokeClick}
                            className="inline-flex cursor-pointer items-center gap-1 rounded-sm text-xs font-medium text-warning-foreground outline-none hover:underline focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring"
                          >
                            <AlarmClockIcon aria-hidden className="size-3" />
                            <span role="status">{translate("sidebar.row.woke")}</span>
                          </button>
                        }
                      />
                    </RowTooltip>
                  ) : topStatus && topStatus.icon !== "woke" ? (
                    // GOAT 2 (owner 2026-12-04): an icon-only status names itself on hover (v1 ThreadStatusLabel tooltip).
                    <RowTooltip popup={<TooltipPopup side="top">{topStatus.label}</TooltipPopup>}>
                    <TooltipTrigger
                      render={
                        <span
                          data-sidebar-row-status={topStatus.icon}
                          className={cn(
                            "inline-flex items-center gap-1 text-xs font-medium",
                            topStatus.className,
                          )}
                        />
                      }
                    >
                      {topStatus.icon === "working" ? (
                        <svg
                          ref={observeSidebarSpinner}
                          data-sidebar-spinner=""
                          aria-hidden
                          viewBox="0 0 16 16"
                          // GOAT 2 PERF-P0-04: turned in steps by observeSidebarSpinner (sidebarSpinner.ts), no compositor animation.
                          className="block size-3.5 shrink-0 [contain:layout_paint]"
                          fill="none"
                        >
                          <circle
                            cx="8"
                            cy="8"
                            r="6"
                            stroke="currentColor"
                            strokeWidth="2"
                            opacity="0.25"
                          />
                          <path
                            d="M8 2a6 6 0 0 1 6 6"
                            stroke="currentColor"
                            strokeWidth="2"
                            strokeLinecap="round"
                          />
                        </svg>
                      ) : topStatus.icon === "waiting" ? (
                        <CircleDotIcon aria-hidden className="size-3.5 shrink-0" />
                      ) : topStatus.icon === "input" ? (
                        <MessageCircleQuestionIcon aria-hidden className="size-4 shrink-0" />
                      ) : topStatus.icon === "request" ? (
                        <UserRoundIcon aria-hidden className="size-4 shrink-0" />
                      ) : topStatus.icon === "approval" ? (
                        <ShieldQuestionIcon aria-hidden className="size-3.5 shrink-0" />
                      ) : topStatus.icon === "failed" ? (
                        <CircleAlertIcon aria-hidden className="size-3.5 shrink-0" />
                      ) : (
                        <CircleDashedIcon aria-hidden className="size-3.5 shrink-0" />
                      )}
                      {/* UX audit R5: in a narrow row the title wins; Approval / Input keep only their icon, their
                          name (screen readers) and the tooltip above. GOAT 1 always shows the word. */}
                      <span
                        role={props.isRouteThread ? undefined : "status"}
                        className={
                          topStatus.icon === "approval" || topStatus.icon === "input"
                            ? "@max-[17rem]/sidebar-row:sr-only"
                            : "sr-only"
                        }
                      >
                        {topStatus.label}
                      </span>
                    </TooltipTrigger>
                    </RowTooltip>
                  ) : (
                    <span className="inline-flex items-center gap-1 text-xs">
                      {isCompletedDone ? (
                        <CheckIcon
                          aria-hidden
                          data-row-status-icon="done"
                          className="size-3 shrink-0 text-muted-foreground opacity-70"
                        />
                      ) : null}
                      <RelativeTimeLabel
                        timestamp={
                          variantAction === "unsettle"
                            ? resolveSettledThreadTimestamp(thread)
                            : resolveThreadActivityTimestamp(thread)
                        }
                      />
                    </span>
                  )}
                </span>
                {variantAction === "unsnooze" ? (
                  !props.snoozeSupported ? null : (
                    <button
                      type="button"
                      aria-label={gt("Wake thread now")}
                      onClick={handleUnsnoozeClick}
                      onPointerDown={handleActionPointerDown}
                      className={cn(
                        "pointer-events-none absolute inset-y-0 right-0 -mr-1 inline-flex cursor-pointer items-center gap-1 rounded-md bg-transparent px-1.5 text-xs text-muted-foreground opacity-0 transition-opacity hover:text-foreground focus-visible:pointer-events-auto focus-visible:opacity-100 group-any-hover/sidebar-row:pointer-events-auto group-any-hover/sidebar-row:opacity-100",
                        isWoke && "group-any-hover/sidebar-row:static",
                      )}
                    >
                      <AlarmClockOffIcon className="mb-px size-3" />
                    </button>
                  )
                ) : !props.settlementSupported ? null : variantAction === "unsettle" ? (
                  <RowTooltip popup={<TooltipPopup side="right">{translate("sidebar.row.reopen")}</TooltipPopup>}>
                    <TooltipTrigger
                      render={
                        <button
                          type="button"
                          aria-label={translate("sidebar.row.reopen")}
                          onClick={handleUnsettleClick}
                          onPointerDown={handleActionPointerDown}
                          className={cn(
                            "pointer-events-none absolute inset-y-0 right-0 -mr-1 inline-flex cursor-pointer items-center gap-1 rounded-md bg-transparent px-1.5 text-xs text-muted-foreground opacity-0 transition-opacity hover:text-foreground focus-visible:pointer-events-auto focus-visible:opacity-100 group-any-hover/sidebar-row:pointer-events-auto group-any-hover/sidebar-row:opacity-100",
                            isWoke && "group-any-hover/sidebar-row:static",
                          )}
                        />
                      }
                    >
                      <Undo2Icon className="mb-px size-3.5" />
                    </TooltipTrigger>
                  </RowTooltip>
                ) : (
                  <button
                    type="button"
                    aria-label={translate("sidebar.row.markDone")}
                    onClick={handleSettleClick}
                    onPointerDown={handleActionPointerDown}
                    className={cn(
                      "pointer-events-none absolute inset-y-0 right-0 inline-flex cursor-pointer items-center gap-1 rounded-md bg-transparent px-2 text-xs text-muted-foreground opacity-0 transition-opacity hover:text-foreground focus-visible:pointer-events-auto focus-visible:opacity-100 group-any-hover/sidebar-row:pointer-events-auto group-any-hover/sidebar-row:opacity-100",
                      isWoke && "group-any-hover/sidebar-row:static",
                    )}
                  >
                    <CheckIcon className="size-3" />
                  </button>
                )}
              </span>
            )}
            {props.sweepAction !== null ? dragDestination : null}
            {props.jumpLabel ? <JumpHintBadge label={props.jumpLabel} /> : null}
          </TooltipTrigger>
        </RowTooltip>
        {delegatedChildrenGroup}
        {props.launchGroup}
      </li>
    );
  }

  const shortDeviceName = sidebarShortDeviceName(props.environmentLabel);

  return (
    <li
      data-thread-item={threadKey}
      {...sortableRootProps}
      {...(fileDropHandlers ?? {})}
      className={cn(
        "list-none py-0.5 [content-visibility:auto]",
        props.detailLine ? "[contain-intrinsic-size:auto_78px]" : "[contain-intrinsic-size:auto_58px]",
        sortable?.isDragging && "relative z-20",
      )}
    >
      <RowTooltip disabled={isRenaming || snoozeMenuOpen || sortable?.isDragging || hoverPreviewOwnsRow} popup={detailsTooltip}>
        <TooltipTrigger
          render={
            <div
              ref={rowRef}
              role="button"
              tabIndex={0}
              data-sidebar-row={threadKey}
              data-sidebar-parent={props.navigationParent}
              data-row-status={rowStatus}
              data-row-selected={isRowSelected ? "true" : undefined}
              aria-label={accessibility.label}
              aria-description={persistenceLabel}
              aria-current={accessibility.current}
              data-testid="sidebar-row-card"
              aria-busy={isRegeneratingTitle || undefined}
              className={cn(
                rowSurfaceClassName,
                "[content-visibility:auto]",
                props.detailLine ? "[contain-intrinsic-size:auto_74px]" : "[contain-intrinsic-size:auto_54px]",
              )}
              onClick={handleClick}
              onDoubleClick={handleDoubleClick}
              onKeyDown={handleKeyDown}
              onContextMenu={handleContextMenu}
            />
          }
        >
          <div
            className={cn(
              "relative z-10 px-(--sidebar-row-content-inset) py-(--sidebar-content-inset)",
              props.detailLine ? "h-[4.625rem]" : "h-[3.375rem]",
            )}
          >
            <div className="flex h-5 min-w-0 items-center gap-1.5">
              {/* GOAT 2 PERF-P0-04: the leading cluster in one box (same flex layout: it grows like the title did),
                so a receding row dims it as one part without the status slot's spinner. */}
              <div className={cn("flex min-w-0 flex-1 items-center gap-1.5", recedePartClassName)}>
                {providerEntry ? (
                  <ProviderInstanceIcon
                    driverKind={providerEntry.driverKind}
                    displayName={providerEntry.displayName}
                    accentColor={providerEntry.accentColor}
                    acpRegistryAgentId={providerEntry.acpRegistryAgentId}
                    acpRegistryIconUrl={providerEntry.acpRegistryIconUrl}
                    showBadge={showInstanceBadge}
                    badgeContent="none"
                    badgeClassName="h-2 min-w-2 px-0"
                    iconClassName="size-3.5 shrink-0 opacity-60"
                  />
                ) : null}
                {draftIndicator}
                {persistenceIndicator}
                {title}
                {historyArchiveHint}
                {pinIndicator}
                {terminalStatusIcon}
                {isRegeneratingTitle ? (
                  <span role="status" className="sr-only">
                    {translate("sidebar.row.regeneratingTitle")}
                  </span>
                ) : null}
              </div>
              {/* The title runs to the status cluster; hover or keyboard focus swaps the
                cluster for the row actions, so no width sits reserved for them. */}
              {sortable?.isDragging ? (
                dragDestination
              ) : (
                <span
                  className={cn(
                    "group/sidebar-status-slot ml-auto flex h-5 shrink-0 items-center justify-end gap-1.5 text-xs",
                    props.sweepAction !== null && "hidden",
                    // GOAT 2 PERF-P0-04: the worktree mark dims as its own part (the spinner beside it does too).
                    recedeByParts &&
                      "[&>[data-testid^=thread-worktree-]]:opacity-(--sidebar-row-recede) [&>[data-testid^=thread-worktree-]]:transition-opacity motion-reduce:[&>[data-testid^=thread-worktree-]]:transition-none",
                  )}
                >
                  {/* Stays put through hover so its path tooltip remains reachable. */}
                  {checkoutThread.worktreePath ? (
                    <ThreadWorktreeIndicator thread={checkoutThread} projectName={props.projectDisplayName} />
                  ) : null}
                  {needsYouDot}
                  <span
                    className={cn(
                      isWokeStatus
                        ? "pointer-events-auto"
                        : "pointer-events-none group-has-[:focus-visible]/sidebar-status-slot:hidden group-any-hover/sidebar-row:hidden",
                      "flex items-center gap-1.5 tabular-nums text-secondary-label empty:hidden",
                      snoozeMenuOpen && "hidden",
                    )}
                  >
                    {/* GOAT 2 (owner decision:04058a1b): GOAT 2 draws every row as the two-line card, also in the
                      Snoozed shelf, so the card's status slot carries the wake label v1's slim shelf row shows. */}
                    {variantAction === "unsnooze" && props.snoozeWakeLabelText !== null ? (
                      <span className="inline-flex items-center gap-1 text-info-foreground">
                        <AlarmClockIcon aria-hidden className="size-3.5 shrink-0" />
                        {props.snoozeWakeLabelText}
                      </span>
                    ) : topStatus ? (
                      isWokeStatus ? (
                        <RowTooltip popup={<TooltipPopup side="top">{translate("sidebar.row.dismissWoke")}</TooltipPopup>}>
                          <TooltipTrigger
                            render={
                              <button
                                type="button"
                                aria-label={translate("sidebar.row.dismissWoke")}
                                onClick={handleAcknowledgeWokeClick}
                                className={cn(
                                  "inline-flex cursor-pointer items-center gap-1 rounded-sm font-medium outline-none hover:underline focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring",
                                  topStatus.className,
                                )}
                              >
                                <AlarmClockIcon aria-hidden className="size-3.5 shrink-0" />
                                <span role="status">{topStatus.label}</span>
                              </button>
                            }
                          />
                        </RowTooltip>
                      ) : (
                        <RowTooltip popup={<TooltipPopup side="top">{topStatus.label}</TooltipPopup>}>
                        <TooltipTrigger
                          render={
                            <span
                              data-sidebar-row-status={topStatus.icon}
                              className={cn(
                                "inline-flex items-center gap-1 font-medium",
                                topStatus.className,
                                // GOAT 2 PERF-P0-04: the spinner's paint stays in this box (it never leaves it: a
                                // circle), so the dimmed second line painted after it needs no layer of its own.
                                recedeByParts && "contain-paint",
                              )}
                            />
                          }
                        >
                          {topStatus.icon === "working" ? (
                            <svg
                              ref={observeSidebarSpinner}
                              data-sidebar-spinner=""
                              aria-hidden
                              viewBox="0 0 16 16"
                              // GOAT 2 PERF-P0-04: turned in steps by observeSidebarSpinner (sidebarSpinner.ts), no compositor animation.
                              className="block size-3.5 shrink-0 [contain:layout_paint]"
                              fill="none"
                            >
                              {/* GOAT 2 PERF-P0-04: dimmed inside the spinner's own drawing (raster once, then only
                                rotated), not on the rotating element. */}
                              <g className={recedePartClassName}>
                                <circle
                                  cx="8"
                                  cy="8"
                                  r="6"
                                  stroke="currentColor"
                                  strokeWidth="2"
                                  opacity="0.25"
                                />
                                <path
                                  d="M8 2a6 6 0 0 1 6 6"
                                  stroke="currentColor"
                                  strokeWidth="2"
                                  strokeLinecap="round"
                                />
                              </g>
                            </svg>
                          ) : topStatus.icon === "waiting" ? (
                            <CircleDotIcon aria-hidden className="size-3.5 shrink-0" />
                          ) : topStatus.icon === "input" ? (
                            <MessageCircleQuestionIcon aria-hidden className="size-4 shrink-0" />
                          ) : topStatus.icon === "request" ? (
                            <UserRoundIcon aria-hidden className="size-4 shrink-0" />
                          ) : topStatus.icon === "approval" ? (
                            <ShieldQuestionIcon aria-hidden className="size-3.5 shrink-0" />
                          ) : topStatus.icon === "failed" ? (
                            <CircleAlertIcon aria-hidden className="size-3.5 shrink-0" />
                          ) : (
                            <CircleDashedIcon aria-hidden className="size-3.5 shrink-0" />
                          )}
                          {/* The open thread announces its own status, so its row
                            stays quiet instead of saying everything twice. */}
                          <span
                            role={props.isRouteThread ? undefined : "status"}
                            className={
                              topStatus.icon === "approval" || topStatus.icon === "input"
                                ? "@max-[17rem]/sidebar-row:sr-only"
                                : "sr-only"
                            }
                          >
                            {topStatus.label}
                          </span>
                        </TooltipTrigger>
                        </RowTooltip>
                      )
                    ) : isCompletedDone ? (
                      <CheckIcon
                        aria-hidden
                        data-row-status-icon="done"
                        className="size-3 shrink-0 text-muted-foreground opacity-70"
                      />
                    ) : null}
                  </span>
                  {props.settlementSupported || showSnoozeButton || hasUnsentDraft ? (
                    <span
                      className={cn(
                        // Collapsed rather than display:none so the buttons stay
                        // reachable by Tab. focus-visible, not focus-within: a mouse
                        // click leaves Settle focused and would pin the actions open.
                        "pointer-events-none -ml-1.5 flex w-0 items-center gap-0.5 overflow-hidden opacity-0 has-[:focus-visible]:pointer-events-auto has-[:focus-visible]:ml-0 has-[:focus-visible]:w-auto has-[:focus-visible]:opacity-100 group-any-hover/sidebar-row:pointer-events-auto group-any-hover/sidebar-row:ml-0 group-any-hover/sidebar-row:w-auto group-any-hover/sidebar-row:opacity-100",
                        snoozeMenuOpen && "pointer-events-auto ml-0 w-auto opacity-100",
                      )}
                    >
                      {hasUnsentDraft ? (
                        <RowTooltip popup={<TooltipPopup side="top">{translate("sidebar.row.discardDraft")}</TooltipPopup>}>
                          <TooltipTrigger
                            render={
                              <button
                                type="button"
                                aria-label={translate("sidebar.row.discardDraft")}
                                onClick={handleDiscardDraftClick}
                                className="inline-flex size-5 cursor-pointer items-center justify-center rounded-md bg-transparent text-muted-foreground hover:text-foreground"
                              />
                            }
                          >
                            <XIcon className="size-3.5" />
                          </TooltipTrigger>
                        </RowTooltip>
                      ) : null}
                      {showSnoozeButton ? (
                        <SnoozeMenuButton
                          open={snoozeMenuOpen}
                          onOpenChange={setSnoozeMenuOpen}
                          onSnooze={handleSnoozePreset}
                          timestampFormat={props.timestampFormat}
                          environmentId={thread.environmentId}
                        />
                      ) : null}
                      {props.settlementSupported ? (
                        <RowTooltip popup={<TooltipPopup side="right">
                            {variantAction === "unsettle" ? translate("sidebar.row.reopen") : translate("sidebar.row.markDone")}
                          </TooltipPopup>}>
                          <TooltipTrigger
                            render={
                              <button
                                type="button"
                                aria-label={
                                  variantAction === "unsettle"
                                    ? translate("sidebar.row.reopen")
                                    : translate("sidebar.row.markDone")
                                }
                                onClick={
                                  variantAction === "unsettle"
                                    ? handleUnsettleClick
                                    : handleSettleClick
                                }
                                onPointerDown={handleActionPointerDown}
                                className="inline-flex size-5 cursor-pointer items-center justify-center rounded-md bg-transparent text-muted-foreground hover:text-foreground"
                              />
                            }
                          >
                            {variantAction === "unsettle" ? (
                              <Undo2Icon className="size-3.5" />
                            ) : (
                              <CheckIcon className="size-3.5" />
                            )}
                          </TooltipTrigger>
                        </RowTooltip>
                      ) : null}
                    </span>
                  ) : null}
                </span>
              )}
              {props.sweepAction !== null ? dragDestination : null}
            </div>
            <div
              className={cn(
                "mt-0.5 flex h-4 min-w-0 items-center gap-1.5 text-xs text-secondary-label",
                recedePartClassName,
              )}
            >
              <span className="min-w-0 flex-1 truncate">
                {checkoutThread.worktreePath && props.projectDisplayName
                  ? props.projectDisplayName
                  : sidebarFolderName(props.project?.workspaceRoot) ?? props.projectDisplayName}
              </span>
              {originLabel ? (
                <span className="max-w-[40%] shrink-0 truncate">{originLabel}</span>
              ) : null}
              <ThreadHistoryArchiveHint
                state={thread.source.historyArchive}
                variant="text"
                className="max-w-[40%] shrink-0 truncate"
              />
              <span className="ml-auto inline-flex min-w-0 max-w-[48%] shrink-0 items-center gap-1.5">
                {prBadge}
                <span className="inline-flex min-w-0 items-center gap-1">
                  {isRemote ? (
                    <>
                      <SidebarEnvironmentConnectionDot environmentId={thread.environmentId} />
                      <GlobeIcon
                        aria-hidden
                        className={cn("size-3 shrink-0", props.environmentHueClassName)}
                      />
                    </>
                  ) : null}
                  {shortDeviceName ? (
                    // oxlint-disable goat/no-native-title-tooltip -- The approved device abbreviation keeps the full label in a native title.
                    <span className="min-w-0 truncate" title={props.environmentLabel ?? undefined}>
                      {shortDeviceName}
                    </span>
                  ) : // oxlint-enable goat/no-native-title-tooltip
                  null}
                </span>
              </span>
            </div>
            {props.detailLine ? (
              <div
                data-sidebar-row-detail=""
                className={cn(
                  "mt-0.5 flex h-4 min-w-0 items-center gap-1.5 text-xs text-muted-foreground",
                  recedePartClassName,
                )}
              >
                {thread.branch ? (
                  <>
                    <GitBranchIcon aria-hidden className="size-3 shrink-0" />
                    <span className="min-w-0 flex-1 truncate">{thread.branch}</span>
                    <span className="max-w-[45%] shrink-0 truncate">{modelLabel}</span>
                  </>
                ) : (
                  <span className="min-w-0 flex-1 truncate">{modelLabel}</span>
                )}
              </div>
            ) : null}
          </div>
          {props.jumpLabel ? <JumpHintBadge label={props.jumpLabel} /> : null}
        </TooltipTrigger>
      </RowTooltip>
      {delegatedChildrenGroup}
      {props.launchGroup}
    </li>
  );
});

// Attached only to the highlighted result, so React calls it each time the
// highlight lands on a different row: a new query, late rows replacing the first
// result, or arrow keys moving past the scrolled edge.
const scrollHighlightedResultIntoView = (node: HTMLLIElement | null) => {
  node?.scrollIntoView({ block: "nearest" });
};

export const SidebarSearchResultRow = memo(function SidebarSearchResultRow(props: {
  isSettled: boolean;
  thread: SidebarThreadSummary;
  project: EnvironmentProject | null;
  projectDisplayName: string | null;
  environmentLabel: string | null;
  environmentMachine: EnvironmentMachineKind;
  providerEntryByInstanceId: ReadonlyMap<string, SidebarProviderEntry>;
  isHighlighted: boolean;
  isRouteActive: boolean;
  resultId: string;
  searchMatch: EnvironmentThreadSearchMatch | null;
  searchQuery: string;
  /** The query `searchMatch` was found for, which lags `searchQuery` while a search runs. */
  searchMatchQuery?: string;
  onHighlight: () => void;
  onSelect: () => void;
  onContextMenu: (threadRef: ScopedThreadRef, position: { x: number; y: number }) => void;
  onFileDropThreads: (threadRef: ScopedThreadRef, files: File[]) => void;
}) {
  const thread =
    useThreadShell(scopeThreadRef(props.thread.environmentId, props.thread.id)) ?? props.thread;
  const accessibility = resolveSidebarRowAccessibility({
    title: thread.title,
    statusLabel: null,
    projectDisplayName: props.projectDisplayName,
    isActive: props.isRouteActive,
  });
  const threadRef = scopeThreadRef(thread.environmentId, thread.id);
  const contextDragListeners = useThreadContextDragHandle({
    threadKey: scopedThreadKey(threadRef),
    title: thread.title,
    disabled: false,
    unrestricted: true,
  });
  const { leaseLiveStatus, rowRef } = useSidebarRowSubscriptionLease(
    props.isHighlighted || props.isRouteActive,
  );
  const gitCwd = thread.worktreePath ?? props.project?.workspaceRoot ?? null;
  const visibleGitStatus = useSidebarBranch(thread, gitCwd, leaseLiveStatus);
  const checkoutThread = withoutRemovedCheckout(thread, visibleGitStatus);
  const branchMismatch = resolveLocalCheckoutBranchMismatch({
    effectiveEnvMode: thread.worktreePath === null ? "local" : "worktree",
    activeWorktreePath: thread.worktreePath,
    activeThreadBranch: thread.branch,
    currentGitBranch: visibleGitStatus?.refName ?? null,
  });
  const modelInstanceId = thread.runtime?.providerInstanceId ?? thread.modelSelection.instanceId;
  const providerEntry = props.providerEntryByInstanceId.get(modelInstanceId) ?? null;
  const showInstanceBadge =
    providerEntry !== null &&
    shouldShowInstanceBadge(providerEntry, props.providerEntryByInstanceId.values());
  const selectedModel = providerEntry?.models.find(
    (model) => model.slug === thread.modelSelection.model,
  );
  const modelLabel = selectedModel
    ? getTriggerDisplayModelName(selectedModel, providerEntry?.driverKind)
    : thread.modelSelection.model;
  const runningTerminalIds = useThreadRunningTerminalIds({
    environmentId: thread.environmentId,
    threadId: thread.id,
  });
  const terminalStatus = terminalStatusFromRunningIds(runningTerminalIds);
  const [isFileDragOver, setIsFileDragOver] = useState(false);
  const onFileDropThreads = props.onFileDropThreads;
  const fileDropHandlers = makeWorkspaceFileDropHandlers({
    setDragActive: (active) => setFileDragActive(setIsFileDragOver, active),
    addFiles: (files) => {
      onFileDropThreads(threadRef, files);
    },
    addFolders: () => {},
  });
  return (
    <li
      ref={props.isHighlighted ? scrollHighlightedResultIntoView : undefined}
      role="presentation"
      className="list-none"
      {...fileDropHandlers}
    >
      <RowTooltip popup={<SidebarThreadTooltip
          thread={checkoutThread}
          project={props.project}
          projectDisplayName={props.projectDisplayName}
          environmentLabel={props.environmentLabel}
          environmentMachine={props.environmentMachine}
          providerEntry={providerEntry}
          providerEntryByInstanceId={props.providerEntryByInstanceId}
          showInstanceBadge={showInstanceBadge}
          modelInstanceId={modelInstanceId}
          modelLabel={modelLabel}
          branchMismatch={branchMismatch}
          terminalStatus={terminalStatus}
          terminalProcessCount={runningTerminalIds.length}
        />}>
        <TooltipTrigger
          render={
            <button
              ref={rowRef}
              id={props.resultId}
              {...contextDragListeners}
              type="button"
              role="option"
              tabIndex={-1}
              aria-selected={props.isHighlighted}
              aria-current={accessibility.current}
              aria-describedby={`${props.resultId}-pr`}
              aria-label={accessibility.label}
              onPointerDown={(event) => {
                contextDragListeners?.onPointerDown?.(event);
                event.preventDefault();
              }}
              onClick={props.onSelect}
              onContextMenu={(event) => {
                event.preventDefault();
                props.onContextMenu(threadRef, { x: event.clientX, y: event.clientY });
              }}
              className={cn(
                "group/sidebar-row group/v2-row @container/sidebar-row flex min-h-9 w-full cursor-pointer items-center gap-2.5 rounded-lg px-2.5 py-1 text-left text-sm outline-none",
                props.isHighlighted || props.isRouteActive
                  ? "bg-sidebar-row-active text-sidebar-foreground"
                  : "text-sidebar-muted-foreground/75 hover:bg-sidebar-row-hover hover:text-sidebar-foreground",
                isFileDragOver && "ring-1 ring-inset ring-primary/70",
                isFileDragOver && !props.isRouteActive && "bg-sidebar-row-hover",
              )}
            />
          }
        >
          {props.project ? (
            <ProjectFavicon
              project={props.project}
              className={cn(
                "size-4 shrink-0 transition-opacity",
                props.isSettled &&
                  !props.isRouteActive &&
                  !props.isHighlighted &&
                  "opacity-40 grayscale group-hover/sidebar-row:opacity-100 group-hover/sidebar-row:grayscale-0",
              )}
            />
          ) : null}
          <span className="flex min-w-0 flex-1 flex-col">
            <span className="flex min-w-0 items-center gap-2.5">
              <span
                className={cn(
                  "min-w-0 flex-1 truncate",
                  props.isSettled
                    ? "font-normal text-secondary-label/70 group-hover/sidebar-row:text-foreground"
                    : "font-medium text-foreground",
                  (props.isHighlighted || props.isRouteActive) && "text-foreground",
                  thread.titleRegeneration != null && "opacity-55",
                )}
              >
                {thread.title}
              </span>
              <span id={`${props.resultId}-pr`} className="contents">
                <ThreadSearchPullRequestNumber
                  thread={thread}
                  query={props.searchQuery}
                  enabled={leaseLiveStatus}
                  settled={props.isSettled}
                />
              </span>
              <span className="min-w-8 shrink-0 text-right text-xs text-muted-foreground/55 dark:text-muted-foreground/70 tabular-nums">
                <RelativeTimeLabel timestamp={resolveThreadActivityTimestamp(thread)} />
              </span>
            </span>
            {props.searchMatch ? (
              <ThreadSearchMatchExcerpt
                match={{
                  source: props.searchMatch.source,
                  snippet: props.searchMatch.snippet,
                  query: props.searchMatchQuery ?? props.searchQuery,
                }}
              />
            ) : null}
          </span>
        </TooltipTrigger>
      </RowTooltip>
    </li>
  );
});
