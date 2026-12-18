import { threadStatusLines } from "./thread-status-lines";
import { isRemoteMachineThread } from "../fleet/threadMachine";
import { USER_INPUT_TOGGLE_TIMING } from "./threadDetailMotion";
import { foldBandKeyboardOffset } from "../../lib/adaptive-viewport";
import { WorkspaceFoldBandContext } from "../../native/adaptive-layout-context";
import { ChildThreadApprovals } from "./ChildThreadApprovals";
import { CloudTaskStatus } from "./CloudTaskStatus";
import { AppText as Text } from "../../components/ui/AppText";
import { useOpenThreadInspector } from "./thread-inspector-navigation";
import { useSidebarWorkspaceTabs } from "../workspace/useSystemWorkspaceTabBar";
import { useWorkspaceTabs } from "../workspace/WorkspaceTabsContext";
import {
  isAtomCommandInterrupted,
  settlePromise,
  squashAtomCommandFailure,
} from "@goat2/client-runtime/state/runtime";
import { AsyncResult } from "effect/reactivity";
import * as Dialog from "../../components/ui/Dialog";
import { useAtomMount, useAtomValue } from "@effect/atom-react";
import { useChildThreadInputs, useThreadReportedModelSelection } from "../../state/entities";
import { UsageLimitRecoveryCard } from "./UsageLimitRecoveryCard";
import { useGoat2UsageLimitRecovery } from "./useGoat2UsageLimitRecovery";
import { useFocusEffect, useIsFocused, useNavigation } from "@react-navigation/native";
import { useAppActive } from "../../lib/appState";
import {
  effectiveSnoozed,
  threadWokeAt,
  isThreadWokeUnseen,
  snoozeWakeLabel,
} from "@goat2/client-runtime/state/thread-settled";
import { childThreadInputsTitle } from "@goat2/client-runtime/state/threads";
import { useKeyboardChatComposerInset, useKeyboardScrollToEnd } from "@legendapp/list/keyboard";
import { useThreadTranscriptSkills } from "./use-thread-transcript-skills";
import type { LegendListRef } from "@legendapp/list/react-native";
import { HeaderHeightContext } from "@react-navigation/elements";
import { NativeLayoutObserver } from "../../native/NativeLayoutObserver";
import * as Regions from "../../lib/reserved-regions";
import {
  MessageId,
  type RuntimeRequestId,
  type ScopedThreadRef,
  type UsageLimitsReport,
  type RunId,
} from "@goat2/contracts";
import {
  appendCodexArtifactTemplateUsePrompt,
  type CodexArtifactTemplate,
} from "@goat2/client/codex-artifact-templates";
import { useDeadlinePassed } from "../../lib/clock";
import { RECONNECT_ERROR_DELAY_MS } from "./threadDetailTiming";
import {
  BACKGROUND_WORK_STOP_RETRY_AFTER_MS,
  type BackgroundWorkStopRequest,
  isBackgroundWorkStopPending,
  limitRecoveryHoldsSnooze,
} from "@goat2/client-runtime/state/thread-execution";
import { resolveSubagentPillSegment } from "@goat2/client-runtime/state/thread-subagents";
import { formatModelSelectionEffort } from "@goat2/client-runtime/state/thread-execution";
import { formatModelSlugName, resolveSelectableModel } from "@goat2/shared/model";
import {
  AuthOrchestrationOperateScope,
  isProviderNativeSubagentThread,
} from "@goat2/contracts";
import type { ActiveTurnComposerAction } from "@goat2/client-runtime/state/composer-dispatch";
import * as Haptics from "expo-haptics";
import { memo, startTransition, useCallback, useContext, useEffect, useRef, useState } from "react";
import {
  AppState,
  Keyboard,
  Platform,
  useWindowDimensions,
  View,
  type GestureResponderEvent,
  type LayoutChangeEvent,
  type ViewInstance,
} from "react-native";
import {
  KeyboardController,
  KeyboardStickyView,
  useKeyboardState,
  useReanimatedKeyboardAnimation,
} from "react-native-keyboard-controller";
import Animated, {
  Easing,
  FadeInDown,
  FadeOut,
  ReduceMotion,
  runOnJS,
  useAnimatedReaction,
  useAnimatedStyle,
  useDerivedValue,
  useReducedMotion,
  useSharedValue,
  withTiming,
} from "react-native-reanimated";
import { useSafeAreaInsets } from "react-native-safe-area-context";
import { useWorkspaceContentWidth } from "../layout/workspace-content-width";
import { useNativeWorkspaceColumnsSupported } from "../../native/NativeWorkspaceColumns";
import {
  useDeviceType,
  useDuoBottomBarInset,
  useNativeColumnLayoutMetrics,
  useNativeLayoutMetrics,
} from "../../native/native-layout-metrics";
import { useAppearancePreferences } from "../settings/appearance/AppearancePreferencesProvider";
import { collectProviderUsageLimits } from "@goat2/shared/usageLimits";
import type { ComposerEditorHandle } from "../../components/ComposerEditor";
import { getComposerDraftSnapshot } from "../../state/use-composer-drafts";
import { RenderErrorBoundary, RenderFailureView } from "../../components/RenderErrorBoundary";
import { CHAT_CONTENT_MAX_WIDTH } from "../../lib/layout";
import { editPendingThreadMessage } from "../../state/edit-pending-thread-message";
import { useThreadDevicePreviewCount } from "../../state/device";
import { ThreadBrowserFloat } from "../browser/ThreadBrowserFloat";
import { useThreadServerBrowserTabCount } from "../../state/preview";
import type { QueuedThreadMessage } from "../../state/thread-outbox-model";
import { scopedThreadKey } from "../../lib/scopedEntities";
import { ThreadConversationFind } from "../conversation-find/ConversationFind";
import { finishThreadMessageJump } from "./threadMessageJump";
import { useThreadMessageJumpLoading } from "./useThreadMessageJumpLoading";
import {
  clearThreadComposerError,
  threadComposerErrorsAtom,
} from "../../state/thread-composer-error";
import { environmentThreadDetails, threadEnvironment } from "../../state/threads";
import { appAtomRegistry } from "../../state/atom-registry";
import {
  attachForegroundResumeAppState,
  foregroundResumeCoordinator,
} from "../../state/foreground-resume-coordinator";
import { threadStreamHaptics } from "./threadStreamHaptics";
import { useAtomCommand } from "../../state/use-atom-command";
import { orchestrationEnvironment } from "../../state/orchestration";
import { useEnvironmentScopeDenied } from "../../state/session";
import { PendingApprovalCard } from "./PendingApprovalCard";
import { PendingRequestPagerBar } from "./PendingRequestPagerBar";
import { MobileAutomationStrip } from "./MobileAutomationStrip";
import { useSafeGT } from "../../i18n/safeGT";
import { ComposerErrorNotice } from "./ComposerErrorNotice";
import { LiveThreadWorkspaceBanner } from "./LiveThreadWorkspaceBanner";
import { ComposerFeedback } from "./ComposerFeedback";
import { ComposerUsageLimits } from "./ComposerUsageLimits";
import { PendingUserInputCard } from "./PendingUserInputCard";
import { ProviderSubagentBar } from "./ProviderSubagentBar";
import { ThreadCreationFailedSlot } from "./ThreadCreationFailedSlot";
import { CompactBeforeSendNotice } from "./CompactBeforeSendNotice";
import {
  FLOATING_WORKING_CONTROL_COVERAGE,
  FloatingWorkingControl,
} from "./floating-working-control";
import {
  collectPendingBackgroundTasks,
  connectionFloatingStatus,
  piExtensionStatus,
  piExtensionForControl,
  resolveComposerBackgroundPlacement,
  stopBackgroundWorkTargets,
  useRunStopAndStartHold,
  type FloatingWorkingStatus,
} from "./floating-working-status";
import { ComposerStatusBanners } from "./ComposerStatusBanners";
import { useThreadComposerTasks } from "./composerTasksPresentation";
import { workingFloatingStatus } from "./turn-settle";
import {
  derivePendingUserInputMaxHeight,
  ESTIMATED_KEYBOARD_HEIGHT,
  USER_INPUT_TOGGLE_DURATION_MS,
} from "./pendingUserInputLayout";
import {
  COMPOSER_COLLAPSED_CHROME,
  THREAD_COMPOSER_BOTTOM_GUTTER,
  ThreadComposer,
} from "./ThreadComposer";
import { ComposerCards, ComposerSlot, useSettledComposerHeight } from "./ComposerSlot";
import { useStableComposerEvent } from "./useStableComposerEvent";
import {
  ComposerConnectionNotice,
  ComposerStatusInset,
  ComposerStatusText,
} from "./ComposerConnectionNotice";
import { ComposerPopoverHost } from "./ComposerPopoverHost";
import { ThreadFeed, type ThreadFeedHandle } from "./ThreadFeed";
import { WorkspaceMutationIdProvider } from "./WorkspaceMutationIdProvider";
import { useThreadTurnSubagents } from "./ThreadAgentsSheet";
import { ComposerQueuedEditBanner } from "./ComposerQueuedEdit";
import { useThreadQueuedCount } from "./ThreadQueueControl";
import { ComposerThreadBars } from "./ComposerThreadBars";
import { resolveThreadFeedSubmissionAnchor } from "./thread-feed-live-follow";
import { useOpenLinkedThread } from "./useOpenLinkedThread";
import { useGlobalVoiceInput } from "../voice-input/VoiceInputProvider";
import { useOfflineSnapshotAge } from "../connection/useOfflineSnapshotAge";
import { threadVisitTracker } from "./threadVisitTracker";
import { useThreadPersistence } from "./useThreadPersistence";
import { threadWorkspaceCwd } from "./threadWorkspaceCwd";
export type { ThreadDetailScreenProps } from "./ThreadDetailScreenProps";
import { redirectDecline } from "./redirectDecline";
import type { ThreadDetailScreenProps } from "./ThreadDetailScreenProps";
import { useToolCallVisibility } from "../../state/toolCallVisibility";
import { ThreadPenFocusScope } from "./ThreadPenFocusScope";
const USAGE_LIMITS_PANEL_GAP = 12;
const NO_BACKGROUND_TASKS = [] as const;
const USAGE_LIMITS_PANEL_MIN_HEIGHT = 96;
const MemoizedThreadComposer = memo(ThreadComposer);
// A child, so focus and app state changes do not re-render the thread body; covered stack screens stay mounted.
function ThreadStreamHaptics(props: { readonly threadRef: ScopedThreadRef | null }) {
  const screenIsFocused = useIsFocused();
  const appIsActive = useAppActive();
  useAtomMount(threadStreamHaptics(screenIsFocused && appIsActive ? props.threadRef : null));
  return null;
}
// Isolated snooze countdown leaf: only mounts when `snoozedUntil !== null` so non-snoozed
// threads never subscribe to `useAppActive()` or re-render `ThreadDetailBody` on lock/unlock.
function ThreadSnoozeClockEffect(props: {
  readonly snoozedUntil: string;
  readonly onTick: (nowIso: string) => void;
}) {
  const appActive = useAppActive();
  const { snoozedUntil, onTick } = props;
  const lastReportedMinuteRef = useRef<number | null>(null);
  useFocusEffect(
    useCallback(() => {
      if (!appActive) return;
      const emit = () => {
        const nowMs = Date.now();
        const wakeAtMs = Date.parse(snoozedUntil);
        const minuteBucket = Math.floor(nowMs / 60_000);
        const passedWake = Number.isFinite(wakeAtMs) && nowMs >= wakeAtMs;
        if (!passedWake && lastReportedMinuteRef.current === minuteBucket) return;
        lastReportedMinuteRef.current = minuteBucket;
        startTransition(() => {
          onTick(new Date(nowMs).toISOString());
        });
      };
      emit();
      const wakeAtMs = Date.parse(snoozedUntil);
      if (Number.isNaN(wakeAtMs) || wakeAtMs <= Date.now()) return;
      const timer = setInterval(() => {
        emit();
        if (Date.now() >= wakeAtMs) clearInterval(timer);
      }, 60_000);
      return () => clearInterval(timer);
    }, [snoozedUntil, appActive, onTick]),
  );
  return null;
}
// The body remounts per thread, except for a draft-to-host ID handoff
// (`resolvedFromThreadId`), which keeps its feed and composer mounted.
export function ThreadDetailScreen(props: ThreadDetailScreenProps) {
  const [statusRequests, setStatusRequests] = useState<
    Record<string, BackgroundWorkStopRequest | undefined>
  >({});
  const currentThreadKey = scopedThreadKey(props.environmentId, props.selectedThread.id);
  const resolvedFromKey =
    props.resolvedFromThreadId != null
      ? scopedThreadKey(props.environmentId, props.resolvedFromThreadId)
      : null;
  const [bodyIdentity, setBodyIdentity] = useState(() => ({
    activeThreadKey: currentThreadKey,
    mountKey: currentThreadKey,
  }));
  let nextBodyIdentity = bodyIdentity;
  if (currentThreadKey !== bodyIdentity.activeThreadKey) {
    const isSameThreadHandoff =
      resolvedFromKey !== null &&
      (resolvedFromKey === bodyIdentity.activeThreadKey ||
        resolvedFromKey === bodyIdentity.mountKey);
    nextBodyIdentity = {
      activeThreadKey: currentThreadKey,
      mountKey: isSameThreadHandoff ? bodyIdentity.mountKey : currentThreadKey,
    };
    setBodyIdentity(nextBodyIdentity);
  }
  return (
    <ThreadDetailBody
      key={nextBodyIdentity.mountKey}
      {...props}
      bodyMountKey={nextBodyIdentity.mountKey}
      statusRequests={statusRequests}
      setStatusRequests={setStatusRequests}
    />
  );
}
// Keep the measured composer height stable during a warm path change. A cold
// opening, a settled failure or a retry from offline shows the snapshot immediately.
function useHideSnapshotAge(phase: ThreadDetailScreenProps["connectionStateLabel"]) {
  const retrying = phase === "connecting" || phase === "reconnecting";
  const [state, setState] = useState<"live" | "away" | number>(
    phase === "connected" ? "live" : "away",
  );
  if (retrying && state === "live") setState(() => Date.now() + RECONNECT_ERROR_DELAY_MS);
  if (!retrying) {
    const next = phase === "connected" ? "live" : "away";
    if (state !== next) setState(next);
  }
  const expired = useDeadlinePassed(typeof state === "number" ? state : null);
  return phase === "connected" || (retrying && state !== "away" && !expired);
}

function ThreadDetailBody(
  props: ThreadDetailScreenProps & {
    readonly bodyMountKey: string;
    statusRequests: Record<string, BackgroundWorkStopRequest | undefined>;
    setStatusRequests: React.Dispatch<
      React.SetStateAction<Record<string, BackgroundWorkStopRequest | undefined>>
    >;
  },
) {
  const gt = useSafeGT();
  const usesNativeWorkspaceColumns = useNativeWorkspaceColumnsSupported();
  const hideSnapshotAge = useHideSnapshotAge(props.connectionStateLabel);
  const offlineSnapshotAge = useOfflineSnapshotAge(props.environmentId, hideSnapshotAge || !!props.connectionRefused);
  const deviceType = useDeviceType();
  const workspace = useWorkspaceTabs();
  const sidebarSearchActive =
    deviceType === "duo-unfolded" &&
    workspace?.state.tabs[workspace.state.selectedTab].searchMode === "active";
  // Keep the last input owner through keyboard dismissal, so closing sidebar
  // search cannot briefly lift the composer into the keyboard's closing frame.
  const [composerOwnsKeyboard, setComposerOwnsKeyboard] = useState(false);
  if (sidebarSearchActive && composerOwnsKeyboard) setComposerOwnsKeyboard(false);
  const navigation = useNavigation();
  const usageLimitRecovery = useGoat2UsageLimitRecovery(props.environmentId, props.selectedThread.id);
  const openLinkedThread = useOpenLinkedThread();
  const openInspector = useOpenThreadInspector();
  const { session: voiceInputSession } = useGlobalVoiceInput();
  const reportedModelSelection = useThreadReportedModelSelection(props.selectedThreadDetailRef);
  const devicePreviewCount = useThreadDevicePreviewCount(
    props.environmentId,
    props.selectedThread.id,
  );
  const dismissKeyboardIfVisible = () => {
    if (KeyboardController.isVisible()) Keyboard.dismiss();
  };
  const openDevicePreview = () => {
    dismissKeyboardIfVisible();
    if (
      openInspector(
        { environmentId: props.environmentId, threadId: props.selectedThread.id },
        { type: "device", environmentId: props.environmentId, threadId: props.selectedThread.id },
      )
    )
      return;
    navigation.navigate("ThreadDevicePreview", {
      environmentId: props.environmentId,
      threadId: props.selectedThread.id,
    });
  };
  const serverBrowserEnabled =
    !props.draftMode && props.serverConfig?.environment.capabilities.serverBrowser === true;
  const browserTabCount = useThreadServerBrowserTabCount({
    environmentId: props.environmentId,
    threadId: props.selectedThread.id,
    enabled: serverBrowserEnabled,
    goat2Enabled: !props.draftMode,
  });
  const openBrowserPreview = (tabId?: string) => {
    dismissKeyboardIfVisible();
    navigation.navigate("ThreadBrowserPreview", {
      environmentId: props.environmentId,
      threadId: props.selectedThread.id,
      ...(tabId === undefined ? {} : { tabId }),
    });
  };
  const insets = useSafeAreaInsets();
  const isKeyboardVisible = useKeyboardState((state) => state.isVisible);
  const liveKeyboardHeight = useKeyboardState((state) => state.height);
  // Android can lose IME hide callbacks on backgrounding. Quarantine translation on resume unless focused input retained its keyboard.
  const [keyboardStateSuspect, setKeyboardStateSuspect] = useState(false);
  const ownedInputFocusedRef = useRef(false);
  useEffect(() => {
    if (Platform.OS !== "android") {
      return;
    }
    attachForegroundResumeAppState(AppState, Platform.OS);
    return foregroundResumeCoordinator.subscribeResume("urgent", () => {
      if (typeof navigation.isFocused === "function" && !navigation.isFocused()) return;
      const nextSuspect = !ownedInputFocusedRef.current;
      setKeyboardStateSuspect((current) => (current === nextSuspect ? current : nextSuspect));
    });
  }, [navigation]);
  useEffect(() => {
    // oxlint-disable-next-line react/set-state-in-effect -- Any native keyboard report clears the suspect flag set when the app resumed.
    setKeyboardStateSuspect(false);
    // oxlint-disable-next-line react/exhaustive-effect-dependencies -- Any keyboard visibility or height report clears the suspect flag set when the app resumed.
  }, [isKeyboardVisible, liveKeyboardHeight]);
  const handleOwnedInputFocusChange = (focused: boolean) => {
    ownedInputFocusedRef.current = focused;
    if (focused) {
      if (deviceType === "duo-folded" || deviceType === "duo-unfolded")
        setComposerOwnsKeyboard(true);
      setKeyboardStateSuspect(false);
    }
  };
  const { width: windowWidth, height: windowHeight } = useWindowDimensions();
  const [composerOverlayWidth, setComposerOverlayWidth] = useState<number | null>(null);
  const navigationHeaderHeight = useContext(HeaderHeightContext) ?? insets.top + 44;
  // The strip includes header clearance in its own height whenever it is in flow.
  const [automationStripVisible, setAutomationStripVisible] = useState(false);
  const headerOverlap =
    Platform.OS === "ios" && props.usesAutomaticContentInsets ? navigationHeaderHeight : 0;
  const [screenMetrics, setScreenMetrics] = useState<Regions.NativeLayoutMetrics | null>(null);
  const columnMetrics = useNativeColumnLayoutMetrics();
  const windowMetrics = useNativeLayoutMetrics();
  const nativeMetrics = usesNativeWorkspaceColumns ? columnMetrics : screenMetrics;
  const controlInsets = Regions.deriveBottomControlInsets(nativeMetrics);
  const agentLabel = gt("{provider} agent", { provider: props.selectedThread.modelSelection.instanceId });
  const selectedThreadKey = scopedThreadKey(props.environmentId, props.selectedThread.id);
  const childThreadInputs = useChildThreadInputs({
    environmentId: props.environmentId,
    threadId: props.selectedThread.id,
  });
  const composerError = useAtomValue(threadComposerErrorsAtom)[selectedThreadKey]?.message ?? null;
  const toolCallVisibility = useToolCallVisibility();
  const queuedCount = useThreadQueuedCount(props.selectedThreadDetailRef);
  const turnSubagents = useThreadTurnSubagents(props.selectedThreadDetailRef);
  const agentsSegment = resolveSubagentPillSegment(turnSubagents);
  const defaultComposerEditorRef = useRef<ComposerEditorHandle>(null);
  const composerEditorRef = props.draftMode?.editorRef ?? defaultComposerEditorRef;
  const isProviderSubagent = isProviderNativeSubagentThread(props.selectedThread.source);
  const editingRunId = props.queuedRunEdit?.runId ?? null;
  useEffect(() => {
    if (editingRunId === null) return;
    const frame = requestAnimationFrame(() => composerEditorRef.current?.focus());
    return () => cancelAnimationFrame(frame);
  }, [editingRunId, composerEditorRef]);
  const composerOverlayRef = useRef<ViewInstance>(null);
  const listRef = useRef<LegendListRef>(null);
  const feedTouchStartRef = useRef<{ pageX: number; pageY: number } | null>(null);
  // Aborted when the screen hides or unmounts; a hidden Activity pane keeps its state but re-runs
  // effects when shown, so each show arms a fresh scope.
  const threadScopeRef = useRef<AbortController | null>(null);
  const ensureThreadScope = () => {
    if (threadScopeRef.current === null || threadScopeRef.current.signal.aborted) {
      threadScopeRef.current = new AbortController();
    }
    return threadScopeRef.current;
  };
  const {
    height: composerHeight,
    heightBesidePending: composerHeightBesidePending,
    onSlotHeight: handleComposerSlotHeight,
    onCardsHeight: handleCardsHeight,
    onPendingHeight: handlePendingCardHeight,
    cancel: cancelComposerHeightSettle,
  } = useSettledComposerHeight();
  const [anchorMessageId, setAnchorMessageId] = useState<MessageId | null>(null);
  const [sendingWithKeyboard, setSendingWithKeyboard] = useState(false);
  if (sendingWithKeyboard && !isKeyboardVisible) setSendingWithKeyboard(false);
  const feedRef = useRef<ThreadFeedHandle>(null);
  const [endFollowEnabled, setEndFollowEnabled] = useState(true);
  // Keep the bottom padding fixed while the keyboard animates. Changing it at
  // keyboardDidHide makes the composer land low, then jump back above the safe area.
  const bottomBarInset = useDuoBottomBarInset();
  const hasSidebarTabBar = useSidebarWorkspaceTabs() === "picker";
  // A pushed screen temporarily inherits the outgoing tab bar's safe area.
  // Use the window edge so hiding that bar cannot move the composer mid-push.
  const bottomSafeArea =
    Platform.OS === "ios" ? (windowMetrics?.safeArea.bottom ?? insets.bottom) : insets.bottom;
  // The pill already adds its own gutter; iPad and Duo align its edge with the native bar.
  const alignedBottomInset =
    bottomBarInset ??
    (Platform.OS === "ios" && Platform.isPad
      ? Math.max(bottomSafeArea, 12) - (hasSidebarTabBar ? 5 : 0)
      : undefined);
  // The Duo's floating sidebar pill ends three points below the composer's usual gutter.
  const composerBottomInset = Math.max(
    0,
    (alignedBottomInset !== undefined
      ? alignedBottomInset - THREAD_COMPOSER_BOTTOM_GUTTER
      : Math.max(bottomSafeArea, 12)) - (hasSidebarTabBar ? 3 : 0),
  );
  // Inside the upper half of a tabletop fold the composer only lifts by the keyboard above that half.
  const foldGap = useContext(WorkspaceFoldBandContext)?.paddingBottom ?? 0;
  const composerKeyboardOffset = foldBandKeyboardOffset({ bottomInset: composerBottomInset, foldGap, keyboardHeight: liveKeyboardHeight });
  const contentPresentationKind = props.contentPresentation.kind;
  const interruptThreadTurn = useAtomCommand(threadEnvironment.interruptTurn, {
    reportFailure: false,
  });
  const controlThreadGoal = useAtomCommand(threadEnvironment.goalControl, {
    reportFailure: false,
  });
  const goalCommandInFlightRef = useRef(false);
  const [goalPending, setGoalPending] = useState(false);
  const handleGoalControl = (action: "resume" | "pause" | "clear", failureMessage: string) => {
    if (!props.canOperateThread || goalCommandInFlightRef.current || persistence.pending) return;
    goalCommandInFlightRef.current = true;
    setGoalPending(true);
    void controlThreadGoal({
      environmentId: props.environmentId,
      input: {
        threadId: props.selectedThread.id,
        action,
      },
    })
      .then((result) => {
        if (result._tag === "Failure" && !isAtomCommandInterrupted(result)) {
          const error = squashAtomCommandFailure(result);
          Dialog.alert(
            failureMessage,
            error instanceof Error ? error.message : gt("Try again."),
          );
        }
      })
      .finally(() => {
        goalCommandInFlightRef.current = false;
        setGoalPending(false);
      });
  };
  const unsnoozeThread = useAtomCommand(threadEnvironment.unsnooze, { reportFailure: false });
  const unsettleThread = useAtomCommand(threadEnvironment.unsettle, { reportFailure: false });
  const canTriageThread = !useEnvironmentScopeDenied(
    props.environmentId,
    AuthOrchestrationOperateScope,
  );
  const updateMetadata = useAtomCommand(threadEnvironment.updateMetadata, { reportFailure: false });
  const visitThread = useAtomCommand(threadEnvironment.visit, { reportFailure: false });
  const { runStop: anyRunStop, startHold } = useRunStopAndStartHold(
    props.selectedThreadDetailRef,
    props.environmentId,
  );
  const backgroundWorkParentBusy =
    props.activeThreadBusy && props.selectedThread.runtime?.status !== "waiting";
  const effectiveBackgroundTasks = collectPendingBackgroundTasks(
    props.selectedThread.pendingBackgroundTasks,
    props.selectedThread.pullRequests,
    backgroundWorkParentBusy,
  );
  // A background Stop matters only while that work is still pending.
  const serverRunStop =
    anyRunStop?.background && effectiveBackgroundTasks.length === 0 ? null : anyRunStop;
  const activeRunId =
    props.selectedThread.runtime?.activeRunId ?? props.activityRun?.runId ?? null;
  // Match Web ThreadMode.tsx:943,961-966,1628-1638: show local "Stopping…" and guard duplicate Stop taps until the active run changes or ends.
  const [pendingStop, setPendingStop] = useState<{
    readonly threadKey: string;
    readonly runId: RunId | null;
    readonly requestedAt: string;
  } | null>(null);
  if (
    pendingStop !== null &&
    (contentPresentationKind !== "ready" ||
      pendingStop.threadKey !== selectedThreadKey ||
      (!props.canStopThread && !props.activeThreadBusy) ||
      (pendingStop.runId !== null && activeRunId !== null && pendingStop.runId !== activeRunId))
  ) {
    setPendingStop(null);
  }
  const localStopPending = pendingStop !== null;
  const runStop =
    serverRunStop ??
    (localStopPending
      ? {
          state: "stopping" as const,
          runId: pendingStop.runId ?? activeRunId,
          requestedAt: pendingStop.requestedAt,
          background: false,
          cloud: false,
          forceStopSupported: false,
        }
      : null);
  const handleStopThread = () => {
    if (!props.canOperateThread || localStopPending) return;
    const stopTargetRunId = activeRunId;
    setPendingStop({
      threadKey: selectedThreadKey,
      runId: stopTargetRunId,
      requestedAt: new Date().toISOString(),
    });
    const stopResult: unknown = props.onStopThread();
    if (
      typeof stopResult === "object" &&
      stopResult !== null &&
      "then" in stopResult &&
      typeof stopResult.then === "function"
    ) {
      void (stopResult as Promise<unknown>).then(
        (value) => {
          if (
            typeof value === "object" &&
            value !== null &&
            "_tag" in value &&
            value._tag === "Failure"
          ) {
            setPendingStop((current) =>
              current?.threadKey === selectedThreadKey && current.runId === stopTargetRunId
                ? null
                : current,
            );
          }
        },
        () => {
          setPendingStop((current) =>
            current?.threadKey === selectedThreadKey && current.runId === stopTargetRunId
              ? null
              : current,
          );
        },
      );
    }
  };
  const forceStopThread = useAtomCommand(orchestrationEnvironment.forceStopThread, {
    reportFailure: false,
  });
  const canForceStop =
    useAtomValue(orchestrationEnvironment.forceStopThread.permissionAtom(props.environmentId)) &&
    !isRemoteMachineThread(props.selectedThread) &&
    props.serverConfig?.environment.capabilities.threadForceStop === true;
  const [forceStoppingKey, setForceStoppingKey] = useState<string | null>(null);
  // The run that ignored Stop, so a confirmation left open cannot hit a newer run.
  const forceStop = async (runId: RunId | undefined) => {
    const threadKey = selectedThreadKey;
    setForceStoppingKey(threadKey);
    const result = await forceStopThread({
      environmentId: props.environmentId,
      input:
        runId === undefined
          ? { threadId: props.selectedThread.id }
          : { threadId: props.selectedThread.id, runId },
    });
    setForceStoppingKey((current) => (current === threadKey ? null : current));
    if (result._tag === "Failure") {
      if (!isAtomCommandInterrupted(result)) Dialog.alert(gt("Could not force stop the agent"));
      return;
    }
    const others = result.value.sharedWithThreadIds.length;
    if (result.value.outcome === "releasing") {
      Dialog.alert(gt("Turn stopped; the agent is still shutting down"));
    }
    if (result.value.outcome === "shared") {
      Dialog.alert(
        gt("Turn stopped; the agent process kept running"),
        others === 0
          ? gt("Newer work is using it.")
          : gt(
              "It is shared with {count, plural, one {# working thread. Stop that thread} other {# working threads. Stop those}} to free it.",
              { count: others },
            ),
      );
    }
  };
  const statusRequest = props.statusRequests[selectedThreadKey] ?? null;
  const statusPending = isBackgroundWorkStopPending(
    statusRequest,
    selectedThreadKey,
    effectiveBackgroundTasks,
    useDeadlinePassed(statusRequest?.retryAt ?? null),
  );
  const [lifecycleNow, setLifecycleNow] = useState(() => new Date().toISOString());
  const snoozedUntil = props.selectedThread.snoozedUntil;
  const snoozed =
    props.serverConfig?.environment.capabilities.threadSnooze === true &&
    effectiveSnoozed(props.selectedThread, { now: lifecycleNow });
  useEffect(() => {
    if (!snoozed || snoozedUntil === null) return;
    const timer = setTimeout(
      () => setLifecycleNow(new Date().toISOString()),
      Math.min(Math.max(0, Date.parse(snoozedUntil) - Date.now()) + 50, 2_147_483_647),
    );
    return () => clearTimeout(timer);
    // oxlint-disable-next-line react/exhaustive-effect-dependencies -- Re-arm if timer clamping fires before the wake time.
  }, [snoozed, snoozedUntil, lifecycleNow]);
  const snoozeShown =
    snoozed && !limitRecoveryHoldsSnooze(props.selectedThread, props.selectedThread.runtime);
  const settled =
    props.serverConfig?.environment.capabilities.threadSettlement === true &&
    props.selectedThread.settledOverride === "settled";
  const wokeAt =
    props.serverConfig?.environment.capabilities.threadSnooze === true
      ? threadWokeAt(props.selectedThread, { now: lifecycleNow })
      : null;
  const woke = isThreadWokeUnseen({
    wokeAt,
    settled,
    lastVisitedAt: props.selectedThread.lastVisitedAt,
    latestRunCompletedAt: props.selectedThread.latestRun?.completedAt ?? null,
  });
  const runStatusAction = async (action: "stop" | "wake" | "unsettle" | "dismiss") => {
    if (action !== "stop" && isRemoteMachineThread(props.selectedThread)) return;
    const permitted =
      action === "wake" || action === "unsettle" ? canTriageThread : props.canOperateThread;
    if (statusPending || !permitted) return;
    const request: BackgroundWorkStopRequest = {
      threadKey: selectedThreadKey,
      taskIds: action === "stop" ? effectiveBackgroundTasks.map((task) => task.taskId) : [],
      retryAt: null,
    };
    props.setStatusRequests((current) => ({ ...current, [request.threadKey]: request }));
    const target = {
      environmentId: props.environmentId,
      input: { threadId: props.selectedThread.id },
    };
    const recovery = props.selectedThread.limitRecovery;
    const recoveryOwnsSnooze =
      recovery?.snooze === true &&
      recovery.runId === props.selectedThread.latestRun?.runId &&
      snoozedUntil !== null &&
      Date.parse(snoozedUntil) === Date.parse(recovery.resetAt);
    const result =
      action === "stop"
        ? await stopBackgroundWorkTargets({
            environmentId: props.environmentId,
            parentThreadId: props.selectedThread.id,
            tasks: effectiveBackgroundTasks,
            activeThreadBusy: backgroundWorkParentBusy,
            delegateChildStopToParent:
              props.serverConfig?.environment.capabilities.threadStop === true &&
              !isRemoteMachineThread(props.selectedThread),
            interruptThreadTurn,
            isInterrupted: isAtomCommandInterrupted,
            formatFailure: (entry) => {
              if (entry._tag !== "Failure") return "";
              const err = squashAtomCommandFailure(entry);
              return err instanceof Error ? err.message : "";
            },
          })
        : action === "wake"
          ? recoveryOwnsSnooze
            ? await updateMetadata({
                ...target,
                input: {
                  ...target.input,
                  limitRecovery: {
                    runId: recovery.runId,
                    resetAt: recovery.resetAt,
                    snooze: false,
                  },
                },
              })
            : await unsnoozeThread({ ...target, input: { ...target.input, reason: "user" } })
          : action === "unsettle"
            ? await unsettleThread({ ...target, input: { ...target.input, reason: "user" } })
            : await visitThread({
                ...target,
                input: { ...target.input, visitedAt: wokeAt ?? lifecycleNow },
              });
    props.setStatusRequests((current) =>
      current[request.threadKey] !== request
        ? current
        : {
            ...current,
            [request.threadKey]:
              action === "stop" && result._tag !== "Failure"
                ? { ...request, retryAt: Date.now() + BACKGROUND_WORK_STOP_RETRY_AFTER_MS }
                : undefined,
          },
    );
    if (result._tag === "Failure" && !isAtomCommandInterrupted(result)) {
      const targetSummary =
        "targetSummary" in result && typeof result.targetSummary === "string"
          ? result.targetSummary
          : null;
      const error = squashAtomCommandFailure(result);
      Dialog.alert(
        action === "stop" ? gt("Could not stop background work") : gt("Could not update thread"),
        targetSummary ?? (error instanceof Error ? error.message : gt("Try again.")),
      );
    }
  };
  const composerTasks = useThreadComposerTasks(
    contentPresentationKind === "ready" ? props.selectedThreadDetailRef : null,
    props.activeThreadBusy,
  );
  const extensionStatus = piExtensionStatus(props.extensionStatuses);
  const openBackgroundWork = () => {
    Keyboard.dismiss();
    navigation.navigate("ThreadBackgroundWork", {
      environmentId: props.environmentId,
      threadId: props.selectedThread.id,
    });
  };
  const lifecycleLine =
    contentPresentationKind === "ready" && (snoozeShown || settled || woke)
      ? {
          state: snoozeShown
            ? ("snoozed" as const)
            : settled
              ? ("settled" as const)
              : ("woke" as const),
          label:
            snoozeShown && snoozedUntil !== null
              ? gt("Snoozed, wakes in {time}", { time: snoozeWakeLabel(snoozedUntil, { now: lifecycleNow }) })
              : settled
                ? gt("Settled")
                : gt("Woke from snooze"),
          action: {
            label: statusPending
              ? snoozeShown
                ? gt("Waking...")
                : settled
                  ? gt("Un-settling...")
                  : gt("Dismissing...")
              : snoozeShown
                ? gt("Wake now")
                : settled
                  ? gt("Un-settle")
                  : gt("Dismiss"),
            accessibilityLabel: snoozeShown ? gt("Wake now") : settled ? gt("Un-settle") : gt("Dismiss"),
            disabled:
              isRemoteMachineThread(props.selectedThread) ||
              !(snoozeShown || settled ? canTriageThread : props.canOperateThread) ||
              statusPending,
            onPress: () =>
              void runStatusAction(snoozeShown ? "wake" : settled ? "unsettle" : "dismiss"),
          },
        }
      : null;
  const statusLines = threadStatusLines({ background: null, lifecycle: lifecycleLine });
  const visibleQueuedCount = isRemoteMachineThread(props.selectedThread) ? 0 : queuedCount;
  const layoutVariant = props.layoutVariant ?? "compact";
  const isSplitLayout = layoutVariant === "split";
  // One chat measure on every platform and window: phone landscape and wide panes center it.
  const contentMaxWidth = CHAT_CONTENT_MAX_WIDTH;
  const showScrollToEndButton =
    !props.draftMode && contentPresentationKind === "ready" && !endFollowEnabled;
  const baseFloatingStatus = ((): FloatingWorkingStatus | null => {
    const connectionStatus = connectionFloatingStatus({
      connectionError: props.connectionError,
      connectionState: props.connectionStateLabel,
      environmentLabel: props.environmentLabel,
      onReconnect: props.onReconnectEnvironment,
    });
    if (connectionStatus !== null && !props.draftMode) {
      return connectionStatus;
    }
    // Before the request check: an agent stuck on an approval may also ignore Stop.
    if (runStop !== null && contentPresentationKind === "ready") {
      const unresponsive = runStop.state === "unresponsive";
      return {
        kind: "stop",
        unresponsive,
        label: unresponsive ? gt("Not responding to Stop") : gt("Stopping…"),
        action:
          unresponsive && canForceStop && runStop.forceStopSupported
            ? {
                label: forceStoppingKey === selectedThreadKey ? gt("Force stopping...") : gt("Force stop"),
                accessibilityLabel: gt("Force stop the agent"),
                disabled: forceStoppingKey === selectedThreadKey,
                onPress: () =>
                  Dialog.confirm({
                    title: gt("Force stop the agent?"),
                    message: gt(
                      "It has not answered Stop. Force stop ends the turn and kills the agent's processes, unless other working threads share them.",
                    ),
                    confirmText: gt("Force stop"),
                    destructive: true,
                    onConfirm: () => {
                      if (runStop.runId !== null) {
                        void forceStop(runStop.runId);
                      }
                    },
                  }),
              }
            : null,
      };
    }
    if (props.activePendingApproval !== null || props.activePendingUserInput !== null) {
      return null;
    }
    if (startHold !== null && contentPresentationKind === "ready") return startHold;
    if (props.creationState?.kind === "preparing") {
      if (props.worktreeSetup || props.creationState.preparingWorktree) return null;
      return { kind: "preparing", label: gt("Starting…") };
    }
    if (props.creationState?.kind === "failed") {
      return null;
    }
    const childInput = childThreadInputs[0];
    if (childInput && contentPresentationKind === "ready") {
      return {
        kind: "child-input",
        label: childThreadInputsTitle(childThreadInputs),
        accessibilityLabel: childInput.hasPendingApprovals
          ? gt("Open approval from {title}", { title: childInput.title })
          : gt("Open question from {title}", { title: childInput.title }),
        onPress: () => {
          Keyboard.dismiss();
          openLinkedThread({ environmentId: props.environmentId, threadId: childInput.id });
        },
      };
    }
    if (extensionStatus !== null && contentPresentationKind === "ready") {
      return { kind: "extension", ...extensionStatus };
    }
    return null;
  })();
  const fallbackComposerWidth = Math.max(0, windowWidth - controlInsets.left - controlInsets.right);
  const measuredComposerWidth = composerOverlayWidth ?? fallbackComposerWidth;
  const { floatingStatus, cardBackgroundTasks } = resolveComposerBackgroundPlacement({
    baseStatus: baseFloatingStatus,
    suppressed:
      Boolean(props.draftMode) ||
      contentPresentationKind !== "ready" ||
      props.activePendingApproval !== null ||
      props.activePendingUserInput !== null ||
      props.creationState?.kind === "failed",
    pendingBackgroundTasks: props.selectedThread.pendingBackgroundTasks,
    pullRequests: props.selectedThread.pullRequests,
    activeThreadBusy: backgroundWorkParentBusy,
    canOperateThread: props.canOperateThread,
    stopping: statusPending,
    availableWidth:
      contentMaxWidth !== undefined
        ? Math.min(measuredComposerWidth, contentMaxWidth)
        : measuredComposerWidth,
    showScrollToEnd: showScrollToEndButton,
    agents: agentsSegment,
    queuedCount: visibleQueuedCount,
    devicePreviewCount,
    browserTabCount,
    extensionLabel: extensionStatus?.label ?? null,
    onOpenBackgroundWork: openBackgroundWork,
    onStopBackgroundWork: () => void runStatusAction("stop"),
  });
  const showWorkingControl = floatingStatus !== null;
  const showFloatingStatus =
    showWorkingControl ||
    visibleQueuedCount > 0 ||
    agentsSegment !== null ||
    devicePreviewCount > 0 ||
    browserTabCount > 0;
  const selectedThreadFeed = props.selectedThreadFeed;
  const { jumpMessageId, jumpMessageLoaded } = useThreadMessageJumpLoading({
    threadKey: selectedThreadKey,
    feed: selectedThreadFeed,
    ready: contentPresentationKind === "ready",
    history: props.historyControls,
  });
  const hasCompactableConversation =
    selectedThreadFeed.some(
      (entry) =>
        entry.type === "message" &&
        entry.message.role === "user" &&
        ((entry.message.attachments?.length ?? 0) > 0 ||
          entry.message.text.trim().toLowerCase() !== "/compact"),
    ) ||
    (props.historyControls?.hasMoreHistory === true &&
      props.selectedThread.latestUserMessageAt !== null);
  const composerOverlapHeight =
    composerHeight ?? COMPOSER_COLLAPSED_CHROME + (hasSidebarTabBar ? 14 : 0) + composerBottomInset;
  // The last collapse toggle; it only applies to the request it was made on.
  const [userInputToggle, setUserInputToggle] = useState<{
    readonly requestId: RuntimeRequestId;
    readonly collapsed: boolean;
  } | null>(null);
  const activeUserInputRequestId = props.activePendingUserInput?.requestId ?? null;
  const questionInFlow = Platform.OS === "android" && activeUserInputRequestId !== null;
  const composerSlotHidden =
    activeUserInputRequestId !== null || props.creationState?.kind === "failed";
  const [usageLimitsPanel, setUsageLimitsPanel] = useState<{
    readonly key: string;
    readonly threadKey: string;
    readonly now: number;
  } | null>(null);
  // Approval/question identity invalidates quota: answering on any client resumes spending.
  const usageLimitsKey = [
    selectedThreadKey,
    props.selectedThread.modelSelection.instanceId,
    props.selectedThread.latestRun?.runId ?? "",
    props.activePendingApproval?.requestId ?? props.activePendingUserInput?.requestId ?? "",
  ].join(":");
  if (usageLimitsPanel !== null && usageLimitsPanel.key !== usageLimitsKey) {
    setUsageLimitsPanel(null);
  }
  const usageLimitsReport =
    usageLimitsPanel !== null && usageLimitsPanel.key === usageLimitsKey
      ? collectProviderUsageLimits(
          props.selectedThread.modelSelection.instanceId,
          props.serverConfig?.providers ?? [],
          props.serverConfig?.usageLimitSources ?? [],
          usageLimitsPanel.now,
          props.selectedThread.modelSelection.model,
        )
      : null;
  const showUsageLimits = (report: UsageLimitsReport | null) =>
    setUsageLimitsPanel(
      report === null
        ? null
        : {
            key: usageLimitsKey,
            threadKey: selectedThreadKey,
            now: Date.parse(report.createdAt),
          },
    );
  const dismissUsageLimits = () => setUsageLimitsPanel(null);
  // Late sends clear only their originating thread's limits panel.
  const clearUsageLimitsFor = (threadKey: string) =>
    setUsageLimitsPanel((current) =>
      current !== null && current.threadKey === threadKey ? null : current,
    );
  const userInputToggled =
    userInputToggle !== null && userInputToggle.requestId === activeUserInputRequestId;
  const userInputCollapsed = userInputToggled && userInputToggle.collapsed;
  // Waiting for a visibility render misses the first keyboard frames.
  const keyboardStickyEnabled =
    Platform.OS === "ios"
      ? deviceType !== "duo-unfolded" || (composerOwnsKeyboard && !sidebarSearchActive)
      : !keyboardStateSuspect;
  const estimatedOverlayHeight = composerOverlapHeight;
  // UIKit adds safe-area bottom to overlay insets; subtract here and include it in ThreadFeed scroll math.
  const nativeInsetOvercount =
    props.usesAutomaticContentInsets === true && Platform.OS === "ios" ? insets.bottom : 0;
  const { contentInsetEndAdjustment, onComposerLayout } = useKeyboardChatComposerInset(
    listRef,
    composerOverlayRef,
    Math.max(0, estimatedOverlayHeight - nativeInsetOvercount),
    -nativeInsetOvercount,
    // The composer already reports its animated height on each layout.
    // Easing these samples again makes the feed trail behind it.
    0,
  );
  // Android lays the screen out below its opaque header and reports a zero
  // header height, so the window height overstates the room by the header.
  const [screenHeight, setScreenHeight] = useState<number | null>(null);
  const handleScreenLayout = useCallback((event: LayoutChangeEvent) => {
    setScreenHeight(event.nativeEvent.layout.height);
  }, []);
  const screenAreaHeight = screenHeight ?? windowHeight;
  // In a tabletop band only the keyboard reaching above that half takes room from the screen.
  const draftViewportHeight = screenAreaHeight - navigationHeaderHeight - Math.max(0, liveKeyboardHeight - foldGap);
  // The question card reads the keyboard frame on the UI thread, in the same frame the sticky
  // view translates, so it gets the full height while the keyboard is closed and never crosses
  // the header while the keyboard moves.
  const { height: keyboardTranslation, progress: keyboardProgress } =
    useReanimatedKeyboardAnimation();
  // The composer's lift: KeyboardStickyView moves it by the keyboard less its opened offset.
  const placeholderKeyboardLift = useDerivedValue(() =>
    keyboardStickyEnabled
      ? Math.max(0, -keyboardTranslation.value - composerKeyboardOffset * keyboardProgress.value)
      : 0,
  );
  const pendingUserInputMaxHeight = useDerivedValue(() =>
    derivePendingUserInputMaxHeight({
      windowHeight: screenAreaHeight,
      keyboardHeight: keyboardStickyEnabled ? Math.max(0, -keyboardTranslation.value - foldGap) : 0,
      navigationHeaderHeight,
      composerOverlapHeight: composerBottomInset,
    }),
  );
  const approvalHeightStyle = useAnimatedStyle(() => ({
    maxHeight: derivePendingUserInputMaxHeight({
      windowHeight: screenAreaHeight,
      keyboardHeight: keyboardStickyEnabled ? Math.max(0, -keyboardTranslation.value - foldGap) : 0,
      navigationHeaderHeight,
      composerOverlapHeight: composerHeightBesidePending ?? composerOverlapHeight,
    }),
    flexGrow: 0,
  }));
  // The usage panel stacks with the composer and any approval card, so it gets
  // whatever room they leave below the header. Measured only while it is open
  // so typing in the composer does not re-render the screen.
  const usageLimitsOpen = usageLimitsReport !== null && activeUserInputRequestId === null;
  // A height React sets from keyboard state lags the sticky translation by a Yoga pass and
  // flashes over the nav header on the way up, so the usage panel reserves the keyboard instead.
  // Gated on `usageLimitsOpen` so opening the keyboard during ordinary chat does not trigger
  // an extra render of the entire screen.
  const [lastKnownKeyboardHeight, setLastKnownKeyboardHeight] = useState(0);
  if (usageLimitsOpen && liveKeyboardHeight > 0 && liveKeyboardHeight !== lastKnownKeyboardHeight) {
    setLastKnownKeyboardHeight(liveKeyboardHeight);
  }
  const reservedKeyboardHeight =
    lastKnownKeyboardHeight > 0 ? lastKnownKeyboardHeight : ESTIMATED_KEYBOARD_HEIGHT;
  const [usageLimitsLayout, setUsageLimitsLayout] = useState({ overlay: 0, panel: 0 });
  const handleComposerOverlayLayout = useCallback(
    (event: LayoutChangeEvent) => {
      if (!questionInFlow) onComposerLayout(event);
      const nextWidth = Math.round(event.nativeEvent.layout.width);
      if (nextWidth > 0) {
        setComposerOverlayWidth((current) =>
          current !== null && Math.abs(current - nextWidth) < 2 ? current : nextWidth,
        );
      }
      if (!usageLimitsOpen) return;
      const overlay = event.nativeEvent.layout.height;
      setUsageLimitsLayout((current) =>
        current.overlay === overlay ? current : { ...current, overlay },
      );
    },
    [onComposerLayout, usageLimitsOpen, questionInFlow],
  );
  const handleUsageLimitsLayout = useCallback((event: LayoutChangeEvent) => {
    const panel = event.nativeEvent.layout.height;
    setUsageLimitsLayout((current) => (current.panel === panel ? current : { ...current, panel }));
  }, []);
  const overlayBesideUsageLimits =
    usageLimitsLayout.overlay > 0
      ? usageLimitsLayout.overlay - usageLimitsLayout.panel
      : composerOverlapHeight;
  // The floor keeps the close row on screen when the stack below leaves no room at all.
  const usageLimitsMaxHeight = Math.max(
    USAGE_LIMITS_PANEL_MIN_HEIGHT,
    Math.min(
      Math.round(screenAreaHeight * 0.4),
      screenAreaHeight -
        navigationHeaderHeight -
        reservedKeyboardHeight -
        overlayBesideUsageLimits -
        USAGE_LIMITS_PANEL_GAP * 2,
    ),
  );
  // A toggle animates the card; a new request starts expanded at once.
  const userInputMotion = !userInputToggled
    ? "fresh"
    : userInputCollapsed
      ? "collapsed"
      : "expanded";
  const userInputCardProgress = useDerivedValue<number>(
    () =>
      userInputMotion === "fresh"
        ? 1
        : withTiming(userInputMotion === "collapsed" ? 0 : 1, USER_INPUT_TOGGLE_TIMING),
    [userInputMotion],
  );
  // Collapsing the inset is instant: the sinking card still covers the strip
  // being revealed, and animating the inset downward drifted the short-content
  // end anchor.
  const userInputInsetProgress = useDerivedValue<number>(() => {
    if (userInputMotion === "collapsed") return 0;
    return userInputMotion === "fresh" ? 1 : withTiming(1, USER_INPUT_TOGGLE_TIMING);
  }, [userInputMotion]);
  const userInputCardCoverage = useSharedValue(0);
  const userInputPanelsTop = useSharedValue(0);
  const userInputCardTop = useSharedValue(0);
  const composerPopoverHeight = useSharedValue(0);
  const { freeze, scrollMessageToEnd } = useKeyboardScrollToEnd({ listRef });
  const reduceMotion = useReducedMotion();
  // Repin timers fire after the render that scheduled them, so they read follow
  // state from the ref the writers below keep in step with it.
  const endFollowEnabledRef = useRef(true);
  const overlayRepinTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);
  const scheduleOverlayRepin = (delayMs: number) => {
    if (overlayRepinTimerRef.current !== null) {
      clearTimeout(overlayRepinTimerRef.current);
    }
    overlayRepinTimerRef.current = setTimeout(() => {
      overlayRepinTimerRef.current = null;
      const list = listRef.current;
      if (!endFollowEnabledRef.current || !list || list.getState().isAtEnd) return;
      void list.scrollToEnd({ animated: Platform.OS === "ios" && !reduceMotion });
    }, delayMs);
  };
  // LegendList does not re-anchor short followed conversations when floating
  // coverage changes after load. Re-pin each time it settles at a new value;
  // the repin checks follow state so a user who scrolled up stays put.
  const settledFloatingCoverageRef = useRef(0);
  const repinAfterCoverageSettles = (coverage: number) => {
    if (coverage === settledFloatingCoverageRef.current) return;
    settledFloatingCoverageRef.current = coverage;
    scheduleOverlayRepin(50);
  };
  const floatingCoverageTarget = showFloatingStatus ? FLOATING_WORKING_CONTROL_COVERAGE : 0;
  const floatingControlCoverage = useDerivedValue(
    () =>
      withTiming(
        floatingCoverageTarget,
        { duration: 180, reduceMotion: ReduceMotion.System },
        (finished) => {
          if (finished) runOnJS(repinAfterCoverageSettles)(floatingCoverageTarget);
        },
      ),
    [floatingCoverageTarget],
  );
  const userInputCoverageApplies = Platform.OS === "ios" && activeUserInputRequestId !== null;
  const questionStatusSpace = useAnimatedStyle(() => ({ height: floatingControlCoverage.value }));
  const combinedContentInsetEndAdjustment = useSharedValue(
    Math.max(0, estimatedOverlayHeight - nativeInsetOvercount),
  );
  useAnimatedReaction(
    () =>
      questionInFlow
        ? 0
        : contentInsetEndAdjustment.value +
          floatingControlCoverage.value +
          (userInputCoverageApplies
            ? userInputInsetProgress.value * userInputCardCoverage.value
            : 0),
    (value) => {
      combinedContentInsetEndAdjustment.set(value);
    },
    [questionInFlow, userInputCoverageApplies],
  );
  const composerPopoverLift = useDerivedValue(() =>
    withTiming(
      !composerSlotHidden && composerPopoverHeight.value > 0 ? composerPopoverHeight.value + 8 : 0,
      { duration: 180, easing: Easing.out(Easing.cubic), reduceMotion: ReduceMotion.System },
    ),
  );
  const floatingControlLift = useDerivedValue(
    () =>
      Math.max(
        userInputCoverageApplies
          ? userInputCardProgress.value * userInputCardCoverage.value -
              userInputPanelsTop.value -
              userInputCardTop.value
          : 0,
        composerPopoverLift.value,
      ),
    [userInputCoverageApplies],
  );
  const handleEndFollowEnabledChange = (enabled: boolean) => {
    endFollowEnabledRef.current = enabled;
    setEndFollowEnabled(enabled);
  };
  // A jump this thread never reached lets go when it closes.
  useEffect(() => {
    const scope = ensureThreadScope();
    return () => {
      scope.abort();
      if (overlayRepinTimerRef.current !== null) clearTimeout(overlayRepinTimerRef.current);
      cancelComposerHeightSettle();
    };
  }, [cancelComposerHeightSettle, props.bodyMountKey]);
  useEffect(() => () => finishThreadMessageJump(selectedThreadKey), [selectedThreadKey]);
  const handleToggleUserInputCollapsed = () => {
    if (activeUserInputRequestId === null) {
      return;
    }
    if (userInputCollapsed) {
      setUserInputToggle({ requestId: activeUserInputRequestId, collapsed: false });
      if (!questionInFlow) scheduleOverlayRepin(USER_INPUT_TOGGLE_DURATION_MS + 50);
    } else {
      Keyboard.dismiss();
      setUserInputToggle({ requestId: activeUserInputRequestId, collapsed: true });
      if (!questionInFlow) scheduleOverlayRepin(60);
    }
  };
  const showContent = props.showContent ?? true;
  // Showing the thread counts as viewing it, before its live shell arrives too.
  useAtomMount(
    threadVisitTracker(
      showContent && !props.draftMode
        ? { environmentId: props.environmentId, threadId: props.selectedThread.id }
        : null,
    ),
  );
  const providerSubagentProvider = props.serverConfig?.providers.find(
    (provider) => provider.instanceId === props.selectedThread.modelSelection.instanceId,
  );
  const providerSubagentModelSlug = providerSubagentProvider
    ? resolveSelectableModel(
        providerSubagentProvider.driver,
        props.selectedThread.modelSelection.model,
        providerSubagentProvider.models,
      )
    : null;
  const providerSubagentCatalogModel = providerSubagentProvider?.models.find(
    (model) => model.slug === providerSubagentModelSlug,
  );
  const workspaceContentWidth = useWorkspaceContentWidth();
  // Clearing animated width can retain the unfolded width after Android resumes folded.
  const composerWidthStyle = useAnimatedStyle(() =>
    isSplitLayout && workspaceContentWidth !== null
      ? {
          width: Math.max(
            0,
            workspaceContentWidth.value - controlInsets.left - controlInsets.right,
          ),
          right: undefined,
        }
      : { width: "auto", right: controlInsets.right },
  );
  const selectedProviderSkills = useThreadTranscriptSkills(props, isProviderSubagent);
  const currentPendingApprovals = () =>
    props.selectedThreadDetailRef === null
      ? []
      : (appAtomRegistry.get(
          environmentThreadDetails.pendingRequestsAtom(props.selectedThreadDetailRef),
        )?.approvals ?? []);
  const persistence = useThreadPersistence(props, {
    goalPending,
    locked: isProviderSubagent || contentPresentationKind !== "ready" || !!startHold,
    stopping: !!runStop,
    queued: queuedCount > 0,
    stop: handleStopThread,
  });
  const persistenceBanner = isProviderSubagent ? null : persistence.banner;
  const handleSendMessage = async (
    followUp?: ActiveTurnComposerAction,
    stillSendable?: () => boolean,
  ) => {
    if (persistence.pending || props.cloudState.composerBlockReason !== null) return null;
    const scope = ensureThreadScope().signal;
    const targetThreadKey = selectedThreadKey;
    const hasUserMessage = selectedThreadFeed.some(
      (entry) => entry.type === "message" && entry.message.role === "user",
    );
    // Runs only once the send path has validated the draft and is about to deliver it, so an
    // empty submit, a queued-message edit, or `/feedback` leaves approvals alone.
    const approvalsToDecline = props.activePendingApprovals;
    const declineBeforeDispatch = redirectDecline(
      props,
      scope,
      approvalsToDecline,
      stillSendable,
      currentPendingApprovals,
    );
    let dismissingKeyboard = false;
    const messageId = await props.onSendMessage(followUp, declineBeforeDispatch, () => {
      if (
        scope.aborted ||
        Platform.OS !== "ios" ||
        !hasUserMessage ||
        !KeyboardController.isVisible()
      )
        return;
      setSendingWithKeyboard(true);
      dismissingKeyboard = true;
    });
    if (messageId === null || scope.aborted) {
      return messageId;
    }
    clearUsageLimitsFor(targetThreadKey);
    const nextAnchorMessageId = resolveThreadFeedSubmissionAnchor({
      currentAnchorMessageId: anchorMessageId,
      submittedMessageId: messageId,
      hasStartedTurn: props.selectedThread.latestRun !== null,
      hasUserMessage,
      queuedMessageCount: props.selectedThreadQueueCount,
      deliveryDeferred: props.connectionStateLabel !== "connected",
    });
    feedRef.current?.resetEndFollow();
    setAnchorMessageId(nextAnchorMessageId);
    if (!dismissingKeyboard) composerEditorRef.current?.blur();
    const followSubmission =
      contentPresentationKind === "ready" &&
      (dismissingKeyboard || nextAnchorMessageId === messageId);
    if (dismissingKeyboard || followSubmission) {
      // Commit the optimistic row before UIKit chooses the closing scroll offset.
      requestAnimationFrame(() => {
        if (scope.aborted) return;
        // Scrolling freezes the keyboard inset, so wait until dismissal has removed it.
        void KeyboardController.dismiss()
          .then(() => {
            if (!followSubmission || scope.aborted || !endFollowEnabledRef.current) return;
            return scrollMessageToEnd({ animated: !reduceMotion, closeKeyboard: false });
          })
          .catch(() => {
            if (!scope.aborted) freeze.set(false);
          });
      });
    }
    return messageId;
  };
  const stableStopThread = useStableComposerEvent(handleStopThread);
  const stableSendMessage = useStableComposerEvent(handleSendMessage);
  const stableShowUsageLimits = useStableComposerEvent(showUsageLimits);
  const stableEditorFocusChange = useStableComposerEvent(handleOwnedInputFocusChange);
  const { composerDraftKey, onChangeDraftMessage } = props;
  const handleEditPendingMessage = (message: QueuedThreadMessage) => {
    if (activeUserInputRequestId !== null) return;
    const scope = ensureThreadScope().signal;
    void settlePromise(() => editPendingThreadMessage(message)).then((edited) => {
      if (AsyncResult.isFailure(edited)) {
        const error = squashAtomCommandFailure(edited);
        Dialog.alert(
          gt("Could not edit message"),
          error instanceof Error ? error.message : gt("Please try again."),
        );
        return;
      }
      if (
        edited.value &&
        !scope.aborted &&
        selectedThreadKey === scopedThreadKey(message.environmentId, message.threadId)
      ) {
        composerEditorRef.current?.focus();
      }
    });
  };
  const collapseComposer = () => {
    if (!ownedInputFocusedRef.current && !KeyboardController.isVisible()) return;
    composerEditorRef.current?.blur();
  };
  const handleUseArtifactTemplate = (template: CodexArtifactTemplate) => {
    const draftMessage =
      composerDraftKey === null ? "" : getComposerDraftSnapshot(composerDraftKey).text;
    const nextDraft = appendCodexArtifactTemplateUsePrompt(draftMessage, template);
    if (nextDraft !== draftMessage) onChangeDraftMessage(nextDraft);
    requestAnimationFrame(() => {
      composerEditorRef.current?.focus();
      composerEditorRef.current?.setSelection({ start: nextDraft.length, end: nextDraft.length });
    });
  };
  const handleScrollToEnd = () => {
    void Haptics.selectionAsync();
    void scrollMessageToEnd({ animated: !reduceMotion, closeKeyboard: false }).catch(() => {
      freeze.set(false);
    });
  };

  const { themeAppearance } = useAppearancePreferences();
  const isDarkMode = themeAppearance === "dark";

  const handleFeedTouchStart = (event: GestureResponderEvent) => {
    // Skip tap-to-dismiss tracking entirely when the editor is unfocused and keyboard is closed
    // so resting feed taps/scrolls never pay JS move math or cross the bridge to call blur().
    if (!ownedInputFocusedRef.current && !KeyboardController.isVisible()) {
      feedTouchStartRef.current = null;
      return;
    }
    feedTouchStartRef.current = {
      pageX: event.nativeEvent.pageX,
      pageY: event.nativeEvent.pageY,
    };
  };

  const handleFeedTouchMove = (event: GestureResponderEvent) => {
    const start = feedTouchStartRef.current;
    if (!start) {
      return;
    }
    const deltaX = event.nativeEvent.pageX - start.pageX;
    const deltaY = event.nativeEvent.pageY - start.pageY;
    if (Math.hypot(deltaX, deltaY) > 8) {
      feedTouchStartRef.current = null;
    }
  };

  const handleFeedTouchEnd = () => {
    if (feedTouchStartRef.current) {
      collapseComposer();
    }
    feedTouchStartRef.current = null;
  };
  const handleFeedTouchCancel = () => {
    feedTouchStartRef.current = null;
  };
  return (
    <View className="flex-1" onLayout={handleScreenLayout}>
      <ThreadStreamHaptics threadRef={props.selectedThreadDetailRef} />
      <ThreadPenFocusScope threadRef={props.selectedThreadDetailRef} />
      {snoozedUntil !== null ? (
        <ThreadSnoozeClockEffect snoozedUntil={snoozedUntil} onTick={setLifecycleNow} />
      ) : null}
      {!usesNativeWorkspaceColumns ? <NativeLayoutObserver onChange={setScreenMetrics} /> : null}
      {props.draftMode ? (
        props.draftMode.content(
          navigationHeaderHeight,
          liveKeyboardHeight + estimatedOverlayHeight + 24,
          draftViewportHeight,
        )
      ) : showContent ? (
        <View
          style={{ flex: 1 }}
          onTouchStart={handleFeedTouchStart}
          onTouchMove={handleFeedTouchMove}
          onTouchEnd={handleFeedTouchEnd}
          onTouchCancel={handleFeedTouchCancel}
        >
          <View
            pointerEvents="none"
            className={
              Platform.OS === "android"
                ? "absolute inset-0 bg-thread-canvas"
                : "absolute inset-0 bg-screen"
            }
          />
          <View
            testID="thread-automation-slot"
            onLayout={(event) => setAutomationStripVisible(event.nativeEvent.layout.height > 0)}
          >
            <MobileAutomationStrip
              key={`automation:${props.environmentId}:${props.selectedThread.id}`}
              environmentId={props.environmentId}
              threadId={props.selectedThread.id}
              feed={props.selectedThreadFeed}
              topInset={headerOverlap}
            />
          </View>
          <RenderErrorBoundary
            key={props.bodyMountKey}
            resetKeys={[props.threadCwd]}
            renderFallback={(fallback) => (
              <RenderFailureView
                {...fallback}
                title={gt("The conversation couldn't be displayed")}
                bottomInset={estimatedOverlayHeight}
              />
            )}
          >
            <WorkspaceMutationIdProvider threadRef={props.selectedThreadDetailRef}>
              <ThreadFeed
                toolCallVisibility={toolCallVisibility}
                environmentId={props.environmentId}
                offline={props.connectionStateLabel !== "connected"}
                threadId={props.selectedThread.id}
                detailRef={props.selectedThreadDetailRef}
                workspaceRoot={props.threadCwd}
                feed={props.selectedThreadFeed}
                statusLines={statusLines}
                pendingHandoff={props.pendingHandoff}
                worktreeSetup={props.worktreeSetup}
                worktreeSetupDetails={props.worktreeSetupDetails}
                preparingWorktree={
                  props.creationState?.kind === "preparing" &&
                  props.creationState.preparingWorktree &&
                  !props.worktreeSetup
                }
                queuedMessages={props.queuedMessages}
                dispatchingMessageId={props.dispatchingMessageId}
                onEditPendingMessage={
                  isProviderSubagent || activeUserInputRequestId !== null
                    ? null
                    : handleEditPendingMessage
                }
                contentPresentation={props.contentPresentation}
                agentLabel={agentLabel}
                threadTitle={props.selectedThread.title}
                latestRun={props.activityRun}
                activeWorkStartedAt={props.activeWorkStartedAt}
                runlessWorkActive={props.runlessWorkActive ?? false}
                listRef={listRef}
                freeze={freeze}
                anchorMessageId={anchorMessageId}
                jumpToMessageId={jumpMessageLoaded ? jumpMessageId : null}
                onJumpedToMessage={() => finishThreadMessageJump(selectedThreadKey)}
                ref={feedRef}
                contentInsetEndAdjustment={combinedContentInsetEndAdjustment}
                keyboardOffset={composerKeyboardOffset}
                sendingWithKeyboard={sendingWithKeyboard}
                fitShortFeedToViewport={questionInFlow && !isKeyboardVisible}
                contentTopInset={automationStripVisible ? 0 : headerOverlap}
                contentBottomInset={
                  questionInFlow
                    ? 0
                    : estimatedOverlayHeight +
                      (showFloatingStatus ? FLOATING_WORKING_CONTROL_COVERAGE : 0)
                }
                placeholderKeyboardLift={placeholderKeyboardLift}
                contentMaxWidth={contentMaxWidth}
                historyControls={props.historyControls}
                pullRefresh={props.pullRefresh}
                onRetryLoad={props.onRetryLoad}
                contentSideInsets={Regions.deriveContentSideInsets(nativeMetrics)}
                layoutVariant={layoutVariant}
                usesAutomaticContentInsets={props.usesAutomaticContentInsets}
                onHeaderMaterialVisibilityChange={props.onHeaderMaterialVisibilityChange}
                onEndFollowEnabledChange={handleEndFollowEnabledChange}
                catchingUp={props.threadCatchingUp}
                skills={selectedProviderSkills}
                onUseArtifactTemplate={handleUseArtifactTemplate}
              />
            </WorkspaceMutationIdProvider>
          </RenderErrorBoundary>
          <ThreadConversationFind
            environmentId={props.environmentId}
            threadId={props.selectedThread.id}
            feed={props.selectedThreadFeed}
            top={props.usesAutomaticContentInsets ? navigationHeaderHeight : 0}
            older={
              props.historyControls
                ? {
                    hasMore: props.historyControls.hasMoreHistory,
                    loading: props.historyControls.loading,
                    onLoad: props.historyControls.onLoadEarlier,
                  }
                : null
            }
          />
        </View>
      ) : (
        <View className="flex-1" />
      )}

      {showContent ? (
        <ThreadBrowserFloat
          key={props.bodyMountKey}
          environmentId={props.environmentId}
          threadId={props.selectedThread.id}
          enabled={serverBrowserEnabled}
          connected={props.connectionStateLabel === "connected"}
          goat2Enabled={!props.draftMode}
          hasBrowserWork={props.selectedThreadFeed.some((entry) =>
            entry.type === "work-toggle" ? entry.toolSurface === "browser" || entry.summaryToolIcon === "browser"
              : entry.type === "activity-group" && entry.activities.some((activity) => activity.workEntry.toolSurface === "browser"))}
          top={navigationHeaderHeight + 8}
          onOpen={openBrowserPreview}
        />
      ) : null}

      {showContent ? (
        <KeyboardStickyView
          enabled={keyboardStickyEnabled}
          pointerEvents="box-none"
          style={
            questionInFlow
              ? {
                  marginLeft: controlInsets.left,
                  marginRight: controlInsets.right,
                  marginBottom: controlInsets.bottom,
                }
              : { position: "absolute", bottom: 0, left: 0, right: 0, top: 0 }
          }
          offset={{ closed: 0, opened: composerKeyboardOffset }}
        >
          <ComposerPopoverHost
            hidden={composerSlotHidden}
            popoverHeight={composerPopoverHeight}
            inFlow={questionInFlow}
          >
            {/* The fixed sticky host gives this bottom-anchored child a stable
              coordinate space. Its top and height can then animate together
              instead of the auto-sized host jumping to Yoga's destination. */}
            <Animated.View
              pointerEvents="box-none"
              style={
                questionInFlow
                  ? isSplitLayout
                    ? composerWidthStyle
                    : undefined
                  : [
                      {
                        position: "absolute",
                        bottom: controlInsets.bottom,
                        left: controlInsets.left,
                        right: controlInsets.right,
                        paddingTop: FLOATING_WORKING_CONTROL_COVERAGE,
                      },
                      composerWidthStyle,
                    ]
              }
            >
              {questionInFlow ? (
                <Animated.View pointerEvents="none" style={questionStatusSpace} />
              ) : null}
              {/* No paddingTop here: the overlay's measured height becomes the
                list's bottom inset, so any padding above the pill/composer
                pushes the resting content floor up by the same amount. */}
              <View
                ref={composerOverlayRef}
                onLayout={handleComposerOverlayLayout}
                className="w-full"
              >
                <FloatingWorkingControl
                  environmentId={props.environmentId}
                  colorScheme={isDarkMode ? "dark" : "light"}
                  status={floatingStatus}
                  extensionStatus={piExtensionForControl(floatingStatus, extensionStatus)}
                  lift={floatingControlLift}
                  devicePreview={
                    devicePreviewCount > 0
                      ? { count: devicePreviewCount, onPress: openDevicePreview }
                      : null
                  }
                  browserPreview={
                    browserTabCount > 0
                      ? { count: browserTabCount, onPress: () => openBrowserPreview() }
                      : null
                  }
                  showScrollToEnd={showScrollToEndButton}
                  onScrollToEnd={handleScrollToEnd}
                  agents={agentsSegment}
                  onOpenAgents={() => {
                    dismissKeyboardIfVisible();
                    navigation.navigate("ThreadAgents", {
                      environmentId: props.environmentId,
                      threadId: props.selectedThread.id,
                    });
                  }}
                  queuedCount={visibleQueuedCount}
                  onOpenQueue={() => {
                    dismissKeyboardIfVisible();
                    navigation.navigate("ThreadQueue", {
                      environmentId: props.environmentId,
                      threadId: props.selectedThread.id,
                    });
                  }}
                />
                {workingFloatingStatus(props.activeWorkStartedAt, props.activityRun) !== null &&
                props.activityRun?.survivingRestartNotice ? (
                  <Text className="px-3 text-xs text-foreground-muted">
                    {props.activityRun.survivingRestartNotice}
                  </Text>
                ) : null}
                <ComposerCards
                  maxWidth={contentMaxWidth}
                  onHeight={(height) => {
                    handleCardsHeight(height);
                    if (Platform.OS === "ios") userInputPanelsTop.set(height);
                  }}
                >
                  {!props.draftMode &&
                  props.serverConfig?.environment.capabilities.worktreeRestore === true ? (
                    <LiveThreadWorkspaceBanner
                      environmentId={props.environmentId}
                      threadId={props.selectedThread.id}
                    />
                  ) : null}
                  <ChildThreadApprovals
                    threadRef={props.selectedThreadDetailRef}
                    maxHeight={pendingUserInputMaxHeight}
                    onOpenWorker={(threadRef) => {
                      Keyboard.dismiss();
                      openLinkedThread(threadRef);
                    }}
                  />
                  {/* A draft shows only its persistence status; a started thread shows every banner in one stack. */}
                  {contentPresentationKind === "ready" && (!props.draftMode || persistenceBanner !== null) ? (
                    <ComposerStatusBanners
                      tasks={props.draftMode ? null : composerTasks}
                      goal={props.draftMode ? null : props.selectedThread.goal}
                      activeThreadBusy={props.activeThreadBusy}
                      canOperateThread={props.canOperateThread}
                      hasBlockingTopDrawer={
                        props.activePendingApproval !== null || props.activePendingUserInput !== null
                      }
                      pendingBackgroundTasks={props.draftMode ? NO_BACKGROUND_TASKS : cardBackgroundTasks}
                      backgroundStopPending={statusPending}
                      onOpenBackgroundWork={openBackgroundWork}
                      onStopBackgroundWork={() => void runStatusAction("stop")}
                      onGoalControl={persistence.pending ? undefined : handleGoalControl}
                      persistence={persistenceBanner}
                    />
                  ) : null}
                  {props.queuedRunEdit !== null ? (
                    <Animated.View
                      className="shrink-0"
                      entering={FadeInDown.duration(180)}
                      exiting={FadeOut.duration(120)}
                    >
                      <ComposerQueuedEditBanner
                        saving={props.isSavingQueuedEdit}
                        onCancel={() => {
                          voiceInputSession.cancel(props.composerDraftKey);
                          props.onCancelQueuedRunEdit();
                        }}
                      />
                    </Animated.View>
                  ) : null}
                  <UsageLimitRecoveryCard
                    key={`${props.selectedThread.id}:${props.selectedThread.latestRun?.runId ?? ""}`}
                    thread={props.selectedThread}
                    environmentId={props.environmentId}
                    goat2Recovery={usageLimitRecovery.recovery}
                    onRetry={usageLimitRecovery.retry}
                    onDismiss={usageLimitRecovery.dismiss}
                  />
                  <ComposerThreadBars
                    threadRef={props.selectedThreadDetailRef}
                    canOperateThread={props.canOperateThread}
                  />
                  {props.feedbackSubmissions.map((submission) => (
                    <ComposerFeedback
                      key={submission.id}
                      submission={submission}
                      onDismiss={() => props.onDismissFeedback(submission.id)}
                    />
                  ))}
                  {composerError !== null ? (
                    <Animated.View
                      className="shrink-0"
                      entering={FadeInDown.duration(180)}
                      exiting={FadeOut.duration(120)}
                    >
                      <ComposerErrorNotice
                        message={composerError}
                        onDismiss={() => clearThreadComposerError(selectedThreadKey)}
                      />
                    </Animated.View>
                  ) : null}
                  <CompactBeforeSendNotice state={props.compactBeforeSend} />
                  {usageLimitsReport && activeUserInputRequestId === null ? (
                    <Animated.View
                      className="shrink-0 px-4"
                      style={{ paddingBottom: USAGE_LIMITS_PANEL_GAP }}
                      onLayout={handleUsageLimitsLayout}
                      entering={FadeInDown.duration(220)}
                      exiting={FadeOut.duration(140)}
                    >
                      <ComposerUsageLimits
                        report={usageLimitsReport}
                        environmentId={props.environmentId}
                        maxHeight={usageLimitsMaxHeight}
                        onClose={dismissUsageLimits}
                      />
                    </Animated.View>
                  ) : null}
                  {props.creationState?.kind === "failed" ? (
                    <ThreadCreationFailedSlot
                      reason={props.creationState.reason}
                      onEditTask={props.creationState.onEditTask}
                      bottomInset={composerBottomInset}
                    />
                  ) : null}
                </ComposerCards>
                <ComposerCards maxWidth={contentMaxWidth} onHeight={handlePendingCardHeight}>
                  {props.activePendingApproval || props.activePendingUserInput ? (
                    <Animated.View
                      className="shrink-0 gap-3 px-4 pb-3"
                      style={
                        activeUserInputRequestId !== null
                          ? { paddingBottom: composerBottomInset }
                          : undefined
                      }
                      entering={FadeInDown.duration(220)}
                      exiting={FadeOut.duration(140)}
                    >
                      {props.activePendingApproval ? (
                        <View className="gap-2">
                          <PendingRequestPagerBar
                            index={props.approvalIndex ?? 0}
                            count={props.approvalCount ?? props.activePendingApprovals.length}
                            label={gt("Pending approvals")}
                            onPrev={props.onSelectPrevApproval}
                            onNext={props.onSelectNextApproval}
                            testIDPrefix="thread-approval-pager"
                          />
                          <PendingApprovalCard
                            maxHeightStyle={approvalHeightStyle}
                            canOperateThread={props.canOperateThread}
                            approval={props.activePendingApproval}
                            respondingApprovalId={props.respondingApprovalId}
                            onRespond={props.onRespondToApproval}
                          />
                        </View>
                      ) : null}
                      {props.activePendingUserInput ? (
                        <View className="gap-2">
                          <PendingRequestPagerBar
                            index={props.userInputIndex ?? 0}
                            count={
                              props.userInputCount ??
                              (props.activePendingUserInputs?.length ?? 1)
                            }
                            label={gt("Pending questions")}
                            onPrev={props.onSelectPrevUserInput}
                            onNext={props.onSelectNextUserInput}
                            testIDPrefix="thread-user-input-pager"
                          />
                          <PendingUserInputCard
                            environmentId={props.environmentId}
                            threadId={props.selectedThread.id}
                            workspaceRoot={props.threadCwd}
                            canOperateThread={props.canOperateThread}
                            pendingUserInput={props.activePendingUserInput}
                            maxHeight={pendingUserInputMaxHeight}
                            collapsed={userInputCollapsed}
                            onToggleCollapsed={handleToggleUserInputCollapsed}
                            onStopThread={handleStopThread}
                            cardProgress={userInputCardProgress}
                            cardCoverage={userInputCardCoverage}
                            onLayout={
                              Platform.OS === "ios"
                                ? (event) => userInputCardTop.set(event.nativeEvent.layout.y)
                                : undefined
                            }
                            onInputFocusChange={handleOwnedInputFocusChange}
                            drafts={props.activePendingUserInputDrafts}
                            answers={props.activePendingUserInputAnswers}
                            respondingUserInputId={props.respondingUserInputId}
                            onSelectOption={props.onSelectUserInputOption}
                            onChangeCustomAnswer={props.onChangeUserInputCustomAnswer}
                            onSubmit={props.onSubmitUserInput}
                            onDismiss={props.onDismissUserInput}
                          />
                        </View>
                      ) : null}
                    </Animated.View>
                  ) : null}
                </ComposerCards>

                <ComposerSlot hidden={composerSlotHidden} onHeight={handleComposerSlotHeight}>
                  {isProviderSubagent ? (
                    <View
                      className="self-center px-3 pt-1.5"
                      style={{
                        width: "100%",
                        maxWidth: contentMaxWidth,
                        paddingBottom: composerBottomInset + 6,
                      }}
                    >
                      <ProviderSubagentBar
                        provider={providerSubagentProvider ?? null}
                        modelLabel={
                          providerSubagentCatalogModel?.name ??
                          formatModelSlugName(props.selectedThread.modelSelection.model)
                        }
                        effortLabel={formatModelSelectionEffort(
                          props.selectedThread.modelSelection,
                          providerSubagentProvider?.models,
                          reportedModelSelection,
                        )}
                        status={props.providerSubagentStatus ?? null}
                        inspect={
                          providerSubagentProvider?.driver === "antigravity"
                            ? {
                                environmentId: props.environmentId,
                                threadId: props.selectedThread.id,
                              }
                            : null
                        }
                        onOpenParent={
                          props.selectedThread.lineage.parentThreadId === null
                            ? null
                            : () =>
                                openLinkedThread({
                                  environmentId: String(props.environmentId),
                                  threadId: String(props.selectedThread.lineage.parentThreadId),
                                })
                        }
                      />
                    </View>
                  ) : (
                    <>
                      {props.cloudState.launchSourceNotice || offlineSnapshotAge !== null ? (
                        <ComposerStatusInset contentMaxWidth={contentMaxWidth}>
                          {props.cloudState.launchSourceNotice ? (
                            <ComposerStatusText>
                              {props.cloudState.launchSourceNotice}
                            </ComposerStatusText>
                          ) : null}
                          {offlineSnapshotAge === null ? null : (
                            <ComposerConnectionNotice
                              machineLabel={props.environmentLabel ?? gt("This machine")}
                              phase={props.connectionStateLabel}
                              snapshotAge={offlineSnapshotAge}
                            />
                          )}
                        </ComposerStatusInset>
                      ) : null}
                      {props.cloudRun ? (
                        <CloudTaskStatus
                          card={props.cloudRun}
                          onRetry={props.onRetryCloudRun ?? null}
                        />
                      ) : null}
                      {props.cloudState.composerBlockReason ? (
                        <ComposerStatusInset contentMaxWidth={contentMaxWidth}>
                          <ComposerStatusText>
                            {props.cloudState.composerBlockReason}
                          </ComposerStatusText>
                        </ComposerStatusInset>
                      ) : null}
                      <MemoizedThreadComposer
                        isDraft={Boolean(props.draftMode)}
                        persistence={persistence.toggle}
                        persistencePending={!!persistence.pending}
                        canOperateThread={props.canOperateThread}
                        reportedModelSelection={reportedModelSelection}
                        editorRef={composerEditorRef}
                        placeholder={
                          props.activePendingApproval
                            ? props.activePendingApproval.supportsFeedback
                              ? gt("Decline with feedback")
                              : gt("Decline with a message")
                            : gt("Ask anything")
                        }
                        contentMaxWidth={contentMaxWidth}
                        draftControls={props.draftMode?.controls(draftViewportHeight)}
                        connectionState={props.connectionStateLabel}
                        environmentLabel={props.environmentLabel}
                        selectedThread={props.selectedThread}
                        hasCompactableConversation={
                          hasCompactableConversation && !props.isCompacting
                        }
                        serverConfig={props.serverConfig}
                        queueCount={props.selectedThreadQueueCount}
                        activeThreadBusy={props.activeThreadBusy}
                        canStopThread={props.canStopThread}
                        environmentId={props.environmentId}
                        projectCwd={threadWorkspaceCwd({
                          threadCwd: props.threadCwd,
                          projectWorkspaceRoot: props.projectWorkspaceRoot,
                          isDraft: props.draftMode !== undefined,
                        })}
                        // Keep follow-ups in the draft until server creation succeeds, or rejection strands them in the outbox.
                        sendBlockedReason={
                          (props.connectionRefused ? props.connectionError ?? gt("Access denied") : null) ??
                          (persistence.pending ? gt("Syncing…") : null) ??
                          props.cloudState.composerBlockReason ??
                          (props.draftMode
                            ? props.draftMode.sendBlockedReason
                            : props.creationState?.kind === "preparing" &&
                                !props.creationState.serverOwned
                              ? gt("Starting the task…")
                              : null)
                        }
                        interactionLocked={props.draftMode?.interactionLocked}
                        draftKey={props.composerDraftKey ?? undefined}
                        followUpBehavior={
                          props.activePendingApprovals.length > 0 &&
                          props.activePendingUserInput === null
                            ? "steer"
                            : props.followUpBehavior
                        }
                        canSteerActiveTurn={props.canSteerActiveTurn}
                        hidden={composerSlotHidden}
                        queuedEdit={
                          props.queuedRunEdit === null
                            ? null
                            : {
                                existingAttachments: props.queuedRunEdit.existingAttachments,
                                saving: props.isSavingQueuedEdit,
                                onRemoveExistingAttachment: props.onRemoveQueuedEditAttachment,
                              }
                        }
                        bottomInset={composerBottomInset}
                        onChangeDraftMessage={props.onChangeDraftMessage}
                        onPickDraftMedia={props.onPickDraftMedia}
                        onPickDraftFiles={props.onPickDraftFiles}
                        onCaptureDraftPhoto={props.onCaptureDraftPhoto}
                        onNativePasteImages={props.onNativePasteImages}
                        onNativePasteText={props.onNativePasteText}
                        onRemoveDraftImage={props.onRemoveDraftImage}
                        onStopThread={stableStopThread}
                        onResumeQueue={
                          persistence.pending || (persistence.paused && !queuedCount) ? null : props.onResumeQueue
                        }
                        onSendMessage={stableSendMessage}
                        onShowUsageLimits={stableShowUsageLimits}
                        canSwitchProvider={props.canSwitchThreadProvider}
                        onUpdateModelSelection={props.onUpdateThreadModelSelection}
                        onUpdateRuntimeMode={props.onUpdateThreadRuntimeMode}
                        onUpdateInteractionMode={props.onUpdateThreadInteractionMode}
                        onEditorFocusChange={stableEditorFocusChange}
                      />
                    </>
                  )}
                </ComposerSlot>
              </View>
            </Animated.View>
          </ComposerPopoverHost>
        </KeyboardStickyView>
      ) : null}
    </View>
  );
}
