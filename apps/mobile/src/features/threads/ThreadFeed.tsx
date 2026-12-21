import { useSafeGT } from "../../i18n/safeGT";
import { useSetupDetails } from "./use-setup-details";
import { ThreadStatusLine } from "./thread-status-line";
import { createPendingTurnAppender } from "./pending-turn-feed";
import { feedHasLanded, feedHeaderHidden, resolveThreadFeedItemType } from "./thread-feed-landing";
import { watchFeedSettle } from "./thread-feed-steady-reveal";
import { useThreadFeedHistoryAndEndPin } from "./useThreadFeedHistoryAndEndPin";
import { initialFeedViewportWidth } from "./thread-feed-initial-width";
import { useOpenPullRequest } from "../../native/useOpenPullRequest";
import { useWorkspaceSettledContentWidth } from "../layout/workspace-content-width";
import { ThreadHandoffDivider } from "./thread-handoff-row";
import { useThreadGuestShare } from "./ThreadGuestShareBar";
import {
  WorktreePreparingHeader,
  WorktreeSetupCard,
  WorktreeSetupDetails,
  WorktreeSetupDetailsLink,
} from "./worktree-setup-card";
import { KeyboardAwareLegendList } from "@legendapp/list/keyboard";
import type { LegendListRef } from "@legendapp/list/react-native";
import { noteCacheWriteScrollActivity } from "@goat2/client-runtime/platform";
import type { ThreadCheckpointSummary } from "@goat2/client-runtime/state/thread-checkpoints";
import type { MessageId } from "@goat2/contracts";
import { CHAT_LIST_ANCHOR_OFFSET, resolveChatListAnchoredEndSpace } from "@goat2/client/chat-list";
import { HeaderHeightContext } from "@react-navigation/elements";
import { useNavigation } from "@react-navigation/native";
import { useNativeWorkspaceColumnsSupported } from "../../native/NativeWorkspaceColumns";
import { goatThreadFeedLinked } from "../../native/goatThreadFeedLinked";
import { useDeviceType } from "../../native/native-layout-metrics";
import { isDuoDevice } from "../../lib/device-type";
import {
  memo,
  useCallback,
  useContext,
  useEffect,
  useEffectEvent,
  useImperativeHandle,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type ComponentRef,
  type Ref,
} from "react";
import {
  Platform,
  type LayoutChangeEvent,
  StyleSheet,
  useWindowDimensions,
  View,
} from "react-native";
import { useReduceMotionEnabled } from "../../lib/appState";
import { FilePreviewModal } from "../../components/FilePreviewModal";
import { PresentationSource } from "../../components/ui/NativePresentation";
import { useSafeAreaInsets } from "react-native-safe-area-context";
import { useUniwindTheme } from "../../lib/useUniwindTheme";
import { IOS_NAV_BAR_HEIGHT } from "../../lib/layoutMetrics";
import { scopedThreadKey } from "../../lib/scopedEntities";
import {
  conversationStartLoaded,
  ThreadFeedLoadEarlierControl,
} from "./ThreadFeedLoadEarlierControl";
import { ThreadFeedPlaceholder } from "./ThreadFeedPlaceholder";
import { VideoPreviewModal } from "../../components/VideoPreviewModal";
import { getReviewSectionIdForCheckpoint } from "../review/reviewModel";
import { setReviewSelectedSectionId } from "../review/reviewState";
import { useAndroidControlSizing } from "../../components/ui/useAndroidControlSizing";
import { useReviewCommentColors } from "../review/ReviewCommentCard";
import {
  deriveCenteredContentHorizontalPadding,
  deriveThreadFeedInitialContentInset,
  deriveThreadWorkLogSizing,
} from "../../lib/layout";
import { useAppearancePreferences } from "../settings/appearance/AppearancePreferencesProvider";
import {
  threadFeedRunIsUnsettled,
  messageFoldRunId,
} from "../../lib/threadActivity";
import { canRetryThreadContentPresentation } from "./threadContentPresentation";
import {
  resolveThreadFeedLiveFollow,
  type ThreadFeedLiveFollowEvent,
  type ThreadWorkGroupScrollPosition,
} from "./thread-feed-live-follow";
import {
  appendGuestPendingMessages,
  type ThreadFeedRow,
} from "./pending-thread-feed";
import { hasActiveStreamingFeedRow, useStreamingSettlingGuard } from "./threadStreamingPerf";
import { quantizeMobileWidgetVisibilityBucket } from "./widgetWebViewLru";
import { useWorkflowOpening } from "./thread-workflow-opening";
import { useOpenLinkedThread } from "./useOpenLinkedThread";
import { useMessageTimeFormatter } from "./useMessageTimeFormatter";
import { ASSISTANT_ROW_HORIZONTAL_PADDING, FEED_PADDING_TOP } from "./thread-feed/constants";
import type {
  FeedEntryRenderProps,
  ThreadFeedHandle,
  ThreadFeedInteractionState,
  ThreadFeedProps,
} from "./thread-feed/types";
import {
  THREAD_MEDIA_VIEWABILITY_CONFIG,
  ThreadFeedScrollView,
} from "./thread-feed/ThreadFeedScrollView";
import type { DisclosureLayout } from "./thread-feed/DisclosureRow";
import { useThreadFeedMarkdown } from "./thread-feed/useThreadFeedMarkdown";
import { useThreadFeedReflow } from "./thread-feed/useThreadFeedReflow";
import { resolveThreadFeedRowFixedSize } from "./thread-feed/threadFeedRowFixedSize";
import { useThreadFeedListData } from "./thread-feed/useThreadFeedListData";
import { useThreadFeedPresentation } from "./thread-feed/useThreadFeedPresentation";
import { ThreadFeedNativeAdapter, nativeLandingIndex, type NativeReadingAnchor } from "./ThreadFeedNativeAdapter";
import { deriveThreadFeedSetupRows } from "./thread-feed/threadFeedSetupRows";
import { useThreadFeedScrollSession } from "./thread-feed/useThreadFeedScrollSession";
import { useThreadFeedDisclosureMotion } from "./thread-feed/useThreadFeedDisclosureMotion";
import { useThreadFeedRowLookups } from "./thread-feed/useThreadFeedRowLookups";
import { renderThreadFeedRow } from "./thread-feed/renderThreadFeedRow";
import { useThreadFeedSettleAnchor } from "./thread-feed/useThreadFeedSettleAnchor";
import { useThreadFeedRowActions } from "./thread-feed/useThreadFeedRowActions";

export type { ThreadFeedHistoryControls } from "./ThreadFeedLoadEarlierControl";
export type { ThreadFeedHandle, ThreadFeedProps } from "./thread-feed/types";
export {
  deriveIsolatedFeedRowProps,
  deriveMobileTurnCopyTextByTerminalId,
  IsolatedFeedEntry,
} from "./thread-feed/IsolatedFeedEntry";
export { quantizeMobileWidgetVisibilityBucket };

/**
 * Use the linked native feed until it encounters a window it cannot draw. The RN list
 * takes over at the reading anchor for the rest of this mount.
 */
export const ThreadFeed = memo(function ThreadFeed(
  props: ThreadFeedProps & { readonly ref?: Ref<ThreadFeedHandle> },
) {
  const [nativeFallback, setNativeFallback] = useState<NativeReadingAnchor | true | null>(null);
  const fallBack = useCallback((_reason: string, held?: NativeReadingAnchor) => setNativeFallback(held ?? true), []);
  if (!nativeFallback && goatThreadFeedLinked()) {
    return <ThreadFeedNativeAdapter {...props} onFallback={fallBack} rnFeed={<ThreadFeedRn {...props} />} />;
  }
  return <ThreadFeedRn {...props} nativeAnchor={nativeFallback === true ? null : nativeFallback} />;
});

const ThreadFeedRn = memo(function ThreadFeedRn({
  ref,
  nativeAnchor,
  ...props
}: ThreadFeedProps & { readonly ref?: Ref<ThreadFeedHandle>; readonly nativeAnchor?: NativeReadingAnchor | null }) {
  const formatMessageTime = useMessageTimeFormatter();
  const { listRef, onEndFollowEnabledChange, onHeaderMaterialVisibilityChange } = props;
  const workflowOpening = useWorkflowOpening(props.detailRef);
  const gt = useSafeGT();
  const guestShare = useThreadGuestShare(props.detailRef);
  const deviceType = useDeviceType();
  const duoColumns = useNativeWorkspaceColumnsSupported() && isDuoDevice(deviceType);
  const openPullRequest = useOpenPullRequest();
  const navigation = useNavigation();
  const openLinkedThread = useOpenLinkedThread();
  const onOpenTurnDiff = useCallback(
    (checkpoint: ThreadCheckpointSummary) => {
      setReviewSelectedSectionId(
        scopedThreadKey(props.environmentId, props.threadId),
        getReviewSectionIdForCheckpoint(checkpoint),
      );
      navigation.navigate("ThreadReview", {
        environmentId: props.environmentId,
        threadId: props.threadId,
      });
    },
    [navigation, props.environmentId, props.threadId],
  );
  const { themeAppearance } = useAppearancePreferences();
  const copyFeedbackTimeoutRef = useRef<ReturnType<typeof setTimeout> | null>(null);
  const userScrollSettleTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);
  const headerMaterialVisibleRef = useRef(false);
  const { width: windowWidth, fontScale } = useWindowDimensions();
  const { appearance } = useAppearancePreferences();
  const workRowSizing = useMemo(
    () =>
      deriveThreadWorkLogSizing({
        baseFontSize: appearance.baseFontSize,
        fontScale,
      }),
    [appearance.baseFontSize, fontScale],
  );
  const settledPaneWidth = useWorkspaceSettledContentWidth();
  const [measuredViewportWidth, setViewportWidth] = useState(() =>
    initialFeedViewportWidth(props.layoutVariant === "split", settledPaneWidth, windowWidth),
  );
  const viewportWidth =
    settledPaneWidth !== null ? Math.round(settledPaneWidth) : measuredViewportWidth;
  const [viewportHeight, setViewportHeight] = useState(0);
  const [disclosureToggleSettling, setDisclosureToggleSettling] = useState(false);
  const [disclosureLayout, setDisclosureLayout] = useState<DisclosureLayout | null>(null);
  const reduceMotion = useReduceMotionEnabled();
  const headerEndRef = useRef<ComponentRef<typeof View>>(null);
  const lastFeedId = props.feed.at(-1)?.id;
  const [disclosureGap, setDisclosureGap] = useState<{
    space: number;
    tail: typeof lastFeedId;
  } | null>(null);
  const disclosureTopSpace = disclosureGap?.tail === lastFeedId ? (disclosureGap?.space ?? 0) : 0;
  // LegendList's geometric follow threshold can reclaim users reading history when streamed rows grow.
  const [endFollowEnabled, setEndFollowEnabled] = useState(!nativeAnchor);
  const endFollowEnabledRef = useRef(!nativeAnchor);
  // A return landing lets go of the sent message's anchor, which otherwise holds the end until
  // every row below it is measured; the next send anchors its own message again.
  const [releasedAnchorId, setReleasedAnchorId] = useState<MessageId | null>(null);
  const anchorMessageId =
    props.anchorMessageId !== null && props.anchorMessageId === releasedAnchorId
      ? null
      : props.anchorMessageId;
  // Only user scrolls from drag through momentum break follow; ignore MVCP and programmatic adjustments.
  const userScrollSessionRef = useRef(false);
  const setEndFollow = (enabled: boolean) => {
    if (endFollowEnabledRef.current === enabled) {
      return;
    }
    endFollowEnabledRef.current = enabled;
    setEndFollowEnabled(enabled);
    onEndFollowEnabledChange?.(enabled);
  };
  const transitionEndFollow = (event: ThreadFeedLiveFollowEvent) => {
    setEndFollow(resolveThreadFeedLiveFollow(endFollowEnabledRef.current, event));
  };
  const [interactionState, setInteractionState] = useState<ThreadFeedInteractionState>({
    copiedRowId: null,
    expandedWorkGroups: {},
    expandedWorkRows: {},
    expandedTurnIds: new Set(),
  });
  const { copiedRowId, expandedWorkGroups, expandedWorkRows, expandedTurnIds } = interactionState;
  const horizontalPadding = props.layoutVariant === "split" ? 20 : 16;
  const contentLeftInset = props.contentSideInsets?.left ?? 0;
  const contentRightInset = props.contentSideInsets?.right ?? 0;
  const usableViewportWidth = Math.max(0, viewportWidth - contentLeftInset - contentRightInset);
  const contentHorizontalPadding = deriveCenteredContentHorizontalPadding({
    viewportWidth: usableViewportWidth,
    maxContentWidth: props.contentMaxWidth ?? null,
    minimumPadding: horizontalPadding,
  });
  const contentWidth = Math.max(0, usableViewportWidth - contentHorizontalPadding * 2);
  const userBubbleMaxWidth = contentWidth * 0.85;
  const markdownContentWidth = Math.max(0, contentWidth - ASSISTANT_ROW_HORIZONTAL_PADDING * 2);
  const reviewCommentBubbleWidth = Math.min(Math.max(280, contentWidth * 0.85), contentWidth);
  const insets = useSafeAreaInsets();
  const topContentInset = props.contentTopInset ?? insets.top + IOS_NAV_BAR_HEIGHT;
  const bottomContentInset = props.contentBottomInset ?? 18;
  const usesNativeAutomaticInsets =
    props.usesAutomaticContentInsets === true && Platform.OS === "ios";
  const initialContentInset = deriveThreadFeedInitialContentInset({
    platform: Platform.OS,
    usesNativeAutomaticInsets,
    bottomContentInset,
  });
  // LegendList cannot see UIKit's adjustedContentInset; include header height in anchor offsets.
  const navigationHeaderHeight = useContext(HeaderHeightContext);
  const anchorTopInset = usesNativeAutomaticInsets
    ? (props.contentTopInset ?? navigationHeaderHeight ?? topContentInset)
    : topContentInset;

  const theme = useUniwindTheme();
  const iconSubtleColor = theme["--color-icon-subtle"];
  const { buttonSize: androidButtonSize, smallIconSize: androidIconSize } =
    useAndroidControlSizing();
  const replyActionSize = useMemo(
    () =>
      Platform.OS === "android"
        ? { button: androidButtonSize, icon: androidIconSize }
        : { button: 28, icon: 13 },
    [androidButtonSize, androidIconSize],
  );
  const screenColor = theme["--color-screen"];
  const userBubbleColor = theme["--color-user-bubble"];
  const {
    onInlinePlaybackStart,
    expandedFile,
    expandedVideo,
    closeFilePreview,
    closeVideoPreview,
    fileShareSourceIdentifier,
    resolveImageSource,
    markdownLinkHandlers,
    markdownStyles,
    renderMarkdownImage,
    renderViewedImage,
    renderReasoning,
    onPressPreview,
  } = useThreadFeedMarkdown(props, { navigation, openLinkedThread, openPullRequest, theme });
  const reviewCommentColors = useReviewCommentColors();
  const setupDetails = useSetupDetails(scopedThreadKey(props.environmentId, props.threadId));
  const reportHeaderMaterialVisibility = (visible: boolean) => {
    if (headerMaterialVisibleRef.current === visible) {
      return;
    }
    headerMaterialVisibleRef.current = visible;
    onHeaderMaterialVisibilityChange?.(visible);
  };
  const feedThreadKey = scopedThreadKey(props.environmentId, props.threadId);
  const [workGroupScrollPositions] = useState(
    () => new Map<string, ThreadWorkGroupScrollPosition>(),
  );
  const clearUserScrollSettle = () => {
    if (userScrollSettleTimerRef.current !== null) {
      clearTimeout(userScrollSettleTimerRef.current);
      userScrollSettleTimerRef.current = null;
    }
  };

  // Opening at a message: once the filled list has loaded, the render that sees
  // the jump unfolds a run hiding the message and stops following the end, so
  // the committed list holds the target row with end maintenance off.
  const [loadedListKey, setLoadedListKey] = useState<string | null>(null);
  const [landedListKey, setLandedListKey] = useState<string | null>(null);
  const landingFallback = useRef<{
    key: string;
    timer: ReturnType<typeof setTimeout>;
    stopSettle: (() => void) | null;
  } | null>(null);
  const { jumpToMessageId } = props;
  const jumpReady = !!jumpToMessageId && loadedListKey === `${feedThreadKey}:filled`;
  const [appendPendingTurn] = useState(createPendingTurnAppender);
  const presentedFeed = appendGuestPendingMessages(
    appendPendingTurn(useThreadFeedPresentation(props, expandedTurnIds, expandedWorkGroups), {
      zen: props.toolCallVisibility === "zen",
      dispatchingMessageId: props.dispatchingMessageId,
    }),
    guestShare,
  );
  const [nativeLanding] = useState(() => {
    if (!nativeAnchor) return undefined;
    const index = nativeLandingIndex(presentedFeed, nativeAnchor.rowId);
    return index < 0 ? undefined : { index, viewOffset: nativeAnchor.top };
  });
  const hasStreamingRow = hasActiveStreamingFeedRow(presentedFeed);
  const streamSettlingGuard = useStreamingSettlingGuard(hasStreamingRow);
  const rawUnsettledTurnId = threadFeedRunIsUnsettled(props.latestRun)
    ? props.latestRun.runId
    : null;
  const unsettledTurnId =
    rawUnsettledTurnId ??
    (streamSettlingGuard.isSettling ? (props.latestRun?.runId ?? null) : null);
  const { stableDetailRef, canEditPending, listAppearanceData, listExtraData } =
    useThreadFeedListData(props, {
      setupDetails,
      formatMessageTime,
      disclosureLayout,
      duoColumns,
      reduceMotion,
      workRowSizing,
      iconSubtleColor,
      markdownStyles,
      resolveImageSource,
      reviewCommentColors,
      themeAppearance,
      userBubbleColor,
      viewportWidth,
      contentWidth,
      workflowOpening,
      unsettledTurnId,
      copiedRowId,
      expandedWorkRows,
    });
  const jumpRunId =
    jumpReady &&
    !presentedFeed.some((entry) => entry.type === "message" && entry.id === jumpToMessageId)
      ? messageFoldRunId(props.feed, jumpToMessageId, presentedFeed)
      : null;
  if (jumpRunId && !expandedTurnIds.has(jumpRunId)) {
    setInteractionState((current) => ({
      ...current,
      expandedTurnIds: new Set(current.expandedTurnIds).add(jumpRunId),
    }));
  }
  const { setupPresentation, finishedSetupDetails, setupAnchorIndex, setupFoldRowId } =
    deriveThreadFeedSetupRows(props, presentedFeed);
  // The empty↔filled key below remounts the list and resets its imperative
  // content-inset override. Seed each fresh instance as it attaches with the
  // current overlay height before the scroll integration's next reaction;
  // on Android the declarative contentInset floor covers this same window.
  const listMountKey = `${feedThreadKey}:${presentedFeed.some((entry) => entry.type !== "thinking") ? "filled" : "empty"}`;
  // The list whose rows were already on the phone (cached or prepared) when this feed first
  // rendered. A list that filled in while shown, or emptied and filled again, is an uncached load
  // and keeps the timed fallbacks.
  const [residentListKey, setResidentListKey] = useState(() =>
    listMountKey.endsWith(":filled") ? listMountKey : null,
  );
  if (residentListKey !== null && residentListKey !== listMountKey) setResidentListKey(null);
  // The last offset the native scroll view reported for the mounted list.
  const nativeScrollRef = useRef<{ key: string; offset: number } | null>(null);
  const {
    loadedListKeyRef,
    listHeaderSizeRef,
    reflowAnchorsSizeChanges,
    reflowFollowsEnd,
    reflowSettleTimerRef,
    cancelReflow,
    beginReflow,
    holdReflowAnchor,
  } = useThreadFeedReflow({
    listRef,
    userScrollSessionRef,
    endFollowEnabledRef,
    listMountKey,
    anchorTopInset,
  });
  const settling = feedHeaderHidden(presentedFeed.length > 0, landedListKey === listMountKey);
  const clearLandingFallback = () => {
    if (landingFallback.current === null) return;
    clearTimeout(landingFallback.current.timer);
    landingFallback.current.stopSettle?.();
    landingFallback.current = null;
  };
  // oxlint-disable-next-line goat/react-effect-budget -- A remounted list must cancel its pending reveal fallback and bound how long a large feed stays hidden waiting for onLoad.
  useEffect(() => {
    const mountRevealTimer = listMountKey.endsWith(":filled")
      ? setTimeout(() => setLandedListKey(listMountKey), 650)
      : null;
    return () => {
      if (mountRevealTimer !== null) clearTimeout(mountRevealTimer);
      if (landingFallback.current?.key === listMountKey) clearLandingFallback();
    };
  }, [listMountKey]);
  const { contentInsetEndAdjustment } = props;
  const attachList = (list: LegendListRef | null) => {
    listRef.current = list;
    const bottom = contentInsetEndAdjustment.get();
    if (list && bottom > 0) list.reportContentInset({ bottom });
  };
  const jumpIndex = jumpReady
    ? presentedFeed.findIndex((entry) => entry.type === "message" && entry.id === jumpToMessageId)
    : null;
  const followsEnd = endFollowEnabled && !jumpReady;
  const landedListKeyRef = useRef<string | null>(landedListKey);
  // oxlint-disable-next-line goat/react-effect-budget -- mirrors landedListKey into a ref so scroll skips duplicate getState/setState
  useEffect(() => { landedListKeyRef.current = landedListKey; }, [landedListKey]);
  const reportLanding = (loaded: boolean) => {
    if (landedListKeyRef.current === listMountKey) return;
    const state = listRef.current?.getState();
    if (
      state &&
      feedHasLanded({
        loaded,
        measured: state.contentLength > 0 && state.scrollLength > 0,
        distanceFromEnd: Math.max(0, state.contentLength - state.scrollLength - state.scroll),
        followsEnd,
        jumping: !!jumpToMessageId,
      })
    ) {
      landedListKeyRef.current = listMountKey;
      setLandedListKey(listMountKey);
      clearLandingFallback();
    }
  };
  const historyAndEndPin = useThreadFeedHistoryAndEndPin({
    listRef,
    loadedListKeyRef,
    userScrollSessionRef,
    listMountKey,
    feedThreadKey,
    feedLength: props.feed.length,
    anchorTopInset,
    settling,
    followsEnd,
    jumpReady,
    disclosureToggleSettling,
    historyControls: props.historyControls,
    reportHeaderMaterialVisibility,
    reportLanding,
    transitionEndFollow,
  });
  const {
    returnFollowsEnd,
    returnHoldTimerRef,
    holdReturnEnd,
    releaseReturnHold,
    returnLanding,
    handleScrollBeginDrag,
    handleScrollEndDrag,
    handleMomentumScrollBegin,
    handleMomentumScrollEnd,
  } = useThreadFeedScrollSession(props, {
    listRef,
    userScrollSessionRef,
    userScrollSettleTimerRef,
    clearUserScrollSettle,
    historyAndEndPin,
    transitionEndFollow,
    cancelReflow,
    setDisclosureGap,
    setReleasedAnchorId,
    setLandedListKey,
    listMountKey,
    jumpToMessageId,
  });
  // ThreadDetailScreen remounts the feed per thread, so only a send resets following.
  useImperativeHandle(ref, () => ({
    resetEndFollow: () => {
      clearUserScrollSettle();
      returnLanding.cancel();
      releaseReturnHold();
      historyAndEndPin.onEndFollowReset();
      userScrollSessionRef.current = false;
      setDisclosureGap(null);
      cancelReflow();
      transitionEndFollow({ type: "reset" });
    },
  }));
  const landJump = useEffectEvent((index: number) => {
    returnLanding.cancel();
    releaseReturnHold();
    if (index !== -1) {
      historyAndEndPin.onEndFollowDisabled();
      setEndFollow(false);
      void listRef.current?.scrollToIndex({ index, viewPosition: 0.2, animated: false });
    }
    props.onJumpedToMessage?.();
  });
  // Z: a native list scroll after the commit that rendered its target row. The
  // row is often already measured, so no LegendList callback fires for that
  // commit, and setEndFollow notifies the parent, so it can't run during render.
  useEffect(() => {
    if (jumpIndex !== null) landJump(jumpIndex);
    // oxlint-disable-next-line react/exhaustive-effect-dependencies -- Jumping to a different message whose row index is unchanged must still land the jump.
  }, [jumpToMessageId, jumpIndex]);

  const handleViewportLayout = (event: LayoutChangeEvent) => {
    const nextWidth = Math.round(event.nativeEvent.layout.width);
    const nextHeight = Math.round(event.nativeEvent.layout.height);
    // A native resize re-wraps the rows before JS hears of it. This event reaches JS ahead
    // of the row measurements it caused, since layout events are sent parent first.
    if (Math.abs(measuredViewportWidth - nextWidth) > 1) beginReflow();
    if (
      Math.abs(measuredViewportWidth - nextWidth) > 1 ||
      Math.abs(viewportHeight - nextHeight) > 1
    ) {
      setDisclosureGap(null);
    }
    setViewportWidth((current) => (Math.abs(current - nextWidth) > 1 ? nextWidth : current));
    setViewportHeight((current) => (Math.abs(current - nextHeight) > 1 ? nextHeight : current));
  };

  const anchoredEndSpace = resolveChatListAnchoredEndSpace(
    presentedFeed,
    anchorMessageId,
    (entry) => (entry.type === "message" ? entry.id : null),
    { anchorOffset: anchorTopInset + CHAT_LIST_ANCHOR_OFFSET },
  );
  const {
    compactionLabelsByEntryId,
    failedRunIds,
    terminalAssistantMessageIds,
    turnCopyTextByTerminalId,
    turnThreadTargets,
    turnArtifacts,
  } = useThreadFeedRowLookups(props, presentedFeed);
  const {
    disclosureAnchorKeyRef,
    disclosureMotionTimer,
    disclosureSettleFrameRef,
    disclosureSettleSecondFrameRef,
    settleDisclosureAfterLayout,
    suspendEndScrollMaintenanceForDisclosure,
  } = useThreadFeedDisclosureMotion({
    listRef,
    userScrollSessionRef,
    headerEndRef,
    historyAndEndPin,
    transitionEndFollow,
    cancelReflow,
    reduceMotion,
    presentedFeed,
    disclosureTopSpace,
    lastFeedId,
    setDisclosureToggleSettling,
    setDisclosureLayout,
    setDisclosureGap,
  });

  // Timers and frames the feed schedules die with it.
  useEffect(
    () => () => {
      if (userScrollSettleTimerRef.current !== null) clearTimeout(userScrollSettleTimerRef.current);
      if (reflowSettleTimerRef.current !== null) clearTimeout(reflowSettleTimerRef.current);
      if (copyFeedbackTimeoutRef.current) clearTimeout(copyFeedbackTimeoutRef.current);
      if (disclosureMotionTimer.current !== null) clearTimeout(disclosureMotionTimer.current);
      if (disclosureSettleFrameRef.current !== null) {
        cancelAnimationFrame(disclosureSettleFrameRef.current);
      }
      if (disclosureSettleSecondFrameRef.current !== null) {
        cancelAnimationFrame(disclosureSettleSecondFrameRef.current);
      }
    },
    [userScrollSettleTimerRef],
  );

  const { settleAnchorId, settleAnchorIndex, releaseSettleAnchorAfterLayout } =
    useThreadFeedSettleAnchor(props.latestRun, presentedFeed, expandedTurnIds, setInteractionState);
  const handleItemSizeChanged = (info: { size: number; previous: number }) => {
    if (disclosureAnchorKeyRef.current !== null) settleDisclosureAfterLayout();
    if (settleAnchorId !== null) releaseSettleAnchorAfterLayout();
    if (returnHoldTimerRef.current !== null) holdReturnEnd();
    historyAndEndPin.handleItemSizeGrowth(info);
  };

  const shouldRestoreVisibleContentPosition = (entry: ThreadFeedRow, index: number) => {
    const disclosureAnchorKey = disclosureAnchorKeyRef.current;
    if (disclosureAnchorKey !== null) return entry.id === disclosureAnchorKey;
    return settleAnchorIndex < 0 || index >= settleAnchorIndex;
  };

  const maintainVisibleContentPosition = {
    data: true,
    size: true,
    shouldRestorePosition: shouldRestoreVisibleContentPosition,
  };

  const { onCopyWorkRow, onToggleWorkGroup, onToggleWorkRow, onToggleTurnFold } =
    useThreadFeedRowActions({
      copyFeedbackTimeoutRef,
      setInteractionState,
      suspendEndScrollMaintenanceForDisclosure,
    });

  const getFixedItemSize = (entry: ThreadFeedRow) =>
    resolveThreadFeedRowFixedSize(entry, { contentWidth, workRowSizing, expandedWorkRows });
  // Row geometry inputs mostly arrive as props with no handler here. LegendList
  // reads getFixedItemSize only when it renders, so its size cache is cleared
  // after the commit that hands it rows at the new geometry; clearing earlier
  // re-caches old sizes.
  const { textSizeKey } = workRowSizing;
  const hasHtmlRenders = presentedFeed.some((entry) => entry.type === "html-render");
  const previousRowGeometry = useRef({ textSizeKey, contentWidth });
  useLayoutEffect(() => {
    const previous = previousRowGeometry.current;
    if (previous.textSizeKey === textSizeKey && previous.contentWidth === contentWidth) return;
    previousRowGeometry.current = { textSizeKey, contentWidth };
    // Rows re-rendered at this width are measured in the next commit, after this effect.
    if (previous.contentWidth !== contentWidth) beginReflow();
    if (previous.textSizeKey !== textSizeKey || hasHtmlRenders) {
      listRef.current?.clearCaches({ mode: "sizes" });
    }
  }, [textSizeKey, contentWidth, hasHtmlRenders, beginReflow, listRef]);

  const feedEntryProps: FeedEntryRenderProps = {
    detailRef: stableDetailRef,
    setupFoldRowId,
    worktreeSetup: props.worktreeSetup ?? null,
    setupDetailsOpen: setupDetails.isOpen,
    onOpenSetupDetails: setupDetails.open,
    formatMessageTime,
    environmentId: props.environmentId,
    offline: props.offline,
    dispatchingMessageId: props.dispatchingMessageId,
    onEditPendingMessage: props.onEditPendingMessage,
    onUseArtifactTemplate: props.onUseArtifactTemplate,
    threadId: props.threadId,
    copiedRowId,
    expandedWorkRows,
    workRowSizing,
    workGroupScrollPositions,
    terminalAssistantMessageIds,
    turnCopyTextByTerminalId,
    unsettledTurnId,
    compactionLabelsByEntryId,
    failedRunIds,
    onCopyWorkRow,
    onToggleWorkGroup,
    onToggleWorkRow,
    onToggleTurnFold,
    onOpenTurnDiff,
    onPressPreview,
    onPlaybackStart: onInlinePlaybackStart,
    markdownLinkHandlers,
    renderMarkdownImage,
    renderViewedImage,
    renderReasoning,
    iconSubtleColor,
    replyActionSize,
    screenColor,
    userBubbleColor,
    markdownStyles,
    reviewCommentColors,
    reviewCommentBubbleWidth,
    themeAppearance,
    duoColumns,
    userBubbleMaxWidth,
    markdownContentWidth,
    contentWidth,
    threadTitle: props.threadTitle,
    skills: props.skills,
    workspaceRoot: props.workspaceRoot,
    workflowOpening,
  };
  const renderItem = (info: { item: ThreadFeedRow; index: number }) =>
    renderThreadFeedRow(info, {
      props,
      failedRunIds,
      terminalAssistantMessageIds,
      turnCopyTextByTerminalId,
      compactionLabelsByEntryId,
      unsettledTurnId,
      copiedRowId,
      canEditPending,
      expandedWorkRows,
      disclosureLayout,
      iconSubtleColor,
      turnThreadTargets,
      turnArtifacts,
      listAppearanceData,
      setupAnchorIndex,
      setupFoldRowId,
      finishedSetupDetails,
      setupPresentation,
      setupDetails,
      feedEntryProps,
    });

  // While earlier history remains, the top edge keeps loading it; a pull refreshes only once the
  // conversation's start is loaded.
  const pullRefresh = conversationStartLoaded(props.historyControls) ? props.pullRefresh : null;

  if (props.contentPresentation.kind === "unavailable" && props.queuedMessages.length === 0) {
    const canRetry =
      canRetryThreadContentPresentation(props.contentPresentation) &&
      props.onRetryLoad !== undefined;
    return (
      <ThreadFeedPlaceholder
        title={props.contentPresentation.title}
        detail={props.contentPresentation.detail}
        actionLabel={canRetry ? "Retry" : undefined}
        onAction={canRetry ? props.onRetryLoad : undefined}
        topInset={anchorTopInset}
        bottomInset={bottomContentInset}
        keyboardLift={props.placeholderKeyboardLift}
        horizontalPadding={horizontalPadding}
        contentSideInsets={props.contentSideInsets}
      />
    );
  }

  if (
    props.contentPresentation.kind === "loading" &&
    presentedFeed.length === 0 &&
    props.queuedMessages.length === 0
  ) {
    return (
      <ThreadFeedPlaceholder
        loading
        title={gt("Syncing conversation…")}
        detail={gt("Loading recent messages from the host.")}
        topInset={anchorTopInset}
        bottomInset={bottomContentInset}
        keyboardLift={props.placeholderKeyboardLift}
        horizontalPadding={horizontalPadding}
        contentSideInsets={props.contentSideInsets}
      />
    );
  }

  return (
    <PresentationSource identifier={fileShareSourceIdentifier} style={{ flex: 1 }}>
      <View className="flex-1" onLayout={handleViewportLayout}>
        <View className="flex-1">
          {/* oxlint-disable-next-line goat/require-registered-list-scroll -- ThreadFeedScrollView is passed through the iOS-only spread below; the prop rejects undefined. */}
          <KeyboardAwareLegendList
            ref={attachList}
            // LegendList cannot see adjustedContentInset; remount so initial positioning waits for UIKit attachment.
            key={listMountKey}
            // Thread rows hold stateful disclosures/media/webviews; keep remount-on-reuse explicit to silence LegendList's default warning.
            recycleItems={false}
            style={settling ? { flex: 1, opacity: 0 } : { flex: 1 }}
            // RN 0.81+ drops inset-area touches (facebook/react-native#54123), making blank post-send space unscrollable.
            applyWorkaroundForContentInsetHitTestBug
            // A tap near the transparent header lands on the status bar; scrolling to the oldest row loses the reader's place.
            scrollsToTop={false}
            {...(Platform.OS === "ios" ? { ScrollViewComponent: ThreadFeedScrollView } : {})}
            {...(pullRefresh
              ? {
                  refreshing: pullRefresh.refreshing,
                  onRefresh: pullRefresh.onRefresh,
                  alwaysBounceVertical: true,
                }
              : {})}
            // Horizontal Duo reservations are already included in the row padding.
            contentInsetAdjustmentBehavior={
              usesNativeAutomaticInsets
                ? duoColumns && props.layoutVariant === "split"
                  ? "scrollableAxes"
                  : "automatic"
                : "never"
            }
            automaticallyAdjustsScrollIndicatorInsets={usesNativeAutomaticInsets}
            {...(usesNativeAutomaticInsets
              ? {
                  // Manual contentInset zeroes UIKit's automatic header inset and scroll-edge region; derive it from the transparent header.
                  scrollIndicatorInsets: { top: 0, left: 0, right: 0, bottom: 0 },
                }
              : { scrollIndicatorInsets: { top: topContentInset, bottom: bottomContentInset } })}
            {...(anchoredEndSpace ? { anchoredEndSpace } : {})}
            // Patched LegendList math must allow -headerInset so short-content end scrolls rest below the header.
            contentInsetStartAdjustment={usesNativeAutomaticInsets ? anchorTopInset : 0}
            contentInsetEndAdjustment={props.contentInsetEndAdjustment}
            keyboardOffset={props.keyboardOffset}
            // UIKit adds the safe-area bottom to raw contentInset; ThreadDetailScreen under-reports it.
            // Include that extra inset in LegendList's scroll math so end scrolls reach the resting offset.
            contentInsetEndStaticAdjustment={usesNativeAutomaticInsets ? insets.bottom : 0}
            // Seed composer height until keyboard integration reports it, or Android's initial end scroll runs too early.
            {...(initialContentInset ? { contentInset: initialContentInset } : {})}
            adjustedInsetCompensation={usesNativeAutomaticInsets ? insets.bottom : 0}
            freeze={props.freeze}
            // Follow the measured end immediately; animating estimates races row measurement on acknowledgement.
            maintainScrollAtEnd={
              disclosureToggleSettling || props.sendingWithKeyboard || !followsEnd
                ? false
                : {
                    animated: false,
                    on: {
                      dataChange: true,
                      itemLayout: true,
                      layout: true,
                    },
                  }
            }
            // A reflow or initial settling grows tall rows well past the near-end threshold
            // that otherwise lets a status-bar tap leave the end.
            maintainScrollAtEndThreshold={
              reflowFollowsEnd || returnFollowsEnd || settling
                ? Number.POSITIVE_INFINITY
                : undefined
            }
            sizeChangeAnchor={reflowAnchorsSizeChanges ? holdReflowAnchor : undefined}
            maintainVisibleContentPosition={
              (followsEnd && !disclosureToggleSettling) ||
              (disclosureToggleSettling && disclosureTopSpace > 0)
                ? false
                : maintainVisibleContentPosition
            }
            data={presentedFeed}
            extraData={listExtraData}
            renderItem={renderItem}
            viewabilityConfig={THREAD_MEDIA_VIEWABILITY_CONFIG}
            keyExtractor={(entry) => entry.id}
            getItemType={(entry) => resolveThreadFeedItemType(entry, terminalAssistantMessageIds)}
            getFixedItemSize={getFixedItemSize}
            // Native layout transitions retain stale row positions during sync, even at duration zero.
            onItemSizeChanged={handleItemSizeChanged}
            drawDistance={500}
            keyboardShouldPersistTaps="always"
            keyboardDismissMode="none"
            keyboardLiftBehavior={props.sendingWithKeyboard ? "persistent" : "whenAtEnd"}
            // Seed viewport size to skip programmatic attach-time positioning, which races UIKit's adjustedContentInset.
            {...(viewportHeight > 0 && viewportWidth > 0
              ? { estimatedListSize: { height: viewportHeight, width: viewportWidth } }
              : {})}
            // Enable overflow: RN scrollTo clamps against raw insets and ignores the automatic header inset.
            scrollToOverflowEnabled
            estimatedItemSize={180}
            alignItemsAtEnd
            initialScrollAtEnd={nativeLanding === undefined}
            initialScrollIndex={nativeLanding}
            onLoad={() => {
              loadedListKeyRef.current = listMountKey;
              setLoadedListKey(listMountKey);
              clearLandingFallback();
              const revealKey = listMountKey;
              const reveal = () => {
                clearLandingFallback();
                setLandedListKey(revealKey);
              };
              landingFallback.current = {
                key: revealKey,
                timer: setTimeout(reveal, 500),
                // Rows that were already here show once the list holds still, not after 500 ms.
                stopSettle:
                  residentListKey === revealKey
                    ? watchFeedSettle({
                        onFrame: () => reportLanding(true),
                        read: () => {
                          const state = listRef.current?.getState();
                          if (!state) return null;
                          const native = nativeScrollRef.current;
                          return {
                            contentLength: state.contentLength,
                            scrollLength: state.scrollLength,
                            scroll: state.scroll,
                            nativeScroll: native?.key === revealKey ? native.offset : null,
                          };
                        },
                        onSettled: reveal,
                      })
                    : null,
              };
              reportLanding(true);
            }}
            // Row positions start below the header; the reflow anchor converts between them.
            onMetricsChange={(metrics) => {
              listHeaderSizeRef.current = metrics.headerSize;
              reportLanding(loadedListKeyRef.current === listMountKey);
            }}
            onScroll={(event) => {
              noteCacheWriteScrollActivity();
              nativeScrollRef.current = {
                key: listMountKey,
                offset: event.nativeEvent.contentOffset.y,
              };
              historyAndEndPin.handleScroll(event);
            }}
            onScrollBeginDrag={handleScrollBeginDrag}
            onScrollEndDrag={handleScrollEndDrag}
            onMomentumScrollBegin={handleMomentumScrollBegin}
            onMomentumScrollEnd={handleMomentumScrollEnd}
            scrollEventThrottle={32}
            ListHeaderComponent={
              <View style={settling ? { opacity: 0 } : undefined}>
                {usesNativeAutomaticInsets ? null : <View style={{ height: topContentInset }} />}
                {setupAnchorIndex < 0 && props.worktreeSetup ? (
                  <WorktreeSetupCard
                    key={props.threadId}
                    {...props.worktreeSetup}
                    detailsOpen={setupDetails.isOpen}
                    onOpenDetails={setupDetails.open}
                    foldAvailable={setupFoldRowId !== null}
                  />
                ) : null}
                {setupAnchorIndex < 0 && finishedSetupDetails ? (
                  <WorktreeSetupDetailsLink onOpen={setupDetails.open} />
                ) : null}
                {setupAnchorIndex < 0 && setupPresentation === "preparing" ? (
                  <WorktreePreparingHeader />
                ) : null}
                {props.historyControls ? (
                  <ThreadFeedLoadEarlierControl
                    {...props.historyControls}
                    onLoadEarlier={() => {
                      returnLanding.cancel();
                      historyAndEndPin.triggerLoadEarlier();
                    }}
                  />
                ) : null}
                <View ref={headerEndRef} collapsable={false} />
              </View>
            }
            ListFooterComponent={
              props.pendingHandoff || props.statusLines?.length ? (
                <View>
                  {props.pendingHandoff ? (
                    <ThreadHandoffDivider
                      environmentId={props.environmentId}
                      endpoints={props.pendingHandoff}
                      iconColor={iconSubtleColor}
                      surfaceColor={screenColor}
                      label={gt("Context handoff pending")}
                    />
                  ) : null}
                  {props.statusLines?.map((line) => (
                    <ThreadStatusLine key={line.key} line={line} iconColor={iconSubtleColor} />
                  ))}
                </View>
              ) : null
            }
            contentContainerStyle={{
              ...(props.fitShortFeedToViewport ? { minHeight: "100%" } : {}),
              paddingTop: FEED_PADDING_TOP + disclosureTopSpace,
              paddingLeft: contentHorizontalPadding + contentLeftInset,
              paddingRight: contentHorizontalPadding + contentRightInset,
            }}
          />
        </View>
        {presentedFeed.length === 0 &&
        !props.worktreeSetup &&
        setupPresentation !== "preparing" &&
        props.activeWorkStartedAt === null &&
        props.contentPresentation.kind === "ready" ? (
          <View
            pointerEvents="none"
            style={[StyleSheet.absoluteFill, { left: contentLeftInset, right: contentRightInset }]}
          >
            <ThreadFeedPlaceholder
              title={gt("No conversation yet")}
              detail={gt(
                "Ask the agent to inspect the repo, run a command, or continue the active thread.",
              )}
              topInset={anchorTopInset}
              bottomInset={bottomContentInset}
              keyboardLift={props.placeholderKeyboardLift}
              horizontalPadding={horizontalPadding}
            />
          </View>
        ) : null}
        {setupDetails.isOpen && props.worktreeSetupDetails ? (
          <WorktreeSetupDetails {...props.worktreeSetupDetails} onClose={setupDetails.close} />
        ) : null}
        <VideoPreviewModal source={expandedVideo} onRequestClose={closeVideoPreview} />
        <FilePreviewModal source={expandedFile} onRequestClose={closeFilePreview} />
      </View>
    </PresentationSource>
  );
});
