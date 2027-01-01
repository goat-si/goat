import { useWebLocale, useWebT } from "~/timeline/webI18n";
import { TurnFoldLabel } from "./TurnFoldLabel";
import { useDisclosureReveal } from "./useDisclosureReveal";
import { keyExtractor, getItemType, timelineListStateFor } from "./timelineListItems";
import {
  TimelineListFooter,
  TIMELINE_LIST_HEADER,
  TIMELINE_LIST_FADE_HEADER,
} from "./TimelineListFooter";
import { useClientSettings } from "../../hooks/useSettings";
import { useDeferredWorkLoading } from "./useDeferredWorkLoading";
import { useHoverPrefetch } from "~/hooks/useHoverPrefetch";
import type { HostFoldedTurn } from "../../timeline/messages-timeline/turnFolds";
import { armTimelineRowSkipping, disarmTimelineRowSkipping } from "../../timeline/rowVisibility";
import { liveAnswerPreview, useTimelineDisplay } from "./MessagesTimeline.toolCallVisibility";
import { AudioPreviewUnmountContext } from "../files/AudioPreview";
import type { OpenThreadOptions } from "../../lib/sentFromNavigation";
import { TimelineHistoryControl } from "./TimelineHistoryControl";
import { useEarlierHistoryPrefetch } from "./useEarlierHistoryPrefetch";
import { timelineHeadingPins } from "./timelineHeadingPins";
import { useSelectedTimelineRowIndices } from "./timelineSelection";
import { useSentCallReveal } from "./useSentCallReveal";
import { TurnThreadCardsRow } from "./TurnThreadCards";
import { TurnArtifactCardsRow } from "./TurnArtifactCards";
import { ThreadFindTimelineContext } from "./ThreadFindProvider";
import { MarkdownFindContext } from "./markdownFindContext";
import { useChatCanvas } from "./ChatCanvasContext";
import { WorkLogBlock } from "./WorkLog";
import { UserMessageTurnMemory, TurnMemoryViewContext, timelineMemoryKey, createTurnMemoryViewScheduler, selectTimelineMemoryKeys, useOptionalHostClient, useTimelineThreadId } from "./TurnMemoryDetails";
import type { WorktreeSetupSnapshot } from "@goat2/contracts";
import { deriveTimelineMinimapItems } from "./timelineMinimapItems";
import {
  type AssistantCitation,
  type QuotedMessageView,
  type EnvironmentId,
  type MessageId,
  type OrchestrationV2TurnItem,
  type RunAttemptId,
  type ServerProviderSkill,
  type RunId,
  ThreadId,
} from "@goat2/contracts";
import { parseScopedThreadKey } from "@goat2/client/runtime/environment/scoped";
import { resolveWorkGroupScrollAnchor } from "@goat2/client/work-log";
import type { WorkflowOpening } from "@goat2/client/runtime/state/subagentRuntime";
import { observeResize } from "~/lib/observeResize";
import { preserveReadingPosition } from "~/lib/preserveReadingPosition";
import { useStableCallback } from "~/hooks/useStableCallback";
const NOOP_USE_ARTIFACT_TEMPLATE = () => {};
const NOOP_OPEN_ATTACHMENT = (_attachment: ChatFileAttachment) => {};
import { resolveChatListAnchoredEndSpace } from "@goat2/client/chat-list";
import {
  memo,
  use,
  useContext,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type ReactNode,
  type SyntheticEvent,
} from "react";
import {
  LegendList,
  type LegendListRef,
  type MaintainScrollAtEndOptions,
} from "@legendapp/list/react";
import { type TimelineEntry } from "../../session-logic";
import type { CodexArtifactTemplate } from "@goat2/client/codex-artifact-templates";
import { type ChatFileAttachment, type TurnDiffSummary } from "../../types";
import type { OpenTurnDiff } from "../../diffPanelStore";
import { BotIcon, ChevronDownIcon, ChevronRightIcon } from "~/components/solar";
import { WorkHistorySkeleton } from "./WorkHistorySkeleton";
import type { ExpandedImagePreview } from "./ExpandedImagePreview";
import {
  CHAT_TIMELINE_ANCHOR_OFFSET,
  rememberTimelinePosition,
  timelineContentOverflowsViewport,
} from "./timelineScrollAnchoring";
import { AssistantSelectionToolbar } from "./AssistantSelectionToolbar";
import type { AssistantCitationSourceAnchor } from "~/lib/assistantTextSelection";
import { type AssistantCitationRequest } from "./AssistantCitationSource";
import { useAssistantCitationTarget } from "./useAssistantCitationTarget";
import { revealMessage } from "../../quote/revealMessage.ts";
import { BotWorkRow } from "../../timeline/BotWorkRow.tsx";
import { resolveCitationPhase, type CitedHistory } from "./citationProcedure";
import {
  resolveTimelineIsAtEnd,
  resolveTimelineMinimapHasPersistentGutter,
  resolveTimelineMinimapCurrentIndex,
  isTimelineMinimapRowVisible,
  resolveTimelineMinimapVisibleRange,
  resolveTimelineMinimapHitStripWidth,
  TIMELINE_MINIMAP_TARGET_OFFSET,
  timelineTurnFoldRunIdsByEntryId,
  worktreeSetupAgentStarted,
  type MessagesTimelineRow,
  type TimelineLatestRun,
} from "./MessagesTimeline.logic";
import { type ThreadFindMatch } from "./threadFind";
import { useThreadFindNavigation } from "./useThreadFindNavigation";
import { TooltipScrollDismissArea } from "../ui/tooltip";
import { CloudRunTimelineRow, WorktreeSetupTimelineRow } from "./TimelineEnvironmentRows";
import type { CloudRunCard as CloudRunCardModel } from "@goat2/client/runtime/state/cloudTask";
import { useOpenPrLink } from "~/forge/openPullRequestLink";
import { usePrefersReducedMotion } from "~/hooks/usePrefersReducedMotion.ts";
import { prefersReducedMotion } from "~/lib/reducedMotion.ts";
import { cn } from "~/lib/utils";
import { type TimestampFormat } from "@goat2/contracts/settings";
import { type HandoffTimelineRun } from "./V2LifecycleRow";
import { TimelineSystemDivider } from "./TimelineSystemDivider";
import { forwardWheelToTimeline } from "./timelineMinimapWheel";
import { TimelineMinimap } from "./TimelineMinimap";
import {
  type TimelineRowSharedState,
  type TimelineRowActivityState,
  TimelineRowCtx,
  TimelineRowActivityCtx,
  type TimelineRow,
} from "./timelineRowContext";
import { TimelineRowTimestamp } from "./TimelineRowParts";
import { ContextCompactionTimelineRow } from "./ContextCompactionTimelineRow";
import {
  WorkGroupSection,
  WorkingTimelineRow,
  ThinkingTimelineRow,
  LiveWorkEntryTimelineRow,
  WorkGroupToggleTimelineRow,
} from "./TimelineWorkGroupRows";
import { ViewedImagesTimelineRow } from "./TimelineWorkEntryRow";
import { UserMessageRow } from "./TimelineUserMessageRow";
import {
  AssistantTimelineRow,
  AssistantMetaTimelineRow,
  ProposedPlanTimelineRow,
  HtmlRenderTimelineRow,
  McpAppTimelineRow,
} from "./TimelineAssistantRows";
import { V2EventTimelineRow } from "./TimelineV2EventRow";
import { RunEndChangedFilesRow } from "./RunEndChangedFilesRow";
import { useTimelineEndPin } from "./useTimelineEndPin";
import { startTimelinePositionRestore } from "./useTimelinePositionRestore";
import {
  attachTimelineViewport,
  nextListOpening,
  resolveTimelineEndMaintenance,
  shouldPreserveTimelineReadingPosition,
  useTimelineViewportSelection,
  type TimelineListOpening,
  type TimelineViewport,
} from "./timelineViewport";
import { useThreadFindPositionReader } from "./useThreadFindPositionReader";
import { ThreadActivityAnnouncer } from "./ThreadActivityAnnouncer";
import { useStableHandoffRuns, useIncrementalTimelineRows, useStableRows } from "./useTimelineRows";
import "../../i18n/groups/threadView.ts";
// A floating preview over the lower half of a narrow chat covers the timeline's last rows,
// so the end must scroll them above it as it does for the composer.
function resolveTimelineEndInset(composerInset: number, canvas: ReturnType<typeof useChatCanvas>) {
  const frame = canvas?.layout.overlapsChat ? canvas.layout.frame : null;
  const height = canvas?.container.height ?? 0;
  if (!frame || frame.y + frame.height / 2 < height / 2) return composerInset;
  return Math.max(composerInset, Math.ceil(height - frame.y));
}
const EMPTY_TIMELINE_SKILLS: ReadonlyArray<ServerProviderSkill> = [];
const TIMELINE_MAINTAIN_SCROLL_AT_END = {
  animated: false,
  on: {
    dataChange: true,
    footerLayout: false,
    itemLayout: true,
    layout: true,
  },
} as const satisfies MaintainScrollAtEndOptions;
const EMPTY_RUN_IDS: ReadonlySet<RunId> = new Set();
const EMPTY_OPEN_REQUEST_IDS: ReadonlySet<string> = new Set();
const EMPTY_TIMELINE_ENTRIES: ReadonlyArray<TimelineEntry> = [];
const TIMELINE_MAINTAIN_SCROLL_AT_END_SMOOTH = {
  ...TIMELINE_MAINTAIN_SCROLL_AT_END,
  animated: true,
} as const satisfies MaintainScrollAtEndOptions;
const CITED_HISTORY_LOADING: CitedHistory = { _tag: "loading" };
export interface MessagesTimelineHistoryControls {
  readonly hasMoreHistory: boolean;
  readonly loading: boolean;
  readonly error: string | null;
  readonly progressKey?: string | null;
  readonly onLoadEarlier: (throughEntryId?: string) => void;
}
interface MessagesTimelineProps {
  citationRequest?: AssistantCitationRequest | null;
  citationHistory?: CitedHistory;
  onCiteAssistantText?: (
    citation: AssistantCitation,
    sourceAnchor: AssistantCitationSourceAnchor,
  ) => boolean;
  isWorking: boolean;
  syncing?: boolean;
  runlessWorkActive?: boolean;
  activeTurnInProgress: boolean;
  activeTurnStartedAt?: string | null;
  worktreeSetup?: WorktreeSetupSnapshot | null;
  cloudRun?: CloudRunCardModel | null;
  onRetryCloudRun?: (runId: RunId) => void;
  onCancelWorktreeSetup?: () => void;
  retryableWorkspacePreparationRunIds?: ReadonlySet<RunId>;
  onRetryWorkspacePreparation?: (runId: RunId) => void;
  onWorktreeSetupWorkLocally?: () => void;
  onOpenWorktreeSetupTerminal?: (terminalId: string) => void;
  isPreparingWorktree?: boolean;
  isCompacting?: boolean;
  awaitingUser?: "approval" | "input" | null;
  /** Which request is waiting, so a second one of the same kind is announced too. */
  awaitingRequestId?: string | null;
  footer?: ReactNode;
  /**
   * GOAT 2 adaptation (P3-R for P3-A, recorded in scripts/v1-lift.d/timeline_render.txt): hides rows another GOAT 2
   * surface already shows, after deriveMessagesTimelineRows and before row stabilization. Keep it a stable reference.
   */
  rowsFilter?: (rows: MessagesTimelineRow[]) => MessagesTimelineRow[];
  listRef: React.RefObject<LegendListRef | null>;
  onScrollableNodeChange?: (node: HTMLElement | null) => void;
  timelineEntries: ReadonlyArray<TimelineEntry>;
  latestRun: TimelineLatestRun | null;
  usageLimitRunId?: RunId | null;
  /** The run the screen reader announcer follows; see announcedRun. */
  announcedRun?: { readonly runId: RunId; readonly status: TimelineLatestRun["status"] } | null;
  /** See isDetailBehindShell. */
  detailBehindShell?: boolean;
  runningRunId?: RunId | null;
  turnDiffSummaries: ReadonlyArray<TurnDiffSummary>;
  routeThreadKey: string;
  /** Scoped key of the thread that owns the mounted right panel (e.g. parent thread for a Side Chat). */
  panelThreadKey?: string;
  displayThreadKey?: string;
  paintOnly?: boolean;
  /** Off where another region already speaks the thread's status, like a subagent's bar. */
  announceTurnStatus?: boolean;
  onOpenTurnDiff?: OpenTurnDiff;
  onOpenThread: (
    threadId: OrchestrationV2TurnItem["threadId"],
    options?: OpenThreadOptions,
  ) => void;
  renderHtmlRender?: TimelineRowSharedState["renderHtmlRender"];
  turnItemSource?: TimelineRowSharedState["turnItemSource"];
  parentThreadLink?: {
    readonly threadId: ThreadId;
    readonly title: string;
  } | null;
  workflowOpening?: WorkflowOpening | null;
  onForkFromRun?: TimelineRowSharedState["onForkFromRun"];
  onRollbackCheckpoint: (input: {
    readonly checkpointId: string;
    readonly scopeId: string;
  }) => void;
  supportsConversationRollback: boolean;
  threadStartCheckpointAvailable?: boolean;
  availableRevertTurnCounts?: ReadonlySet<number> | undefined;
  onRevertToTurnCount: (targetTurnCount: number, messageId: MessageId) => void;
  onUseArtifactTemplate?: (template: CodexArtifactTemplate) => void;
  onSendAppMessage?: (text: string) => Promise<void>;
  onRunShellCommand?: (command: string) => void;
  isRevertingCheckpoint: boolean;
  onImageExpand: (preview: ExpandedImagePreview) => void;
  onFileOpen?: (attachment: ChatFileAttachment) => void;
  onFileDownload?: (attachment: ChatFileAttachment) => void;
  activeThreadEnvironmentId: EnvironmentId;
  markdownCwd: string | undefined;
  resolvedTheme: "light" | "dark";
  timestampFormat: TimestampFormat;
  workspaceRoot: string | undefined;
  skills?: ReadonlyArray<ServerProviderSkill>;
  runs: ReadonlyArray<HandoffTimelineRun>;
  anchorMessageId: MessageId | null;
  onAnchorReady: (messageId: MessageId, anchorIndex: number) => void;
  onAnchorSizeChanged: (messageId: MessageId, size: number) => void;
  contentInsetEndAdjustment: number;
  onIsAtEndChange: (isAtEnd: boolean) => void;
  /** Disable while reading history to prevent LegendList re-pinning near the bottom. */
  liveFollowEnabled: boolean;
  /** True during the post-send settle window so transient scrollTop=0 layout frames cannot trigger load-older or poison remembered scroll. */
  isPostSendGuarded?: (() => boolean) | undefined;
  onContentOverflowChange?: (overflows: boolean) => void;
  onToolOutputCollapsedAtEnd?: () => void;
  /** Receives the list's viewport when it mounts; the returned cleanup runs when it goes away. */
  onViewportAttach?: (viewport: TimelineViewport) => () => void;
  findOpen?: boolean;
  hideEmptyPlaceholder?: boolean;
  /** GOAT 2 Bot chat: a short conversation starts from the bottom, right above the composer (LegendList alignItemsAtEnd). */
  alignItemsAtEnd?: boolean;
  /** Composer space to center the empty state against; held steady through collapse. */
  emptyPlaceholderInset: number;
  topFadeEnabled?: boolean;
  historyControls?: MessagesTimelineHistoryControls | undefined;
  /** Settled turns the host's replay folded (Perf-R6a), by run: each keeps a fold row that loads its work on open. */
  hostFoldedTurns?: ReadonlyMap<RunId, HostFoldedTurn> | undefined;
  /** Loads one host-folded turn's work (HostClient.expandFoldedTurn). */
  onExpandHostFoldedTurn?: ((runId: RunId) => void) | undefined;
  /** Request ids still open in the log, plus `runId/itemId` for each. A question keeps its preceding message while its id is here or it is answered. */
  openRequestIds?: ReadonlySet<string> | undefined;
  /** Request ids a person answered in the log, keyed like `openRequestIds`. Such a question keeps its preceding message too (#6296). */
  answeredRequestIds?: ReadonlySet<string> | undefined;
  findExpanded?: boolean;
  findQuery?: string;
  activeFindMatch?: ThreadFindMatch | null;
  findNavigationId?: number;
}
export function MessagesTimeline(props: MessagesTimelineProps) {
  const find = useContext(ThreadFindTimelineContext);
  const findOpen = find?.findOpen ?? props.findOpen;
  return (
    <ConversationTimeline
      {...props}
      {...find}
      liveFollowEnabled={!findOpen && props.liveFollowEnabled}
    />
  );
}
const ConversationTimeline = memo(function ConversationTimeline({
  citationRequest = null,
  citationHistory = CITED_HISTORY_LOADING,
  onCiteAssistantText,
  isWorking,
  syncing = false,
  runlessWorkActive = false,
  activeTurnInProgress,
  activeTurnStartedAt = null,
  worktreeSetup = null,
  cloudRun = null,
  onRetryCloudRun,
  footer = null,
  rowsFilter,
  onCancelWorktreeSetup,
  retryableWorkspacePreparationRunIds = EMPTY_RUN_IDS,
  onRetryWorkspacePreparation,
  onWorktreeSetupWorkLocally,
  onOpenWorktreeSetupTerminal,
  isPreparingWorktree = false,
  isCompacting = false,
  awaitingUser = null,
  awaitingRequestId = null,
  listRef,
  onScrollableNodeChange,
  timelineEntries: allTimelineEntries,
  findOpen = false,
  findExpanded = false,
  findQuery = "",
  activeFindMatch = null,
  findNavigationId = 0,
  latestRun,
  usageLimitRunId = null,
  announcedRun = null,
  detailBehindShell = false,
  runningRunId = null,
  turnDiffSummaries,
  routeThreadKey,
  panelThreadKey,
  displayThreadKey,
  paintOnly = false,
  announceTurnStatus = true,
  onOpenTurnDiff,
  onOpenThread,
  renderHtmlRender,
  turnItemSource,
  parentThreadLink = null,
  workflowOpening = null,
  onForkFromRun,
  onRollbackCheckpoint,
  supportsConversationRollback,
  threadStartCheckpointAvailable = false,
  availableRevertTurnCounts,
  onRevertToTurnCount,
  onUseArtifactTemplate = NOOP_USE_ARTIFACT_TEMPLATE,
  onSendAppMessage,
  onRunShellCommand,
  isRevertingCheckpoint,
  onImageExpand,
  onFileOpen = NOOP_OPEN_ATTACHMENT,
  onFileDownload = NOOP_OPEN_ATTACHMENT,
  activeThreadEnvironmentId,
  markdownCwd,
  resolvedTheme,
  timestampFormat,
  workspaceRoot,
  skills = EMPTY_TIMELINE_SKILLS,
  runs: runsProp,
  anchorMessageId,
  onAnchorReady,
  onAnchorSizeChanged,
  contentInsetEndAdjustment: composerInsetEnd,
  onIsAtEndChange,
  onContentOverflowChange,
  liveFollowEnabled,
  isPostSendGuarded,
  onToolOutputCollapsedAtEnd,
  onViewportAttach,
  hideEmptyPlaceholder = false,
  alignItemsAtEnd = false,
  emptyPlaceholderInset,
  topFadeEnabled = false,
  historyControls,
  hostFoldedTurns,
  onExpandHostFoldedTurn,
  openRequestIds = EMPTY_OPEN_REQUEST_IDS,
  answeredRequestIds = EMPTY_OPEN_REQUEST_IDS,
}: MessagesTimelineProps) {
  const t = useWebT();
  const webLocale = useWebLocale();
  const canvas = useChatCanvas();
  const contentInsetEndAdjustment = resolveTimelineEndInset(composerInsetEnd, canvas);
  const listIdentityKey = displayThreadKey ?? routeThreadKey;
  const memoryClient = useOptionalHostClient();
  const memoryThreadId = useTimelineThreadId();
  const memoryScheduler = useMemo(() => memoryClient ? createTurnMemoryViewScheduler(memoryClient) : null, [memoryClient]);
  const memoryViewRef = useRef<{ scheduler: NonNullable<typeof memoryScheduler>; identity: string; threadId: string } | null>(null);
  // Snapshot restore positions on identity changes; ongoing scroll writes must not move them.
  // Find open at the opening is part of the snapshot: opening find later
  // announces its own navigation (threadFindStore's announceOpening).
  const [listState, setListState] = useState(() => ({
    ...timelineListStateFor(listIdentityKey),
    findOpenAtOpening: findOpen,
  }));
  const [expandedRunIds, setExpandedRunIds] = useState<ReadonlySet<RunId>>(
    () => listState.rememberedPosition?.disclosures?.runs ?? new Set(),
  );
  const [expandedWorkGroupIds, setExpandedWorkGroupIds] = useState<ReadonlySet<string>>(
    () => listState.rememberedPosition?.disclosures?.workGroups ?? new Set(),
  );
  const [expandedAttemptIds, setExpandedAttemptIds] = useState<ReadonlySet<RunAttemptId>>(
    () => listState.rememberedPosition?.disclosures?.attempts ?? new Set(),
  );
  // A list that opens on a thread with find open takes the opening step below,
  // so the restore runs and releases follow once for find.
  const [positionedThreadKey, setPositionedThreadKey] = useState<string | null>(() =>
    listState.rememberedPosition?.atEnd === false || findOpen ? null : listIdentityKey,
  );
  const restoringThreadPosition = positionedThreadKey !== listIdentityKey;
  const [restoreMaskExpired, setRestoreMaskExpired] = useState(false);
  const [findListReady, setFindListReady] = useState(false);
  // LegendList 3.3.5 opens at the end by retrying a scroll offset it measured before its first layout. Older
  // entries prepended in that window (the requests dock and the Inbox detail read older pages as a thread opens)
  // leave it scrolling back to that stale end, which reads as the reader scrolling up and releases follow. Until
  // the list has loaded it shows the entries from the one it opened with; the older ones follow on load, and from
  // then on maintainVisibleContentPosition keeps the visible rows in place.
  const [openingFirstEntryId, setOpeningFirstEntryId] = useState<TimelineEntry["id"] | null>(null);
  if (!findListReady && openingFirstEntryId === null && allTimelineEntries.length > 0) {
    setOpeningFirstEntryId(allTimelineEntries[0]!.id);
  }
  const openingStart =
    findListReady || openingFirstEntryId === null
      ? 0
      : allTimelineEntries.findIndex((entry) => entry.id === openingFirstEntryId);
  const timelineEntries = useMemo(
    () => (openingStart > 0 ? allTimelineEntries.slice(openingStart) : allTimelineEntries),
    [allTimelineEntries, openingStart],
  );
  // LegendList 3.3.5 keeps its opening end target for up to 2 s after onLoad and re-resolves it when rows change.
  // Revealing the held older entries in that window can resolve it against the first page's stale end (2343 of
  // 92180 px in the owner-load thread) and release follow on a slow CPU. Once this list has loaded the thread it
  // opened, initialScrollAtEnd turns off, which drops that target on the next data change; from then on
  // maintainVisibleContentPosition and the end pin keep the place, as they do for later pages.
  const [loadedListIdentity, setLoadedListIdentity] = useState<string | null>(null);
  const reducedMotion = usePrefersReducedMotion();
  const [settlingListIdentity, setSettlingListIdentity] = useState<string | null>(listIdentityKey);
  const [playingAudioRows, setPlayingAudioRows] = useState<ReadonlyMap<HTMLAudioElement, string>>(
    () => new Map(),
  );
  const [fullscreenAppRowId, setFullscreenAppRowId] = useState<string | null>(null);
  let paintedExpandedRunIds = expandedRunIds;
  let paintedExpandedWorkGroupIds = expandedWorkGroupIds;
  let paintedExpandedAttemptIds = expandedAttemptIds;
  const identityChanged = listState.identity !== listIdentityKey;
  const { rememberedPosition, workGroupViewState } = identityChanged
    ? timelineListStateFor(listIdentityKey)
    : listState;
  if (identityChanged) {
    setPlayingAudioRows(new Map());
    setListState({
      identity: listIdentityKey,
      rememberedPosition,
      workGroupViewState,
      findOpenAtOpening: findOpen,
    });
    setPositionedThreadKey(null);
    setRestoreMaskExpired(false);
    setSettlingListIdentity(listIdentityKey);
    // A viewer pinned in another thread must not keep live follow off here,
    // nor when that thread comes back.
    setFullscreenAppRowId(null);
    paintedExpandedRunIds = rememberedPosition?.disclosures?.runs ?? new Set();
    paintedExpandedWorkGroupIds = rememberedPosition?.disclosures?.workGroups ?? new Set();
    paintedExpandedAttemptIds = rememberedPosition?.disclosures?.attempts ?? new Set();
    setExpandedRunIds(paintedExpandedRunIds);
    setExpandedWorkGroupIds(paintedExpandedWorkGroupIds);
    setExpandedAttemptIds(paintedExpandedAttemptIds);
  }
  const citationThreadRef = parseScopedThreadKey(routeThreadKey);
  const panelThreadRef = panelThreadKey ? parseScopedThreadKey(panelThreadKey) : citationThreadRef;
  const openPullRequest = useOpenPrLink(panelThreadRef ?? undefined);
  const [minimapStripMap] = useState(() => new Map<string, HTMLSpanElement>());
  const [disclosureToggleSettling, setDisclosureToggleSettling] = useState(false);
  const disclosureAnchorKeyRef = useRef<string | null>(null);
  const disclosureSettleFrameRef = useRef<number | null>(null);
  const disclosureSettleSecondFrameRef = useRef<number | null>(null);
  const findActive = findExpanded;
  const disclosureCollapsedRef = useRef(false);
  const scheduleDisclosureSettle = () => {
    if (disclosureSettleFrameRef.current !== null) {
      cancelAnimationFrame(disclosureSettleFrameRef.current);
    }
    if (disclosureSettleSecondFrameRef.current !== null) {
      cancelAnimationFrame(disclosureSettleSecondFrameRef.current);
    }
    disclosureSettleFrameRef.current = requestAnimationFrame(() => {
      disclosureSettleSecondFrameRef.current = requestAnimationFrame(() => {
        disclosureAnchorKeyRef.current = null;
        setDisclosureToggleSettling(false);
        disclosureSettleFrameRef.current = null;
        disclosureSettleSecondFrameRef.current = null;
        if (
          disclosureCollapsedRef.current &&
          resolveTimelineIsAtEnd(listRef.current?.getState()) === true
        ) {
          onToolOutputCollapsedAtEnd?.();
        }
      });
    });
  };
  const suspendEndScrollMaintenanceForDisclosure = (anchorKey: string, collapsed = false) => {
    disclosureAnchorKeyRef.current = anchorKey;
    disclosureCollapsedRef.current = collapsed;
    setDisclosureToggleSettling(true);
    scheduleDisclosureSettle();
  };
  const shouldRestoreVisibleContentPosition = (row: MessagesTimelineRow) => {
    const disclosureAnchorKey = disclosureAnchorKeyRef.current;
    return disclosureAnchorKey === null || row.id === disclosureAnchorKey;
  };
  const disclosureReveal = useDisclosureReveal({
    listRef,
    identity: listIdentityKey,
    composerInset: contentInsetEndAdjustment,
    reducedMotion,
  });
  const preserveDisclosurePosition = (
    anchorKey: string,
    reveal?: { readonly entryId?: string | undefined; readonly contentKey?: string | undefined },
  ) => {
    const following =
      isWorking && liveFollowEnabled && resolveTimelineIsAtEnd(listRef.current?.getState());
    disclosureReveal.prepare(anchorKey, following ? undefined : reveal);
    suspendEndScrollMaintenanceForDisclosure(anchorKey, !reveal);
  };
  const onToggleTurnFold = (runId: RunId) => {
    suspendEndScrollMaintenanceForDisclosure(`turn-fold:${runId}`);
    setExpandedRunIds((existing) => {
      const next = new Set(existing);
      if (next.has(runId)) {
        next.delete(runId);
      } else {
        next.add(runId);
      }
      return next;
    });
  };
  const onToggleWorkGroup = (groupId: string, anchorKey: string) => {
    preserveDisclosurePosition(
      anchorKey,
      expandedWorkGroupIds.has(groupId) ? undefined : { contentKey: `${groupId}:details` },
    );
    setExpandedWorkGroupIds((existing) => {
      const next = new Set(existing);
      if (next.has(groupId)) {
        next.delete(groupId);
      } else {
        next.add(groupId);
      }
      return next;
    });
  };
  const onToggleAttemptFold = (attemptId: RunAttemptId) => {
    suspendEndScrollMaintenanceForDisclosure(`attempt-fold:${attemptId}`);
    setExpandedAttemptIds((existing) => {
      const next = new Set(existing);
      if (next.has(attemptId)) {
        next.delete(attemptId);
      } else {
        next.add(attemptId);
      }
      return next;
    });
  };
  // An interrupted run opens its fold; a newer run closes the previous run's.
  const [observedLatestRun, setObservedLatestRun] = useState({
    identity: listIdentityKey,
    runId: latestRun?.runId,
    status: latestRun?.status,
  });
  if (
    observedLatestRun.identity !== listIdentityKey ||
    observedLatestRun.runId !== latestRun?.runId ||
    observedLatestRun.status !== latestRun?.status
  ) {
    setObservedLatestRun({
      identity: listIdentityKey,
      runId: latestRun?.runId,
      status: latestRun?.status,
    });
    const previousRunId = observedLatestRun.runId;
    if (
      observedLatestRun.identity === listIdentityKey &&
      latestRun &&
      previousRunId !== undefined
    ) {
      if (latestRun.runId === previousRunId) {
        if (observedLatestRun.status === "running" && latestRun.status === "interrupted") {
          setExpandedRunIds((existing) => new Set(existing).add(latestRun.runId));
        }
      } else {
        setExpandedRunIds((existing) => {
          if (!existing.has(previousRunId)) return existing;
          const next = new Set(existing);
          next.delete(previousRunId);
          return next;
        });
      }
    }
  }
  const screenReaderAnnouncements = useClientSettings(
    (settings) => settings.screenReaderAnnouncements,
  );
  const display = useTimelineDisplay(findActive, citationRequest);
  // Imported turns and post-steer work fold under synthetic keys, not the entries' run ids.
  const findFoldRunIds = findActive
    ? timelineTurnFoldRunIdsByEntryId({
        openRequestIds,
        answeredRequestIds,
        timelineEntries,
        latestRun,
        runningRunId,
        isWorking,
        runlessWorkActive,
        ...display,
      })
    : null;
  const activeFindRunId =
    findActive && activeFindMatch ? findFoldRunIds?.get(activeFindMatch.entryId) : undefined;
  const [expandedFindRunId, setExpandedFindRunId] = useState<RunId | undefined>();
  if (expandedFindRunId !== activeFindRunId) {
    setExpandedFindRunId(activeFindRunId);
    if (activeFindRunId) {
      setExpandedRunIds((previous) =>
        previous.has(activeFindRunId) ? previous : new Set(previous).add(activeFindRunId),
      );
    }
  }
  // A cited response folded inside a turn opens its fold once per activation;
  // the user can fold it again. Only a citation that can still land opens one.
  // The marker stops the O(entries) fold lookup once the entry is found, since
  // the href stays in the URL after the citation settles.
  const [citationExpandedFor, setCitationExpandedFor] = useState<string | null>(null);
  // Back/Forward can restore an earlier activation key, so the marker clears
  // between activations and a revisit opens the fold again.
  if (!citationRequest && citationExpandedFor !== null) setCitationExpandedFor(null);
  const citedEntry =
    citationRequest &&
    citationExpandedFor !== citationRequest.key &&
    citationHistory._tag !== "failed"
      ? timelineEntries.find(
          (entry) =>
            entry.kind === "message" &&
            entry.message.role === "assistant" &&
            entry.message.id === citationRequest.citation.messageId,
        )
      : undefined;
  if (citationRequest && citedEntry) {
    const citedRunId = (
      findFoldRunIds ??
      timelineTurnFoldRunIdsByEntryId({
        openRequestIds,
        answeredRequestIds,
        timelineEntries,
        latestRun,
        runningRunId,
        isWorking,
        runlessWorkActive,
        ...display,
      })
    ).get(citedEntry.id);
    setCitationExpandedFor(citationRequest.key);
    if (citedRunId) {
      setExpandedRunIds((previous) =>
        previous.has(citedRunId) ? previous : new Set(previous).add(citedRunId),
      );
    }
    const citedAttempt = citedEntry.attempt;
    if (citedAttempt?.status === "superseded") {
      setExpandedAttemptIds((previous) =>
        previous.has(citedAttempt.id) ? previous : new Set(previous).add(citedAttempt.id),
      );
    }
  }
  const visibleExpandedRunIds =
    !activeFindRunId || paintedExpandedRunIds.has(activeFindRunId)
      ? paintedExpandedRunIds
      : new Set(paintedExpandedRunIds).add(activeFindRunId);
  const activeFindAttemptId = activeFindMatch
    ? timelineEntries.find((entry) => entry.id === activeFindMatch.entryId)?.attempt?.id
    : undefined;
  const [expandedFindAttemptId, setExpandedFindAttemptId] = useState<RunAttemptId | undefined>();
  if (expandedFindAttemptId !== activeFindAttemptId) {
    setExpandedFindAttemptId(activeFindAttemptId);
    if (activeFindAttemptId) {
      setExpandedAttemptIds((previous) =>
        previous.has(activeFindAttemptId) ? previous : new Set(previous).add(activeFindAttemptId),
      );
    }
  }
  const visibleExpandedAttemptIds =
    activeFindAttemptId && !paintedExpandedAttemptIds.has(activeFindAttemptId)
      ? new Set(paintedExpandedAttemptIds).add(activeFindAttemptId)
      : paintedExpandedAttemptIds;
  const rawRows = useIncrementalTimelineRows(`${listIdentityKey}\0${workspaceRoot ?? ""}\0${webLocale}`, {
    timelineEntries,
    latestRun,
    usageLimitRunId,
    runningRunId,
    expandedRunIds: visibleExpandedRunIds,
    hostFoldedTurns,
    openRequestIds,
    answeredRequestIds,
    expandedAttemptIds: visibleExpandedAttemptIds,
    expandedWorkGroupIds,
    isWorking,
    runlessWorkActive,
    activeTurnStartedAt,
    turnDiffSummaries,
    supportsConversationRollback,
    threadStartCheckpointAvailable,
    availableRevertTurnCounts,
    worktreeSetup,
    cloudRun,
    ...display,
  });
  const filteredRows = useMemo(() => (rowsFilter ? rowsFilter(rawRows) : rawRows), [rawRows, rowsFilter]);
  if (!findListReady && openingStart > 0 && filteredRows.length === 0) {
    setOpeningFirstEntryId(allTimelineEntries[0]?.id ?? null);
  }
  const rows = useStableRows(filteredRows, listIdentityKey);
  // Run status/timestamps change per stream event; keep them out of shared row context.
  const runs = useStableHandoffRuns(runsProp);
  const minimapItems = deriveTimelineMinimapItems(rows);
  const minimapRowIndices = minimapItems.map((item) => item.rowIndex);
  const restoreRowIndex =
    restoringThreadPosition && rememberedPosition?.atEnd === false
      ? rows.findIndex((row) => row.id === rememberedPosition.rowId)
      : -1;
  const restoringAlwaysRender =
    restoringThreadPosition && restoreRowIndex >= 0 ? { indices: [restoreRowIndex] } : undefined;
  const showsEmptyState =
    rows.length === 0 &&
    !isWorking &&
    parentThreadLink === null &&
    historyControls === undefined &&
    footer === null;
  const [listOpening, setListOpening] = useState<TimelineListOpening>(() =>
    nextListOpening({ mounted: false }, !showsEmptyState, listIdentityKey),
  );
  const nextOpening = nextListOpening(listOpening, !showsEmptyState, listIdentityKey);
  if (nextOpening !== listOpening) setListOpening(nextOpening);
  const listOpenedOn = nextOpening.mounted ? nextOpening.identity : null;
  const viewportRef = useRef<TimelineViewport | null>(null);
  const navigateTimeline = () => viewportRef.current?.navigate({ releasesFollow: true });
  const restoreReady = restoringThreadPosition && rows.length > 0;
  // Bound the visual restore mask to real thread switches with rows so empty threads with
  // history/footer controls and unchanged-transcript identity upgrades (e.g. BotChat) stay visible.
  const firstRowId = rows[0]?.id ?? null;
  const lastRowId = rows[rows.length - 1]?.id ?? null;
  const [restoreMaskBounds, setRestoreMaskBounds] = useState<{
    readonly identity: string;
    readonly firstId: string | null;
    readonly lastId: string | null;
    readonly skipMaskForIdentity: string | null;
  }>(() => ({
    identity: listIdentityKey,
    firstId: firstRowId,
    lastId: lastRowId,
    skipMaskForIdentity: null,
  }));
  let skipRestoreMask = restoreMaskBounds.skipMaskForIdentity === listIdentityKey;
  if (restoreMaskBounds.identity !== listIdentityKey) {
    const unchangedTranscript =
      firstRowId !== null &&
      firstRowId === restoreMaskBounds.firstId &&
      lastRowId === restoreMaskBounds.lastId;
    skipRestoreMask = unchangedTranscript;
    setRestoreMaskBounds({
      identity: listIdentityKey,
      firstId: firstRowId,
      lastId: lastRowId,
      skipMaskForIdentity: unchangedTranscript ? listIdentityKey : null,
    });
  } else if (restoreMaskBounds.firstId !== firstRowId || restoreMaskBounds.lastId !== lastRowId) {
    setRestoreMaskBounds({
      identity: listIdentityKey,
      firstId: firstRowId,
      lastId: lastRowId,
      skipMaskForIdentity: restoreMaskBounds.skipMaskForIdentity,
    });
  }
  const needsRestoreMask =
    restoreReady &&
    citationRequest === null &&
    !skipRestoreMask &&
    (rememberedPosition?.atEnd === false || listOpenedOn !== listIdentityKey);
  const effectiveMaskExpired = identityChanged ? false : restoreMaskExpired;
  const maskingThreadRestore = needsRestoreMask && !effectiveMaskExpired;
  useEffect(() => {
    if (!needsRestoreMask) {
      setRestoreMaskExpired(false);
      return;
    }
    if (restoreMaskExpired) return;
    // Wait for both elapsed time and enough animation frames for LegendList's 2-frame
    // runWhenReady + 2-frame settleListScroll to land, so a single slow frame under load
    // cannot reveal scrollTop=0 early; keep a hard wall-clock ceiling for paused rAF tabs.
    const startedAt = performance.now();
    let frameCount = 0;
    let rafId: number | null = null;
    const expire = () => {
      if (rafId !== null) {
        cancelAnimationFrame(rafId);
        rafId = null;
      }
      setRestoreMaskExpired(true);
    };
    const hardTimer = setTimeout(expire, 1500);
    const tick = () => {
      frameCount += 1;
      if (frameCount >= 6 && performance.now() - startedAt >= 250) {
        clearTimeout(hardTimer);
        rafId = null;
        setRestoreMaskExpired(true);
        return;
      }
      rafId = requestAnimationFrame(tick);
    };
    rafId = requestAnimationFrame(tick);
    return () => {
      clearTimeout(hardTimer);
      if (rafId !== null) cancelAnimationFrame(rafId);
    };
  }, [listIdentityKey, needsRestoreMask, restoreMaskExpired]);
  // Z: syncs LegendList's scroll position with which thread it shows. The list
  // is not keyed per thread and reports no "new data" event, and the restore
  // must land before paint, after LegendList's own layout effects applied the
  // new data. A citation request that arrives mid-restore takes over.
  const { findOpenAtOpening } = identityChanged ? { findOpenAtOpening: findOpen } : listState;
  useLayoutEffect(() => {
    const list = listRef.current;
    const viewport = viewportRef.current;
    if (!restoreReady || !list || !viewport) return;
    return startTimelinePositionRestore({
      list,
      viewport,
      listIdentityKey,
      listOpenedOn,
      rememberedPosition,
      citationPending: citationRequest !== null,
      releaseForFind: findOpenAtOpening,
      onPositioned: setPositionedThreadKey,
    });
  }, [
    citationRequest,
    findOpenAtOpening,
    listIdentityKey,
    listOpenedOn,
    listRef,
    rememberedPosition,
    restoreReady,
  ]);
  const [timelineViewportElement, setTimelineViewportElement] = useState<HTMLDivElement | null>(
    null,
  );
  const {
    target: readyCitationRequest,
    positioning: citationPositioning,
    onListLoad: onCitationListLoad,
    alwaysRender: citationAlwaysRender,
  } = useAssistantCitationTarget({
    request: citationRequest,
    phase: citationRequest
      ? resolveCitationPhase({
          history: citationHistory,
          messageId: citationRequest.citation.messageId,
          entries: timelineEntries,
          rows,
        })
      : null,
    viewport: timelineViewportElement,
    onManualNavigation: navigateTimeline,
  });
  const handleListLoad = () => {
    onCitationListLoad();
    setFindListReady(true);
    setLoadedListIdentity(listIdentityKey);
  };
  useSentCallReveal({
    entries: timelineEntries,
    rows,
    listRef,
    listReady: findListReady,
    threadRef: citationThreadRef,
    history: historyControls,
    foldKeyOf: (entryId) =>
      (
        findFoldRunIds ??
        timelineTurnFoldRunIdsByEntryId({
          openRequestIds,
          answeredRequestIds,
          timelineEntries,
          latestRun,
          runningRunId,
          isWorking,
          runlessWorkActive,
          ...display,
        })
      ).get(entryId),
    onNavigate: navigateTimeline,
  });
  const [minimapHasPersistentGutter, setMinimapHasPersistentGutter] = useState(false);
  // Every full-screen viewer reports false when it unmounts, so a row that leaves the list
  // while full screen releases its pin too.
  const onAppFullscreenChange = (rowId: string, fullscreen: boolean) => {
    setFullscreenAppRowId((current) => (fullscreen ? rowId : current === rowId ? null : current));
  };
  const alwaysRenderIndices = useSelectedTimelineRowIndices(
    timelineViewportElement,
    rows,
    restoringAlwaysRender?.indices,
  );
  const alwaysRenderKeys = [
    ...timelineHeadingPins(rows),
    ...(citationAlwaysRender?.keys ?? []),
    ...(fullscreenAppRowId === null ? [] : [fullscreenAppRowId]),
    ...new Set(
      [...playingAudioRows].filter(([audio]) => audio.isConnected).map(([, rowId]) => rowId),
    ),
  ];
  const alwaysRender =
    alwaysRenderIndices.length === 0 && alwaysRenderKeys.length === 0
      ? undefined
      : {
          ...(alwaysRenderIndices.length === 0 ? {} : { indices: alwaysRenderIndices }),
          ...(alwaysRenderKeys.length === 0 ? {} : { keys: alwaysRenderKeys }),
        };
  const [minimapHitStripWidth, setMinimapHitStripWidth] = useState(0);
  const minimapPosition = useMemo(() => createMinimapPositionStore(), [listIdentityKey]);
  const handleAnchorReady = (info: { anchorIndex: number | undefined }) => {
    if (anchorMessageId !== null && info.anchorIndex !== undefined) {
      onAnchorReady(anchorMessageId, info.anchorIndex);
    }
  };
  const handleAnchorSizeChanged = (size: number) => {
    if (anchorMessageId !== null) {
      onAnchorSizeChanged(anchorMessageId, size);
    }
  };
  const anchoredEndSpaceConfig = resolveChatListAnchoredEndSpace(
    rows,
    anchorMessageId,
    (row) => (row.kind === "message" && row.message.role === "user" ? row.message.id : null),
    { anchorOffset: CHAT_TIMELINE_ANCHOR_OFFSET },
  );
  const anchoredEndSpace = anchoredEndSpaceConfig
    ? {
        ...anchoredEndSpaceConfig,
        onReady: handleAnchorReady,
        onSizeChanged: handleAnchorSizeChanged,
      }
    : undefined;
  const maintainVisibleContentPosition = {
    data: true,
    size: true,
    shouldRestorePosition: shouldRestoreVisibleContentPosition,
  };
  const timelineListFooter = (
    <TimelineListFooter composerInset={anchoredEndSpace ? 0 : contentInsetEndAdjustment}>
      {footer}
    </TimelineListFooter>
  );
  const measureContentOverflow = () =>
    timelineContentOverflowsViewport(listRef.current?.getState?.(), {
      composerInset: contentInsetEndAdjustment,
      anchorOffset: CHAT_TIMELINE_ANCHOR_OFFSET,
    });
  // Read next frame, after LegendList's layout effects settle row positions.
  const contentOverflowFrameRef = useRef<number | null>(null);
  const cancelContentOverflowFrame = () => {
    if (contentOverflowFrameRef.current !== null) {
      cancelAnimationFrame(contentOverflowFrameRef.current);
      contentOverflowFrameRef.current = null;
    }
  };
  const reportContentOverflow = () => {
    if (!onContentOverflowChange || contentOverflowFrameRef.current !== null) return;
    contentOverflowFrameRef.current = requestAnimationFrame(() => {
      contentOverflowFrameRef.current = null;
      onContentOverflowChange(measureContentOverflow());
    });
  };
  const refreshMinimap = useStableCallback(() => {
    const state = listRef.current?.getState?.();
    if (restoringThreadPosition || state?.data !== rows) return;
    if (!state) return;
    const firstBufferedIndex = state.startBuffered;
    const firstBufferedRow: HTMLElement | undefined =
      firstBufferedIndex == null ? undefined : state.elementAtIndex(firstBufferedIndex);
    const firstBufferedTop =
      firstBufferedIndex == null ? undefined : state.positionAtIndex(firstBufferedIndex);
    const viewport: HTMLElement | undefined = listRef.current?.getScrollableNode();
    // Cached row positions exclude the header and pending scroll adjustments.
    const scroll =
      firstBufferedRow && viewport && firstBufferedTop !== undefined
        ? firstBufferedTop +
          viewport.getBoundingClientRect().top -
          firstBufferedRow.getBoundingClientRect().top
        : state.scroll;
    const visibleRange = resolveTimelineMinimapVisibleRange({ ...state, scroll });
    if (memoryScheduler && memoryClient) {
      const bufferedRange = resolveTimelineMinimapVisibleRange({
        ...state, scroll: scroll - state.scrollLength, scrollLength: state.scrollLength * 3,
      });
      memoryScheduler.updateVisible(selectTimelineMemoryKeys(rows, visibleRange, bufferedRange,
        (row) => timelineMemoryKey(row, memoryClient, memoryThreadId)));
    }
    if (minimapItems.length === 0) return;
    // Long threads share a strip between items; it is in view if any of them is.
    const stripsInView = new Map<HTMLSpanElement, boolean>();
    for (const [index, item] of minimapItems.entries()) {
      const strip = minimapStripMap.get(item.id);
      if (!strip) continue;
      const inView = isTimelineMinimapRowVisible(
        item.rowIndex,
        minimapItems[index + 1]?.rowIndex,
        visibleRange.start,
        visibleRange.end,
      );
      stripsInView.set(strip, inView || stripsInView.get(strip) === true);
    }
    for (const [strip, inView] of stripsInView) {
      const next = inView ? "true" : "false";
      // Avoid dirtying style state on every scroll tick for unchanged strips.
      if (strip.dataset.inView !== next) {
        strip.dataset.inView = next;
      }
    }
    // Ignore rows ending within the offset minimap navigation leaves above its target, or
    // Next turn keeps retargeting the same row. 1px absorbs device-pixel scroll rounding.
    const currentInset = TIMELINE_MINIMAP_TARGET_OFFSET + 1;
    const currentRange = resolveTimelineMinimapVisibleRange({
      ...state,
      scroll: scroll + currentInset,
      scrollLength: state.scrollLength - currentInset,
    });
    const nextCurrentIndex = resolveTimelineMinimapCurrentIndex({
      visibleStart: currentRange.start,
      visibleEnd: currentRange.end,
      rowIndices: minimapRowIndices,
    });
    // The exact bottom, not the follow re-arm zone: Next can still scroll inside that zone.
    minimapPosition.publish(
      rows,
      nextCurrentIndex,
      viewport !== undefined &&
        viewport.scrollHeight - viewport.scrollTop - viewport.clientHeight <= 1,
    );
  });
  const minimapRefreshFrameRef = useRef<number | null>(null);
  const scheduleMinimapRefresh = useStableCallback(() => {
    if (minimapRefreshFrameRef.current !== null) return;
    // LegendList recycles row containers before React commits their positions.
    minimapRefreshFrameRef.current = requestAnimationFrame(() => {
      minimapRefreshFrameRef.current = null;
      refreshMinimap();
    });
  });
  // oxlint-disable-next-line goat/react-effect-budget -- replacement rows need a fresh position even when geometry does not change
  useLayoutEffect(() => {
    scheduleMinimapRefresh();
  }, [rows, scheduleMinimapRefresh]);
  // oxlint-disable-next-line goat/react-effect-budget -- restored positions can settle without a scroll event
  useLayoutEffect(() => {
    const previous = memoryViewRef.current;
    if (previous && (previous.scheduler !== memoryScheduler || previous.identity !== listIdentityKey || previous.threadId !== memoryThreadId)) {
      previous.scheduler.endView();
      memoryViewRef.current = null;
    }
    if (!memoryViewRef.current && memoryScheduler && memoryThreadId && listRef.current) {
      memoryScheduler.beginView(memoryThreadId);
      memoryViewRef.current = { scheduler: memoryScheduler, identity: listIdentityKey, threadId: memoryThreadId };
    }
    if (restoringThreadPosition) memoryScheduler?.updateVisible([]);
    else scheduleMinimapRefresh();
  }, [listIdentityKey, memoryScheduler, memoryThreadId, restoringThreadPosition, scheduleMinimapRefresh]);
  // The measurement the last remember wrote, so a follow release can rewrite
  // it without reading render state from a listener.
  const lastRememberedRef = useRef<{
    readonly data: unknown;
    readonly threadKey: string;
    readonly position: Parameters<typeof rememberTimelinePosition>[1];
  } | null>(null);
  const rememberPosition = (followingEnd: boolean) => {
    const state = listRef.current?.getState?.();
    if (restoringThreadPosition || state?.data !== rows) return;
    const isAtEnd = resolveTimelineIsAtEnd(state);
    const position = state.data.length ? resolveWorkGroupScrollAnchor(state) : undefined;
    if (position && isAtEnd !== undefined && !paintOnly) {
      const index = state.indexByKey(position.rowId);
      const row = index === undefined ? undefined : state.elementAtIndex(index);
      const element = listRef.current?.getScrollableNode();
      if (row && element) {
        const measured = {
          ...position,
          offsetWithinRow: element.getBoundingClientRect().top - row.getBoundingClientRect().top,
          scrollOffset: element.scrollTop,
          atEnd: isAtEnd,
          disclosures: {
            runs: paintedExpandedRunIds,
            workGroups: paintedExpandedWorkGroupIds,
            attempts: paintedExpandedAttemptIds,
            workGroupState: workGroupViewState,
          },
        };
        lastRememberedRef.current = { data: rows, threadKey: listIdentityKey, position: measured };
        rememberTimelinePosition(listIdentityKey, measured, followingEnd);
      }
    }
    return isAtEnd;
  };
  // A follow release without a scroll after it would leave the position
  // remembered as following.
  const rememberReleasedPosition = () => {
    const last = lastRememberedRef.current;
    if (last && listRef.current?.getState().data === last.data) {
      rememberTimelinePosition(last.threadKey, last.position, false);
    }
  };
  const handleScroll = () => {
    if (restoringThreadPosition || listRef.current?.getState?.().data !== rows) return;
    if (liveFollowEnabled && isPostSendGuarded?.()) {
      const scrollNode = listRef.current?.getScrollableNode();
      if (scrollNode && scrollNode.scrollTop === 0 && scrollNode.scrollHeight > scrollNode.clientHeight) {
        return;
      }
    }
    const isAtEnd = rememberPosition(liveFollowEnabled && !anchoredEndSpace);
    if (isAtEnd !== undefined && !citationPositioning) {
      onIsAtEndChange(isAtEnd);
    }
    reportContentOverflow();
    scheduleMinimapRefresh();
  };
  const handleItemSizeChanged = () => {
    if (disclosureAnchorKeyRef.current !== null) {
      scheduleDisclosureSettle();
    }
    reportContentOverflow();
    scheduleMinimapRefresh();
  };
  const measureTimelineGutter = (viewportElement: HTMLElement) => {
    const lane = viewportElement.querySelector<HTMLElement>("[data-timeline-root]");
    // ChatCanvas can shift the lane off center, so measure the gutter the minimap sits in.
    const sideGutter = lane
      ? lane.getBoundingClientRect().left - viewportElement.getBoundingClientRect().left
      : 0;
    const nextHasPersistentGutter = resolveTimelineMinimapHasPersistentGutter(sideGutter);
    setMinimapHasPersistentGutter((current) =>
      current === nextHasPersistentGutter ? current : nextHasPersistentGutter,
    );
    setMinimapHitStripWidth(resolveTimelineMinimapHitStripWidth(sideGutter));
  };
  // Rows added, removed or rewrapped (chat width) change the content size,
  // which moves the scroll position, the overflow, and the content lane width.
  const handleContentSizeChanged = useStableCallback((laidOutData: unknown) => {
    // The first laid-out content of a newly shown thread ends its settling; a
    // frame the previous thread scheduled laid out the previous thread's rows.
    if (laidOutData === rows) {
      setSettlingListIdentity((current) => (current === listIdentityKey ? null : current));
    }
    handleScroll();
  });
  // The content lane only moves or changes width with the viewport, the chat
  // width setting or the canvas insets (which resize its row frame), never with
  // streamed content; measuring per content frame would force a layout on every chunk.
  const measuredLaneWidthRef = useRef<string | null>(null);
  const observeLaneWidth = (lane: HTMLDivElement | null) => {
    const frame = lane?.parentElement;
    if (!lane || !frame) return;
    return observeResize([frame, lane], () => {
      const widths = `${frame.clientWidth}:${lane.clientWidth}`;
      if (widths === measuredLaneWidthRef.current) return;
      measuredLaneWidthRef.current = widths;
      const viewportElement = lane.closest<HTMLElement>("[data-assistant-citation-viewport]");
      if (viewportElement) measureTimelineGutter(viewportElement);
    });
  };
  const attachTimelineViewportElement = (viewportElement: HTMLDivElement | null) => {
    setTimelineViewportElement(viewportElement);
    if (!viewportElement) return;
    const stopObserving = observeResize(viewportElement, () => {
      measureTimelineGutter(viewportElement);
      scheduleMinimapRefresh();
    });
    return () => {
      stopObserving();
      setTimelineViewportElement(null);
    };
  };
  // Row actions are invoked after commit; keep their identity while forwarding to
  // the current render's implementation. Optional actions still control visibility.
  const stableOpenPullRequest = useStableCallback(openPullRequest);
  const stableRevertToTurnCount = useStableCallback(onRevertToTurnCount);
  const stableForkFromRun = useStableCallback((...args: Parameters<NonNullable<typeof onForkFromRun>>) => onForkFromRun!(...args));
  const stableRollbackCheckpoint = useStableCallback(onRollbackCheckpoint);
  const stableRetryWorkspacePreparation = useStableCallback((...args: Parameters<NonNullable<typeof onRetryWorkspacePreparation>>) => onRetryWorkspacePreparation!(...args));
  const stableRevealMessage = useStableCallback((quote: QuotedMessageView) =>
    revealMessage({ rows, quote, threadId: citationThreadRef?.threadId, list: listRef.current, container: timelineViewportElement, onNavigate: navigateTimeline, viewOffset: TIMELINE_MINIMAP_TARGET_OFFSET }));
  const sharedState: TimelineRowSharedState = {
    citationRequest: readyCitationRequest,
    listRef,
    timestampFormat,
    routeThreadKey,
    threadRef: citationThreadRef,
    panelThreadRef,
    markdownCwd,
    resolvedTheme,
    workspaceRoot,
    skills,
    runs,
    activeThreadEnvironmentId,
    onRevertToTurnCount: stableRevertToTurnCount,
    onRunShellCommand,
    findActive,
    onRevealMessage: stableRevealMessage,
    onImageExpand,
    onFileOpen,
    onUseArtifactTemplate,
    onSendAppMessage,
    onAppFullscreenChange,
    onFileDownload,
    openPullRequest: stableOpenPullRequest,
    onOpenTurnDiff,
    onOpenThread,
    renderHtmlRender,
    turnItemSource,
    workflowOpening,
    onForkFromRun: onForkFromRun ? stableForkFromRun : undefined,
    onRollbackCheckpoint: stableRollbackCheckpoint,
    onToggleTurnFold,
    onExpandHostFoldedTurn: onExpandHostFoldedTurn ?? null,
    onToggleAttemptFold,
    onToggleWorkGroup,
    onToggleWorkEntry: (anchorKey, collapsed, entryId) =>
      preserveDisclosurePosition(anchorKey, collapsed ? undefined : { entryId }),
    onWorkEntryContentReady: disclosureReveal.ready,
    onCancelWorktreeSetup: onCancelWorktreeSetup ?? null,
    onRetryCloudRun: onRetryCloudRun ?? null,
    retryableWorkspacePreparationRunIds,
    onRetryWorkspacePreparation: onRetryWorkspacePreparation ? stableRetryWorkspacePreparation : null,
    onWorktreeSetupWorkLocally: onWorktreeSetupWorkLocally ?? null,
    onOpenWorktreeSetupTerminal: onOpenWorktreeSetupTerminal ?? null,
    workGroupViewState,
  };
  const compactionAwaitingRow =
    isCompacting &&
    !rows.some(
      (row) =>
        (row.kind === "context-compaction" && row.active) ||
        (row.kind === "working" && row.compacting),
    );
  const backgroundWorktreeSetup =
    worktreeSetup !== null &&
    worktreeSetup.phase === "running" &&
    worktreeSetupAgentStarted(worktreeSetup) &&
    latestRun?.startedAt != null
      ? worktreeSetup
      : null;
  const activityState: TimelineRowActivityState = {
    isWorking,
    isCompacting: compactionAwaitingRow,
    isRevertingCheckpoint,
    backgroundWorktreeSetup,
    activeTurnInProgress,
    awaitingUser: awaitingUser !== null,
    isPreparingWorktree,
    providerStartingLabel: latestRun?.providerStartingLabel ?? null,
    latestRunId: latestRun?.runId ?? null,
    liveAnswerPreview:
      isWorking && display.toolCallVisibility === "zen" ? liveAnswerPreview(timelineEntries) : null,
  };
  // Mounted in both the empty and filled timeline so a thread's first turn
  // starts from a baseline instead of a fresh, silent region.
  const activityAnnouncer = (
    <ThreadActivityAnnouncer
      threadKey={paintOnly || !announceTurnStatus ? null : listIdentityKey}
      status={awaitingUser ?? (isWorking ? "working" : "idle")}
      requestId={awaitingRequestId}
      runId={announcedRun?.runId ?? null}
      runStatus={announcedRun?.status ?? null}
      detailBehind={detailBehindShell}
      level={screenReaderAnnouncements}
      entries={screenReaderAnnouncements === "status" ? EMPTY_TIMELINE_ENTRIES : timelineEntries}
      workspaceRoot={workspaceRoot}
    />
  );
  const listHeaderLeadingContent =
    parentThreadLink === null ? (
      topFadeEnabled ? (
        TIMELINE_LIST_FADE_HEADER
      ) : (
        TIMELINE_LIST_HEADER
      )
    ) : (
      <div className="messages-timeline-row-frame">
        <div className="chat-content-lane pt-1 sm:pt-2">
          <TimelineSystemDivider
            label={t("threadView.subagentOf")}
            detail={parentThreadLink.title}
            icon={BotIcon}
            actionLabel={t("timeline.openParentThread")}
            onAction={() => onOpenThread(parentThreadLink.threadId)}
          />
        </div>
      </div>
    );
  const guardedHistoryControls: MessagesTimelineHistoryControls | undefined = historyControls
    ? {
        ...historyControls,
        onLoadEarlier: (throughEntryId?: string) => {
          if (isPostSendGuarded?.()) return;
          historyControls.onLoadEarlier(throughEntryId);
        },
      }
    : undefined;
  // GOAT 2: scrolling up toward the top loads the earlier turns and holds the row being read (useEarlierHistoryPrefetch).
  const earlierHistory = useEarlierHistoryPrefetch({
    history: guardedHistoryControls,
    identity: listIdentityKey,
    ready: findListReady && !restoringThreadPosition && !findActive && !citationPositioning,
    isPostSendGuarded,
    oldestEntryId: allTimelineEntries[0]?.id ?? null,
    listRef,
  });
  const listHeader = (
    <>
      {parentThreadLink === null ? listHeaderLeadingContent : null}
      {earlierHistory.history ? <TimelineHistoryControl {...earlierHistory.history} /> : null}
      {parentThreadLink !== null ? listHeaderLeadingContent : null}
    </>
  );
  const registerTimeline = canvas?.registerTimeline;
  const [timelineViewport, setTimelineViewport] = useState<TimelineViewport | null>(null);
  const timelineSelectionActive = useTimelineViewportSelection(timelineViewport);
  // Stable so the list attaches once per mount. A re-attach reports no overflow for a frame,
  // which flips the resting composer, resizes it, and re-renders this list again.
  const shouldPreserveReadingPosition = useStableCallback(() =>
    shouldPreserveTimelineReadingPosition({ liveFollowEnabled, selectionActive: timelineSelectionActive, anchoredEndSpace, findActive, citationPositioning, restoringThreadPosition }),
  );
  const setTimelineList = useStableCallback((list: LegendListRef | null) => {
    listRef.current = list;
    if (list && memoryScheduler && memoryThreadId && !memoryViewRef.current) {
      memoryScheduler.beginView(memoryThreadId);
      memoryViewRef.current = { scheduler: memoryScheduler, identity: listIdentityKey, threadId: memoryThreadId };
    }
    const scrollNode: HTMLElement | null = list?.getScrollableNode() ?? null;
    registerTimeline?.(scrollNode);
    onScrollableNodeChange?.(scrollNode);
    let scrollIdleTimer: ReturnType<typeof setTimeout> | null = null;
    const onPassiveTimelineScroll = () => {
      if (!scrollNode) return;
      if (scrollNode.dataset.timelineScrolling !== "true") {
        scrollNode.dataset.timelineScrolling = "true";
      }
      if (scrollIdleTimer !== null) clearTimeout(scrollIdleTimer);
      scrollIdleTimer = setTimeout(() => {
        scrollIdleTimer = null;
        delete scrollNode.dataset.timelineScrolling;
      }, 120);
    };
    scrollNode?.addEventListener("scroll", onPassiveTimelineScroll, { passive: true });
    const viewport = scrollNode ? attachTimelineViewport(scrollNode) : null;
    viewportRef.current = viewport;
    setTimelineViewport(viewport);
    const stopPreservingReadingPosition = scrollNode
      ? preserveReadingPosition(scrollNode, shouldPreserveReadingPosition)
      : undefined;
    const detachViewport = viewport ? onViewportAttach?.(viewport) : undefined;
    const detachEarlierHistory = viewport ? earlierHistory.attach(viewport) : undefined;
    const stopRememberingRelease = viewport?.onFollowReleased(rememberReleasedPosition);
    const stopDisclosureReveal = viewport?.subscribe(disclosureReveal.clear);
    let contentSizeFrame: number | null = null;
    // LegendList lays rows out from layout effects; the next frame sees them settled.
    let scheduledData: unknown = null;
    const scheduleContentSizeChanged = () => {
      if (!list) return;
      const laidOutData = list.getState().data;
      if (contentSizeFrame !== null) {
        if (scheduledData === laidOutData) return;
        cancelAnimationFrame(contentSizeFrame);
      }
      scheduledData = laidOutData;
      contentSizeFrame = requestAnimationFrame(() => {
        contentSizeFrame = null;
        handleContentSizeChanged(laidOutData);
        disclosureReveal.reveal();
      });
    };
    const stopListeningToContentSize = list
      ?.getState()
      .listen("totalSize", () => scheduleContentSizeChanged());
    scheduleContentSizeChanged();
    return () => {
      memoryViewRef.current?.scheduler.endView();
      memoryViewRef.current = null;
      scrollNode?.removeEventListener("scroll", onPassiveTimelineScroll);
      if (scrollIdleTimer !== null) {
        clearTimeout(scrollIdleTimer);
        scrollIdleTimer = null;
      }
      if (scrollNode) delete scrollNode.dataset.timelineScrolling;
      stopListeningToContentSize?.();
      stopPreservingReadingPosition?.();
      stopRememberingRelease?.();
      onContentOverflowChange?.(false);
      stopDisclosureReveal?.();
      if (contentSizeFrame !== null) cancelAnimationFrame(contentSizeFrame);
      disclosureReveal.dispose();
      detachViewport?.();
      detachEarlierHistory?.();
      viewport?.dispose();
      if (viewportRef.current === viewport) viewportRef.current = null;
      setTimelineViewport((current) => (current === viewport ? null : current));
      // A list that mounts again opens again: hold older entries until it loads (openingFirstEntryId).
      setFindListReady(false);
      setOpeningFirstEntryId(null);
      setLoadedListIdentity(null);
      // Refresh frames only read the list; disclosure frames still run so the
      // settle flag clears.
      cancelContentOverflowFrame();
      if (minimapRefreshFrameRef.current !== null) {
        cancelAnimationFrame(minimapRefreshFrameRef.current);
        minimapRefreshFrameRef.current = null;
      }
      listRef.current = null;
      registerTimeline?.(null);
      onScrollableNodeChange?.(null);
    };
  });
  useThreadFindPositionReader({
    threadKey: listIdentityKey,
    navigate: navigateTimeline,
    timelineViewportElement,
    findFoldRunIds,
    timelineEntries,
    latestRun,
    runningRunId,
    isWorking,
    runlessWorkActive,
    toolCallVisibility: display.toolCallVisibility,
    rows,
    contentInsetEndAdjustment,
    openRequestIds,
    answeredRequestIds,
  });
  useThreadFindNavigation({
    // Find reveals its match only after the opening restore settles; both
    // scroll the list directly, so the restore would otherwise pull it back.
    listReady: findListReady && !restoringThreadPosition,
    historyControls,
    entries: timelineEntries,
    container: timelineViewportElement,
    query: findQuery,
    match: activeFindMatch,
    navigationId: findNavigationId,
    rowIndex: activeFindMatch ? rows.findIndex((row) => row.id === activeFindMatch.entryId) : -1,
    listRef,
    contentInsetEndAdjustment,
  });
  // LegendList moves rows one commit late; per-row providers prevent thread context leaks.
  const onAudioPlaybackChange = (rowId: string, event: SyntheticEvent) => {
    const audio = event.target;
    if (!(audio instanceof HTMLAudioElement)) return;
    setPlayingAudioRows((current) => {
      const playing = !audio.paused && !audio.ended;
      if (playing === current.has(audio)) return current;
      const next = new Map(current);
      if (playing) next.set(audio, rowId);
      else next.delete(audio);
      return next;
    });
  };
  const onAudioUnmount = useStableCallback((audio: HTMLAudioElement) => {
    setPlayingAudioRows((current) => {
      if (!current.has(audio)) return current;
      const next = new Map(current);
      next.delete(audio);
      return next;
    });
  });
  const isLiveTimelineRow = (item: MessagesTimelineRow) =>
    (item.kind === "message" && item.message.streaming) ||
    item.kind === "work-live" ||
    item.kind === "working" ||
    item.kind === "thinking" ||
    item.id === fullscreenAppRowId;
  const renderItem = ({ item }: { item: MessagesTimelineRow }) => (
    <TimelineRowCtx value={sharedState}>
      <div
        className="messages-timeline-row-frame"
        ref={isLiveTimelineRow(item) ? disarmTimelineRowSkipping : armTimelineRowSkipping}
        // Live rows keep rendering when off screen (timeline/rowVisibility.ts).
        data-row-live={isLiveTimelineRow(item) ? "" : undefined}
        onPlayCapture={(event) => onAudioPlaybackChange(item.id, event)}
        onPauseCapture={(event) => onAudioPlaybackChange(item.id, event)}
        onEndedCapture={(event) => onAudioPlaybackChange(item.id, event)}
      >
        <div
          ref={observeLaneWidth}
          className="chat-content-lane overflow-x-clip"
          data-timeline-root="true"
        >
          <TurnMemoryViewContext value={memoryScheduler}>
            <AudioPreviewUnmountContext value={onAudioUnmount}>
              <TimelineRowContent row={item} />
            </AudioPreviewUnmountContext>
          </TurnMemoryViewContext>
        </div>
      </div>
    </TimelineRowCtx>
  );
  const listExtraData = { identity: listIdentityKey, rowCount: rows.length, sharedState };
  const endMaintenance = resolveTimelineEndMaintenance({
    citationPositioning, restoringThreadPosition, rememberedAtEnd: rememberedPosition?.atEnd, anchoredEndSpace, liveFollowEnabled, selectionActive: timelineSelectionActive, fullscreenAppRowId, disclosureToggleSettling, isWorking, syncing, prefersReducedMotion, settlingListIdentity, smooth: TIMELINE_MAINTAIN_SCROLL_AT_END_SMOOTH, instant: TIMELINE_MAINTAIN_SCROLL_AT_END,
  });
  useTimelineEndPin({
    listRef,
    scrollNode: timelineViewport?.scrollNode ?? null,
    viewport: timelineViewport,
    enabled: endMaintenance !== false,
    smooth: endMaintenance === TIMELINE_MAINTAIN_SCROLL_AT_END_SMOOTH,
  });
  const forwardMinimapWheel = (event: WheelEvent) => {
    const scrollNode = listRef.current?.getScrollableNode();
    if (scrollNode) forwardWheelToTimeline(event, scrollNode);
  };
  if (showsEmptyState) {
    if (hideEmptyPlaceholder) {
      return (
        <>
          {activityAnnouncer}
          <div className="h-full min-h-0" data-timeline-loading="true" />
        </>
      );
    }
    return (
      <>
        {activityAnnouncer}
        <div
          className="flex h-full items-center justify-center ps-(--chat-lane-inset-start) pe-(--chat-lane-inset-end)"
          style={{ paddingBottom: emptyPlaceholderInset }}
        >
          <p className="text-sm text-muted-foreground">{t("threadView.emptyThread")}</p>
        </div>
      </>
    );
  }
  return (
    <>
      {activityAnnouncer}
      <MarkdownFindContext value={findActive}>
        <TimelineRowActivityCtx value={activityState}>
          <TooltipScrollDismissArea
            ref={attachTimelineViewportElement}
            className="relative h-full min-h-0"
            data-assistant-citation-viewport="true"
            // A11 row skipping (timeline/rowVisibility.ts), off while find reads rows or a citation is placed.
            data-timeline-row-skip={findActive || citationPositioning ? undefined : ""}
          >
            {onCiteAssistantText && citationThreadRef ? (
              <AssistantSelectionToolbar
                viewport={timelineViewportElement}
                threadRef={citationThreadRef}
                onCite={onCiteAssistantText}
              />
            ) : null}
            <LegendList<MessagesTimelineRow>
              ref={setTimelineList}
              data={rows}
              extraData={listExtraData}
              keyExtractor={keyExtractor}
              getItemType={getItemType}
              renderItem={renderItem}
              estimatedItemSize={90}
              alignItemsAtEnd={alignItemsAtEnd}
              initialScrollAtEnd={
                liveFollowEnabled &&
                !findActive &&
                citationRequest === null &&
                rememberedPosition?.atEnd !== false &&
                loadedListIdentity !== listIdentityKey
              }
              // Legend needs a data refresh to mount new pins without a scroll event.
              dataVersion={`${readyCitationRequest?.key ?? listIdentityKey}:${alwaysRenderKeys.join(",")}`}
              {...(alwaysRender ? { alwaysRender } : {})}
              onLoad={handleListLoad}
              {...(anchoredEndSpace ? { anchoredEndSpace } : {})}
              contentInsetEndAdjustment={anchoredEndSpace ? contentInsetEndAdjustment : 0}
              maintainScrollAtEnd={endMaintenance}
              // Find keeps the anchoring: an older page that find reads while it is open would
              // otherwise push the rows under the reader down by the page's height.
              maintainVisibleContentPosition={
                citationPositioning ||
                (restoringThreadPosition && rememberedPosition?.atEnd === false)
                  ? false
                  : maintainVisibleContentPosition
              }
              maintainScrollAtEndThreshold={1}
              onScroll={handleScroll}
              onItemSizeChanged={handleItemSizeChanged}
              onMetricsChange={scheduleMinimapRefresh}
              // A viewport resize changes how much of the content fits.
              onLayout={reportContentOverflow}
              tabIndex={-1}
              data-workspace-focus-default
              data-timeline-ready={findListReady ? "true" : undefined}
              aria-busy={maskingThreadRestore ? "true" : undefined}
              className={cn(
                "messages-timeline-scroll scrollbar-gutter-both h-full min-h-0 overflow-x-hidden overscroll-y-contain [overflow-anchor:none]",
                topFadeEnabled && "topbar-scroll-fade",
                maskingThreadRestore && "opacity-0",
              )}
              ListHeaderComponent={listHeader}
              ListFooterComponent={timelineListFooter}
            />
            <TimelineMinimap
              positionSource={minimapPosition}
              positionData={rows}
              currentIndex={null}
              atEnd={false}
              items={minimapItems}
              hasPersistentGutter={minimapHasPersistentGutter}
              hitStripWidth={minimapHitStripWidth}
              stripMap={minimapStripMap}
              onWheel={forwardMinimapWheel}
              onSelect={(item) => {
                navigateTimeline();
                void listRef.current?.scrollToIndex({
                  index: item.rowIndex,
                  animated: !prefersReducedMotion(),
                  viewOffset: TIMELINE_MINIMAP_TARGET_OFFSET,
                });
              }}
            />
          </TooltipScrollDismissArea>
        </TimelineRowActivityCtx>
      </MarkdownFindContext>
    </>
  );
});
// Scroll position changes independently of the timeline rows and their contexts.
function createMinimapPositionStore() {
  let snapshot: { data: unknown; index: number | null; atEnd: boolean } = { data: null, index: null, atEnd: false };
  const listeners = new Set<() => void>();
  return {
    getSnapshot: () => snapshot,
    subscribe: (listener: () => void) => {
      listeners.add(listener);
      return () => { listeners.delete(listener); };
    },
    publish: (data: unknown, index: number | null, atEnd: boolean) => {
      if (snapshot.data === data && snapshot.index === index && snapshot.atEnd === atEnd) return;
      snapshot = { data, index, atEnd };
      for (const listener of listeners) listener();
    },
  };
}

const TimelineRowContent = memo(function TimelineRowContent({ row }: { row: TimelineRow }) {
  const isAssistantMessage = row.kind === "message" && row.message.role === "assistant";
  const isExpandedToolGroup = row.kind === "work" && row.isExpandedToolGroup;
  const isSubagentGroup = row.kind === "event" && row.projectedItem.item.type === "subagent";
  const isWorkLogRow =
    row.kind === "work" ||
    row.kind === "work-live" ||
    row.kind === "work-toggle" ||
    row.kind === "thinking";
  const isExpandedToolGroupHeader =
    (row.kind === "work-toggle" || row.kind === "work-live" || row.kind === "thinking") &&
    row.expanded === true;
  return (
    <div
      className={cn(
        isWorkLogRow || isSubagentGroup
          ? undefined
          : row.kind === "turn-fold" || row.kind === "working"
            ? "pb-1.5"
            : (isAssistantMessage && !row.showAssistantMeta) ||
                row.kind === "worktree-setup" ||
                row.kind === "cloud-run" ||
                row.kind === "event" ||
                row.kind === "thread-cards" ||
                row.kind === "artifact-cards" ||
                row.kind === "bot-work" ||
                row.kind === "attempt-fold" ||
                row.kind === "sent-message" ||
                row.kind === "html-render" ||
                row.kind === "mcp-app" ||
                row.kind === "viewed-images"
              ? "pb-2"
              : "pb-4",
        isAssistantMessage || row.kind === "assistant-meta" ? "group/assistant" : null,
      )}
      data-timeline-row-id={row.id}
      data-timeline-row-kind={row.kind}
      data-message-id={
        row.kind === "message" || row.kind === "assistant-meta" ? row.message.id : undefined
      }
      data-message-role={row.kind === "message" ? row.message.role : undefined}
      data-bot-work-ids={row.kind === "bot-work" ? row.results.map((result) => result.messageId).join(" ") : undefined}
      data-bot-gap={row.botRhythm?.gap}
      data-bot-group={row.botRhythm?.group}
      data-bot-group-meta={row.botRhythm?.metaHidden ? "hidden" : undefined}
    >
      {isWorkLogRow ? (
        <WorkLogBlock
          continues={row.continuesWorkLog}
          layout={
            isExpandedToolGroup
              ? "group-content"
              : isExpandedToolGroupHeader
                ? "group-header"
                : "standalone"
          }
        >
          {row.kind === "work" ? (
            <WorkGroupSection
              anchorKey={row.id}
              groupedEntries={row.groupedEntries}
              isExpandedToolGroup={row.isExpandedToolGroup}
              displayLabel={row.displayLabel}
              repeatCount={row.repeatCount}
            />
          ) : null}
          {row.kind === "work-live" ? <LiveWorkEntryTimelineRow row={row} /> : null}
          {row.kind === "work-toggle" ? <WorkGroupToggleTimelineRow row={row} /> : null}
          {row.kind === "thinking" ? <ThinkingTimelineRow row={row} /> : null}
        </WorkLogBlock>
      ) : null}
      {row.kind === "turn-fold" ? <TurnFoldTimelineRow key={row.id} row={row} /> : null}
      {row.kind === "attempt-fold" ? <AttemptFoldTimelineRow row={row} /> : null}
      {row.kind === "context-compaction" ? <ContextCompactionTimelineRow row={row} /> : null}
      {row.kind === "message" && row.message.role === "user" ? <><UserMessageRow row={row} />{row.showMemoryWork ? <UserMessageTurnMemory row={row} /> : null}</> : null}
      {isAssistantMessage || row.kind === "sent-message" ? (
        <AssistantTimelineRow row={row} />
      ) : null}
      {row.kind === "assistant-meta" ? <AssistantMetaTimelineRow row={row} /> : null}
      {row.kind === "proposed-plan" ? <ProposedPlanTimelineRow row={row} /> : null}
      {row.kind === "html-render" ? <HtmlRenderTimelineRow row={row} /> : null}
      {row.kind === "viewed-images" ? <ViewedImagesTimelineRow row={row} /> : null}
      {row.kind === "mcp-app" ? <McpAppTimelineRow row={row} /> : null}
      {row.kind === "working" ? <WorkingTimelineRow row={row} /> : null}
      {row.kind === "worktree-setup" ? <WorktreeSetupTimelineRow row={row} /> : null}
      {row.kind === "cloud-run" ? <CloudRunTimelineRow row={row} /> : null}
      {row.kind === "event" ? <V2EventTimelineRow row={row} /> : null}
      {row.kind === "event" || row.kind === "work" ? <RunEndChangedFilesRow row={row} /> : null}
      {row.kind === "thread-cards" ? <TurnThreadCardsRow row={row} /> : null}
      {row.kind === "artifact-cards" ? <TurnArtifactCardsRow row={row} /> : null}
      {row.kind === "bot-work" ? <BotWorkRow row={row} /> : null}
    </div>
  );
});
function TurnFoldTimelineRow({ row }: { row: Extract<TimelineRow, { kind: "turn-fold" }> }) {
  const Chevron = row.expanded ? ChevronDownIcon : ChevronRightIcon;
  const ctx = use(TimelineRowCtx);
  const { loading, error, toggle } = useDeferredWorkLoading(row, () =>
    ctx.onToggleTurnFold(row.runId),
  );
  // A collapsed turn whose work the host's replay left out (and that is not loading or failed): resting on its
  // "Worked for" header loads that work ahead of the click (P14-2), so the click opens it at once.
  const hostFold = row.hostFold;
  const prefetchable =
    !row.expanded && hostFold !== undefined && !hostFold.loading && hostFold.error === null;
  const prefetch = useHoverPrefetch(() => {
    if (prefetchable) ctx.onExpandHostFoldedTurn?.(row.runId);
  }, prefetchable);
  return (
    <div className="group/timeline-row border-b border-border/60 pb-2 pe-0.5 pt-1">
      <div className="relative flex items-center gap-1">
        <button
          {...prefetch}
          type="button"
          aria-expanded={row.expanded}
          data-scroll-anchor-ignore
          onClick={toggle}
          aria-busy={loading}
          className="flex cursor-pointer select-none items-center gap-1 rounded-md px-1 text-work-log text-secondary-label tabular-nums transition-colors hover:text-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring/70"
        >
          <span>
            <TurnFoldLabel status={row.status} duration={row.duration} />
            {error ? ` · ${error}` : ""}
          </span>
          <Chevron className="size-3.5" />
        </button>
        <TimelineRowTimestamp
          createdAt={row.createdAt}
          timestampFormat={ctx.timestampFormat}
          className="ms-auto"
        />
      </div>
      {loading ? <WorkHistorySkeleton /> : null}
      {row.expanded && row.memoryUserRow ? <UserMessageTurnMemory row={row.memoryUserRow} /> : null}
    </div>
  );
}
function AttemptFoldTimelineRow({ row }: { row: Extract<TimelineRow, { kind: "attempt-fold" }> }) {
  const t = useWebT();
  const ctx = use(TimelineRowCtx);
  const { loading, error, toggle } = useDeferredWorkLoading(row, () =>
    ctx.onToggleAttemptFold(row.attemptId),
  );
  return (
    <div>
      <button
        type="button"
        aria-expanded={row.expanded}
        data-scroll-anchor-ignore
        data-superseded-attempt-id={row.attemptId}
        onClick={toggle}
        aria-busy={loading}
        className="flex w-full cursor-pointer select-none items-center gap-2 rounded-md border border-border/60 bg-muted/20 px-2.5 py-2 text-left transition-colors hover:bg-muted/35 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring/70"
      >
        {row.expanded ? (
          <ChevronDownIcon className="size-3.5 shrink-0 text-muted-foreground" />
        ) : (
          <ChevronRightIcon className="size-3.5 shrink-0 text-muted-foreground" />
        )}
        <span className="text-xs font-medium text-foreground/80">
          {t("threadView.supersededAttempt")}
          {error ? ` · ${error}` : ""}
        </span>
        <span className="text-2xs text-muted-foreground">{t("threadView.cutOffBySteer")}</span>
      </button>
      {loading ? <WorkHistorySkeleton /> : null}
    </div>
  );
}
