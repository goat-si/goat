import {
  isWorkLogMicroGlyph,
  workRowSymbolName,
  type WorkLogMicroGlyphKind,
} from "./thread-work-log-icons";
import { WorkLogMicroGlyph } from "./WorkLogMicroGlyph";
import { isSessionClearedEntryId, SessionClearedDividerRow } from "../../components/SessionClearedDividerRow";
import { Button } from "../../components/ui/Button";
import { ThreadSubagentGroup } from "./thread-subagent-group";
import { usePaneVisible } from "../../lib/paneVisibility";
import { useWorkShimmerTurn } from "./work-shimmer-arbiter";
import { ThreadWidgetVisibilityContext } from "./widgetWebViewLru";
import { ProposedPlanCard } from "./ProposedPlanCard";
import {
  EXPANDABLE_ROW_MIN_HEIGHT,
  WorkLogLabel,
  WorkLogBlock,
  WorkLogRows,
  WorkLogIconSlot,
  WorkLogPressable,
} from "./work-log-layout";
import { QuestionAnswerHistory } from "./QuestionAnswerHistory";
import { ThreadCommandOutput, useCommandOutputStreaming } from "./thread-command-output";
import { FileChangeInlineDiff } from "./FileChangeInlineDiff";
import {
  getQuestionAnswerPreview,
  hasQuestionAnswer,
} from "@goat2/client-runtime/work-log/user-input";
import * as Haptics from "expo-haptics";
import { Image } from "expo-image";
import { type AppSymbolName, SymbolView } from "../../components/ui/AppSymbol";
import { MaskedView } from "@expo/ui/community/masked-view";
import type { LegendListRef } from "@legendapp/list/react-native";
import { AnimatedLegendList } from "@legendapp/list/reanimated";
import { useIsFocused, useNavigation } from "@react-navigation/native";
import {
  memo,
  useContext,
  useEffect,
  useEffectEvent,
  useId,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type ComponentProps,
  type ReactNode,
} from "react";
import {
  Animated as NativeAnimated,
  Alert,
  type ColorValue,
  Pressable,
  ScrollView,
  StyleSheet,
  useAnimatedValue,
  View,
} from "react-native";
import Svg, { Defs, LinearGradient, Rect, Stop } from "react-native-svg";
import {
  ORCHESTRATION_V2_WORKSPACE_PREPARATION_FAILURE_CODE,
  type EnvironmentId,
  type OrchestrationV2ProjectedTurnItem,
  type RunId,
  type ScopedThreadRef,
  type ThreadId,
  type ToolActivityIcon,
} from "@goat2/contracts";
import { useAtomValue } from "@effect/atom-react";
import * as DateTime from "effect/DateTime";
import { scopeThreadRef } from "@goat2/client-runtime/environment";
import { useReasoningText } from "../../state/entities";
import { environmentThreadDetails, threadEnvironment } from "../../state/threads";
import { useAtomCommand } from "../../state/use-atom-command";
import { useFormattingLocale } from "../../i18n/I18nProvider";
import { toolActivityFaviconUrl } from "@goat2/client/favicon";
import { isJavaScriptReplTool } from "@goat2/shared/toolActivity";
import {
  computerUseDisplayInput,
  computerUseRun,
  hasComputerUseHistory,
} from "@goat2/client-runtime/work-log/computer-use";
import { compactWorkEntryText } from "../../lib/workEntryRowLabel";
import { commandCodeText, ReplCodeText } from "./ReplCodeText";
import {
  formatScreenCellInlineRow,
  parseScreenCellEntry,
  screenCellSurfaceKind,
} from "./screenCellPresentation";
import { threadComputerUseEntry } from "./threadComputerUseEntry";
import type { ScreenCellLiveViewAction } from "./ThreadScreenCellCard";

import { AppText as Text } from "../../components/ui/AppText";
import { BrowserAppIcon } from "./BrowserAppIcon";
import { useReduceMotionEnabled } from "../../lib/appState";
import { useResumeSafeAnimationActive } from "../../state/use-resume-safe-animation";
import { cn } from "../../lib/cn";
import { THREAD_WORK_ROW_MIN_HEIGHT, type deriveThreadWorkLogSizing } from "../../lib/layout";
import { formatItemFullDetail, type ThreadFeedActivity } from "../../lib/threadActivity";
import { relativizeWorkLabelPaths, workEntryRowLabel } from "../../lib/workEntryRowLabel";
import {
  toolCallLines,
  turnItemOutputImages,
  turnItemOutputText,
} from "@goat2/client-runtime/work-log/item-detail";
import { useTurnItemDetail } from "../../state/queries";
import {
  resolveThreadWorkGroupInitialScroll,
  shouldFollowThreadWorkGroupAppend,
  type ThreadWorkGroupScrollPosition,
} from "./thread-feed-live-follow";
import {
  resolveWorkEntryToolPresentation,
  toolGroupAction,
  workEntryViewedImagePath,
} from "@goat2/client-runtime/work-log/presentation";
import {
  computerUseAppName,
  computerUseAppToolIcon,
  computerUseObservedApp,
  fileChangeLineCounts,
  liveThoughtLine,
  resolveWorkGroupScrollAnchor,
  type ToolGroupSummaryKind,
  workEntryToolSummary,
  type WorkLogLineCounts,
} from "@goat2/client/work-log";
import { PullRequestDiffStats } from "../pull-requests/PullRequestPresentation";
import { notificationChildThreadId } from "@goat2/client-runtime/state/thread-execution";
import type { MarkdownImageRenderer } from "../../native/SelectableMarkdownText";
import type { FilePreviewSource } from "../../components/FilePreviewModal";
import { FilePreviewGallery } from "../../components/FilePreviewGallery";
import { ThreadMarkdownImage } from "./ThreadMarkdownImage";
import Animated, {
  FadeIn,
  FadeOut,
  LinearTransition,
  ReduceMotion,
  useAnimatedStyle,
  useSharedValue,
  withTiming,
} from "react-native-reanimated";
import { useAssetUrl } from "../../state/assets";
import { PullRequestGlyph } from "../pull-requests/pullRequestGlyphs";
import { useOpenLinkedThread } from "./useOpenLinkedThread";
import { startShimmerSteps } from "./work-shimmer-steps";
import { decodeRemoteMachineThreadId } from "@goat2/client";
import { MOTION_TOKENS } from "@goat2/client/motion";

const SHIMMER_WIDTH = 72;
const SHIMMER_ICON_AND_GAP_WIDTH = 30;
export const THREAD_DISCLOSURE_TRANSITION_MS = MOTION_TOKENS.durations.disclosureMs;
const WORK_LOG_LAYOUT_TRANSITION = LinearTransition.duration(
  THREAD_DISCLOSURE_TRANSITION_MS,
).reduceMotion(ReduceMotion.System);
const WORK_LOG_DETAIL_ENTER_TRANSITION = FadeIn.duration(140).reduceMotion(ReduceMotion.System);
const WORK_LOG_DETAIL_EXIT_TRANSITION = FadeOut.duration(
  MOTION_TOKENS.durations.disclosureExitMs,
).reduceMotion(ReduceMotion.System);
const WORK_LOG_FRESH_ROW_ENTER_TRANSITION = FadeIn.duration(200).reduceMotion(ReduceMotion.System);
type WorkContentIcon =
  | AppSymbolName
  | WorkLogMicroGlyphKind
  | "browser"
  | "computer"
  | "device"
  | "t3-code"
  | "pull-request";

function WorkLogIcon(props: {
  readonly icon: WorkContentIcon;
  readonly color: ColorValue;
  readonly colorClassName?: string;
  readonly highlighted?: boolean;
  readonly environmentId?: EnvironmentId;
  readonly surfaceIconHash?: string | null;
}) {
  const colorClassName = props.highlighted ? "accent-foreground" : props.colorClassName;
  const microGlyphOpacity =
    props.colorClassName?.includes("/40") ? 0.4 : undefined;
  if (props.icon === "t3-code") {
    return (
      <WorkLogMicroGlyph kind="fanout" color={props.color} opacity={microGlyphOpacity} />
    );
  }
  if (isWorkLogMicroGlyph(props.icon)) {
    return (
      <WorkLogMicroGlyph kind={props.icon} color={props.color} opacity={microGlyphOpacity} />
    );
  }
  if (props.icon === "computer" || props.icon === "browser" || props.icon === "device") {
    return (
      <BrowserAppIcon
        surface={
          props.icon === "browser" ? "browser" : props.icon === "device" ? "phone" : "computer"
        }
        size={14}
        {...(props.environmentId ? { environmentId: props.environmentId } : {})}
        {...(props.surfaceIconHash ? { iconHash: props.surfaceIconHash } : {})}
        {...(colorClassName ? { colorClassName } : { color: props.color })}
      />
    );
  }
  return (
    <SymbolView
      name={props.icon === "pull-request" ? PullRequestGlyph.pullRequest : props.icon}
      size={14}
      weight="medium"
      {...(colorClassName ? { tintColorClassName: colorClassName } : { tintColor: props.color })}
      type="monochrome"
    />
  );
}

export function ThreadDisclosureChevron(props: {
  readonly expanded: boolean;
  readonly collapsedDirection: "right" | "down";
  readonly size: number;
  readonly tintColor: ColorValue;
}) {
  const expandedAngle = props.collapsedDirection === "right" ? 90 : 180;
  const rotation = useSharedValue(props.expanded ? expandedAngle : 0);

  useLayoutEffect(() => {
    rotation.set(
      withTiming(props.expanded ? expandedAngle : 0, {
        duration: THREAD_DISCLOSURE_TRANSITION_MS,
        reduceMotion: ReduceMotion.System,
      }),
    );
  }, [expandedAngle, props.expanded, rotation]);

  const rotationStyle = useAnimatedStyle(() => ({
    transform: [{ rotate: `${rotation.value}deg` }],
  }));

  return (
    <Animated.View
      accessible={false}
      accessibilityElementsHidden
      importantForAccessibility="no-hide-descendants"
      pointerEvents="none"
      style={[{ width: props.size, height: props.size }, rotationStyle]}
    >
      <SymbolView
        name={props.collapsedDirection === "right" ? "chevron.right" : "chevron.down"}
        size={props.size}
        tintColor={props.tintColor}
        type="monochrome"
      />
    </Animated.View>
  );
}

function ShimmerWorkContent(props: {
  readonly textClassName?: string;
  readonly compact?: boolean;
  readonly environmentId?: EnvironmentId;
  readonly highlighted: boolean;
  readonly icon: WorkContentIcon;
  readonly iconSubtleColor: ColorValue;
  readonly label: string;
  readonly onTextLayout?: ComponentProps<typeof Text>["onTextLayout"];
  readonly showIcon: boolean;
  readonly themeAppearance?: "light" | "dark";
  readonly toolIcon?: ToolActivityIcon;
  readonly surfaceIconHash?: string | null;
}) {
  return (
    <View className="flex-row items-center gap-1.5">
      {props.showIcon ? (
        <View className="h-6 w-6 shrink-0 items-center justify-center">
          {props.toolIcon && props.environmentId ? (
            <ToolActivityIconView
              environmentId={props.environmentId}
              icon={props.toolIcon}
              fallback={props.icon}
              fallbackColor={props.iconSubtleColor}
              themeAppearance={props.themeAppearance ?? "light"}
            />
          ) : (
            <WorkLogIcon
              icon={props.icon}
              color={props.iconSubtleColor}
              highlighted={props.highlighted}
              {...(props.environmentId ? { environmentId: props.environmentId } : {})}
              {...(props.surfaceIconHash ? { surfaceIconHash: props.surfaceIconHash } : {})}
            />
          )}
        </View>
      ) : null}
      <Text
        className={cn(
          "min-w-0 shrink",
          props.compact ? "text-xs" : "text-sm",
          props.highlighted ? "text-foreground" : "text-foreground-muted",
          props.textClassName,
        )}
        numberOfLines={1}
        onTextLayout={props.onTextLayout}
      >
        {props.label}
      </Text>
    </View>
  );
}

export function ShimmeringWorkContent(props: {
  readonly className?: string;
  readonly textClassName?: string;
  readonly compact?: boolean;
  readonly environmentId?: EnvironmentId;
  readonly icon: WorkContentIcon;
  readonly iconSubtleColor: ColorValue;
  readonly label: string;
  readonly showIcon: boolean;
  readonly themeAppearance?: "light" | "dark";
  readonly toolIcon?: ToolActivityIcon;
  readonly surfaceIconHash?: string | null;
}) {
  const [availableWidth, setAvailableWidth] = useState(0);
  const [textWidth, setTextWidth] = useState(0);
  const appIsActive = useResumeSafeAnimationActive();
  const reducedMotion = useReduceMotionEnabled();
  const screenIsFocused = useIsFocused();
  const paneVisible = usePaneVisible();
  const widgetVisibility = useContext(ThreadWidgetVisibilityContext);
  const rowVisible = widgetVisibility === null || widgetVisibility.visible;
  const progress = useAnimatedValue(0, { useNativeDriver: true });
  const gradientId = `work-shimmer-${useId().replaceAll(":", "")}`;
  const contentWidth = Math.min(
    availableWidth,
    (props.showIcon ? SHIMMER_ICON_AND_GAP_WIDTH : 0) + Math.ceil(textWidth),
  );
  const animates = useWorkShimmerTurn(
    contentWidth > 0 && !reducedMotion && appIsActive && screenIsFocused && paneVisible && rowVisible,
  );

  useEffect(() => {
    progress.setValue(0);
    if (!animates) return;
    return startShimmerSteps(progress);
  }, [animates, progress]);

  const sweepTranslateX = progress.interpolate({
    inputRange: [0, 1],
    outputRange: [-SHIMMER_WIDTH, contentWidth],
  });
  const counterSweepTranslateX = progress.interpolate({
    inputRange: [0, 1],
    outputRange: [SHIMMER_WIDTH, -contentWidth],
  });

  return (
    <View
      className={cn("min-w-0 flex-1 overflow-hidden", props.className)}
      onLayout={(event) => setAvailableWidth(event.nativeEvent.layout.width)}
    >
      <ShimmerWorkContent
        textClassName={props.textClassName}
        compact={props.compact}
        environmentId={props.environmentId}
        highlighted={false}
        icon={props.icon}
        iconSubtleColor={props.iconSubtleColor}
        label={props.label}
        showIcon={props.showIcon}
        themeAppearance={props.themeAppearance}
        toolIcon={props.toolIcon}
        surfaceIconHash={props.surfaceIconHash}
        onTextLayout={(event) => setTextWidth(event.nativeEvent.lines[0]?.width ?? 0)}
      />
      {animates ? (
        <NativeAnimated.View
          pointerEvents="none"
          accessible={false}
          accessibilityElementsHidden
          importantForAccessibility="no-hide-descendants"
          style={{
            position: "absolute",
            top: 0,
            bottom: 0,
            left: 0,
            overflow: "hidden",
            width: SHIMMER_WIDTH,
            transform: [{ translateX: sweepTranslateX }],
          }}
        >
          <MaskedView
            style={StyleSheet.absoluteFill}
            maskElement={
              <Svg width="100%" height="100%">
                <Defs>
                  <LinearGradient id={gradientId} x1="0%" x2="100%" y1="0%" y2="0%">
                    <Stop offset="0" stopColor="white" stopOpacity={0} />
                    <Stop offset="0.15" stopColor="white" stopOpacity={0.12} />
                    <Stop offset="0.35" stopColor="white" stopOpacity={0.55} />
                    <Stop offset="0.5" stopColor="white" stopOpacity={1} />
                    <Stop offset="0.65" stopColor="white" stopOpacity={0.55} />
                    <Stop offset="0.85" stopColor="white" stopOpacity={0.12} />
                    <Stop offset="1" stopColor="white" stopOpacity={0} />
                  </LinearGradient>
                </Defs>
                <Rect width="100%" height="100%" fill={`url(#${gradientId})`} />
              </Svg>
            }
          >
            <NativeAnimated.View
              style={{ width: availableWidth, transform: [{ translateX: counterSweepTranslateX }] }}
            >
              <ShimmerWorkContent
                textClassName={props.textClassName}
                compact={props.compact}
                environmentId={props.environmentId}
                highlighted
                icon={props.icon}
                iconSubtleColor={props.iconSubtleColor}
                label={props.label}
                showIcon={props.showIcon}
                themeAppearance={props.themeAppearance}
                toolIcon={props.toolIcon}
                surfaceIconHash={props.surfaceIconHash}
              />
            </NativeAnimated.View>
          </MaskedView>
        </NativeAnimated.View>
      ) : null}
    </View>
  );
}

// Animate only fresh rows; virtualization remounts old rows during scrolling.
const FRESH_ROW_WINDOW_MS = 3_000;
function isFreshRow(createdAt: string): boolean {
  const timestamp = Date.parse(createdAt);
  return Number.isFinite(timestamp) && Date.now() - timestamp < FRESH_ROW_WINDOW_MS;
}

// Match min-h-8; disable exact sizing when native accessibility scaling can exceed it.
const WORK_ROW_HEIGHT = THREAD_WORK_ROW_MIN_HEIGHT;
const WORK_ROW_GAP = 1;
const WORK_LOG_BOTTOM_MARGIN = 3.5;
const WORK_GROUP_MAX_HEIGHT = 256;
const WORK_GROUP_EDGE_FADE_HEIGHT = 12;

export const WORK_GROUP_TOGGLE_HEIGHT = EXPANDABLE_ROW_MIN_HEIGHT;

function workLogRowsHeight(
  activities: ReadonlyArray<ThreadFeedActivity>,
  rowHeight = WORK_ROW_HEIGHT,
): number {
  return activities.length * rowHeight + Math.max(0, activities.length - 1) * WORK_ROW_GAP;
}

export function collapsedWorkLogHeight(
  activities: ReadonlyArray<ThreadFeedActivity>,
  continues = false,
): number {
  const bottomMargin = continues ? 0 : WORK_LOG_BOTTOM_MARGIN;
  if (activities.length === 0) {
    return 0;
  }
  if (activities[0]?.projectedItem.item.type === "subagent") {
    return bottomMargin + WORK_ROW_HEIGHT;
  }
  const height = workLogRowsHeight(activities);
  return (
    bottomMargin +
    (activities[0]?.groupedToolDetail ? Math.min(height, WORK_GROUP_MAX_HEIGHT) : height)
  );
}

interface ThreadWorkLogProps {
  readonly continuesWorkLog?: boolean | undefined;
  readonly activities: ReadonlyArray<ThreadFeedActivity>;
  readonly anchorKey: string;
  readonly environmentId: EnvironmentId;
  readonly threadId: ThreadId;
  readonly detailRef?: ScopedThreadRef | null | undefined;
  readonly workspaceRoot?: string | null | undefined;
  readonly copiedRowId: string | null;
  readonly expandedRows: Readonly<Record<string, boolean>>;
  readonly rowSizing: ReturnType<typeof deriveThreadWorkLogSizing>;
  readonly scrollPositions: Map<string, ThreadWorkGroupScrollPosition>;
  readonly iconSubtleColor: ColorValue;
  readonly edgeFadeColor: string;
  readonly themeAppearance: "light" | "dark";
  readonly onCopyRow: (rowId: string, value: string) => void;
  /** `groupId` is the group a lone call stands in for; it opens and closes with the row. */
  readonly onToggleRow: (rowId: string, anchorKey: string, groupId?: string) => void;
  readonly renderImage: MarkdownImageRenderer;
  readonly renderReasoning: (text: string) => ReactNode;
  readonly onPressPreview: (source: FilePreviewSource) => void;
  readonly onOpenLiveView?: (target: {
    readonly surface: "browser" | "desktop";
    readonly threadId: ThreadId;
  }) => void;
}

interface ThreadWorkLogRowConfig {
  readonly anchorKey: string;
  readonly copiedRowId: string | null;
  readonly expandedRows: Readonly<Record<string, boolean>>;
  readonly environmentId: EnvironmentId;
  readonly threadId: ThreadId;
  readonly detailRef: ScopedThreadRef | null | undefined;
  readonly workspaceRoot: string | null | undefined;
  readonly iconSubtleColor: ColorValue;
  readonly onCopyRow: (rowId: string, value: string) => void;
  readonly onToggleRow: (rowId: string, anchorKey: string, groupId?: string) => void;
  readonly renderImage: MarkdownImageRenderer;
  readonly renderReasoning: (text: string) => ReactNode;
  readonly onPressPreview: (source: FilePreviewSource) => void;
  readonly onOpenLiveView?: ThreadWorkLogProps["onOpenLiveView"];
  readonly themeAppearance: "light" | "dark";
}

const LiveReasoningMarkdown = memo(function LiveReasoningMarkdown(props: {
  readonly detailRef: ScopedThreadRef | null | undefined;
  readonly row: ThreadFeedActivity;
  readonly fallbackText: string;
  readonly renderReasoning: (text: string) => ReactNode;
}) {
  const streaming =
    props.row.projectedItem.item.type === "reasoning" &&
    props.row.projectedItem.item.streaming === true;
  const liveText = useReasoningText(
    streaming ? (props.detailRef ?? null) : null,
    props.row.projectedItem,
  );
  return <>{props.renderReasoning(liveText ?? props.fallbackText)}</>;
});

export function ThreadWorkLog(props: ThreadWorkLogProps) {
  const rowConfig = useMemo<ThreadWorkLogRowConfig>(
    () => ({
      anchorKey: props.anchorKey,
      copiedRowId: props.copiedRowId,
      expandedRows: props.expandedRows,
      environmentId: props.environmentId,
      threadId: props.threadId,
      detailRef: props.detailRef,
      workspaceRoot: props.workspaceRoot,
      iconSubtleColor: props.iconSubtleColor,
      onCopyRow: props.onCopyRow,
      onToggleRow: props.onToggleRow,
      renderImage: props.renderImage,
      renderReasoning: props.renderReasoning,
      onPressPreview: props.onPressPreview,
      onOpenLiveView: props.onOpenLiveView,
      themeAppearance: props.themeAppearance,
    }),
    [
      props.anchorKey,
      props.copiedRowId,
      props.expandedRows,
      props.environmentId,
      props.threadId,
      props.detailRef,
      props.workspaceRoot,
      props.iconSubtleColor,
      props.onCopyRow,
      props.onToggleRow,
      props.renderImage,
      props.renderReasoning,
      props.onPressPreview,
      props.onOpenLiveView,
      props.themeAppearance,
    ],
  );

  if (props.activities.length === 0) {
    return null;
  }

  const plan = props.activities[0]?.projectedItem.item;
  if (plan?.type === "proposed_plan") {
    return (
      <ProposedPlanCard
        environmentId={props.environmentId}
        threadId={props.threadId}
        workspaceRoot={props.workspaceRoot}
        markdown={plan.markdown}
        renderMarkdown={props.renderReasoning}
      />
    );
  }

  if (props.activities[0]?.projectedItem.item.type === "subagent") {
    return <ThreadSubagentGroup {...props} />;
  }

  if (
    props.activities[0]?.groupedToolDetail &&
    props.activities.every((row) => row.projectedItem.item.type === "reasoning")
  ) {
    return (
      <ScrollView nestedScrollEnabled className="ml-7 max-h-96 py-1">
        {props.activities.map((row) => (
          <View key={row.id}>
            <LiveReasoningMarkdown
              detailRef={props.detailRef}
              row={row}
              fallbackText={row.workEntry.detail ?? ""}
              renderReasoning={props.renderReasoning}
            />
          </View>
        ))}
      </ScrollView>
    );
  }

  return (
    <WorkLogBlock continues={props.continuesWorkLog}>
      {props.activities[0]?.groupedToolDetail ? (
        <ThreadWorkGroupList
          activities={props.activities}
          edgeFadeColor={props.edgeFadeColor}
          expandedRows={props.expandedRows}
          groupId={props.anchorKey}
          rowSizing={props.rowSizing}
          scrollPositions={props.scrollPositions}
          rowConfig={rowConfig}
        />
      ) : (
        <WorkLogRows>
          {props.activities.map((row) => (
            <ThreadWorkLogRow
              key={row.id}
              row={row}
              anchorKey={rowConfig.anchorKey}
              copied={rowConfig.copiedRowId === row.id}
              expanded={rowConfig.expandedRows[row.id] ?? false}
              environmentId={rowConfig.environmentId}
              threadId={rowConfig.threadId}
              detailRef={rowConfig.detailRef}
              workspaceRoot={rowConfig.workspaceRoot}
              iconSubtleColor={rowConfig.iconSubtleColor}
              onCopyRow={rowConfig.onCopyRow}
              onToggleRow={rowConfig.onToggleRow}
              renderImage={rowConfig.renderImage}
              renderReasoning={rowConfig.renderReasoning}
              onPressPreview={rowConfig.onPressPreview}
              {...(rowConfig.onOpenLiveView === undefined
                ? {}
                : { onOpenLiveView: rowConfig.onOpenLiveView })}
              themeAppearance={rowConfig.themeAppearance}
            />
          ))}
        </WorkLogRows>
      )}
    </WorkLogBlock>
  );
}

function ThreadWorkGroupList(props: {
  readonly activities: ReadonlyArray<ThreadFeedActivity>;
  readonly edgeFadeColor: string;
  readonly expandedRows: Readonly<Record<string, boolean>>;
  readonly groupId: string;
  readonly rowSizing: ReturnType<typeof deriveThreadWorkLogSizing>;
  readonly scrollPositions: Map<string, ThreadWorkGroupScrollPosition>;
  readonly rowConfig: ThreadWorkLogRowConfig;
}) {
  const estimatedRowsHeight = workLogRowsHeight(
    props.activities,
    props.rowSizing.estimatedRowHeight,
  );
  const [initialPosition] = useState(() => {
    const position = props.scrollPositions.get(props.groupId);
    return props.activities.some((row) => row.id === position?.rowId) ? position : undefined;
  });
  const [initialScrollIndex] = useState(() =>
    resolveThreadWorkGroupInitialScroll(props.activities, initialPosition),
  );
  const [restoringPosition, setRestoringPosition] = useState(initialScrollIndex !== undefined);
  const listRef = useRef<LegendListRef>(null);
  const loadedRef = useRef(false);
  const userScrollingRef = useRef(false);
  const pendingAppendHeightRef = useRef<number | null>(null);
  const previousContent = useRef({
    rows: props.activities,
    height: Math.max(estimatedRowsHeight, initialPosition?.contentHeight ?? 0),
    expandedRows: props.expandedRows,
  });
  const [measuredContent, setMeasuredContent] = useState(() => ({
    height: Math.max(estimatedRowsHeight, initialPosition?.contentHeight ?? 0),
    rowCount: props.activities.length,
  }));
  const contentHeight = Math.max(
    1,
    measuredContent.height +
      Math.max(0, props.activities.length - measuredContent.rowCount) *
        (props.rowSizing.estimatedRowHeight + WORK_ROW_GAP),
  );
  const height = Math.min(contentHeight, WORK_GROUP_MAX_HEIGHT);
  const scrollOffset = useSharedValue(initialPosition?.scrollOffset ?? 0);
  const sharedValues = { scrollOffset };

  const topFadeStyle = useAnimatedStyle(() => ({
    opacity: Math.min(1, Math.max(0, scrollOffset.value) / WORK_GROUP_EDGE_FADE_HEIGHT),
  }));
  const bottomFadeStyle = useAnimatedStyle(() => ({
    opacity: Math.min(
      1,
      Math.max(0, contentHeight - height - scrollOffset.value) / WORK_GROUP_EDGE_FADE_HEIGHT,
    ),
  }));
  const rememberPosition = () => {
    if (!loadedRef.current) return;
    const state = listRef.current?.getState();
    const position = state && resolveWorkGroupScrollAnchor(state);
    if (!state || !position) return;
    props.scrollPositions.set(props.groupId, {
      ...position,
      contentHeight: state.contentLength,
    });
  };
  const finishPendingAppend = () => {
    const targetHeight = pendingAppendHeightRef.current;
    const state = listRef.current?.getState();
    if (
      targetHeight !== null &&
      state &&
      !userScrollingRef.current &&
      Math.abs(state.scrollLength - targetHeight) <= 1
    ) {
      pendingAppendHeightRef.current = null;
      void listRef.current?.scrollToEnd({ animated: false });
    }
  };
  // LegendList notifies from child layout effects. Effect Events see the
  // committed rows before those effects run, unlike a parent layout-effect ref.
  const onContentSizeChange = useEffectEvent((nextHeight: number) => {
    const previous = previousContent.current;
    const detailsChanged = previous.expandedRows !== props.expandedRows;
    const followAppend =
      loadedRef.current &&
      shouldFollowThreadWorkGroupAppend({
        previousRows: previous.rows,
        rows: props.activities,
        previousContentHeight: previous.height,
        contentHeight: nextHeight,
        viewportHeight: Math.min(previous.height, WORK_GROUP_MAX_HEIGHT),
        scrollOffset: scrollOffset.value,
        detailsChanged,
        userScrolling: userScrollingRef.current,
      });
    previousContent.current = {
      rows: props.activities,
      height: nextHeight,
      expandedRows: props.expandedRows,
    };
    setMeasuredContent((current) =>
      current.height === nextHeight && current.rowCount === props.activities.length
        ? current
        : { height: nextHeight, rowCount: props.activities.length },
    );
    if (followAppend) {
      pendingAppendHeightRef.current = Math.min(nextHeight, WORK_GROUP_MAX_HEIGHT);
    } else if (detailsChanged || userScrollingRef.current || previous.rows !== props.activities) {
      pendingAppendHeightRef.current = null;
    } else if (pendingAppendHeightRef.current !== null) {
      pendingAppendHeightRef.current = Math.min(nextHeight, WORK_GROUP_MAX_HEIGHT);
    }
    finishPendingAppend();
    rememberPosition();
  });
  // Native ScrollView reports size after LegendList lays out rows. Use LegendList's JS size
  // so group height and row measurements settle in the same commit.
  useLayoutEffect(() => {
    const list = listRef.current;
    if (!list) return;
    const unsubscribe = list.getState().listen("totalSize", () => {
      onContentSizeChange(list.getState().contentLength);
    });
    onContentSizeChange(list.getState().contentLength);
    return unsubscribe;
  }, []);
  const getFixedItemSize = (row: ThreadFeedActivity, index: number) =>
    props.expandedRows[row.id] || row.prominent || props.rowSizing.fixedRowHeight === undefined
      ? undefined
      : props.rowSizing.fixedRowHeight + (index < props.activities.length - 1 ? WORK_ROW_GAP : 0);
  const renderItem = ({ item, index }: { item: ThreadFeedActivity; index: number }) => (
    <View className={index < props.activities.length - 1 ? "pb-px" : undefined}>
      <ThreadWorkLogRow
        row={item}
        anchorKey={props.rowConfig.anchorKey}
        copied={props.rowConfig.copiedRowId === item.id}
        expanded={props.rowConfig.expandedRows[item.id] ?? false}
        environmentId={props.rowConfig.environmentId}
        threadId={props.rowConfig.threadId}
        detailRef={props.rowConfig.detailRef}
        workspaceRoot={props.rowConfig.workspaceRoot}
        iconSubtleColor={props.rowConfig.iconSubtleColor}
        onCopyRow={props.rowConfig.onCopyRow}
        onToggleRow={props.rowConfig.onToggleRow}
        renderImage={props.rowConfig.renderImage}
        renderReasoning={props.rowConfig.renderReasoning}
        onPressPreview={props.rowConfig.onPressPreview}
        {...(props.rowConfig.onOpenLiveView === undefined
          ? {}
          : { onOpenLiveView: props.rowConfig.onOpenLiveView })}
        themeAppearance={props.rowConfig.themeAppearance}
      />
    </View>
  );

  return (
    <View style={{ height, overflow: "hidden" }}>
      {/* oxlint-disable-next-line goat/require-registered-list-scroll -- Nested in a fixed-height card inside the thread feed, which owns the header's scroll view. */}
      <AnimatedLegendList
        ref={listRef}
        data={props.activities}
        keyExtractor={workLogRowKey}
        estimatedItemSize={props.rowSizing.estimatedRowHeight + WORK_ROW_GAP}
        getFixedItemSize={getFixedItemSize}
        initialScrollIndex={initialScrollIndex}
        // 50px bootstrap overscan may leave expanded details unmeasured until after scroll restoration.
        alwaysRender={
          restoringPosition && initialPosition ? { keys: [initialPosition.rowId] } : undefined
        }
        recycleItems={false}
        extraData={props.rowConfig}
        renderItem={renderItem}
        sharedValues={sharedValues}
        onLayout={finishPendingAppend}
        onLoad={() => {
          loadedRef.current = true;
          setRestoringPosition(false);
          rememberPosition();
        }}
        onScroll={rememberPosition}
        onScrollBeginDrag={() => {
          userScrollingRef.current = true;
          pendingAppendHeightRef.current = null;
        }}
        onScrollEndDrag={() => {
          userScrollingRef.current = false;
        }}
        onMomentumScrollBegin={() => {
          userScrollingRef.current = true;
          pendingAppendHeightRef.current = null;
        }}
        onMomentumScrollEnd={() => {
          userScrollingRef.current = false;
          rememberPosition();
        }}
        maintainVisibleContentPosition
        nestedScrollEnabled
        directionalLockEnabled
        showsVerticalScrollIndicator
        scrollsToTop={false}
        bounces={false}
        keyboardShouldPersistTaps="handled"
        style={{ height }}
      />
      <Animated.View
        pointerEvents="none"
        className="absolute inset-x-0 top-0"
        style={[{ height: WORK_GROUP_EDGE_FADE_HEIGHT }, topFadeStyle]}
      >
        <EdgeFade color={props.edgeFadeColor} direction="down" />
      </Animated.View>
      <Animated.View
        pointerEvents="none"
        className="absolute inset-x-0 bottom-0"
        style={[{ height: WORK_GROUP_EDGE_FADE_HEIGHT }, bottomFadeStyle]}
      >
        <EdgeFade color={props.edgeFadeColor} direction="up" />
      </Animated.View>
    </View>
  );
}

function EdgeFade(props: { readonly color: string; readonly direction: "up" | "down" }) {
  const gradientId = `work-group-fade-${useId().replaceAll(":", "")}`;
  return (
    <Svg width="100%" height="100%">
      <Defs>
        <LinearGradient id={gradientId} x1="0%" x2="0%" y1="0%" y2="100%">
          <Stop
            offset={0}
            stopColor={props.color}
            stopOpacity={props.direction === "down" ? 1 : 0}
          />
          <Stop
            offset={1}
            stopColor={props.color}
            stopOpacity={props.direction === "down" ? 0 : 1}
          />
        </LinearGradient>
      </Defs>
      <Rect width="100%" height="100%" fill={`url(#${gradientId})`} />
    </Svg>
  );
}

function workLogRowKey(row: ThreadFeedActivity): string {
  return row.id;
}

function WorkspacePreparationRetryButton(props: {
  readonly environmentId: EnvironmentId;
  readonly threadId: ThreadId;
  readonly runId: RunId;
}) {
  const retryable = useAtomValue(
    environmentThreadDetails.quietThreadAtom(scopeThreadRef(props.environmentId, props.threadId)),
    (thread) => {
      const run = thread?.projection.runs.find((candidate) => candidate.id === props.runId);
      return run?.status === "failed" && run.workspacePreparation !== undefined;
    },
  );
  const retry = useAtomCommand(threadEnvironment.retryWorkspacePreparation, "retry setup");
  const [busy, setBusy] = useState(false);
  if (!retryable) return null;
  return (
    <View className="ml-7 mt-2">
      <Button
        label="Retry"
        tone="secondary"
        accessibilityLabel="Retry workspace preparation"
        disabled={busy}
        onPress={() => {
          setBusy(true);
          void Haptics.selectionAsync();
          void retry({
            environmentId: props.environmentId,
            input: { threadId: props.threadId, runId: props.runId },
          }).finally(() => setBusy(false));
        }}
        icon="arrow.clockwise"
      />
    </View>
  );
}

interface SetupScriptSkipProps {
  readonly environmentId: EnvironmentId;
  readonly threadId: ThreadId;
  readonly runId: RunId;
  readonly approval: { readonly name: string; readonly command: string; readonly digest: string };
}

export function setupScriptSkipCopy(locale: string) {
  return locale.toLowerCase().startsWith("ko")
    ? { label: "설정 건너뛰고 계속", confirm: "설정 스크립트를 실행하지 않고 이 대화를 다시 시작할까요?", cancel: "취소", remote: "이 대화가 실행되는 호스트에서 설정을 건너뛰고 다시 시도하세요." }
    : { label: "Continue without setup", confirm: "Retry this thread without running the setup script?", cancel: "Cancel", remote: "To continue without setup, retry on the host that owns this thread." };
}

function CurrentSetupScriptSkipButton(props: SetupScriptSkipProps & { readonly itemId: string }) {
  const current = useAtomValue(
    environmentThreadDetails.quietThreadAtom(scopeThreadRef(props.environmentId, props.threadId)),
    (thread) => {
      const projection = thread?.projection;
      if (!projection) return false;
      const failures = projection.turnItems.filter((item) => item.type === "error");
      const latest = failures.at(-1);
      return latest?.id === props.itemId && !projection.runs.some((run) =>
        DateTime.toEpochMillis(run.requestedAt) > DateTime.toEpochMillis(latest.updatedAt));
    },
  );
  return current ? <SetupScriptSkipButton {...props} /> : null;
}

export function SetupScriptSkipButton(props: SetupScriptSkipProps) {
  const retry = useAtomCommand(threadEnvironment.retryWorkspacePreparation, "skip setup");
  const locale = useFormattingLocale();
  const copy = setupScriptSkipCopy(locale);
  const [busy, setBusy] = useState(false);
  const remote = decodeRemoteMachineThreadId(props.threadId) !== null;
  return (
    <View className="ml-7 mt-2 gap-1">
      <Text selectable className="text-sm text-foreground">{props.approval.name}</Text>
      <Text selectable className="font-mono text-xs text-foreground">{props.approval.command}</Text>
      <Text selectable className="font-mono text-xs text-foreground-muted">SHA-256: {props.approval.digest.slice(0, 12)}</Text>
      {remote ? <Text className="text-sm text-foreground-muted">{copy.remote}</Text> : <Button label={copy.label} tone="secondary" disabled={busy} onPress={() => {
        Alert.alert(
          copy.label,
          copy.confirm,
          [
            { text: copy.cancel, style: "cancel" },
            { text: copy.label, onPress: () => {
              setBusy(true);
              void retry({ environmentId: props.environmentId, input: {
                threadId: props.threadId, runId: props.runId, skipSetup: true,
              } }).finally(() => setBusy(false));
            } },
          ],
        );
      }} />}
    </View>
  );
}

const ThreadWorkLogRow = memo(function ThreadWorkLogRow(
  props: Omit<
    ThreadWorkLogProps,
    | "continuesWorkLog"
    | "activities"
    | "copiedRowId"
    | "edgeFadeColor"
    | "expandedRows"
    | "rowSizing"
    | "scrollPositions"
  > & {
    readonly row: ThreadFeedActivity;
    readonly copied: boolean;
    readonly expanded: boolean;
  },
) {
  const { row, expanded } = props;
  const openLinkedThread = useOpenLinkedThread();
  const navigation = useNavigation();
  const isCommandExecution = row.projectedItem.item.type === "command_execution";
  const streamsOutput =
    useCommandOutputStreaming(props.environmentId, expanded && isCommandExecution) &&
    isCommandExecution;
  const fetchedDetail = useTurnItemDetail(
    expanded && row.fetchesDetail && !streamsOutput
      ? { environmentId: props.environmentId, row: row.projectedItem }
      : null,
  );
  const failureItem = row.projectedItem.item;
  if (failureItem.type === "error" && failureItem.status === "failed") {
    const warning = failureItem.failure.class === "usage_limit";
    const timestamp = new Date(row.createdAt);
    const resetAt = failureItem.failure.resetAt;
    // The reset time is the viewer's local time; naming the zone keeps it unambiguous.
    const resetTime = resetAt
      ? `${new Date(resetAt).toLocaleString(undefined, {
          month: "short",
          day: "numeric",
          hour: "numeric",
          minute: "2-digit",
        })} (${new Intl.DateTimeFormat().resolvedOptions().timeZone})`
      : null;
    const label = warning
      ? `Usage limit reached.${resetTime ? ` Retry after ${resetTime}.` : ""}`
      : row.summary;
    return (
      <WorkLogPressable
        accessibilityLabel={warning ? label : `${row.summary}: ${failureItem.failure.message}`}
        accessibilityHint="Long press to copy."
        onLongPress={() => props.onCopyRow(row.id, row.getCopyText())}
      >
        <View className="flex-1 py-1">
          <View className="flex-row items-center gap-1.5">
            <WorkLogIconSlot>
              <WorkLogIcon
                icon="exclamationmark.circle"
                color={props.iconSubtleColor}
                colorClassName={warning ? "accent-warning-foreground" : "accent-danger-foreground"}
              />
            </WorkLogIconSlot>
            <Text
              className={
                warning
                  ? "min-w-0 flex-1 font-goat-medium text-sm text-warning-foreground"
                  : "min-w-0 flex-1 font-goat-medium text-sm text-adaptive-rose-600-400"
              }
            >
              {label}
            </Text>
            {props.copied ? (
              <Text className="pr-1 font-goat-medium text-3xs text-adaptive-emerald-600-400">
                Copied
              </Text>
            ) : null}
            <Text
              accessibilityLabel={timestamp.toLocaleString()}
              className="shrink-0 text-xs text-foreground-tertiary"
            >
              {timestamp.toLocaleString(undefined, {
                month: "short",
                day: "numeric",
                hour: "numeric",
                minute: "2-digit",
              })}
            </Text>
          </View>
          {!warning ? (
            <Text selectable className="ml-7 text-sm text-foreground">
              {failureItem.failure.message}
            </Text>
          ) : null}
          {failureItem.failure.log ? (
            <Text
              selectable
              className="ml-7 mt-1 font-mono text-xs leading-snug text-foreground-muted"
            >
              {failureItem.failure.log}
            </Text>
          ) : null}
          {failureItem.failure.code === ORCHESTRATION_V2_WORKSPACE_PREPARATION_FAILURE_CODE &&
          failureItem.runId !== null ? (
            <WorkspacePreparationRetryButton
              environmentId={props.environmentId}
              threadId={failureItem.threadId}
              runId={failureItem.runId}
            />
          ) : null}
          {failureItem.failure.code === "setup_script" && failureItem.failure.retryable === true &&
          failureItem.failure.setupScriptApproval && failureItem.runId !== null ? (
            <CurrentSetupScriptSkipButton environmentId={props.environmentId} threadId={failureItem.threadId}
              itemId={failureItem.id} runId={failureItem.runId} approval={failureItem.failure.setupScriptApproval} />
          ) : null}
        </View>
      </WorkLogPressable>
    );
  }
  const notifiedSubagentThreadId =
    row.projectedItem.item.type === "notification"
      ? notificationChildThreadId(row.projectedItem.item.source)
      : undefined;
  const hasHistory = hasComputerUseHistory(row.projectedItem.item);
  const screenCell = parseScreenCellEntry(row.projectedItem.item, row.workEntry.toolLifecycleStatus);
  const screenCellLiveView: ScreenCellLiveViewAction | undefined =
    screenCell !== null && screenCell.status === "running"
      ? {
          active: true,
          kind:
            screenCell.targetKind === "site" || screenCell.targetKind === "browser"
              ? "browser"
              : "desktop",
          onOpenLiveView: () => {
            const surface =
              screenCell.targetKind === "site" || screenCell.targetKind === "browser"
                ? "browser"
                : "desktop";
            if (props.onOpenLiveView) {
              props.onOpenLiveView({
                surface,
                threadId: row.projectedItem.sourceThreadId,
              });
              return;
            }
            navigation.navigate("ThreadBrowserPreview", {
              environmentId: String(props.environmentId),
              threadId: String(row.projectedItem.sourceThreadId),
              surface,
            });
          },
        }
      : undefined;
  // Only a running cell keeps its card open (for live view); finished cells fold like any tool call.
  const inlineScreenCell = screenCell !== null && screenCellLiveView?.active === true;
  const collapsedScreenshotCount =
    screenCell !== null && !inlineScreenCell && !expanded ? screenCell.images.length : 0;
  const canExpand =
    (inlineScreenCell ? false : row.canExpand || hasHistory || screenCell !== null) &&
    notifiedSubagentThreadId === undefined;
  const reasoning = row.projectedItem.item.type === "reasoning" ? row.projectedItem.item : null;
  const fetchedItem = fetchedDetail.data?.item ?? null;
  const isRead = toolGroupAction(row.workEntry) === "read";
  const shownItem = fetchedItem ?? row.projectedItem.item;
  const call =
    screenCell !== null
      ? null
      : expanded && !isRead && shownItem.type === "command_execution"
        ? toolCallLines({ command: shownItem.input })
        : expanded && !isRead && shownItem.type === "dynamic_tool"
          ? toolCallLines({ args: computerUseDisplayInput(shownItem.toolName, shownItem.input) })
          : expanded && shownItem.type === "file_search"
            ? toolCallLines({ args: { pattern: shownItem.pattern } })
            : expanded && shownItem.type === "web_search"
              ? toolCallLines({ args: { query: shownItem.patterns?.join(", ") } })
              : null;
  const failedExitCode =
    call && shownItem.type === "command_execution" && shownItem.exitCode
      ? shownItem.exitCode
      : null;
  // A failed edit keeps its text detail: its diffStr holds the provider's error.
  const inlineDiff =
    expanded &&
    row.projectedItem.item.type === "file_change" &&
    row.projectedItem.item.status !== "failed";
  const fullDetail =
    expanded &&
    screenCell === null &&
    !reasoning &&
    !call &&
    !inlineDiff &&
    !row.workEntry.questionAnswer
      ? fetchedItem && !isRead
        ? formatItemFullDetail(row.projectedItem, fetchedItem)
        : row.getFullDetail()
      : null;
  const outputImages = expanded ? turnItemOutputImages(shownItem) : [];
  const viewedImagePath = workEntryViewedImagePath(row.workEntry);
  const fetchedOutput =
    !expanded || streamsOutput
      ? null
      : shownItem.type === "file_search" || shownItem.type === "web_search"
        ? turnItemOutputText(shownItem)
        : fetchedItem
          ? (turnItemOutputText(fetchedItem) ??
            (outputImages.length > 0 || viewedImagePath ? null : "No output."))
          : fetchedDetail.error
            ? `Couldn't load output: ${fetchedDetail.error}`
            : row.fetchesDetail
              ? fetchedDetail.data
                ? "Output is no longer available."
                : "Loading output…"
              : null;
  const exitLine =
    failedExitCode === null ? null : (
      <Text className="mt-1.5 font-mono text-2xs leading-normal text-danger-foreground">
        exit {failedExitCode}
      </Text>
    );
  const toolPresentation = resolveWorkEntryToolPresentation(row.workEntry);
  const computerUse = computerUseRun(row.projectedItem.item);
  const screenCellInline = screenCell ? formatScreenCellInlineRow(screenCell) : null;
  const screenCellSurface = screenCell ? screenCellSurfaceKind(screenCell) : null;
  const previewText = relativizeWorkLabelPaths(
    row.groupStandIn?.label ??
      screenCellInline?.primary ??
      computerUse?.summary ??
      workEntryRowLabel(row.workEntry, false, props.workspaceRoot),
    row.workEntry.changedFiles,
    props.workspaceRoot,
  );
  const answerPreview = row.workEntry.questionAnswer
    ? getQuestionAnswerPreview(row.workEntry.questionAnswer)
    : null;
  const toolSummary =
    screenCellInline !== null
      ? screenCellInline.meta
      : workEntryToolSummary(row.workEntry.structuredPayload);
  const accessiblePreview = [previewText, answerPreview, toolSummary].filter(Boolean).join(": ");
  const displayText = relativizeWorkLabelPaths(
    row.groupStandIn?.label ??
      screenCellInline?.primary ??
      workEntryRowLabel(row.workEntry, expanded, props.workspaceRoot),
    row.workEntry.changedFiles,
    props.workspaceRoot,
  );
  const isSystemNotice = row.projectedItem.item.type === "system_notice";
  if (isSystemNotice && isSessionClearedEntryId(row.projectedItem.item.id)) {
    return <SessionClearedDividerRow entryId={row.projectedItem.item.id} />;
  }
  const isUsageLimit =
    row.projectedItem.item.type === "error" &&
    row.projectedItem.item.failure.class === "usage_limit" &&
    row.projectedItem.item.status !== "completed";
  const iconIsDestructive =
    !isSystemNotice && !isUsageLimit && (row.icon === "alert" || row.icon === "warning");
  const failed = row.status === "failure";
  // A pid-only call names its app in its observation's output, which the wire item carries.
  const observedApp =
    computerUse && row.projectedItem.item.type === "dynamic_tool"
      ? computerUseObservedApp(row.projectedItem.item.output)
      : null;
  const computerUseApp = computerUse ? computerUseAppName(computerUse.app, observedApp) : null;
  const toolIcon =
    screenCellSurface !== null
      ? undefined
      : (row.workEntry.toolIcon ??
        row.workEntry.toolSource?.icon ??
        (computerUse ? computerUseAppToolIcon(computerUse.app, observedApp) : undefined));
  const icon: WorkContentIcon = reasoning
    ? "thought"
    : screenCellSurface !== null
      ? screenCellSurface === "browser"
        ? "browser"
        : screenCellSurface === "phone"
          ? "device"
          : "computer"
      : (toolPresentation?.icon ?? workRowSymbolName(row.icon));
  const lineCounts = fileChangeLineCounts(row.projectedItem.item);

  return (
    <Animated.View
      layout={WORK_LOG_LAYOUT_TRANSITION}
      className="overflow-hidden"
      {...(isFreshRow(row.createdAt) ? { entering: WORK_LOG_FRESH_ROW_ENTER_TRANSITION } : {})}
    >
      <WorkLogPressable
        accessibilityRole={
          notifiedSubagentThreadId !== undefined ? "link" : canExpand ? "button" : undefined
        }
        accessibilityLabel={
          (computerUseApp === null ? "" : `${computerUseApp}: `) +
          (lineCounts
            ? `${accessiblePreview}, ${lineCountsAccessibilityText(lineCounts)}${failed ? ", tool call failed" : ""}`
            : failed
              ? `${accessiblePreview}, tool call failed`
              : accessiblePreview)
        }
        accessibilityHint={
          notifiedSubagentThreadId !== undefined
            ? "Opens this agent's thread. Long press to copy."
            : canExpand
              ? `Double tap to ${expanded ? "hide" : "show"} full details. Long press to copy.`
              : "Long press to copy."
        }
        accessibilityState={canExpand ? { expanded } : undefined}
        onPress={() => {
          if (notifiedSubagentThreadId !== undefined) {
            openLinkedThread({
              environmentId: String(props.environmentId),
              threadId: String(notifiedSubagentThreadId),
            });
            return;
          }
          if (canExpand) {
            void Haptics.selectionAsync();
            props.onToggleRow(row.id, props.anchorKey, row.groupStandIn?.groupId);
          }
        }}
        onLongPress={() => props.onCopyRow(row.id, row.getCopyText())}
      >
        {row.live && !expanded ? (
          <ShimmeringWorkContent
            environmentId={props.environmentId}
            icon={icon}
            iconSubtleColor={props.iconSubtleColor}
            label={toolSummary ? `${displayText}  ${toolSummary}` : displayText}
            showIcon
            themeAppearance={props.themeAppearance}
            toolIcon={toolIcon}
            surfaceIconHash={screenCell?.iconHash ?? null}
          />
        ) : (
          <>
            <WorkLogIconSlot>
              {toolIcon ? (
                <ToolActivityIconView
                  environmentId={props.environmentId}
                  icon={toolIcon}
                  fallback={icon}
                  fallbackColor={props.iconSubtleColor}
                  themeAppearance={props.themeAppearance}
                />
              ) : (
                <WorkLogIcon
                  icon={icon}
                  color={props.iconSubtleColor}
                  environmentId={props.environmentId}
                  surfaceIconHash={screenCell?.iconHash ?? null}
                  colorClassName={
                    isUsageLimit
                      ? "accent-warning-foreground"
                      : iconIsDestructive
                        ? "accent-adaptive-rose-600-400"
                        : failed
                          ? "accent-danger-foreground/40"
                          : undefined
                  }
                />
              )}
            </WorkLogIconSlot>
            <WorkLogLabel
              tone={isUsageLimit ? "warning" : iconIsDestructive ? "danger" : "default"}
            >
              {displayText}
              {answerPreview ? (
                <Text
                  className={
                    !expanded &&
                    row.workEntry.questionAnswer &&
                    hasQuestionAnswer(row.workEntry.questionAnswer)
                      ? "text-foreground"
                      : "text-foreground-tertiary"
                  }
                >{`  ${answerPreview}`}</Text>
              ) : null}
              {toolSummary ? (
                <Text className="text-foreground-tertiary">{`  ${toolSummary}`}</Text>
              ) : null}
            </WorkLogLabel>
          </>
        )}

        <View className="shrink-0 flex-row items-center gap-px">
          {props.copied ? (
            <Text className="pr-1 font-goat-medium text-3xs text-adaptive-emerald-600-400">
              Copied
            </Text>
          ) : null}
          {lineCounts ? (
            <View className="pr-1">
              <PullRequestDiffStats
                additions={lineCounts.additions}
                deletions={lineCounts.deletions}
                compact
              />
            </View>
          ) : null}
          {failed && toolIcon !== undefined ? (
            <View
              className="h-4 w-4 items-center justify-center"
              accessibilityElementsHidden
              importantForAccessibility="no-hide-descendants"
            >
              <SymbolView
                name="xmark"
                size={11}
                tintColorClassName="accent-danger-foreground/40"
                type="monochrome"
              />
            </View>
          ) : null}
          {collapsedScreenshotCount > 0 ? (
            <View
              className="h-4 w-4 items-center justify-center"
              accessibilityElementsHidden
              importantForAccessibility="no-hide-descendants"
            >
              <SymbolView
                name="photo"
                size={11}
                tintColor={props.iconSubtleColor}
                type="monochrome"
              />
            </View>
          ) : null}
          <View className="h-4 w-4 items-center justify-center">
            {canExpand ? (
              <ThreadDisclosureChevron
                expanded={expanded}
                collapsedDirection="down"
                size={11}
                tintColor={props.iconSubtleColor}
              />
            ) : null}
          </View>
        </View>
      </WorkLogPressable>

      {hasHistory || screenCell !== null
        ? threadComputerUseEntry(
            props.environmentId,
            row.projectedItem,
            computerUse,
            row.workEntry.toolLifecycleStatus,
            expanded,
            props.onPressPreview,
            screenCellLiveView,
          )
        : null}
      {expanded &&
      (reasoning ||
        inlineDiff ||
        fullDetail ||
        call ||
        fetchedOutput ||
        viewedImagePath ||
        outputImages.length > 0 ||
        row.workEntry.questionAnswer) ? (
        <Animated.View
          entering={WORK_LOG_DETAIL_ENTER_TRANSITION}
          exiting={WORK_LOG_DETAIL_EXIT_TRANSITION}
          layout={WORK_LOG_LAYOUT_TRANSITION}
          className={reasoning ? "ml-7 py-1" : "pb-1 pt-0.5"}
        >
          {row.workEntry.questionAnswer ? (
            <QuestionAnswerHistory
              environmentId={props.environmentId}
              answer={row.workEntry.questionAnswer}
            />
          ) : null}
          {viewedImagePath ? (
            <View className="pb-1.5">
              {props.renderImage({ href: viewedImagePath, alt: null, title: null })}
            </View>
          ) : null}
          {inlineDiff ? (
            <FileChangeInlineDiff environmentId={props.environmentId} row={row.projectedItem} />
          ) : null}
          <FilePreviewGallery
            value={outputImages.map((resource) => ({
              kind: "image",
              environmentId: props.environmentId,
              resource,
            }))}
          >
            {outputImages.map((resource) => (
              <View key={resource.index} className="pb-1.5">
                <ThreadMarkdownImage
                  environmentId={props.environmentId}
                  resource={resource}
                  alt={null}
                  onPressPreview={props.onPressPreview}
                />
              </View>
            ))}
          </FilePreviewGallery>
          <ScrollView
            nestedScrollEnabled
            directionalLockEnabled
            showsVerticalScrollIndicator
            className="max-h-60"
            contentContainerStyle={{ paddingRight: 8 }}
          >
            {reasoning ? (
              <LiveReasoningMarkdown
                detailRef={props.detailRef}
                row={row}
                fallbackText={reasoning.text}
                renderReasoning={props.renderReasoning}
              />
            ) : call ? (
              [
                commandCodeText(call.command, props.themeAppearance),
                ...(call.args ?? []).map(([key, value]) =>
                  key === "code" &&
                  shownItem.type === "dynamic_tool" &&
                  isJavaScriptReplTool(shownItem.toolName) ? (
                    <View key={key}>
                      <Text className="font-mono text-2xs leading-normal text-foreground-muted">
                        {key}
                      </Text>
                      <ReplCodeText code={value} theme={props.themeAppearance} />
                    </View>
                  ) : (
                    `${key} ${value}`
                  ),
                ),
                call.argsText,
              ]
                .filter((line) => Boolean(line))
                .map(
                  (line, index) =>
                    /* oxlint-disable react/no-array-index-key -- Log lines are stateless positions within this output. */ typeof line ===
                    "string" ? (
                      <Text
                        key={`${index}:${line}`}
                        selectable
                        className="font-mono text-2xs leading-normal text-foreground"
                      >
                        {line}
                      </Text>
                    ) : (
                      line
                    ) /* oxlint-enable react/no-array-index-key */,
                )
            ) : fullDetail ? (
              <Text selectable className="font-mono text-2xs leading-normal text-foreground-muted">
                {fullDetail}
              </Text>
            ) : null}
            {fetchedOutput ? (
              <Text
                selectable
                className={cn(
                  "font-mono text-2xs leading-normal text-foreground-muted",
                  (!call || call.command || call.args || call.argsText) && "mt-1.5",
                )}
              >
                {fetchedOutput}
              </Text>
            ) : null}
            {streamsOutput ? null : exitLine}
          </ScrollView>
          {streamsOutput ? (
            <>
              <ThreadCommandOutput
                environmentId={props.environmentId}
                threadId={row.projectedItem.sourceThreadId}
                itemId={row.projectedItem.sourceItemId}
                themeAppearance={props.themeAppearance}
              />
              {exitLine}
            </>
          ) : null}
        </Animated.View>
      ) : null}
    </Animated.View>
  );
});

export function ThreadWorkGroupToggle(props: {
  readonly environmentId: EnvironmentId;
  readonly rowSizing: ReturnType<typeof deriveThreadWorkLogSizing>;
  readonly expanded: boolean;
  readonly hiddenCount: number;
  readonly iconSubtleColor: import("react-native").ColorValue;
  readonly summary: string;
  readonly summaryKind: ToolGroupSummaryKind;
  readonly summaryToolIcon?: "browser" | "device" | "t3-code" | "pull-request" | "thought";
  readonly themeAppearance: "light" | "dark";
  readonly toolSurface?: import("@goat2/contracts").ToolActivitySurface;
  readonly toolIcon?: ToolActivityIcon;
  readonly hasFailure: boolean;
  readonly shimmer: boolean;
  readonly thought?: string | undefined;
  readonly detailRef?: ScopedThreadRef | null | undefined;
  readonly liveThoughtItem?: OrchestrationV2ProjectedTurnItem | undefined;
  readonly lineCounts?: WorkLogLineCounts | undefined;
  readonly trailing?: ReactNode;
  readonly onToggle: () => void;
}) {
  const liveReasoningText = useReasoningText(
    props.liveThoughtItem ? (props.detailRef ?? null) : null,
    props.liveThoughtItem,
  );
  const liveThought =
    liveReasoningText !== null && liveReasoningText.trim() !== ""
      ? compactWorkEntryText(liveThoughtLine(liveReasoningText))
      : undefined;
  const thought = liveThought || props.thought;
  const summaryLabel = props.lineCounts
    ? `${props.summary}, ${lineCountsAccessibilityText(props.lineCounts)}`
    : props.summary;
  const statusLabel = props.hasFailure ? `${summaryLabel}, tool call failed` : summaryLabel;
  const accessibilityLabel = thought ? `${thought} ${statusLabel}` : statusLabel;
  const icon: WorkContentIcon =
    props.summaryToolIcon ??
    (props.toolSurface
      ? workRowSymbolName(props.toolSurface)
      : toolGroupSummarySymbolName(props.summaryKind));

  return (
    <WorkLogBlock layout="group-header">
      {thought ? (
        <Pressable
          accessible={false}
          onPress={props.onToggle}
          className="flex-row items-start gap-1.5 rounded-md px-0.5 active:bg-subtle"
        >
          <WorkLogIconSlot>
            <WorkLogIcon icon="thought" color={props.iconSubtleColor} />
          </WorkLogIconSlot>
          <Text
            key={props.rowSizing.textSizeKey}
            selectable={false}
            numberOfLines={4}
            ellipsizeMode="tail"
            className="min-w-0 flex-1 py-0.5 text-sm text-foreground-muted"
          >
            {thought}
          </Text>
        </Pressable>
      ) : null}
      <View className="flex-row items-center">
        <View className="min-w-0 flex-1">
          <WorkLogPressable
            accessibilityRole="button"
            accessibilityState={{ expanded: props.expanded }}
            accessibilityLabel={accessibilityLabel}
            accessibilityHint={`Double tap to ${props.expanded ? "hide" : "show"} ${props.hiddenCount} tool ${props.hiddenCount === 1 ? "call" : "calls"}.`}
            onPress={() => {
              void Haptics.selectionAsync();
              props.onToggle();
            }}
            rowSizing={props.rowSizing}
            expandable
          >
            {props.shimmer ? (
              <ShimmeringWorkContent
                key={props.rowSizing.textSizeKey}
                environmentId={props.environmentId}
                icon={icon}
                iconSubtleColor={props.iconSubtleColor}
                label={props.summary}
                showIcon
                themeAppearance={props.themeAppearance}
                toolIcon={props.toolIcon}
              />
            ) : (
              <>
                <WorkLogIconSlot>
                  <ToolActivityIconView
                    environmentId={props.environmentId}
                    icon={props.toolIcon}
                    fallback={icon}
                    fallbackColor={props.iconSubtleColor}
                    themeAppearance={props.themeAppearance}
                  />
                </WorkLogIconSlot>
                <WorkLogLabel key={props.rowSizing.textSizeKey}>{props.summary}</WorkLogLabel>
                {props.lineCounts ? (
                  <PullRequestDiffStats
                    additions={props.lineCounts.additions}
                    deletions={props.lineCounts.deletions}
                    compact
                  />
                ) : null}
              </>
            )}
            <ThreadDisclosureChevron
              expanded={props.expanded}
              collapsedDirection="down"
              size={11}
              tintColor={props.iconSubtleColor}
            />
          </WorkLogPressable>
        </View>
        {props.trailing}
      </View>
    </WorkLogBlock>
  );
}

function lineCountsAccessibilityText(counts: WorkLogLineCounts): string {
  return `${counts.additions} ${counts.additions === 1 ? "line" : "lines"} added, ${counts.deletions} removed`;
}

export function ThreadThinkingRow(props: {
  readonly rowSizing: ReturnType<typeof deriveThreadWorkLogSizing>;
  readonly iconSubtleColor: ColorValue;
  readonly providerStartingLabel?: string | undefined;
}) {
  const label = props.providerStartingLabel ?? "Thinking";
  return (
    <View
      accessible
      accessibilityLabel={label}
      className="-mx-1 min-h-8 flex-row items-center px-1.5 py-0"
      style={{ minHeight: props.rowSizing.estimatedRowHeight }}
    >
      <ShimmeringWorkContent
        key={props.rowSizing.textSizeKey}
        icon="thought"
        iconSubtleColor={props.iconSubtleColor}
        label={label}
        showIcon
      />
    </View>
  );
}

function ToolActivityIconView(props: {
  readonly environmentId: EnvironmentId;
  readonly icon?: ToolActivityIcon;
  readonly fallback: WorkContentIcon;
  readonly fallbackColor: ColorValue;
  readonly themeAppearance: "light" | "dark";
}) {
  if (!props.icon) {
    return <WorkLogIcon icon={props.fallback} color={props.fallbackColor} />;
  }
  if (props.icon._tag === "website") {
    const source = toolActivityFaviconUrl(props.icon, props.themeAppearance, 32);
    return source ? (
      <ToolActivityImage
        key={source}
        source={source}
        fallback={props.fallback}
        color={props.fallbackColor}
        themeAppearance={props.themeAppearance}
      />
    ) : (
      <WorkLogIcon icon={props.fallback} color={props.fallbackColor} />
    );
  }
  if (props.icon._tag === "themed-logo") {
    const source =
      props.themeAppearance === "dark"
        ? (props.icon.logoUrlDark ?? props.icon.logoUrl)
        : props.icon.logoUrl;
    return (
      <ToolActivityImage
        key={source}
        source={source}
        fallback={props.fallback}
        color={props.fallbackColor}
        themeAppearance={props.themeAppearance}
      />
    );
  }
  return (
    <NativeAppToolActivityIcon
      environmentId={props.environmentId}
      app={props.icon.app}
      fallback={props.fallback}
      color={props.fallbackColor}
      themeAppearance={props.themeAppearance}
    />
  );
}

function NativeAppToolActivityIcon(props: {
  readonly environmentId: EnvironmentId;
  readonly app: Extract<ToolActivityIcon, { readonly _tag: "native-app" }>["app"];
  readonly fallback: WorkContentIcon;
  readonly color: ColorValue;
  readonly themeAppearance: "light" | "dark";
}) {
  const source = useAssetUrl(props.environmentId, {
    _tag: "native-app-icon",
    app: props.app,
  });
  return source ? (
    <ToolActivityImage
      key={source}
      source={source}
      fallback={props.fallback}
      color={props.color}
      themeAppearance={props.themeAppearance}
    />
  ) : (
    <WorkLogIcon icon={props.fallback} color={props.color} />
  );
}

function ToolActivityImage(props: {
  readonly source: string;
  readonly fallback: WorkContentIcon;
  readonly color: ColorValue;
  readonly themeAppearance: "light" | "dark";
}) {
  const [loaded, setLoaded] = useState(false);
  const [failed, setFailed] = useState(false);
  return (
    <View className="h-4 w-4 items-center justify-center overflow-hidden rounded-[3px] bg-screen">
      {!loaded || failed ? <WorkLogIcon icon={props.fallback} color={props.color} /> : null}
      {!failed ? (
        <View
          style={[
            StyleSheet.absoluteFill,
            props.themeAppearance === "light" ? { filter: [{ brightness: 0.7 }] } : undefined,
          ]}
        >
          <Image
            source={props.source}
            cachePolicy="memory-disk"
            contentFit="contain"
            style={[
              StyleSheet.absoluteFill,
              { opacity: loaded ? (props.themeAppearance === "dark" ? 0.7 : 1) : 0 },
            ]}
            onLoad={() => setLoaded(true)}
            onError={() => setFailed(true)}
          />
        </View>
      ) : null}
    </View>
  );
}

function toolGroupSummarySymbolName(kind: ToolGroupSummaryKind): WorkContentIcon {
  switch (kind) {
    case "pull-request":
    case "link-pr":
    case "unlink-pr":
    case "list-prs":
    case "watch-pr":
    case "unwatch-pr":
      return PullRequestGlyph.pullRequest;
    case "read":
    case "list":
      return "file";
    case "edit":
      return "diff";
    case "thread-create":
      return { ios: "bubble.left", android: "chat" };
    case "command":
      return "command";
    case "device":
      return { ios: "iphone", android: "smartphone" };
    case "browser":
    case "search":
    case "code-search":
      return "search";
    case "reasoning":
      return "thought";
    case "other":
    case "agent-tool":
    case "tone-tool":
    case "dynamic-tool":
    case "update":
    case "mixed":
      return "fanout";
  }
}
