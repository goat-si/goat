import {
  EnvironmentId,
  MessageId,
  ModelSelection,
  NodeId,
  ProjectId,
  ProviderDriverKind,
  ProviderInstanceId,
  RunId,
  RuntimeMode,
  ThreadId,
  ThreadPullRequestLink,
  type OrchestrationV2Subagent,
} from "@goat2/contracts";
import * as Cause from "effect/Cause";
import * as Schema from "effect/Schema";
import { act, createElement, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { beforeEach, describe, expect, it, vi } from "vite-plus/test";
import type { ThreadDetailScreenProps } from "./ThreadDetailScreenProps";

const mocks = vi.hoisted(() => ({
  interruptCalls: [] as Array<Record<string, unknown>>,
  alertCalls: [] as Array<{ readonly title: string; readonly message?: string }>,
  confirmResult: true,
  interruptResult: { _tag: "Success" as const, value: { sequence: 1 } } as {
    readonly _tag: string;
    readonly value?: unknown;
    readonly cause?: unknown;
  },
  sharedValue: <T,>(initial: T) => ({ value: initial, set: vi.fn() }),
}));

vi.mock("react-native", () => ({
  Platform: {
    OS: "ios",
    select: (opts: { ios?: unknown; default?: unknown }) => opts.ios ?? opts.default,
  },
  AppState: { currentState: "active", addEventListener: () => ({ remove: vi.fn() }) },
  Keyboard: {
    dismiss: vi.fn(),
    isVisible: () => false,
    addListener: () => ({ remove: vi.fn() }),
  },
  Pressable: (props: {
    accessibilityLabel?: string;
    disabled?: boolean;
    children?: ReactNode;
    onPress?: () => void;
  }) =>
    createElement(
      "button",
      {
        "aria-label": props.accessibilityLabel,
        disabled: props.disabled,
        onClick: props.onPress,
      },
      props.children,
    ),
  ScrollView: ({ children }: { children?: ReactNode }) => createElement("div", null, children),
  Text: ({ children }: { children?: ReactNode }) => createElement("span", null, children),
  View: ({ children, accessibilityLabel }: { children?: ReactNode; accessibilityLabel?: string }) =>
    createElement("div", { "aria-label": accessibilityLabel }, children),
  useWindowDimensions: () => ({ width: 240, height: 844 }),
}));

vi.mock("react-native-keyboard-controller", () => ({
  KeyboardController: { dismiss: vi.fn() },
  KeyboardStickyView: ({ children }: { children?: ReactNode }) => createElement("div", null, children),
  useKeyboardState: (selector?: (state: { height: number; progress: number; isVisible: boolean }) => unknown) => {
    const state = { height: 0, progress: 0, isVisible: false };
    return selector ? selector(state) : state;
  },
  useReanimatedKeyboardAnimation: () => ({
    height: mocks.sharedValue(0),
    progress: mocks.sharedValue(0),
  }),
}));

vi.mock("react-native-reanimated", () => ({
  default: {
    View: ({ children }: { children?: ReactNode }) => createElement("div", null, children),
    createAnimatedComponent: <T,>(Component: T) => Component,
  },
  Easing: { out: () => () => 0, inOut: () => () => 0, cubic: () => 0 },
  FadeIn: {
    duration: () => ({
      delay: () => ({ reduceMotion: () => undefined }),
      reduceMotion: () => undefined,
    }),
  },
  FadeInDown: { duration: () => ({ reduceMotion: () => undefined }) },
  FadeOut: { duration: () => ({ reduceMotion: () => undefined }) },
  LayoutAnimationConfig: ({ children }: { children?: ReactNode }) => createElement("div", null, children),
  ReduceMotion: { System: 0 },
  runOnJS: <T extends (...args: never[]) => unknown>(fn: T) => fn,
  useAnimatedReaction: vi.fn(),
  useAnimatedStyle: () => ({}),
  useDerivedValue: (fn: () => unknown) => mocks.sharedValue(fn()),
  useReducedMotion: () => true,
  useSharedValue: mocks.sharedValue,
  withTiming: <T,>(value: T) => value,
}));

vi.mock("expo-glass-effect", () => ({
  GlassContainer: ({ children }: { children?: ReactNode }) => createElement("div", null, children),
  GlassView: ({ children }: { children?: ReactNode }) => createElement("div", null, children),
}));

vi.mock("uniwind", () => ({
  withUniwind: <T,>(Component: T) => Component,
}));

vi.mock("react-native-safe-area-context", () => ({
  useSafeAreaInsets: () => ({ top: 0, right: 0, bottom: 34, left: 0 }),
}));

vi.mock("@react-navigation/native", () => ({
  useFocusEffect: vi.fn(),
  useIsFocused: () => true,
  useNavigation: () => ({ navigate: vi.fn() }),
}));

vi.mock("@react-navigation/elements", async () => {
  const React = await import("react");
  return { HeaderHeightContext: React.createContext(0) };
});

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

vi.mock("@effect/atom-react", () => ({
  useAtomMount: vi.fn(),
  useAtomValue: (atom: unknown) =>
    atom === "permission-granted"
      ? true
      : atom === "permission-denied"
        ? false
        : atom === "atom-null"
          ? null
          : {},
}));

vi.mock("expo-haptics", () => ({
  impactAsync: vi.fn(),
  notificationAsync: vi.fn(),
  ImpactFeedbackStyle: { Light: "Light", Medium: "Medium" },
  NotificationFeedbackType: { Success: "Success", Error: "Error" },
}));

vi.mock("@legendapp/list/keyboard", () => ({
  useKeyboardChatComposerInset: () => 0,
  useKeyboardScrollToEnd: () => vi.fn(),
}));

vi.mock("../../lib/appState", () => ({ useAppActive: () => true }));
vi.mock("../../lib/clock", () => ({ useDeadlinePassed: () => false }));
vi.mock("../../lib/commandMetadata", () => ({ makeTurnCommandMetadata: () => ({}) }));
vi.mock("../../lib/uuid", () => ({ uuidv4: () => "uuid-test-1" }));
vi.mock("../../native/native-glass", () => ({ NATIVE_LIQUID_GLASS_SUPPORTED: false }));
vi.mock("../../components/ui/AppSymbol", () => ({
  SymbolView: (props: { name: string }) => createElement("span", { "data-symbol": props.name }),
}));
vi.mock("../../components/ui/AppActivityIndicator", () => ({
  AppActivityIndicator: () => createElement("span", { "data-spinner": "true" }),
}));
vi.mock("../../components/ui/ControlPill", () => ({
  ControlPill: (props: { accessibilityLabel?: string; label?: string; onPress?: () => void }) =>
    createElement(
      "button",
      { "aria-label": props.accessibilityLabel, onClick: props.onPress },
      props.label ?? props.accessibilityLabel,
    ),
}));
vi.mock("../../components/ui/IconButton", () => ({
  IconButton: (props: {
    accessibilityLabel?: string;
    disabled?: boolean;
    onPress?: () => void;
    children?: ReactNode;
  }) =>
    createElement(
      "button",
      { "aria-label": props.accessibilityLabel, disabled: props.disabled, onClick: props.onPress },
      props.children,
    ),
}));
vi.mock("../browser/browser-preview-button", () => ({ BrowserPreviewButton: () => null }));
vi.mock("../devices/device-preview-button", () => ({ DevicePreviewButton: () => null }));
vi.mock("./thread-work-log", () => ({
  ShimmeringWorkContent: (props: { label: string }) => createElement("span", null, props.label),
}));
vi.mock("./use-visible-second-clock", () => ({
  useVisibleSecondClock: () => Date.parse("2026-12-03T10:00:15.000Z"),
}));

vi.mock("../../state/entities", () => ({
  useChildThreadInputs: () => [],
  useThreadReportedModelSelection: () => undefined,
  useThreadShell: () => undefined,
}));
vi.mock("../../state/device", () => ({ useThreadDevicePreviewCount: () => 0 }));
vi.mock("../../state/preview", () => ({ useThreadServerBrowserTabCount: () => 0 }));
vi.mock("../../state/session", () => ({ useEnvironmentScopeDenied: () => false }));
// Find in thread has its own tests (features/conversation-find); this screen only places it.
vi.mock("../conversation-find/ConversationFind", () => ({ ThreadConversationFind: () => null }));
vi.mock("../../state/toolCallVisibility", () => ({ useToolCallVisibility: () => "all" }));
vi.mock("../../state/use-atom-command", () => ({
  useAtomCommand: () => async (arg: Record<string, unknown>) => {
    mocks.interruptCalls.push(arg);
    return mocks.interruptResult;
  },
}));
vi.mock("../../state/orchestration", () => ({
  orchestrationEnvironment: {
    stopHeldTurn: { permissionAtom: () => "permission-denied" },
    forceStopThread: { mutationAtom: () => ({}), permissionAtom: () => "permission-denied" },
    interruptTurn: { mutationAtom: () => ({}), permissionAtom: () => "permission-granted" },
    stopWorkflow: { mutationAtom: () => ({}), permissionAtom: () => "permission-granted" },
  },
}));
vi.mock("../../state/threads", () => ({
  environmentThreadDetails: {
    runStopAtom: () => "atom-null",
    startHoldAtom: () => "atom-null",
    threadAtom: () => "atom-null",
    pendingRequestsAtom: () => "atom-null",
  },
  threadEnvironment: {
    interruptTurn: { mutationAtom: () => ({}) },
    startTurn: { mutationAtom: () => ({}) },
    goalControl: { mutationAtom: () => ({}) },
    unsnooze: { mutationAtom: () => ({}) },
    unsettle: { mutationAtom: () => ({}) },
    updateMetadata: { mutationAtom: () => ({}) },
    visit: { mutationAtom: () => ({}) },
    wake: { mutationAtom: () => ({}) },
    settle: { mutationAtom: () => ({}) },
    goal: { mutationAtom: () => ({}) },
  },
}));
vi.mock("../../state/use-composer-drafts", () => ({
  getComposerDraftSnapshot: () => ({ text: "", attachments: [], cursor: 0 }),
}));
vi.mock("../../state/thread-composer-error", () => ({
  clearThreadComposerError: vi.fn(),
  threadComposerErrorsAtom: {},
}));
vi.mock("../../state/edit-pending-thread-message", () => ({ editPendingThreadMessage: vi.fn() }));
vi.mock("../../state/atom-registry", () => ({ appAtomRegistry: {} }));
vi.mock("../../components/ui/AppText", () => ({
  AppText: ({ children }: { children?: ReactNode }) => createElement("span", null, children),
}));
vi.mock("../../components/ui/Dialog", () => ({
  alert: (title: string, message?: string) => {
    mocks.alertCalls.push({ title, message });
  },
  confirm: (opts?: { readonly onConfirm?: () => void }) => {
    if (mocks.confirmResult) opts?.onConfirm?.();
  },
}));
vi.mock("../../components/RenderErrorBoundary", () => ({
  RenderErrorBoundary: ({ children }: { children?: ReactNode }) => createElement("div", null, children),
  RenderFailureView: () => null,
}));
vi.mock("../../native/NativeLayoutObserver", () => ({ NativeLayoutObserver: () => null }));
vi.mock("../../native/NativeWorkspaceColumns", () => ({
  useNativeWorkspaceColumnsSupported: () => false,
}));
vi.mock("../../native/native-layout-metrics", () => ({
  useDeviceType: () => "phone",
  useDuoBottomBarInset: () => 0,
  useNativeColumnLayoutMetrics: () => null,
  useNativeLayoutMetrics: () => null,
}));
vi.mock("../layout/workspace-content-width", () => ({ useWorkspaceContentWidth: () => 240 }));
vi.mock("../settings/appearance/AppearancePreferencesProvider", () => ({
  useAppearancePreferences: () => ({ colorScheme: "light", resolvedColorScheme: "light", themeVariables: {} }),
}));
vi.mock("../workspace/useSystemWorkspaceTabBar", () => ({
  useSidebarWorkspaceTabs: () => null,
}));
vi.mock("../workspace/WorkspaceTabsContext", () => ({ useWorkspaceTabs: () => null }));
vi.mock("../voice-input/VoiceInputProvider", () => ({
  useVoiceInput: () => ({ state: "idle" }),
  useGlobalVoiceInput: () => ({ session: null }),
}));
vi.mock("../connection/useOfflineSnapshotAge", () => ({ useOfflineSnapshotAge: () => null }));
vi.mock("./thread-inspector-navigation", () => ({ useOpenThreadInspector: () => () => false }));
vi.mock("./useOpenLinkedThread", () => ({ useOpenLinkedThread: () => vi.fn() }));
vi.mock("./useThreadMessageJumpLoading", () => ({
  useThreadMessageJumpLoading: () => false,
}));
vi.mock("./threadMessageJump", () => ({ finishThreadMessageJump: vi.fn() }));
vi.mock("./threadStreamHaptics", () => ({ threadStreamHaptics: () => ({}) }));
vi.mock("./threadVisitTracker", () => ({ threadVisitTracker: () => ({}) }));
vi.mock("./use-thread-transcript-skills", () => ({ useThreadTranscriptSkills: () => [] }));
vi.mock("./ThreadAgentsSheet", () => ({ useThreadTurnSubagents: () => null }));
vi.mock("./ThreadQueueControl", () => ({ useThreadQueuedCount: () => 0 }));
vi.mock("./composerTasksPresentation", () => ({ useThreadComposerTasks: () => null }));
vi.mock("./ComposerSlot", () => ({
  ComposerCards: ({ children }: { children?: ReactNode }) => createElement("div", null, children),
  ComposerSlot: ({ children }: { children?: ReactNode }) => createElement("div", null, children),
  useSettledComposerHeight: () => ({
    height: 0,
    heightBesidePending: 0,
    onCardsHeight: vi.fn(),
    onSlotHeight: vi.fn(),
    onPendingHeight: vi.fn(),
    cancel: vi.fn(),
  }),
}));
vi.mock("./ComposerPopoverHost", () => ({
  ComposerPopoverHost: ({ children }: { children?: ReactNode }) => createElement("div", null, children),
}));
vi.mock("./WorkspaceMutationIdProvider", () => ({
  WorkspaceMutationIdProvider: ({ children }: { children?: ReactNode }) => createElement("div", null, children),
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
  ThreadFeed: () => createElement("div", { "data-testid": "thread-feed" }),
}));
vi.mock("./ThreadComposer", () => ({
  COMPOSER_COLLAPSED_CHROME: 0,
  THREAD_COMPOSER_BOTTOM_GUTTER: 6,
  ComposerSurface: ({ children }: { children?: ReactNode }) => createElement("div", null, children),
  ThreadComposer: () => createElement("div", { "data-testid": "thread-composer" }),
}));
vi.mock("../browser/ThreadBrowserFloat", () => ({ ThreadBrowserFloat: () => null }));

import { SubagentStopButton } from "./SubagentStopButton";
import { ThreadDetailScreen } from "./ThreadDetailScreen";

const ENV_ID = EnvironmentId.make("env-1");
const PARENT_ID = ThreadId.make("thread-parent");
const PROJECT_ID = ProjectId.make("proj-1");
const decodePrLink = Schema.decodeUnknownSync(ThreadPullRequestLink);

async function renderIntoDom(element: ReactNode) {
  const container = document.createElement("div");
  const root = createRoot(container);
  await act(async () => {
    root.render(element);
  });
  return {
    container,
    [Symbol.asyncDispose]: async () => {
      await act(async () => {
        root.unmount();
      });
    },
  };
}

function makeDetailProps(): ThreadDetailScreenProps {
  const reviewPr = decodePrLink({
    host: "github.com",
    repository: "org/repo",
    number: 88,
    url: "https://github.com/org/repo/pull/88",
    source: "manual",
    linkedAt: "2026-12-03T10:00:00.000Z",
    snapshot: {
      state: "open",
      title: "Review PR",
      headBranch: "feat/review-pr",
      baseBranch: "goat2",
      isDraft: false,
      updatedAt: "2026-12-03T10:00:00.000Z",
      syncedAt: "2026-12-03T10:00:00.000Z",
      checksState: "pending",
      reviewDecision: "review-required",
    },
    stack: null,
    watch: {
      startedAt: "2026-12-03T10:00:00.000Z",
      headSha: "abc1234",
      failedChecks: [],
      passed: false,
      remarksThrough: "2026-12-03T10:00:00.000Z",
      remarkIds: [],
      conflicting: false,
      wakes: 0,
      checksPending: true,
    },
  });

  return {
    cloudState: { showLocalWorkspace: true } as unknown as ThreadDetailScreenProps["cloudState"],
    canOperateThread: true,
    selectedThread: {
      id: PARENT_ID,
      environmentId: ENV_ID,
      source: {
        id: PARENT_ID,
        projectId: PROJECT_ID,
        title: "Parent thread",
        providerInstanceId: ProviderInstanceId.make("codex"),
        modelSelection: Schema.decodeUnknownSync(ModelSelection)({
          instanceId: "codex",
          model: "gpt-5.4",
        }),
        runtimeMode: Schema.decodeUnknownSync(RuntimeMode)("full-access"),
        interactionMode: "default",
        branch: null,
        worktreePath: null,
        activeProviderThreadId: null,
        lineage: { rootThreadId: PARENT_ID, parentThreadId: null, relationshipToParent: null },
        forkedFrom: null,
        createdBy: "user",
        creationSource: "mobile",
        latestRunId: RunId.make("run-parent-1"),
        activeRunId: RunId.make("run-parent-1"),
        status: "running",
        pendingRuntimeRequest: null,
        latestVisibleMessage: null,
        latestUserMessageAt: null,
        hasActionableProposedPlan: false,
        itemCount: 0,
        visibleItemCount: 0,
        createdAt: "2026-12-03T10:00:00.000Z",
        updatedAt: "2026-12-03T10:00:05.000Z",
        archivedAt: null,
        settledOverride: null,
        settledAt: null,
        lastVisitedAt: null,
        deletedAt: null,
        pendingBackgroundTasks: [
          {
            taskId: "bg-child-1",
            kind: "subagent",
            description: "Worker A",
            childThreadId: ThreadId.make("child-a"),
            childActiveRunId: RunId.make("child-run-a"),
          },
          {
            taskId: "bg-child-2",
            kind: "subagent",
            description: "Worker B",
            childThreadId: ThreadId.make("child-b"),
            childActiveRunId: RunId.make("child-run-b"),
          },
        ],
        pullRequests: [reviewPr],
      },
      title: "Parent thread",
      modelSelection: Schema.decodeUnknownSync(ModelSelection)({
        instanceId: "codex",
        model: "gpt-5.4",
      }),
      runtimeMode: Schema.decodeUnknownSync(RuntimeMode)("full-access"),
      runtime: { status: "waiting", activeTurnId: "run-parent-1", startedAt: "2026-12-03T10:00:00.000Z" },
      project: null,
      goal: null,
      pullRequests: [reviewPr],
      pendingBackgroundTasks: [
        {
          taskId: "bg-child-1",
          kind: "subagent",
          description: "Worker A",
          childThreadId: ThreadId.make("child-a"),
          childActiveRunId: RunId.make("child-run-a"),
        },
        {
          taskId: "bg-child-2",
          kind: "subagent",
          description: "Worker B",
          childThreadId: ThreadId.make("child-b"),
          childActiveRunId: RunId.make("child-run-b"),
        },
      ],
    } as unknown as ThreadDetailScreenProps["selectedThread"],
    selectedThreadDetailRef: { environmentId: ENV_ID, threadId: PARENT_ID },
    contentPresentation: {
      kind: "ready",
      phase: "live",
    } as unknown as ThreadDetailScreenProps["contentPresentation"],
    screenTone: { label: "Waiting", pillClassName: "", textClassName: "" },
    connectionError: null,
    environmentLabel: "Mac Studio",
    feedbackSubmissions: [],
    onDismissFeedback: vi.fn(),
    selectedThreadFeed: [],
    activityRun: {
      runId: RunId.make("run-parent-1"),
      status: "waiting",
      startedAt: "2026-12-03T10:00:00.000Z",
      finishedAt: null,
      stopReason: null,
      errorMessage: null,
    } as unknown as ThreadDetailScreenProps["activityRun"],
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
    activeThreadBusy: true,
    canStopThread: true,
    queuedRunEdit: null,
    composerDraftKey: "draft-parent",
    followUpBehavior: "steer",
    canSteerActiveTurn: true,
    isSavingQueuedEdit: false,
    onCancelQueuedRunEdit: vi.fn(),
    onRemoveQueuedEditAttachment: vi.fn(),
    environmentId: ENV_ID,
    projectWorkspaceRoot: "/repo",
    threadCwd: "/repo",
    selectedThreadQueueCount: 0,
    queuedMessages: [],
    dispatchingMessageId: null,
    serverConfig: {
      providers: [],
      environment: {
        capabilities: { threadStop: true },
      },
    } as never,
    statusRequests: {},
    onOpenConnectionEditor: vi.fn(),
    onChangeDraftMessage: vi.fn(),
    onPickDraftMedia: async () => {},
    onPickDraftFiles: async () => {},
    onCaptureDraftPhoto: async () => {},
    onNativePasteImages: async () => {},
    onNativePasteText: async () => {},
    onRemoveDraftImage: vi.fn(),
    onStopThread: vi.fn(),
    onResumeQueue: null,
    onSendMessage: async () => null,
    onReconnectEnvironment: vi.fn(),
    canSwitchThreadProvider: true,
    onUpdateThreadModelSelection: vi.fn(),
    onUpdateThreadRuntimeMode: vi.fn(),
    onRespondToApproval: vi.fn(),
    onSelectUserInputOption: vi.fn(),
    onChangeUserInputCustomAnswer: vi.fn(),
    onSubmitUserInput: async () => {},
    onDismissUserInput: async () => {},
    showContent: true,
  } as ThreadDetailScreenProps;
}

describe("ThreadDetailScreen & SubagentStopButton visibility and stop scope", () => {
  beforeEach(() => {
    mocks.interruptCalls.length = 0;
    mocks.alertCalls.length = 0;
    mocks.confirmResult = true;
    mocks.interruptResult = { _tag: "Success", value: { sequence: 1 } };
  });

  it("keeps pending child + manual PR watch visible during waiting and delegates background stop to parent cleanly", async () => {
    mocks.interruptResult = {
      _tag: "Failure",
      cause: Cause.fail(new Error("Could not stop Worker B (run changed or not running)")),
    };

    await using view = await renderIntoDom(createElement(ThreadDetailScreen, makeDetailProps()));

    // During parent `waiting`, BOTH the active subagents (+1) AND the manual PR watch (+1) must remain visible.
    expect(view.container.textContent).toMatch(
      /Waiting on 2 subagents and 1 monitor|Waiting · Worker A \+2/,
    );

    const stopBtn = view.container.querySelector('button[aria-label="Stop background work"]');
    expect(stopBtn).not.toBeNull();

    await act(async () => {
      (stopBtn as HTMLButtonElement).click();
      await Promise.resolve();
      await Promise.resolve();
    });

    // Local GOAT 2 thread must delegate stop to the parent command rather than issuing unfenced child stops.
    expect(mocks.interruptCalls).toEqual([
      {
        environmentId: ENV_ID,
        input: { threadId: PARENT_ID },
      },
    ]);
    // Must surface the per-target failure message verbatim (never mangled into "Stopped N of M...").
    expect(mocks.alertCalls).toEqual([
      {
        title: "Could not stop background work",
        message: "Could not stop Worker B (run changed or not running)",
      },
    ]);
  });

  it("SubagentStopButton aligns stop call with active child run and surfaces per-target failure", async () => {
    mocks.interruptResult = {
      _tag: "Failure",
      cause: Cause.fail(new Error("Child run changed or is no longer running; check child status")),
    };
    const subagent: OrchestrationV2Subagent = {
      id: NodeId.make("child-a"),
      threadId: PARENT_ID,
      runId: RunId.make("run-parent-1"),
      parentNodeId: NodeId.make("node-1"),
      origin: "app_owned",
      createdBy: "agent",
      driver: ProviderDriverKind.make("codex"),
      providerInstanceId: ProviderInstanceId.make("codex"),
      providerThreadId: null,
      childThreadId: ThreadId.make("child-a"),
      nativeTaskRef: null,
      prompt: "Worker A",
      title: "Worker A",
      model: "gpt-5.4",
      status: "waiting",
      result: null,
      startedAt: null,
      completedAt: null,
      updatedAt: "2026-12-03T10:00:05.000Z" as unknown as OrchestrationV2Subagent["updatedAt"],
    };

    await using view = await renderIntoDom(
      createElement(SubagentStopButton, {
        environmentId: ENV_ID,
        subagent,
      }),
    );

    const stopBtn = view.container.querySelector('button[aria-label="Stop agent Worker A"]');
    expect(stopBtn).not.toBeNull();

    await act(async () => {
      (stopBtn as HTMLButtonElement).click();
      await Promise.resolve();
      await Promise.resolve();
    });

    expect(mocks.interruptCalls).toEqual([
      {
        environmentId: ENV_ID,
        input: {
          threadId: PARENT_ID,
          subagentId: NodeId.make("child-a"),
        },
      },
    ]);
    expect(mocks.alertCalls).toEqual([
      {
        title: "Could not stop agent",
        message: "Child run changed or is no longer running; check child status",
      },
    ]);
  });
});
