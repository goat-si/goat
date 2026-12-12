import {
  GoatThreadFeedView,
  feedTypographyFromMarkdownSizes,
  threadFeedThemeFromVariables,
  type FeedEvents,
  type FeedRow,
  type GoatThreadFeedHandle,
} from "../../../modules/goat-thread-feed";
import type { ThreadCheckpointSummary } from "@goat2/client-runtime/state/thread-checkpoints";
import type { RunId } from "@goat2/contracts";
import { useNavigation } from "@react-navigation/native";
import { requireOptionalNativeModule } from "expo";
import {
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

import { FilePreviewModal } from "../../components/FilePreviewModal";
import { PresentationSource } from "../../components/ui/NativePresentation";
import { VideoPreviewModal } from "../../components/VideoPreviewModal";
import { useSafeGT } from "../../i18n/safeGT";
import { resolveMarkdownFontSizes } from "../../lib/appearancePreferences";
import { copyTextWithHaptic } from "../../lib/copyTextWithHaptic";
import { deriveCenteredContentHorizontalPadding } from "../../lib/layout";
import { IOS_NAV_BAR_HEIGHT } from "../../lib/layoutMetrics";
import { themeColorToNativeColor } from "../../lib/mobileTheme";
import { scopedThreadKey } from "../../lib/scopedEntities";
import { useUniwindTheme } from "../../lib/useUniwindTheme";
import { useOpenPullRequest } from "../../native/useOpenPullRequest";
import { part12Flags } from "../../perf/part12Flags";
import { getReviewSectionIdForCheckpoint } from "../review/reviewModel";
import { setReviewSelectedSectionId } from "../review/reviewState";
import { useAppearancePreferences } from "../settings/appearance/AppearancePreferencesProvider";
import { appendGuestPendingMessages, type ThreadFeedRow } from "./pending-thread-feed";
import { createPendingTurnAppender } from "./pending-turn-feed";
import type { ThreadFeedHandle, ThreadFeedProps } from "./thread-feed/types";
import { useThreadFeedMarkdown } from "./thread-feed/useThreadFeedMarkdown";
import { useThreadFeedPresentation } from "./thread-feed/useThreadFeedPresentation";
import { useThreadGuestShare } from "./ThreadGuestShareBar";
import {
  createNativeFeedSender,
  mapThreadFeedRows,
  nativeThreadFeedBlocker,
  shouldUseNativeThreadFeed,
  type NativeFeedSender,
} from "./threadFeedNativeRowMapper";
import { useWorkflowOpening } from "./thread-workflow-opening";
import { useOpenLinkedThread } from "./useOpenLinkedThread";

let nativeModuleLinked: boolean | null = null;

/** Flag "mobile.feedThread" is "native" and the native feed is linked into this build (checked once). */
export function nativeThreadFeedEnabled(): boolean {
  const flag = part12Flags()["mobile.feedThread"];
  if (flag !== "native") return false;
  nativeModuleLinked ??= requireOptionalNativeModule("GoatThreadFeed") !== null;
  return shouldUseNativeThreadFeed(flag, nativeModuleLinked);
}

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

/**
 * The thread timeline on the native feed: the same presented rows as the RN list, sent as row batches. Anything
 * the native feed cannot show with the RN feed's actions (nativeThreadFeedBlocker, worktree setup, a pending
 * handoff, status lines, a history error, an unresolvable theme, a rejected batch) calls onFallback once, and the
 * parent shows the RN list for the rest of the mount. Loading and empty states use the RN list's placeholders.
 */
export function ThreadFeedNativeAdapter({
  ref,
  onFallback,
  rnFeed,
  ...props
}: ThreadFeedProps & {
  readonly ref?: Ref<ThreadFeedHandle>;
  readonly onFallback: (reason: string) => void;
  /** The RN list, shown while the thread loads or has no rows (it owns those placeholders). */
  readonly rnFeed: ReactNode;
}) {
  const gt = useSafeGT();
  const navigation = useNavigation();
  const openLinkedThread = useOpenLinkedThread();
  const openPullRequest = useOpenPullRequest();
  const uniwindTheme = useUniwindTheme();
  const { appearance } = useAppearancePreferences();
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

  const blocker =
    props.worktreeSetup || props.worktreeSetupDetails || props.preparingWorktree
      ? "worktree-setup"
      : props.pendingHandoff
        ? "pending-handoff"
        : (props.statusLines?.length ?? 0) > 0
          ? "status-lines"
          : props.historyControls?.error
            ? "history-error"
            : !themeResult.ok
              ? "theme"
              : nativeThreadFeedBlocker(presented, {
                  workflowOpeningMessageId: workflowOpening?.messageId ?? null,
                  canEditPendingMessages: props.onEditPendingMessage !== null,
                });
  useLayoutEffect(() => {
    if (blocker !== null) onFallback(blocker);
  }, [blocker, onFallback]);

  const rows = useMemo<Array<FeedRow>>(
    () =>
      mapThreadFeedRows(presented, {
        // The RN thinking row's own fallback label (thread-work-log ThreadThinkingRow).
        labels: { thinking: "Thinking", changedFiles: (count) => gt("{count} files", { count }) },
        expandedWorkRows: interaction.expandedWorkRows,
      }),
    [presented, interaction.expandedWorkRows, gt],
  );
  const toggles = useMemo(() => toggleTargets(presented), [presented]);
  const showNative = blocker === null && props.contentPresentation.kind === "ready" && rows.length > 0;

  const view = useRef<GoatThreadFeedHandle>(null);
  const senderRef = useRef<NativeFeedSender | null>(null);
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

  useImperativeHandle(ref, () => ({ resetEndFollow: () => void view.current?.scrollToBottom(true) }), []);

  // Opening at a message: bring it into view once the native feed holds it (the presentation unfolds its run).
  const { jumpToMessageId, onJumpedToMessage } = props;
  useEffect(() => {
    if (!showNative || !jumpToMessageId) return;
    if (!rows.some((row) => row.id === jumpToMessageId)) return;
    let cancelled = false;
    void view.current?.scrollToRow(jumpToMessageId, "center", false).then((found) => {
      if (!cancelled && found) onJumpedToMessage?.();
    });
    return () => {
      cancelled = true;
    };
  }, [showNative, jumpToMessageId, onJumpedToMessage, rows]);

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

  const history = props.historyControls;
  const onToggleRow: Handler<"onToggleRow"> = ({ nativeEvent }) => {
    const target = toggles.get(nativeEvent.rowId);
    if (target === undefined) return;
    const expanded = !nativeEvent.collapsed;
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
  const openLink = (href: string) => markdown.markdownLinkHandlers.onLinkPress(href);

  return (
    <PresentationSource identifier={markdown.fileShareSourceIdentifier} style={{ flex: 1 }}>
      <View
        className="flex-1"
        onLayout={(event: LayoutChangeEvent) => setWidth(event.nativeEvent.layout.width)}
      >
        <GoatThreadFeedView
          ref={view}
          style={{ flex: 1 }}
          theme={themeResult.theme}
          contentInsetTop={props.contentTopInset ?? insets.top + IOS_NAV_BAR_HEIGHT}
          contentInsetBottom={
            (props.contentBottomInset ?? 18) + Math.max(0, keyboardHeight - props.keyboardOffset)
          }
          contentPaddingLeft={centered + sideLeft}
          contentPaddingRight={centered + sideRight}
          keyboardDismissMode="none"
          keyboardLiftMode={props.sendingWithKeyboard ? "persistent" : "whenAtEnd"}
          onToggleRow={onToggleRow}
          onOpenTurnDiff={onOpenTurnDiff}
          onOpenFileLink={({ nativeEvent }) => openLink(nativeEvent.path)}
          onOpenLink={({ nativeEvent }) => openLink(nativeEvent.url)}
          onOpenThread={({ nativeEvent }) => openLink("goat-thread://v1/" + nativeEvent.threadId)}
          onCopyCode={({ nativeEvent }) =>
            copyTextWithHaptic(nativeEvent.code, { target: "thread-code-block", feedback: "selection" })
          }
          onScrollPositionChange={({ nativeEvent }) =>
            props.onEndFollowEnabledChange?.(nativeEvent.pinned)
          }
          onVisibleRangeChange={({ nativeEvent }) => {
            // The oldest loaded row is in view: load earlier history, as the RN list does at its top edge.
            if (
              history !== undefined &&
              history.hasMoreHistory &&
              !history.loading &&
              history.cursor !== null &&
              nativeEvent.firstRowId === rows[0]?.id
            ) {
              history.onLoadEarlier();
            }
          }}
        />
        <VideoPreviewModal source={markdown.expandedVideo} onRequestClose={markdown.closeVideoPreview} />
        <FilePreviewModal source={markdown.expandedFile} onRequestClose={markdown.closeFilePreview} />
      </View>
    </PresentationSource>
  );
}
