// @vitest-environment jsdom
import { EnvironmentId, ProjectId, ThreadId } from "@goat2/contracts";
import type { EnvironmentThreadShell } from "@goat2/client-runtime/state/shell";
import { act, createElement, useEffect, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";
import type { ThreadDetailScreenProps } from "./ThreadDetailScreenProps";

const mocks = vi.hoisted(() => ({
  feedMounts: 0,
  feedUnmounts: 0,
  lastFeedThreadId: null as string | null,
  composerMounts: 0,
  composerUnmounts: 0,
  lastComposerThreadId: null as string | null,
  browserFloatMounts: 0,
  browserFloatUnmounts: 0,
}));

vi.mock("react-native", () => ({
  AppState: { addEventListener: () => ({ remove: () => {} }) },
  Keyboard: { dismiss: vi.fn() },
  Platform: { OS: "ios", isPad: false },
  StyleSheet: { create: <T,>(styles: T) => styles, hairlineWidth: 1, absoluteFill: {} },
  useWindowDimensions: () => ({ width: 390, height: 844 }),
  View: (props: { readonly children?: ReactNode }) => createElement("div", null, props.children),
}));

vi.mock("react-native-keyboard-controller", () => ({
  KeyboardController: { dismiss: vi.fn() },
  KeyboardStickyView: (props: { readonly children?: ReactNode }) =>
    createElement("div", null, props.children),
  useKeyboardState: () => ({ isVisible: false, height: 0 }),
  useReanimatedKeyboardAnimation: () => ({
    height: { value: 0 },
    progress: { value: 0 },
  }),
}));

vi.mock("react-native-reanimated", () => {
  const AnimatedView = (props: { readonly children?: ReactNode }) =>
    createElement("div", null, props.children);
  return {
    default: { View: AnimatedView },
    Easing: { out: () => () => 0, cubic: () => 0 },
    FadeInDown: { duration: () => ({ easing: () => ({ reduceMotion: () => ({}) }) }) },
    FadeOut: { duration: () => ({ reduceMotion: () => ({}) }) },
    ReduceMotion: { System: "system" },
    runOnJS: (fn: unknown) => fn,
    useAnimatedReaction: () => {},
    useAnimatedStyle: () => ({}),
    useDerivedValue: (fn: () => unknown) => ({ value: fn() }),
    useReducedMotion: () => false,
    useSharedValue: (value: unknown) => ({ value }),
    withTiming: (value: unknown) => value,
  };
});

vi.mock("react-native-safe-area-context", () => ({
  useSafeAreaInsets: () => ({ top: 44, right: 0, bottom: 34, left: 0 }),
}));

vi.mock("@react-navigation/native", () => ({
  useFocusEffect: () => {},
  useIsFocused: () => true,
  useNavigation: () => ({ navigate: vi.fn(), goBack: vi.fn() }),
}));

vi.mock("@react-navigation/elements", async () => {
  const React = await import("react");
  return { HeaderHeightContext: React.createContext<number | undefined>(88) };
});

vi.mock("@effect/atom-react", () => ({
  useAtomMount: () => {},
  useAtomValue: () => ({}),
}));

vi.mock("expo-haptics", () => ({
  impactAsync: vi.fn(),
  selectionAsync: vi.fn(),
  ImpactFeedbackStyle: { Light: "light" },
}));

vi.mock("@legendapp/list/keyboard", () => ({
  useKeyboardChatComposerInset: () => ({ value: 0 }),
  useKeyboardScrollToEnd: () => ({ freeze: false, scrollMessageToEnd: vi.fn() }),
}));

vi.mock("../../lib/appState", () => ({ useAppActive: () => true }));
vi.mock("../../lib/clock", () => ({ useDeadlinePassed: () => false }));
vi.mock("../../lib/commandMetadata", () => ({
  makeTurnCommandMetadata: () => ({
    commandId: "cmd-1",
    messageId: "msg-1",
    threadId: "thr-1",
    createdAt: "2026-12-04T00:00:00.000Z",
  }),
}));
vi.mock("../../lib/uuid", () => ({ uuidv4: () => "test-uuid-1" }));
vi.mock("../../state/entities", () => ({
  useChildThreadInputs: () => [],
  useThreadReportedModelSelection: () => null,
}));
vi.mock("../../state/device", () => ({ useThreadDevicePreviewCount: () => 0 }));
vi.mock("../../state/preview", () => ({ useThreadServerBrowserTabCount: () => 0 }));
vi.mock("../../state/session", () => ({ useEnvironmentScopeDenied: () => false }));
// Find in thread has its own tests (features/conversation-find); this screen only places it.
vi.mock("../conversation-find/ConversationFind", () => ({ ThreadConversationFind: () => null }));
vi.mock("../../state/toolCallVisibility", () => ({ useToolCallVisibility: () => "all" }));
vi.mock("../../state/use-atom-command", () => ({
  useAtomCommand: () => vi.fn(async () => ({ _tag: "Success", value: {} })),
}));
vi.mock("../../state/orchestration", () => ({
  orchestrationEnvironment: {
    forceStopThread: { permissionAtom: () => ({}) },
    stopHeldTurn: { permissionAtom: () => ({}) },
  },
}));
vi.mock("../../state/threads", () => ({
  environmentThreadDetails: {
    runStopAtom: () => ({}),
    startHoldAtom: () => ({}),
    turnSubagentsAtom: () => ({}),
  },
  threadEnvironment: {
    interruptTurn: {},
    startTurn: {},
    goalControl: {},
    unsnooze: {},
    unsettle: {},
    updateMetadata: {},
    visit: {},
  },
}));
vi.mock("../../state/use-composer-drafts", () => ({
  getComposerDraftSnapshot: () => ({ text: "", attachments: [], context: [] }),
}));
vi.mock("../../state/thread-composer-error", () => ({
  clearThreadComposerError: vi.fn(),
  threadComposerErrorsAtom: {},
}));
vi.mock("../../state/edit-pending-thread-message", () => ({
  editPendingThreadMessage: vi.fn(),
}));
vi.mock("../../state/atom-registry", () => ({ appAtomRegistry: {} }));
vi.mock("../../components/ui/AppText", () => ({
  AppText: (props: { readonly children?: ReactNode }) => createElement("span", null, props.children),
}));
vi.mock("../../components/ui/Dialog", () => ({ alert: vi.fn(), confirm: vi.fn() }));
vi.mock("../../components/ui/AppActivityIndicator", () => ({
  AppActivityIndicator: () => createElement("span", { "data-spinner": "true" }),
}));
vi.mock("../../components/ui/AppSymbol", () => ({
  SymbolView: (props: { readonly name: string }) =>
    createElement("span", { "data-symbol": props.name }),
}));
vi.mock("../../components/RenderErrorBoundary", () => ({
  RenderErrorBoundary: (props: { readonly children?: ReactNode }) =>
    createElement("div", { "data-testid": "render-error-boundary" }, props.children),
  RenderFailureView: () => null,
}));
vi.mock("../../native/NativeLayoutObserver", () => ({ NativeLayoutObserver: () => null }));
vi.mock("../../native/NativeWorkspaceColumns", () => ({
  useNativeWorkspaceColumnsSupported: () => false,
}));
vi.mock("../../native/native-layout-metrics", () => ({
  useDeviceType: () => "phone",
  useDuoBottomBarInset: () => undefined,
  useNativeColumnLayoutMetrics: () => null,
  useNativeLayoutMetrics: () => null,
}));
vi.mock("../layout/workspace-content-width", () => ({ useWorkspaceContentWidth: () => 390 }));
vi.mock("../settings/appearance/AppearancePreferencesProvider", () => ({
  useAppearancePreferences: () => ({ themeVariables: {} }),
}));
vi.mock("../workspace/useSystemWorkspaceTabBar", () => ({
  useSidebarWorkspaceTabs: () => "none",
}));
vi.mock("../workspace/WorkspaceTabsContext", () => ({ useWorkspaceTabs: () => null }));
vi.mock("../voice-input/VoiceInputProvider", () => ({
  useGlobalVoiceInput: () => ({ session: { cancel: vi.fn() } }),
}));
vi.mock("../connection/useOfflineSnapshotAge", () => ({ useOfflineSnapshotAge: () => null }));
vi.mock("./thread-inspector-navigation", () => ({ useOpenThreadInspector: () => () => false }));
vi.mock("./useOpenLinkedThread", () => ({ useOpenLinkedThread: () => vi.fn() }));
vi.mock("./useThreadMessageJumpLoading", () => ({
  useThreadMessageJumpLoading: () => ({ jumpMessageId: null, jumpMessageLoaded: false }),
}));
vi.mock("./threadMessageJump", () => ({ finishThreadMessageJump: vi.fn() }));
vi.mock("./threadStreamHaptics", () => ({ threadStreamHaptics: () => ({}) }));
vi.mock("./threadVisitTracker", () => ({ threadVisitTracker: () => ({}) }));
vi.mock("./use-thread-transcript-skills", () => ({ useThreadTranscriptSkills: () => [] }));
vi.mock("./ThreadAgentsSheet", () => ({ useThreadTurnSubagents: () => null }));
vi.mock("./ThreadQueueControl", () => ({ useThreadQueuedCount: () => 0 }));
vi.mock("./composerTasksPresentation", () => ({ useThreadComposerTasks: () => null }));
vi.mock("./floating-working-status", async (importOriginal) => {
  const actual = await importOriginal<typeof import("./floating-working-status")>();
  return {
    ...actual,
    useRunStopAndStartHold: () => ({ runStop: null, startHold: null }),
  };
});
vi.mock("./floating-working-control", () => ({
  FLOATING_WORKING_CONTROL_COVERAGE: 48,
  FloatingWorkingControl: () => null,
}));
vi.mock("./ComposerStatusBanners", () => ({ ComposerStatusBanners: () => null }));
vi.mock("./ComposerSlot", () => ({
  ComposerCards: (props: { readonly children?: ReactNode }) =>
    createElement("div", null, props.children),
  ComposerSlot: (props: { readonly children?: ReactNode }) =>
    createElement("div", null, props.children),
  useSettledComposerHeight: () => ({
    height: 60,
    heightBesidePending: 60,
    onSlotHeight: vi.fn(),
    onCardsHeight: vi.fn(),
    onPendingHeight: vi.fn(),
    cancel: vi.fn(),
  }),
}));
vi.mock("./ComposerPopoverHost", () => ({
  ComposerPopoverHost: (props: { readonly children?: ReactNode }) =>
    createElement("div", null, props.children),
}));
vi.mock("./WorkspaceMutationIdProvider", () => ({
  WorkspaceMutationIdProvider: (props: { readonly children?: ReactNode }) =>
    createElement("div", null, props.children),
}));
vi.mock("./PendingApprovalCard", () => ({ PendingApprovalCard: () => null }));
vi.mock("./PendingRequestPagerBar", () => ({ PendingRequestPagerBar: () => null }));
vi.mock("./MobileAutomationStrip", () => ({ MobileAutomationStrip: () => null }));
vi.mock("../../i18n/safeGT", () => ({ useSafeGT: () => (s: string) => s }));
vi.mock("./PendingUserInputCard", () => ({ PendingUserInputCard: () => null }));
vi.mock("./ComposerErrorNotice", () => ({ ComposerErrorNotice: () => null }));
vi.mock("./LiveThreadWorkspaceBanner", () => ({ LiveThreadWorkspaceBanner: () => null }));
vi.mock("./ComposerFeedback", () => ({ ComposerFeedback: () => null }));
vi.mock("./ComposerUsageLimits", () => ({ ComposerUsageLimits: () => null }));
vi.mock("./ProviderSubagentBar", () => ({ ProviderSubagentBar: () => null }));
vi.mock("./ThreadCreationFailedSlot", () => ({ ThreadCreationFailedSlot: () => null }));
vi.mock("./CompactBeforeSendNotice", () => ({ CompactBeforeSendNotice: () => null }));
vi.mock("./ComposerQueuedEdit", () => ({ ComposerQueuedEditBanner: () => null }));
vi.mock("./ComposerThreadBars", () => ({ ComposerThreadBars: () => null }));
vi.mock("./ChildThreadApprovals", () => ({ ChildThreadApprovals: () => null }));
vi.mock("./CloudTaskStatus", () => ({ CloudTaskStatus: () => null }));
vi.mock("./UsageLimitRecoveryCard", () => ({ UsageLimitRecoveryCard: () => null }));
vi.mock("./useGoat2UsageLimitRecovery", () => ({ useGoat2UsageLimitRecovery: () => ({ recovery: null, retry: vi.fn(), dismiss: vi.fn() }) }));
vi.mock("./redirectDecline", () => ({ redirectDecline: () => null }));

vi.mock("./ThreadFeed", () => ({
  ThreadFeed: (props: { readonly threadId: string }) => {
    mocks.lastFeedThreadId = props.threadId;
    useEffect(() => {
      mocks.feedMounts += 1;
      return () => {
        mocks.feedUnmounts += 1;
      };
    }, []);
    return createElement("div", {
      "data-testid": "thread-feed",
      "data-thread-id": props.threadId,
    });
  },
}));

vi.mock("./ThreadComposer", () => ({
  COMPOSER_COLLAPSED_CHROME: 56,
  THREAD_COMPOSER_BOTTOM_GUTTER: 8,
  ThreadComposer: (props: { readonly selectedThread: { readonly id: string } }) => {
    mocks.lastComposerThreadId = props.selectedThread.id;
    useEffect(() => {
      mocks.composerMounts += 1;
      return () => {
        mocks.composerUnmounts += 1;
      };
    }, []);
    return createElement("div", {
      "data-testid": "thread-composer",
      "data-thread-id": props.selectedThread.id,
    });
  },
}));

vi.mock("../browser/ThreadBrowserFloat", () => ({
  ThreadBrowserFloat: (props: { readonly threadId: string }) => {
    useEffect(() => {
      mocks.browserFloatMounts += 1;
      return () => {
        mocks.browserFloatUnmounts += 1;
      };
    }, []);
    return createElement("div", {
      "data-testid": "thread-browser-float",
      "data-thread-id": props.threadId,
    });
  },
}));

import { ThreadDetailScreen } from "./ThreadDetailScreen";

const ENV_ID = EnvironmentId.make("pen:mac-studio");
const PROJECT_ID = ProjectId.make("proj_1");
const LOCAL_THREAD_ID = ThreadId.make("11111111-2222-4333-8444-555555555555");
const HOST_THREAD_ID = ThreadId.make("thr_host_assigned_1");
const OTHER_THREAD_ID = ThreadId.make("thr_other_2");

function makeShell(id: ThreadId): EnvironmentThreadShell {
  return {
    id,
    environmentId: ENV_ID,
    projectId: PROJECT_ID,
    title: "First send thread",
    modelSelection: { instanceId: "codex", model: "gpt-5" },
    runtimeMode: "full-access",
    interactionMode: "default",
    branch: "main",
    worktreePath: null,
    latestRun: null,
    status: "running",
    pendingBackgroundTasks: [],
    pendingRuntimeRequest: null,
    pullRequests: [],
    lastVisitedAt: null,
    settledOverride: null,
    settledAt: null,
    unsettledAt: null,
    snoozedUntil: null,
    snoozedAt: null,
    pinnedAt: null,
    pinOrderKey: null,
    autoSettleDisabledAt: null,
    source: {
      lineage: { parentThreadId: null, relationshipToParent: null, rootThreadId: id },
      creationSource: "mobile",
    },
    limitRecovery: null,
    runtime: null,
  } as unknown as EnvironmentThreadShell;
}

function makeProps(
  threadId: ThreadId,
  extra?: Partial<ThreadDetailScreenProps>,
): ThreadDetailScreenProps {
  return {
    cloudState: { showLocalWorkspace: true } as ThreadDetailScreenProps["cloudState"],
    canOperateThread: true,
    selectedThread: makeShell(threadId),
    selectedThreadDetailRef: { environmentId: ENV_ID, threadId },
    contentPresentation: { kind: "ready" },
    screenTone: { label: "Connected", pillClassName: "", textClassName: "" },
    connectionError: null,
    environmentLabel: "Mac Studio",
    feedbackSubmissions: [],
    onDismissFeedback: () => {},
    selectedThreadFeed: [],
    activityRun: null,
    activeWorkStartedAt: null,
    isCompacting: false,
    creationState: null,
    activePendingApproval: null,
    activePendingApprovals: [],
    respondingApprovalId: null,
    activePendingUserInput: null,
    activePendingUserInputDrafts: {},
    activePendingUserInputAnswers: null,
    respondingUserInputId: null,
    connectionStateLabel: "connected",
    activeThreadBusy: false,
    canStopThread: false,
    queuedRunEdit: null,
    composerDraftKey: `thread:${ENV_ID}:${threadId}`,
    followUpBehavior: "queue",
    canSteerActiveTurn: false,
    isSavingQueuedEdit: false,
    onCancelQueuedRunEdit: () => {},
    onRemoveQueuedEditAttachment: () => {},
    environmentId: ENV_ID,
    projectWorkspaceRoot: "/repo",
    threadCwd: "/repo",
    selectedThreadQueueCount: 0,
    queuedMessages: [],
    dispatchingMessageId: null,
    serverConfig: null,
    onOpenConnectionEditor: () => {},
    onChangeDraftMessage: () => {},
    onPickDraftMedia: async () => {},
    onPickDraftFiles: async () => {},
    onCaptureDraftPhoto: async () => {},
    onNativePasteImages: async () => {},
    onNativePasteText: async () => {},
    onRemoveDraftImage: () => {},
    onStopThread: () => {},
    onResumeQueue: null,
    onSendMessage: async () => null,
    onReconnectEnvironment: () => {},
    canSwitchThreadProvider: false,
    onUpdateThreadModelSelection: () => {},
    onUpdateThreadRuntimeMode: () => {},
    onRespondToApproval: async () => {},
    onSelectUserInputOption: () => {},
    onChangeUserInputCustomAnswer: () => {},
    onSubmitUserInput: async () => {},
    onDismissUserInput: async () => {},
    ...extra,
  };
}

describe("ThreadDetailScreen draft-to-host first-send body stability", () => {
  beforeEach(() => {
    (globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
    mocks.feedMounts = 0;
    mocks.feedUnmounts = 0;
    mocks.lastFeedThreadId = null;
    mocks.composerMounts = 0;
    mocks.composerUnmounts = 0;
    mocks.lastComposerThreadId = null;
    mocks.browserFloatMounts = 0;
    mocks.browserFloatUnmounts = 0;
  });

  afterEach(() => {
    document.body.innerHTML = "";
  });

  it("keeps ThreadDetailBody, ThreadFeed, ThreadComposer, and ThreadBrowserFloat mounted across draft-to-host ID handoff, then remounts on a different thread", async () => {
    const container = document.createElement("div");
    const root = createRoot(container);

    try {
      // 1. Initial render right after first send with local draft UUID.
      await act(async () => {
        root.render(createElement(ThreadDetailScreen, makeProps(LOCAL_THREAD_ID)));
      });
      expect(mocks.feedMounts).toBe(1);
      expect(mocks.feedUnmounts).toBe(0);
      expect(mocks.composerMounts).toBe(1);
      expect(mocks.browserFloatMounts).toBe(1);
      expect(mocks.lastFeedThreadId).toBe(LOCAL_THREAD_ID);

      // 2. Host assigns its real threadId and hands off from LOCAL_THREAD_ID.
      await act(async () => {
        root.render(
          createElement(
            ThreadDetailScreen,
            makeProps(HOST_THREAD_ID, { resolvedFromThreadId: LOCAL_THREAD_ID }),
          ),
        );
      });
      expect(mocks.feedMounts).toBe(1);
      expect(mocks.feedUnmounts).toBe(0);
      expect(mocks.composerMounts).toBe(1);
      expect(mocks.composerUnmounts).toBe(0);
      expect(mocks.browserFloatMounts).toBe(1);
      expect(mocks.browserFloatUnmounts).toBe(0);
      expect(mocks.lastFeedThreadId).toBe(HOST_THREAD_ID);
      expect(mocks.lastComposerThreadId).toBe(HOST_THREAD_ID);

      // 3. Subsequent renders once creation state clears (resolvedFromThreadId -> null) MUST stay mounted.
      await act(async () => {
        root.render(
          createElement(
            ThreadDetailScreen,
            makeProps(HOST_THREAD_ID, { resolvedFromThreadId: null }),
          ),
        );
      });
      expect(mocks.feedMounts).toBe(1);
      expect(mocks.feedUnmounts).toBe(0);
      expect(mocks.composerMounts).toBe(1);
      expect(mocks.browserFloatMounts).toBe(1);

      // 4. Navigating to a genuinely different thread MUST remount ThreadDetailBody cleanly.
      await act(async () => {
        root.render(createElement(ThreadDetailScreen, makeProps(OTHER_THREAD_ID)));
      });
      expect(mocks.feedMounts).toBe(2);
      expect(mocks.feedUnmounts).toBe(1);
      expect(mocks.composerMounts).toBe(2);
      expect(mocks.composerUnmounts).toBe(1);
      expect(mocks.browserFloatMounts).toBe(2);
      expect(mocks.browserFloatUnmounts).toBe(1);
      expect(mocks.lastFeedThreadId).toBe(OTHER_THREAD_ID);
    } finally {
      await act(async () => {
        root.unmount();
      });
    }
  });
});
