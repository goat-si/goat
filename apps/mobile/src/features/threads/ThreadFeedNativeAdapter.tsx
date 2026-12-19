import type { LegendListRef } from "@legendapp/list/react-native";
import { assistantReplyStatusBadge } from "@goat2/client-runtime/state/thread-workflows";
import type { ThreadCheckpointSummary } from "@goat2/client-runtime/state/thread-checkpoints";
import type { MessageId, OrchestrationV2ProjectedTurnItem, RunId, ScopedThreadRef } from "@goat2/contracts";
import { decodeRemoteMachineThreadId } from "@goat2/client";
import { renderAssistantCitationsAsText } from "@goat2/shared/assistantCitations";
import { requireOptionalNativeModule } from "expo";
import { HeaderHeightContext } from "@react-navigation/elements";
import { useNavigation } from "@react-navigation/native";
import {
  memo,
  useCallback,
  useContext,
  useEffect,
  useImperativeHandle,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type ReactNode,
  type Ref,
} from "react";
import { Keyboard, Platform, View, type LayoutChangeEvent, type NativeSyntheticEvent } from "react-native";
import { useSafeAreaInsets } from "react-native-safe-area-context";
import { useResolveClassNames } from "uniwind";

import {
  GoatThreadFeedView,
  feedTypographyFromMarkdownSizes,
  threadFeedThemeFromVariables,
  type FeedEvents,
  type FeedRow,
  type GoatThreadFeedHandle,
} from "../../../modules/goat-thread-feed";
import { FilePreviewModal } from "../../components/FilePreviewModal";
import { AppActivityIndicator } from "../../components/ui/AppActivityIndicator";
import { ThreadFeedLoadEarlierControl } from "./ThreadFeedLoadEarlierControl";
import { PresentationSource } from "../../components/ui/NativePresentation";
import { VideoPreviewModal } from "../../components/VideoPreviewModal";
import { localizeThreadStatus } from "../../components/ui/statusLabels";
import { useSafeGT } from "../../i18n/safeGT";
import { resolveMarkdownFontSizes } from "../../lib/appearancePreferences";
import { copyTextWithHaptic } from "../../lib/copyTextWithHaptic";
import { deriveCenteredContentHorizontalPadding } from "../../lib/layout";
import { IOS_NAV_BAR_HEIGHT } from "../../lib/layoutMetrics";
import { themeColorToNativeColor } from "../../lib/mobileTheme";
import { scopedThreadKey } from "../../lib/scopedEntities";
import { messageFoldRunId, threadFeedRunIsUnsettled, type ThreadFeedActivity } from "../../lib/threadActivity";
import { useUniwindTheme } from "../../lib/useUniwindTheme";
import { useOpenPullRequest } from "../../native/useOpenPullRequest";
import { useAssistantMessageText } from "../../state/entities";
import { useQueuedMessageConflict } from "../../state/threadOutboxConflicts";
import { useQueuedMessageDeliveryUncertain } from "../../state/threadOutboxUncertain";
import { useQueuedMessageWaitReason } from "../../state/threadOutboxWaitReasons";
import { getReviewSectionIdForCheckpoint } from "../review/reviewModel";
import { setReviewSelectedSectionId } from "../review/reviewState";
import { useAppearancePreferences } from "../settings/appearance/AppearancePreferencesProvider";
import { AssistantReader } from "./AssistantReader";
import { canReadResponse } from "./thread-feed/assistantReader";
import { useAssistantFork } from "./AssistantForkButton";
import { appendGuestPendingMessages, type ThreadFeedRow } from "./pending-thread-feed";
import { createPendingTurnAppender } from "./pending-turn-feed";
import type { ThreadFeedHandle, ThreadFeedProps } from "./thread-feed/types";
import { useThreadFeedMarkdown } from "./thread-feed/useThreadFeedMarkdown";
import { useThreadFeedPresentation } from "./thread-feed/useThreadFeedPresentation";
import { useThreadFeedRowLookups } from "./thread-feed/useThreadFeedRowLookups";
import { useThreadGuestShare } from "./ThreadGuestShareBar";
import {
  activityExpandsNatively,
  createNativeFeedSender,
  FOOTER_ACTIONS,
  mapThreadFeedRows,
  nativeThreadFeedBlocker,
  overlayLiveTexts,
  type NativeFeedSender,
} from "./threadFeedNativeRowMapper";
import { useWorkflowOpening } from "./thread-workflow-opening";
import { useMessageTimeFormatter } from "./useMessageTimeFormatter";
import { useOpenLinkedThread } from "./useOpenLinkedThread";

export interface NativeReadingAnchor {
  readonly rowId: string;
  readonly top: number;
}

export function nativeLandingIndex(rows: ReadonlyArray<ThreadFeedRow>, rowId: string): number {
  const exact = rows.findIndex((entry) => entry.id === rowId);
  if (exact >= 0) return exact;
  return rows.findIndex((entry) =>
    (entry.type === "activity-group" && entry.activities.some((item) => item.id === rowId)) ||
    ("checkpointSummary" in entry && entry.checkpointSummary && entry.id + ":diff" === rowId),
  );
}

type MessageEntry = Extract<ThreadFeedRow, { type: "message" }>;

type ToggleTarget =
  | { readonly type: "row"; readonly rowId: string }
  | { readonly type: "group"; readonly groupId: string }
  | { readonly type: "turn"; readonly runId: RunId };

interface Interaction {
  readonly expandedWorkGroups: Record<string, boolean>;
  readonly expandedWorkRows: Record<string, boolean>;
  readonly expandedTurnIds: ReadonlySet<RunId>;
}

function toggleTargets(rows: ReadonlyArray<ThreadFeedRow>): Map<string, ToggleTarget> {
  const targets = new Map<string, ToggleTarget>();
  for (const entry of rows) {
    if (entry.type === "activity-group") {
      for (const activity of entry.activities) targets.set(activity.id, { type: "row", rowId: activity.id });
    } else if (entry.type === "work-toggle") {
      targets.set(entry.id, { type: "group", groupId: entry.groupId });
    } else if (entry.type === "run-fold") {
      targets.set(entry.id, { type: "turn", runId: entry.runId });
    }
  }
  return targets;
}

function checkpointFor(rows: ReadonlyArray<ThreadFeedRow>, turnId: string): ThreadCheckpointSummary | null {
  for (const entry of rows) {
    const checkpoint = "checkpointSummary" in entry ? entry.checkpointSummary : undefined;
    if (checkpoint !== undefined && checkpoint.runId === turnId) return checkpoint;
  }
  return null;
}

type Handler<K extends keyof FeedEvents> = (event: NativeSyntheticEvent<FeedEvents[K]>) => void;

/**
 * Points the thread screen's list handle at the native feed. The screen's jump-to-end button and send follow make
 * two list calls (scrollToEnd, getState().isAtEnd); the native feed answers those, and no other list call is made
 * while it shows. Returns the detach.
 */
function attachNativeListHandle(
  listRef: ThreadFeedProps["listRef"],
  view: { readonly current: GoatThreadFeedHandle | null },
  atEnd: { readonly current: boolean },
): () => void {
  const handle = {
    scrollToEnd: async ({ animated }: { animated?: boolean } = {}) => view.current?.scrollToBottom(animated ?? true),
    getState: () => ({ isAtEnd: atEnd.current }),
  };
  const target = listRef as { current: unknown };
  target.current = handle as unknown as LegendListRef;
  return () => {
    if (target.current === handle) target.current = null;
  };
}

/** The software keyboard's height while it is shown (the native feed lifts its tail by it). */
function useKeyboardHeight(): number {
  const [height, setHeight] = useState(0);
  useEffect(() => {
    const show = Platform.OS === "ios" ? "keyboardWillShow" : "keyboardDidShow";
    const hide = Platform.OS === "ios" ? "keyboardWillHide" : "keyboardDidHide";
    const subscriptions = [
      Keyboard.addListener(show, (event) => setHeight(event.endCoordinates.height)),
      Keyboard.addListener(hide, () => setHeight(0)),
    ];
    return () => subscriptions.forEach((subscription) => subscription.remove());
  }, []);
  return height;
}

/** Streams one assistant message's live text (the RN row's LiveAssistantMarkdownContent subscription). */
const LiveTextProbe = memo(function LiveTextProbe(props: {
  readonly rowId: string;
  readonly detailRef: ScopedThreadRef | null;
  readonly projectedItem: OrchestrationV2ProjectedTurnItem | undefined;
  readonly onText: (rowId: string, text: string | null) => void;
}) {
  const text = useAssistantMessageText(props.detailRef, props.projectedItem);
  const { rowId, onText } = props;
  useLayoutEffect(() => onText(rowId, text), [rowId, text, onText]);
  useLayoutEffect(() => () => onText(rowId, null), [rowId, onText]);
  return null;
});

/** Whether a settled reply can be forked (the RN fork button's rules), and its fork action. */
const ForkProbe = memo(function ForkProbe(props: {
  readonly rowId: string;
  readonly environmentId: ThreadFeedProps["environmentId"];
  readonly projectedItem: OrchestrationV2ProjectedTurnItem;
  readonly sourceTitle: string;
  readonly onFork: (rowId: string, fork: (() => void) | null) => void;
}) {
  const { available, fork } = useAssistantFork(props);
  const { rowId, onFork } = props;
  useLayoutEffect(() => onFork(rowId, available ? fork : null));
  useLayoutEffect(() => () => onFork(rowId, null), [rowId, onFork]);
  return null;
});

/** A queued message whose delivery needs the RN row's banners (conflict, uncertain delivery, a wait reason). */
const PendingProbe = memo(function PendingProbe(props: {
  readonly messageId: MessageId;
  readonly onProblem: (messageId: string) => void;
}) {
  const conflict = useQueuedMessageConflict(props.messageId);
  const uncertain = useQueuedMessageDeliveryUncertain(props.messageId);
  const reason = useQueuedMessageWaitReason(props.messageId);
  const problem = conflict !== null || uncertain || reason !== undefined;
  const { messageId, onProblem } = props;
  useLayoutEffect(() => {
    if (problem) onProblem(messageId);
  }, [problem, messageId, onProblem]);
  return null;
});

/**
 * The thread timeline on the native feed: the same presented rows as the RN list, sent as row batches, with the RN
 * rows' footers (time, copy, edit, fork). Anything the native feed cannot show with the RN feed's actions
 * (nativeThreadFeedBlocker, older native builds without history support, worktree setup, a pending handoff, status lines, turn cards,
 * delivery banners, an unresolvable theme, a rejected batch) calls onFallback once, and the parent shows the RN list
 * for the rest of the mount. Loading and empty states use the RN list's placeholders.
 */
export function ThreadFeedNativeAdapter({
  ref,
  onFallback,
  rnFeed,
  ...props
}: ThreadFeedProps & {
  readonly ref?: Ref<ThreadFeedHandle>;
  readonly onFallback: (reason: string, anchor?: NativeReadingAnchor) => void;
  /** The RN list, shown while the thread loads or has no rows (it owns those placeholders). */
  readonly rnFeed: ReactNode;
}) {
  const gt = useSafeGT();
  const navigation = useNavigation();
  const openLinkedThread = useOpenLinkedThread();
  const openPullRequest = useOpenPullRequest();
  const uniwindTheme = useUniwindTheme();
  const { appearance, mathRenderingEnabled } = useAppearancePreferences();
  const formatMessageTime = useMessageTimeFormatter();
  const workflowOpening = useWorkflowOpening(props.detailRef);
  const guestShare = useThreadGuestShare(props.detailRef);
  const insets = useSafeAreaInsets();
  const keyboardHeight = useKeyboardHeight();
  const [interaction, setInteraction] = useState<Interaction>({
    expandedWorkGroups: {},
    expandedWorkRows: {},
    expandedTurnIds: new Set(),
  });
  const [appendPendingTurn] = useState(createPendingTurnAppender);
  const presented = appendGuestPendingMessages(
    appendPendingTurn(
      useThreadFeedPresentation(props, interaction.expandedTurnIds, interaction.expandedWorkGroups),
      { zen: props.toolCallVisibility === "zen", dispatchingMessageId: props.dispatchingMessageId },
    ),
    guestShare,
  );
  const lookups = useThreadFeedRowLookups(props, presented);
  const markdown = useThreadFeedMarkdown(props, {
    navigation,
    openLinkedThread,
    openPullRequest,
    theme: uniwindTheme,
  });

  const statusRunning = useResolveClassNames("text-adaptive-sky-600-400").color;
  const statusDone = useResolveClassNames("text-adaptive-emerald-600-400").color;
  const statusFailed = useResolveClassNames("text-adaptive-rose-600-400").color;
  const themeResult = useMemo(() => {
    const native = (value: unknown) => (typeof value === "string" ? themeColorToNativeColor(value) : "");
    const variables = Object.fromEntries(
      Object.entries(uniwindTheme).map(([name, value]) => [name, native(value)]),
    );
    return threadFeedThemeFromVariables(
      variables,
      { running: native(statusRunning), done: native(statusDone), failed: native(statusFailed) },
      feedTypographyFromMarkdownSizes(resolveMarkdownFontSizes(appearance.baseFontSize)),
    );
  }, [uniwindTheme, statusRunning, statusDone, statusFailed, appearance.baseFontSize]);

  const unsettledRunId = threadFeedRunIsUnsettled(props.latestRun) ? props.latestRun.runId : null;
  const messages = useMemo(
    () => presented.filter((entry): entry is MessageEntry => entry.type === "message"),
    [presented],
  );
  // Settled turn answers: each carries the turn's footer (copy, fork, time) and maybe the turn's cards.
  const settledAnswers = useMemo(
    () =>
      messages.filter(
        (entry) =>
          entry.message.role === "assistant" &&
          lookups.terminalAssistantMessageIds.has(entry.message.id) &&
          !entry.message.streaming &&
          !(unsettledRunId !== null && entry.message.runId === unsettledRunId),
      ),
    [messages, lookups.terminalAssistantMessageIds, unsettledRunId],
  );
  const remoteThread = decodeRemoteMachineThreadId(props.threadId) !== null;
  const hasTurnCards = useMemo(
    () =>
      settledAnswers.some((entry) => {
        const runId = entry.message.runId;
        if (runId === null) return false;
        return (
          (lookups.turnThreadTargets.get(runId)?.length ?? 0) > 0 ||
          (!remoteThread && (lookups.turnArtifacts.get(runId)?.length ?? 0) > 0)
        );
      }),
    [settledAnswers, lookups.turnThreadTargets, lookups.turnArtifacts, remoteThread],
  );
  const [pendingProblem, setPendingProblem] = useState(false);
  const notePendingProblem = useCallback(() => setPendingProblem(true), []);
  const history = props.historyControls;
  const [canPage] = useState(() =>
    requireOptionalNativeModule<{ historyRevision?: number }>("GoatThreadFeed")?.historyRevision === 1,
  );
  const navigationHeader = useContext(HeaderHeightContext);
  // The project screen reports the overlap left after the automation strip, including zero.
  const automaticHeader = props.usesAutomaticContentInsets && Platform.OS === "ios" ? navigationHeader : null;
  const top = props.contentTopInset ?? automaticHeader ?? insets.top + IOS_NAV_BAR_HEIGHT;
  const [atStart, setAtStart] = useState(false);
  const [controlHeight, setControlHeight] = useState(0);
  const readingAnchor = useRef<NativeReadingAnchor | undefined>(undefined);
  const preparing = useRef(false);
  const paging = history && (history.hasMoreHistory || history.loading || history.error !== null);

  const earlyBlocker =
    props.worktreeSetup || props.worktreeSetupDetails || props.preparingWorktree
      ? "worktree-setup"
      : props.pendingHandoff
        ? "pending-handoff"
        : (props.statusLines?.length ?? 0) > 0
          ? "status-lines"
          : !canPage && paging
            ? "history"
            : !themeResult.ok
              ? "theme"
              : hasTurnCards
                ? "turn-cards"
                : pendingProblem
                  ? "pending-delivery"
                  : null;
  const workflowOpeningMessageId = workflowOpening?.messageId ?? null;
  const contentBlocker = useMemo(
    () =>
      earlyBlocker !== null
        ? null
        : nativeThreadFeedBlocker(presented, { workflowOpeningMessageId }),
    [earlyBlocker, presented, workflowOpeningMessageId],
  );
  const blocker = earlyBlocker ?? contentBlocker;
  useLayoutEffect(() => {
    if (blocker !== null) onFallback(blocker, props.jumpToMessageId ? undefined : readingAnchor.current);
  }, [blocker, onFallback, props.jumpToMessageId]);

  // Live text of streaming replies, kept apart so a token rebuilds one row (the presented rows hold still).
  const [liveTexts, setLiveTexts] = useState<ReadonlyMap<string, string>>(new Map());
  const onLiveText = useCallback((rowId: string, text: string | null) => {
    setLiveTexts((current) => {
      if (text === null ? !current.has(rowId) : current.get(rowId) === text) return current;
      const next = new Map(current);
      if (text === null) next.delete(rowId);
      else next.set(rowId, text);
      return next;
    });
  }, []);
  const forks = useRef(new Map<string, () => void>());
  const [forkableIds, setForkableIds] = useState<ReadonlySet<string>>(new Set());
  const onFork = useCallback((rowId: string, fork: (() => void) | null) => {
    if (fork === null) forks.current.delete(rowId);
    else forks.current.set(rowId, fork);
    setForkableIds((current) => {
      if (current.has(rowId) === (fork !== null)) return current;
      const next = new Set(current);
      if (fork === null) next.delete(rowId);
      else next.add(rowId);
      return next;
    });
  }, []);

  const editableIds = useMemo(() => {
    const ids = new Set<string>();
    if (props.onEditPendingMessage === null) return ids;
    for (const entry of messages) {
      const pending = entry.pendingMessage;
      if (
        pending !== undefined &&
        entry.acknowledged !== true &&
        pending.creation === undefined &&
        pending.messageId !== props.dispatchingMessageId
      ) {
        ids.add(entry.message.id);
      }
    }
    return ids;
  }, [messages, props.onEditPendingMessage, props.dispatchingMessageId]);

  const baseRows = useMemo<Array<FeedRow>>(
    () =>
      mapThreadFeedRows(presented, {
        // The RN thinking row's own fallback label (thread-work-log ThreadThinkingRow).
        labels: { thinking: gt("Thinking"), changedFiles: (count) => gt("{count} files", { count }) },
        expandedWorkRows: interaction.expandedWorkRows,
        footers: {
          formatTime: formatMessageTime,
          terminalAssistantIds: lookups.terminalAssistantMessageIds,
          failedRunIds: lookups.failedRunIds,
          turnCopyTextByTerminalId: lookups.turnCopyTextByTerminalId,
          unsettledRunId,
          forkableIds,
          editableIds,
          statusBadge: (message, showMeta) => {
            const raw = assistantReplyStatusBadge(message.projectedItem, showMeta);
            return raw ? localizeThreadStatus(raw, gt) : null;
          },
          // The RN buttons' accessibility labels.
          labels: {
            copy: gt("Copy message"),
            read: gt("Read", { $context: "Open response reader" }),
            edit: gt("Edit pending message"),
            fork: gt("Fork from this response"),
            pending: gt("Pending"),
          },
        },
      }),
    [
      presented,
      interaction.expandedWorkRows,
      gt,
      formatMessageTime,
      lookups.terminalAssistantMessageIds,
      lookups.failedRunIds,
      lookups.turnCopyTextByTerminalId,
      unsettledRunId,
      forkableIds,
      editableIds,
    ],
  );
  const rows = useMemo(() => overlayLiveTexts(baseRows, liveTexts), [baseRows, liveTexts]);
  const toggles = useMemo(() => toggleTargets(presented), [presented]);
  const activitiesById = useMemo(() => {
    const map = new Map<string, ThreadFeedActivity>();
    for (const entry of presented) {
      if (entry.type === "activity-group") for (const activity of entry.activities) map.set(activity.id, activity);
    }
    return map;
  }, [presented]);
  const entriesById = useMemo(() => new Map(presented.map((entry) => [entry.id, entry])), [presented]);
  const showNative = blocker === null && props.contentPresentation.kind === "ready" && rows.length > 0;

  const view = useRef<GoatThreadFeedHandle>(null);
  const senderRef = useRef<NativeFeedSender | null>(null);
  const [heldIds, setHeldIds] = useState<ReadonlySet<string>>(() => new Set());
  const heldIdsRef = useRef(heldIds);
  // Keep the old inset until the last prepend reaches native. Removing it in
  // the React commit would clamp UIKit to the old first row before the batch.
  const awaitingPage = controlHeight > 0 && rows[0] !== undefined && !heldIds.has(rows[0].id);
  const reserveControl = paging || awaitingPage;
  const refresh = reserveControl ? null : props.pullRefresh;
  // One sender per mounted native view: a remount starts again from revision 0 with a resetWindow.
  useEffect(() => {
    if (!showNative) return;
    const sender = createNativeFeedSender({
      apply: (batch) => {
        const current = view.current;
        return current === null
          ? Promise.reject(new Error("GoatThreadFeed is not mounted"))
          : current.applyRowBatch(batch);
      },
      onFallback,
      onAccepted: (held, idsChanged) => {
        if (idsChanged === false) return;
        const current = heldIdsRef.current;
        if (current.size === held.length && held.every((row) => current.has(row.id))) return;
        const next = new Set(held.map((row) => row.id));
        heldIdsRef.current = next;
        setHeldIds(next);
      },
    });
    senderRef.current = sender;
    return () => {
      sender.dispose();
      senderRef.current = null;
    };
  }, [showNative, onFallback]);
  useEffect(() => {
    if (showNative) senderRef.current?.submit(rows);
  }, [showNative, rows]);

  const atEnd = useRef(true);
  const requestEarlier = (manual: boolean) => {
    const current = view.current;
    if (!current || preparing.current || !history?.hasMoreHistory || history.loading || history.cursor === null ||
        (!manual && history.error !== null) || props.jumpToMessageId) return;
    preparing.current = true;
    void current.prepareForHistory().then(
      (held) => {
        preparing.current = false;
        if (current !== view.current || !held) return;
        readingAnchor.current = held;
        history.onLoadEarlier();
      },
      () => {
        preparing.current = false;
        if (current === view.current) onFallback("history-anchor", readingAnchor.current);
      },
    );
  };
  const { listRef } = props;
  useLayoutEffect(() => {
    if (!showNative) return;
    return attachNativeListHandle(listRef, view, atEnd);
  }, [showNative, listRef]);

  useImperativeHandle(ref, () => ({ resetEndFollow: () => void view.current?.scrollToBottom(true) }), []);

  // Opening at a message: unfold the run hiding it, then bring it into view once the native feed holds it.
  const { jumpToMessageId, onJumpedToMessage } = props;
  const jumpRunId = jumpToMessageId ? messageFoldRunId(props.feed, jumpToMessageId, presented) : null;
  if (jumpRunId && !interaction.expandedTurnIds.has(jumpRunId)) {
    setInteraction((current) => ({ ...current, expandedTurnIds: new Set(current.expandedTurnIds).add(jumpRunId) }));
  }
  useEffect(() => {
    if (!showNative || !jumpToMessageId || !heldIds.has(jumpToMessageId)) return;
    let cancelled = false;
    void view.current?.scrollToRow(jumpToMessageId, "center", false).then((found) => {
      if (!cancelled && found) onJumpedToMessage?.();
    });
    return () => {
      cancelled = true;
    };
  }, [showNative, jumpToMessageId, onJumpedToMessage, heldIds]);

  const [reader, setReader] = useState<{
    readonly environmentId: ThreadFeedProps["environmentId"];
    readonly threadId: ThreadFeedProps["threadId"];
    readonly text: string;
  } | null>(null);
  const sameThread = reader?.threadId === props.threadId && reader.environmentId === props.environmentId;
  if (reader && !sameThread) setReader(null);
  const [width, setWidth] = useState(0);
  const horizontalPadding = props.layoutVariant === "split" ? 20 : 16;
  const sideLeft = props.contentSideInsets?.left ?? 0;
  const sideRight = props.contentSideInsets?.right ?? 0;
  const centered = deriveCenteredContentHorizontalPadding({
    viewportWidth: Math.max(0, width - sideLeft - sideRight),
    maxContentWidth: props.contentMaxWidth ?? null,
    minimumPadding: horizontalPadding,
  });

  if (blocker !== null) return null;
  if (!showNative || !themeResult.ok) return rnFeed;

  const onToggleRow: Handler<"onToggleRow"> = ({ nativeEvent }) => {
    const target = toggles.get(nativeEvent.rowId);
    if (target === undefined) return;
    const expanded = !nativeEvent.collapsed;
    if (target.type === "row" && expanded) {
      const activity = activitiesById.get(target.rowId);
      if (activity !== undefined && !activityExpandsNatively(activity)) {
        onFallback("tool-detail");
        return;
      }
    }
    setInteraction((current) => {
      if (target.type === "row") {
        return { ...current, expandedWorkRows: { ...current.expandedWorkRows, [target.rowId]: expanded } };
      }
      if (target.type === "group") {
        return {
          ...current,
          expandedWorkGroups: { ...current.expandedWorkGroups, [target.groupId]: expanded },
        };
      }
      const turns = new Set(current.expandedTurnIds);
      if (expanded) turns.add(target.runId);
      else turns.delete(target.runId);
      return { ...current, expandedTurnIds: turns };
    });
  };
  const onOpenTurnDiff: Handler<"onOpenTurnDiff"> = ({ nativeEvent }) => {
    const checkpoint = checkpointFor(presented, nativeEvent.turnId);
    if (checkpoint === null) return;
    setReviewSelectedSectionId(
      scopedThreadKey(props.environmentId, props.threadId),
      getReviewSectionIdForCheckpoint(checkpoint),
    );
    navigation.navigate("ThreadReview", { environmentId: props.environmentId, threadId: props.threadId });
  };
  const onRowAction: Handler<"onRowAction"> = ({ nativeEvent }) => {
    const entry = entriesById.get(nativeEvent.rowId);
    if (entry?.type !== "message") return;
    const message = entry.message;
    switch (nativeEvent.actionId) {
      case FOOTER_ACTIONS.copy: {
        const text =
          message.role === "assistant"
            ? (lookups.turnCopyTextByTerminalId?.get(message.id) ?? renderAssistantCitationsAsText(message.text))
            : message.text;
        copyTextWithHaptic(text, { target: "thread-message", feedback: "selection" });
        return;
      }
      case FOOTER_ACTIONS.read: {
        // A native tap may arrive after the run has resumed or the row was replaced.
        if (!settledAnswers.includes(entry)) return;
        const text = lookups.turnCopyTextByTerminalId.get(message.id) ?? renderAssistantCitationsAsText(message.text);
        if (canReadResponse(message, lookups.failedRunIds, text)) {
          setReader({ environmentId: props.environmentId, threadId: props.threadId, text });
        }
        return;
      }
      case FOOTER_ACTIONS.edit:
        if (entry.pendingMessage && props.onEditPendingMessage) props.onEditPendingMessage(entry.pendingMessage);
        return;
      case FOOTER_ACTIONS.fork:
        forks.current.get(message.id)?.();
        return;
      default:
        return;
    }
  };
  const openLink = (href: string) => markdown.markdownLinkHandlers.onLinkPress(href);

  return (
    <PresentationSource identifier={markdown.fileShareSourceIdentifier} style={{ flex: 1 }}>
      <View
        className="flex-1"
        onLayout={(event: LayoutChangeEvent) => setWidth(event.nativeEvent.layout.width)}
      >
        {messages.map((entry) =>
          entry.message.role === "assistant" && entry.message.streaming ? (
            <LiveTextProbe
              key={"live:" + entry.id}
              rowId={entry.id}
              detailRef={props.detailRef}
              projectedItem={entry.message.projectedItem}
              onText={onLiveText}
            />
          ) : null,
        )}
        {settledAnswers.map((entry) =>
          entry.message.projectedItem ? (
            <ForkProbe
              key={"fork:" + entry.id}
              rowId={entry.message.id}
              environmentId={props.environmentId}
              projectedItem={entry.message.projectedItem}
              sourceTitle={props.threadTitle}
              onFork={onFork}
            />
          ) : null,
        )}
        {messages.map((entry) =>
          entry.pendingMessage !== undefined && entry.acknowledged !== true ? (
            <PendingProbe
              key={"pending:" + entry.id}
              messageId={entry.pendingMessage.messageId}
              onProblem={notePendingProblem}
            />
          ) : null,
        )}
        <GoatThreadFeedView
          ref={view}
          style={{ flex: 1 }}
          theme={{ ...themeResult.theme, mathRenderingEnabled }}
          contentInsetTop={top + (reserveControl ? controlHeight : 0)}
          {...(canPage ? {
            historyMode: paging ? "earlier" : refresh ? (refresh.refreshing ? "refreshing" : "refresh") : "none",
            onHistoryEdge: ({ nativeEvent }) => {
              setAtStart(nativeEvent.atStart);
              if (readingAnchor.current) {
                readingAnchor.current = { rowId: nativeEvent.rowId, top: nativeEvent.top };
              }
              if (nativeEvent.action === "earlier") void requestEarlier(false);
              if (nativeEvent.action === "refresh" && refresh && !refresh.refreshing) refresh.onRefresh();
            },
          } : {})}
          contentInsetBottom={
            (props.contentBottomInset ?? 18) + Math.max(0, keyboardHeight - props.keyboardOffset)
          }
          contentPaddingLeft={centered + sideLeft}
          contentPaddingRight={centered + sideRight}
          keyboardDismissMode="none"
          keyboardLiftMode={props.sendingWithKeyboard ? "persistent" : "whenAtEnd"}
          onToggleRow={onToggleRow}
          onOpenTurnDiff={onOpenTurnDiff}
          onRowAction={onRowAction}
          onOpenFileLink={({ nativeEvent }) => openLink(nativeEvent.path)}
          onOpenLink={({ nativeEvent }) => openLink(nativeEvent.url)}
          onOpenThread={({ nativeEvent }) => openLink("goat-thread://v1/" + nativeEvent.threadId)}
          onCopyCode={({ nativeEvent }) =>
            copyTextWithHaptic(nativeEvent.code, { target: "thread-code-block", feedback: "selection" })
          }
          onScrollPositionChange={({ nativeEvent }) => {
            atEnd.current = nativeEvent.nearBottom;
            if (nativeEvent.pinned) readingAnchor.current = undefined;
            props.onEndFollowEnabledChange?.(nativeEvent.pinned);
          }}
        />
        {paging && history ? (
          <View
            style={{ position: "absolute", top, left: sideLeft, right: sideRight, opacity: atStart ? 1 : 0 }}
            onLayout={(event: LayoutChangeEvent) => {
              const height = event.nativeEvent.layout.height;
              if (height > 0) setControlHeight(height);
            }}
            pointerEvents={atStart ? "box-none" : "none"}
            accessibilityElementsHidden={!atStart}
            importantForAccessibility={atStart ? "auto" : "no-hide-descendants"}
          >
            <ThreadFeedLoadEarlierControl {...history} onLoadEarlier={() => void requestEarlier(true)} />
          </View>
        ) : null}
        {Platform.OS === "android" && refresh?.refreshing ? (
          <View pointerEvents="none" style={{ position: "absolute", top, alignSelf: "center" }}>
            <AppActivityIndicator size="small" colorClassName="accent-icon-muted" />
          </View>
        ) : null}
        <VideoPreviewModal source={markdown.expandedVideo} onRequestClose={markdown.closeVideoPreview} />
        {sameThread ? <AssistantReader {...reader} onClose={() => setReader(null)} /> : null}
        <FilePreviewModal source={markdown.expandedFile} onRequestClose={markdown.closeFilePreview} />
      </View>
    </PresentationSource>
  );
}
