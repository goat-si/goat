// @vitest-environment jsdom
import { EnvironmentId, ProjectId, ProviderThreadId, RunId, ThreadId } from "@goat2/contracts";
import { HeaderHeightContext } from "@react-navigation/elements";
import type { EnvironmentThreadShell } from "@goat2/client-runtime/state/shell";
import { act, createElement, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";
import { SafeGTContext } from "../../i18n/safeGT";
import type { ThreadDetailScreenProps } from "./ThreadDetailScreenProps";
import { buildThreadFeed } from "../../lib/threadActivity";
import { projected, userMessage } from "../../lib/threadActivity.testkit";

const mocks = vi.hoisted(() => ({
  feedTop: undefined as number | undefined,
  stripLayout: undefined as NativeViewProps["onLayout"],
  startTurnCalls: [] as Array<unknown>,
  goalControlCalls: [] as Array<unknown>,
  alert: vi.fn(),
  persistenceControl: vi.fn(),
  updateMetadata: vi.fn(),
  persistence: null as { enabled: boolean; disabled: boolean; toggle: () => void } | null,
  floatingStatus: null as { readonly kind: string; readonly label?: string } | null,
  onBannerGoalControl: null as
    | ((action: "resume" | "pause" | "clear", failureMessage: string) => void)
    | null,
  hasBlockingTopDrawer: undefined as boolean | undefined,
  offlineSnapshotAge: null as string | null,
  composerMaxWidth: undefined as number | undefined,
}));

type NativeViewProps = {
  readonly onLayout?: (event: { nativeEvent: { layout: { height: number } } }) => void;
  readonly children?: ReactNode;
  readonly accessibilityLabel?: string;
  readonly className?: string;
  readonly style?: unknown;
  readonly testID?: string;
};

vi.mock("react-native", () => ({
  Pressable: (props: NativeViewProps & { onPress: () => void; disabled?: boolean }) =>
    createElement("button", { onClick: props.onPress, disabled: props.disabled,
      "aria-label": props.accessibilityLabel }, props.children),
  AppState: { addEventListener: () => ({ remove: () => {} }) },
  Keyboard: { dismiss: vi.fn() },
  Platform: { OS: "ios", isPad: false },
  StyleSheet: { create: <T,>(styles: T) => styles, hairlineWidth: 1, absoluteFill: {} },
  useWindowDimensions: () => ({ width: 390, height: 844 }),
  View: (props: NativeViewProps) => {
    if (props.testID === "thread-automation-slot") mocks.stripLayout = props.onLayout;
    return createElement(
      "div",
      {
        "aria-label": props.accessibilityLabel,
        className: props.className,
        "data-testid": props.testID,
        "data-style":
          props.style !== null && typeof props.style === "object" && !Array.isArray(props.style)
            ? JSON.stringify(props.style)
            : undefined,
      },
      props.children,
    );
  },
}));

vi.mock("react-native-keyboard-controller", () => ({
  KeyboardController: { dismiss: vi.fn() },
  KeyboardStickyView: (props: { readonly children?: ReactNode }) =>
    createElement("div", null, props.children),
  useKeyboardState: () => ({ isVisible: false, height: 0 }),
  useReanimatedKeyboardAnimation: () => ({ height: { value: 0 }, progress: { value: 0 } }),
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
vi.mock("../../state/threads", () => ({
  environmentThreadDetails: {
    runStopAtom: () => ({}),
    startHoldAtom: () => ({}),
    turnSubagentsAtom: () => ({}),
  },
  threadEnvironment: {
    interruptTurn: { tag: "interruptTurn" },
    startTurn: { tag: "startTurn" },
    goalControl: { tag: "goalControl" },
    persistenceControl: { tag: "persistenceControl" },
    unsnooze: { tag: "unsnooze" },
    unsettle: { tag: "unsettle" },
    updateMetadata: { tag: "updateMetadata" },
    visit: { tag: "visit" },
  },
}));
vi.mock("../../state/use-atom-command", () => ({
  useAtomCommand: (cmd: { readonly tag?: string }) =>
    vi.fn(async (arg: unknown) => {
      if (cmd.tag === "persistenceControl") return mocks.persistenceControl(arg);
      if (cmd.tag === "updateMetadata") return mocks.updateMetadata(arg);
      if (cmd.tag === "startTurn") {
        mocks.startTurnCalls.push(arg);
      } else if (cmd.tag === "goalControl") {
        mocks.goalControlCalls.push(arg);
      }
      return { _tag: "Success", value: {} };
    }),
}));
vi.mock("../../state/orchestration", () => ({
  orchestrationEnvironment: {
    forceStopThread: { permissionAtom: () => ({}) },
    stopHeldTurn: { permissionAtom: () => ({}) },
  },
}));
vi.mock("../../state/use-composer-drafts", () => ({
  getComposerDraftSnapshot: () => ({ text: "", attachments: [], context: [] }),
}));
vi.mock("../../state/thread-composer-error", () => ({
  clearThreadComposerError: vi.fn(),
  threadComposerErrorsAtom: {},
}));
vi.mock("../../state/edit-pending-thread-message", () => ({ editPendingThreadMessage: vi.fn() }));
vi.mock("../../state/atom-registry", () => ({ appAtomRegistry: {} }));
vi.mock("../../components/ui/AppText", () => ({
  AppText: (props: { readonly children?: ReactNode }) =>
    createElement("span", null, props.children),
}));
vi.mock("../../components/ui/Dialog", () => ({ alert: mocks.alert, confirm: vi.fn() }));
vi.mock("../../components/RenderErrorBoundary", () => ({
  RenderErrorBoundary: (props: { readonly children?: ReactNode }) =>
    createElement("div", null, props.children),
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
vi.mock("../workspace/useSystemWorkspaceTabBar", () => ({ useSidebarWorkspaceTabs: () => "none" }));
vi.mock("../workspace/WorkspaceTabsContext", () => ({ useWorkspaceTabs: () => null }));
vi.mock("../voice-input/VoiceInputProvider", () => ({
  useGlobalVoiceInput: () => ({ session: { cancel: vi.fn() } }),
}));
vi.mock("../connection/useOfflineSnapshotAge", () => ({
  useOfflineSnapshotAge: (_environmentId: unknown, hidden: boolean) =>
    hidden ? null : mocks.offlineSnapshotAge,
}));
vi.mock("../../components/ui/AppSymbol", () => ({
  SymbolView: (props: { readonly name: string }) =>
    createElement("span", { "data-symbol": props.name }),
}));
vi.mock("../../components/ui/AppActivityIndicator", () => ({
  AppActivityIndicator: () => createElement("span", { "data-spinner": "true" }),
}));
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
  FloatingWorkingControl: (props: {
    readonly status: { readonly kind: string; readonly label?: string } | null;
  }) => {
    mocks.floatingStatus = props.status;
    return createElement(
      "div",
      { "data-testid": "floating-status", "data-kind": props.status?.kind ?? "none" },
      props.status && "label" in props.status ? props.status.label : "",
    );
  },
}));
vi.mock("./ComposerStatusBanners", () => ({
  ComposerStatusBanners: (props: {
    readonly onGoalControl?: (
      action: "resume" | "pause" | "clear",
      failureMessage: string,
    ) => void;
    readonly hasBlockingTopDrawer?: boolean;
    readonly persistence?: import("./ComposerStatusBanners").ComposerPersistenceBannerModel | null;
  }) => {
    mocks.onBannerGoalControl = props.onGoalControl ?? null;
    mocks.hasBlockingTopDrawer = props.hasBlockingTopDrawer;
    // Persistence status lives in the composer status banners: draw its title, state and actions so the
    // controls below are pressed through the same props the real banner receives.
    const persistence = props.persistence;
    return persistence
      ? createElement(
          "div",
          { "data-testid": "composer-persistence-banner" },
          `${persistence.title} · ${persistence.state}`,
          ...persistence.actions.map((action) =>
            createElement(
              "button",
              { key: action.key, "aria-label": action.label, disabled: !action.onPress, onClick: action.onPress },
              action.label,
            ),
          ),
        )
      : null;
  },
}));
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
  ThreadFeed: (props: { contentTopInset?: number }) => {
    mocks.feedTop = props.contentTopInset;
    return createElement("div", { "data-testid": "mounted-feed" });
  },
}));
vi.mock("../browser/ThreadBrowserFloat", () => ({ ThreadBrowserFloat: () => null }));
vi.mock("./ThreadComposer", () => ({
  COMPOSER_COLLAPSED_CHROME: 56,
  THREAD_COMPOSER_BOTTOM_GUTTER: 8,
  ThreadComposer: (props: {
    readonly placeholder: string;
    readonly onStopThread: () => void;
    readonly persistence?: typeof mocks.persistence;
    readonly contentMaxWidth?: number;
  }) => {
    mocks.composerMaxWidth = props.contentMaxWidth;
    mocks.persistence = props.persistence ?? null;
    return createElement(
      "button",
      {
        type: "button",
        "data-testid": "composer-stop",
        "data-placeholder": props.placeholder,
        onClick: props.onStopThread,
      },
      "Stop",
    );
  },
}));

import { ThreadDetailScreen } from "./ThreadDetailScreen";

const ENV_ID = EnvironmentId.make("pen:mac-studio");
const PROJECT_ID = ProjectId.make("proj_1");
const THREAD_ID = ThreadId.make("thr_1");

function makeProps(
  runId: string | null,
  extra?: Partial<ThreadDetailScreenProps>,
): ThreadDetailScreenProps {
  const thread = {
    id: THREAD_ID,
    environmentId: ENV_ID,
    projectId: PROJECT_ID,
    title: "Thread",
    modelSelection: { instanceId: "codex", model: "gpt-5" },
    runtimeMode: "full-access",
    interactionMode: "default",
    branch: "main",
    worktreePath: null,
    latestRun: null,
    status: runId ? "running" : "idle",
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
      lineage: { parentThreadId: null, relationshipToParent: null, rootThreadId: THREAD_ID },
      creationSource: "mobile",
    },
    limitRecovery: null,
    goal: { objective: "Finish task", status: "active" },
    runtime: runId
      ? { status: "running", activeRunId: RunId.make(runId), activeRunStartedAt: null }
      : { status: "idle", activeRunId: null, activeRunStartedAt: null },
  } as unknown as EnvironmentThreadShell;

  return {
    cloudState: { showLocalWorkspace: true } as ThreadDetailScreenProps["cloudState"],
    canOperateThread: true,
    selectedThread: thread,
    selectedThreadDetailRef: { environmentId: ENV_ID, threadId: THREAD_ID },
    contentPresentation: { kind: "ready" },
    screenTone: { label: "Connected", pillClassName: "", textClassName: "" },
    connectionError: null,
    environmentLabel: "Mac Studio",
    feedbackSubmissions: [],
    onDismissFeedback: () => {},
    selectedThreadFeed: [],
    activityRun: runId
      ? ({ runId: RunId.make(runId), status: "running" } as ThreadDetailScreenProps["activityRun"])
      : null,
    activeWorkStartedAt: runId ? "2026-12-04T00:00:00.000Z" : null,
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
    activeThreadBusy: runId !== null,
    canStopThread: runId !== null,
    queuedRunEdit: null,
    composerDraftKey: `thread:${ENV_ID}:${THREAD_ID}`,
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
    onUpdateThreadInteractionMode: () => {},
    onRespondToApproval: async () => {},
    onSelectUserInputOption: () => {},
    onChangeUserInputCustomAnswer: () => {},
    onSubmitUserInput: async () => {},
    onDismissUserInput: async () => {},
    ...extra,
  };
}

describe("ThreadDetailScreen stop & goal dispatch parity", () => {
  beforeEach(() => {
    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
    mocks.startTurnCalls = [];
    mocks.goalControlCalls = [];
    mocks.alert.mockClear();
    mocks.persistenceControl.mockReset().mockResolvedValue({ _tag: "Success" });
    mocks.updateMetadata.mockReset().mockResolvedValue({ _tag: "Success" });
    mocks.floatingStatus = null;
    mocks.onBannerGoalControl = null;
    mocks.offlineSnapshotAge = null;
    mocks.composerMaxWidth = undefined;
  });

  afterEach(() => {
    document.body.innerHTML = "";
  });

  it.each([
    [null, "Ask anything"],
    [true, "Decline with feedback"],
    [false, "Decline with a message"],
  ] as const)("translates the composer placeholder for approval feedback %s", async (feedback, source) => {
    const view = document.createElement("div");
    const root = createRoot(view);
    const activePendingApproval = feedback === null ? null : {
      requestId: "approval", supportsFeedback: feedback,
    } as ThreadDetailScreenProps["activePendingApproval"];
    try {
      await act(async () => root.render(
        <SafeGTContext value={(text) => "KO:" + text}>
          <ThreadDetailScreen {...makeProps(null, { activePendingApproval })} />
        </SafeGTContext>,
      ));
      expect(view.querySelector("[data-placeholder]")?.getAttribute("data-placeholder")).toBe("KO:" + source);
    } finally {
      await act(async () => root.unmount());
    }
  });

  function persistent(run: string | null, paused: string | null, enabled = true) {
    const props = makeProps(run);
    const modelSelection = {
      ...props.selectedThread.modelSelection,
      options: [{ id: "persistenceMode", value: enabled }],
    };
    const status = run ? "running" as const : "idle" as const;
    return {
      ...props,
      selectedThread: {
        ...props.selectedThread, goal: null, modelSelection,
        activeProviderThreadId: ProviderThreadId.make("session"),
        source: { ...props.selectedThread.source, status, modelSelection, activeRunId: run ? RunId.make(run) : null },
        persistencePausedRunId: paused ? RunId.make(paused) : null,
      },
      serverConfig: {
        environment: { capabilities: {} },
        providers: [{ instanceId: modelSelection.instanceId, driver: modelSelection.instanceId, status: "ready", enabled: true, installed: true,
          auth: { status: "authenticated" }, models: [{ slug: modelSelection.model, capabilities: {
            optionDescriptors: [{ type: "boolean", id: "persistenceMode", label: "Persistence" }],
          } }] }],
      } as unknown as ThreadDetailScreenProps["serverConfig"],
    };
  }

  it("binds Pause and Resume to confirmed runs, with no chat, goal or queue fallback", async () => {
    const view = document.createElement("div");
    const root = createRoot(view);
    const show = (props: ThreadDetailScreenProps) => act(async () => root.render(<ThreadDetailScreen {...props} />));
    const button = (name: string) => view.querySelector<HTMLButtonElement>(`[aria-label="${name}"]`);
    try {
      const running = persistent("running-1", null);
      await show(running);
      expect(button("Pause")).not.toBeNull();
      expect(mocks.persistence?.disabled).toBe(true);
      await act(async () => { button("Pause")?.click(); button("Pause")?.click(); });
      expect(mocks.persistenceControl).toHaveBeenCalledExactlyOnceWith({
        environmentId: ENV_ID, input: { threadId: THREAD_ID, action: "pause", expectedRunId: "running-1" },
      });
      expect(button("Resume")).toBeNull();
      await show(persistent(null, null));
      expect(button("Resume")).toBeNull();
      const paused = persistent(null, "running-1");
      await show({ ...paused, selectedThreadQueueCount: 1 });
      expect(button("Resume")).toBeNull();
      await show({ ...paused, threadCatchingUp: true });
      expect(button("Resume")).toBeNull();
      await show({ ...paused, selectedThread: { ...paused.selectedThread, goal: makeProps(null).selectedThread.goal } });
      expect(button("Resume")).toBeNull();
      await show(paused);
      expect(button("Resume")).not.toBeNull();
      await act(async () => button("Resume")?.click());
      expect(mocks.persistenceControl).toHaveBeenLastCalledWith({
        environmentId: ENV_ID, input: { threadId: THREAD_ID, action: "resume", expectedRunId: "running-1" },
      });
      const onStopThread = vi.fn();
      await show({ ...persistent("running-2", null), onStopThread });
      await act(async () => button("Pause")?.click());
      // A pending Pause keeps its place, disabled, so Stop does not move under the finger.
      expect(button("Pause")?.disabled).toBe(true);
      expect(button("Stop")).not.toBeNull();
      await act(async () => button("Stop")?.click());
      expect(onStopThread).toHaveBeenCalledOnce();
      expect(button("Pause")?.disabled).toBe(true);
      expect(mocks.startTurnCalls).toEqual([]);
      expect(mocks.goalControlCalls).toEqual([]);
    } finally {
      await act(async () => root.unmount());
    }
  });

  it("only shows confirmed supported persistence in the composer and keeps settings reversible", async () => {
    const view = document.createElement("div");
    const root = createRoot(view);
    const onUpdateThreadModelSelection = vi.fn();
    const show = (props: ThreadDetailScreenProps) => act(async () =>
      root.render(<ThreadDetailScreen {...props} onUpdateThreadModelSelection={onUpdateThreadModelSelection} />));
    try {
      const idle = persistent(null, null, false);
      await show({ ...idle, serverConfig: null });
      expect(mocks.persistence).toBeNull();
      await show(idle);
      expect(view.textContent).not.toContain("Persistence mode");
      expect(mocks.persistence?.enabled).toBe(false);
      await act(async () => { mocks.persistence?.toggle(); mocks.persistence?.toggle(); });
      expect(mocks.updateMetadata).toHaveBeenCalledExactlyOnceWith({
        environmentId: ENV_ID, input: { threadId: THREAD_ID, modelSelection: persistent(null, null).selectedThread.modelSelection },
      });
      expect(mocks.persistence?.enabled).toBe(false);
      expect(mocks.persistence?.disabled).toBe(true);
      expect(view.textContent).not.toContain("Persistence mode");
      await show({ ...persistent(null, null), serverConfig: null });
      expect(mocks.persistence).toBeNull();
      expect(view.textContent).not.toContain("Persistence mode");
      await show(persistent(null, null));
      expect(view.textContent).toContain("Persistence mode");
      expect(view.querySelectorAll('[data-testid="composer-persistence-banner"]')).toHaveLength(1);
      expect(mocks.persistence?.enabled).toBe(true);
      expect(mocks.persistence?.disabled).toBe(false);
      await act(async () => mocks.persistence?.toggle());
      expect(mocks.updateMetadata).toHaveBeenLastCalledWith({
        environmentId: ENV_ID, input: { threadId: THREAD_ID, modelSelection: idle.selectedThread.modelSelection },
      });
      await show(idle);
      expect(view.textContent).not.toContain("Persistence mode");
      expect(onUpdateThreadModelSelection).not.toHaveBeenCalled();
    } finally {
      await act(async () => root.unmount());
    }
  });

  it("uses the machine-scoped id for an observed peer run", async () => {
    const view = document.createElement("div");
    const root = createRoot(view);
    const running = persistent("peer-run", null);
    const id = ThreadId.make("goat2-remote:peer:task");
    const selectedThread = {
      ...running.selectedThread, id,
      source: { ...running.selectedThread.source, id, remoteMachine: { nodeId: "peer", name: "Remote" } },
    };
    try {
      await act(async () => root.render(<ThreadDetailScreen {...running} selectedThread={selectedThread} />));
      await act(async () => view.querySelector<HTMLButtonElement>('[aria-label="Pause"]')?.click());
      expect(mocks.persistenceControl).toHaveBeenCalledExactlyOnceWith({
        environmentId: ENV_ID, input: { threadId: id, action: "pause", expectedRunId: "peer-run" },
      });
    } finally {
      await act(async () => root.unmount());
    }
  });

  it("unlocks on a refusal or missing echo and ignores delayed replies after replacement", async () => {
    vi.useFakeTimers();
    const view = document.createElement("div");
    const root = createRoot(view);
    const render = (props: ThreadDetailScreenProps) =>
      act(async () => root.render(<ThreadDetailScreen {...props} />));
    const pause = () => view.querySelector<HTMLButtonElement>('[aria-label="Pause"]');
    try {
      await render(persistent("a", null));
      mocks.persistenceControl.mockResolvedValueOnce({ _tag: "Failure" });
      await act(async () => pause()?.click());
      expect(pause()?.disabled).toBe(false);
      expect(mocks.alert).toHaveBeenCalledOnce();
      await act(async () => pause()?.click());
      expect(pause()?.disabled).toBe(true);
      await act(async () => vi.advanceTimersByTimeAsync(15_001));
      expect(mocks.alert).toHaveBeenCalledTimes(2);
      expect(pause()?.disabled).toBe(false);
      const late = Promise.withResolvers<{ _tag: string }>();
      mocks.persistenceControl.mockReturnValueOnce(late.promise);
      await act(async () => pause()?.click());
      await render(persistent("b", null));
      expect(pause()).not.toBeNull();
      await act(async () => late.resolve({ _tag: "Failure" }));
      expect(mocks.alert).toHaveBeenCalledTimes(2);
      expect(mocks.persistenceControl).toHaveBeenCalledTimes(3);
    } finally {
      await act(async () => root.unmount());
      vi.useRealTimers();
    }
  });

  it("rejects stale menu callbacks, a fenced shell, pending requests, and a changed session", async () => {
    const view = document.createElement("div");
    const root = createRoot(view);
    const render = (props: ThreadDetailScreenProps) =>
      act(async () => root.render(<ThreadDetailScreen {...props} />));
    try {
      const idle = persistent(null, null, false);
      await render(idle);
      const staleToggle = mocks.persistence?.toggle;
      expect(staleToggle).toBeDefined();
      await render({ ...idle, canOperateThread: false });
      await act(async () => staleToggle?.());
      expect(mocks.updateMetadata).not.toHaveBeenCalled();
      await render({ ...idle, selectedThread: { ...idle.selectedThread,
        source: { ...idle.selectedThread.source, status: "interrupted" },
      } });
      expect(mocks.persistence?.disabled).toBe(true);
      await render({ ...idle, selectedThread: { ...idle.selectedThread,
        source: { ...idle.selectedThread.source, remoteMachine: { nodeId: "peer", name: "Remote" } },
      } });
      expect(mocks.persistence?.disabled).toBe(true);
      const paused = persistent(null, "run");
      for (const patch of [
        { activeProviderThreadId: null },
        { hasPendingApprovals: true },
        { hasPendingUserInput: true },
      ]) {
        await render({ ...paused, selectedThread: { ...paused.selectedThread, ...patch } });
        expect(view.querySelector('[aria-label="Resume"]')).toBeNull();
      }
      const running = persistent("a", null);
      await render({ ...running, activityRun: makeProps("b").activityRun });
      expect(view.querySelector('[aria-label="Pause"]')).toBeNull();
      await render({ ...running, selectedThread: { ...running.selectedThread,
        goal: makeProps("a").selectedThread.goal,
      } });
      expect(view.querySelector('[aria-label="Pause"]')).toBeNull();
      expect(view.textContent).toContain("Use the goal controls");
    } finally {
      await act(async () => root.unmount());
    }
  });

  it("reserves the measured glass header exactly once as the automation strip appears and leaves", async () => {
    const root = createRoot(document.createElement("div"));
    const first = buildThreadFeed([projected(userMessage(), 0)]);
    const show = (height: number, automatic = true, sent = true) => act(async () => {
      root.render(
        <HeaderHeightContext.Provider value={height}>
          <ThreadDetailScreen {...makeProps(sent ? "run-1" : null, {
            usesAutomaticContentInsets: automatic,
            selectedThreadFeed: sent ? first : [],
          })} />
        </HeaderHeightContext.Provider>,
      );
    });
    const strip = (height: number) => act(async () => {
      mocks.stripLayout?.({ nativeEvent: { layout: { height } } });
    });
    try {
      await show(0, true, false);
      expect(mocks.feedTop).toBe(0);
      await show(118, true, false);
      expect(mocks.feedTop).toBe(118);
      await show(118);
      expect(mocks.feedTop).toBe(118);
      await strip(160);
      expect(mocks.feedTop).toBe(0);
      await strip(0);
      expect(mocks.feedTop).toBe(118);
      await show(118, false);
      expect(mocks.feedTop).toBe(0);
    } finally {
      await act(async () => root.unmount());
    }
  });

  it("shows Stopping... on FloatingWorkingControl and guards duplicate Stop taps until run changes", async () => {
    const onStop = vi.fn();
    const container = document.createElement("div");
    const root = createRoot(container);

    await act(async () =>
      root.render(createElement(ThreadDetailScreen, makeProps("run-1", { onStopThread: onStop }))),
    );
    const stopBtn = container.querySelector<HTMLButtonElement>('[data-testid="composer-stop"]');
    expect(stopBtn).not.toBeNull();

    await act(async () => {
      stopBtn?.click();
    });
    expect(onStop).toHaveBeenCalledTimes(1);
    expect(mocks.floatingStatus).toMatchObject({ kind: "stop", label: "Stopping…" });

    // Duplicate tap while pending on run-1 does not re-trigger onStop.
    await act(async () => {
      stopBtn?.click();
    });
    expect(onStop).toHaveBeenCalledTimes(1);

    // Switching to run-2 clears pendingStop so Stop becomes active again.
    await act(async () =>
      root.render(createElement(ThreadDetailScreen, makeProps("run-2", { onStopThread: onStop }))),
    );
    expect(mocks.floatingStatus?.kind).not.toBe("stop");

    await act(async () => {
      container.querySelector<HTMLButtonElement>('[data-testid="composer-stop"]')?.click();
    });
    expect(onStop).toHaveBeenCalledTimes(2);
    await act(async () => root.unmount());
  });

  it("routes banner pause, resume, and clear through non-chat goalControl without startTurn", async () => {
    mocks.startTurnCalls.length = 0;
    mocks.goalControlCalls.length = 0;
    const container = document.createElement("div");
    const root = createRoot(container);

    await act(async () =>
      root.render(
        createElement(
          ThreadDetailScreen,
          makeProps("run-1", { activeThreadBusy: true, canSteerActiveTurn: true }),
        ),
      ),
    );
    await act(async () => {
      mocks.onBannerGoalControl?.("clear", "Failed to clear goal.");
    });
    expect(mocks.goalControlCalls.at(-1)).toMatchObject({
      input: { threadId: ThreadId.make("thr_1"), action: "clear" },
    });

    await act(async () =>
      root.render(
        createElement(
          ThreadDetailScreen,
          makeProps("run-1", { activeThreadBusy: true, canSteerActiveTurn: false }),
        ),
      ),
    );
    await act(async () => {
      mocks.onBannerGoalControl?.("pause", "Failed to pause goal.");
    });
    expect(mocks.goalControlCalls.at(-1)).toMatchObject({
      input: { threadId: ThreadId.make("thr_1"), action: "pause" },
    });

    await act(async () => {
      mocks.onBannerGoalControl?.("resume", "Failed to resume goal.");
    });
    expect(mocks.goalControlCalls.at(-1)).toMatchObject({
      input: { threadId: ThreadId.make("thr_1"), action: "resume" },
    });
    expect(mocks.startTurnCalls).toHaveLength(0);

    await act(async () => root.unmount());
  });

  it("passes hasBlockingTopDrawer=true when approval or user-input drawer is open", async () => {
    const container = document.createElement("div");
    const root = createRoot(container);

    await act(async () => root.render(createElement(ThreadDetailScreen, makeProps("run-1"))));
    expect(mocks.hasBlockingTopDrawer).toBe(false);

    await act(async () =>
      root.render(
        createElement(
          ThreadDetailScreen,
          makeProps("run-1", {
            activePendingApproval: {
              requestId: "req-1",
            } as ThreadDetailScreenProps["activePendingApproval"],
          }),
        ),
      ),
    );
    expect(mocks.hasBlockingTopDrawer).toBe(true);

    await act(async () => root.unmount());
  });

  it("keeps the measured composer inset stable for a warm retry and reports a prolonged outage", async () => {
    vi.useFakeTimers();
    mocks.offlineSnapshotAge = "last state just now";
    const container = document.createElement("div");
    const root = createRoot(container);
    const draw = (phase: ThreadDetailScreenProps["connectionStateLabel"]) =>
      act(async () => root.render(createElement(ThreadDetailScreen, makeProps("run-1", {
        connectionStateLabel: phase,
        canOperateThread: phase === "connected",
        threadCatchingUp: phase !== "connected",
      }))));
    const notice = () => container.querySelector('[data-testid="composer-status-inset"]');
    try {
      await draw("connected");
      const feed = container.querySelector<HTMLElement>('[data-testid="mounted-feed"]')!;
      const composer = container.querySelector('[data-testid="composer-stop"]');
      expect(composer).not.toBeNull();
      feed.scrollTop = 137;
      await draw("reconnecting");
      expect(notice()).toBeNull();
      await act(async () => vi.advanceTimersByTimeAsync(1_000));
      await draw("connecting");
      expect(notice()).toBeNull();
      await draw("connected");
      await act(async () => vi.advanceTimersByTimeAsync(5_000));
      expect(notice()).toBeNull();
      expect(container.querySelector('[data-testid="mounted-feed"]')).toBe(feed);
      expect(feed.scrollTop).toBe(137);
      expect(container.querySelector('[data-testid="composer-stop"]')).toBe(composer);
      await draw("reconnecting");
      await act(async () => vi.advanceTimersByTimeAsync(3_000));
      await draw("connecting");
      await act(async () => vi.advanceTimersByTimeAsync(2_000));
      expect(notice()?.textContent).toContain("Reconnecting");
      await draw("connected");
      expect(notice()).toBeNull();
      await draw("reconnecting");
      await draw("offline");
      expect(notice()?.textContent).toContain("is offline");
    } finally {
      await act(async () => root.unmount());
      vi.useRealTimers();
    }
  });

  it("shows the offline notice as a status row inside the composer's inset and width", async () => {
    mocks.offlineSnapshotAge = "last state just now";
    const container = document.createElement("div");
    const root = createRoot(container);
    const offlineProps = {
      connectionStateLabel: "offline",
      environmentLabel: "jun's MacBook Pro",
    } as const;

    await act(async () =>
      root.render(createElement(ThreadDetailScreen, makeProps("run-1", offlineProps))),
    );
    const notice = container.querySelector<HTMLElement>(
      '[aria-label="jun\'s MacBook Pro is offline. Showing last state just now"]',
    );
    expect(notice).not.toBeNull();
    expect(notice?.textContent).toBe("jun's MacBook Pro is offline · Showing last state just now");
    expect(notice?.querySelector('[data-symbol="wifi.slash"]')).not.toBeNull();

    // Same horizontal inset as ThreadComposer (px-[12px]) and the same max width as its pill.
    const inset = notice?.closest<HTMLElement>('[data-testid="composer-status-inset"]');
    expect(inset).not.toBeNull();
    expect(inset?.className).toContain("px-[12px]");
    const column = inset?.firstElementChild as HTMLElement | null;
    expect(column?.className).toContain("self-center");
    expect(JSON.parse(column?.dataset.style ?? "{}")).toEqual({ maxWidth: mocks.composerMaxWidth });

    await act(async () =>
      root.render(
        createElement(
          ThreadDetailScreen,
          makeProps("run-1", { ...offlineProps, connectionStateLabel: "reconnecting" }),
        ),
      ),
    );
    const reconnecting = container.querySelector<HTMLElement>(
      '[aria-label="Reconnecting to jun\'s MacBook Pro…. Showing last state just now"]',
    );
    expect(reconnecting).not.toBeNull();
    expect(reconnecting?.querySelector('[data-spinner="true"]')).not.toBeNull();

    await act(async () => root.unmount());
  });
});
