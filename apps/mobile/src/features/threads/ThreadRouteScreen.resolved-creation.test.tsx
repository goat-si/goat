// @vitest-environment jsdom
import { EnvironmentId, MessageId, ProjectId, ThreadId } from "@goat2/contracts";
import type { EnvironmentThreadShell } from "@goat2/client-runtime/state/shell";
import * as Option from "effect/Option";
import { Profiler, act, createElement, useEffect, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";
import { submittedThreadParams } from "./thread-route-state";
import type { ThreadRouteScreenProps } from "./thread-route-types";

const nav = await vi.hoisted(async () => {
  const NodeModule = await import("node:module");
  const requireFromHere = NodeModule.createRequire(import.meta.url);
  const requireNavigation = NodeModule.createRequire(
    requireFromHere.resolve("@react-navigation/native/package.json"),
  );
  return requireNavigation("@react-navigation/routers") as {
    StackRouter: typeof import("@react-navigation/native").StackRouter;
    CommonActions: typeof import("@react-navigation/native").CommonActions;
    StackActions: typeof import("@react-navigation/native").StackActions;
  };
});

type StackRouterState = NonNullable<
  ReturnType<ReturnType<typeof nav.StackRouter>["getInitialState"]>
>;

type MockThreadSelection = {
  selectedThread: EnvironmentThreadShell | null;
  selectedThreadRef: { environmentId: EnvironmentId; threadId: ThreadId } | null;
  selectedThreadCreation: {
    message: {
      environmentId: EnvironmentId;
      threadId: ThreadId;
      messageId: MessageId;
      creation?: { projectId: ProjectId; workspaceMode?: "local" | "worktree" };
    };
    outcome:
      | {
          kind: "delivered";
          message: unknown;
          resolvedThreadId?: ThreadId;
        }
      | { kind: "failed"; message: unknown; reason: string }
      | null;
  } | null;
  selectedThreadDetailRef: { environmentId: EnvironmentId; threadId: ThreadId } | null;
  selectedThreadProject: {
    id: ProjectId;
    title: string;
    workspaceRoot: string;
    scripts: ReadonlyArray<never>;
  } | null;
  selectedEnvironmentConnection: { environmentLabel: string } | null;
};

const mocks = vi.hoisted(() => ({
  gitActionsEnabled: [] as Array<boolean | undefined>,
  gitStateEnabled: [] as Array<boolean | undefined>,
  cwd: null as string | null,
  inspectorSupported: false,
  header: null as null | { gitControls: { canOpenFiles: boolean; canOpenTerminal: boolean; onOpenGitInspector?: unknown }; fileInspectorSupported: boolean; localWorkspaceAvailable: boolean; remoteManagementReason?: string | null },
  router: null as ReturnType<typeof nav.StackRouter> | null,
  routerOptions: {
    routeNames: ["Home", "Thread", "ThreadSettings"],
    routeParamList: {},
    routeGetIdList: {},
  },
  navState: null as StackRouterState | null,
  threadRouteKey: "",
  dispatchedActions: [] as Array<{ type: string; source?: string; payload?: unknown }>,
  setParamsCalls: [] as Array<Record<string, unknown>>,
  hostMounts: 0,
  hostUnmounts: 0,
  refused: false,
  connectionState: "connected" as
    | "available"
    | "connecting"
    | "connected"
    | "reconnecting"
    | "offline"
    | "error",
  detailState: {
    status: "ready" as "empty" | "synchronizing" | "ready" | "deleted",
    data: null as unknown as Option.Option<unknown>,
    error: null as unknown as Option.Option<string>,
    history: { hasMoreHistory: false, historyCursor: null, loading: false, error: null },
  },
  selection: {
    selectedThread: null,
    selectedThreadRef: null,
    selectedThreadCreation: null,
    selectedThreadDetailRef: null,
    selectedThreadProject: null,
    selectedEnvironmentConnection: null,
  } as MockThreadSelection,
  onStateChange: null as (() => void) | null,
}));

function currentThreadRoute() {
  const route = mocks.navState?.routes.find((entry) => entry.name === "Thread");
  if (!route) throw new Error("No Thread route in mock navigation state");
  return route;
}

function applyAction(action: { type: string; source?: string; payload?: unknown }) {
  if (!mocks.router || !mocks.navState) throw new Error("Mock router not initialized");
  const scopedAction = { source: mocks.threadRouteKey, ...action };
  mocks.dispatchedActions.push(scopedAction);
  const next = mocks.router.getStateForAction(
    mocks.navState,
    scopedAction as never,
    mocks.routerOptions,
  );
  if (next && next.stale === false) {
    mocks.navState = next;
    const threadRoute = next.routes.find((entry) => entry.name === "Thread");
    if (threadRoute) mocks.threadRouteKey = threadRoute.key;
    mocks.onStateChange?.();
  }
}

vi.mock("@react-navigation/native", () => ({
  StackActions: nav.StackActions,
  CommonActions: nav.CommonActions,
  useNavigation: () => ({
    dispatch: (action: { type: string; payload?: unknown }) => applyAction(action),
    setParams: (params: Record<string, unknown>) => {
      mocks.setParamsCalls.push(params);
      applyAction(nav.CommonActions.setParams(params));
    },
    navigate: vi.fn(),
    canGoBack: () => true,
    goBack: vi.fn(),
  }),
  useRoute: () => currentThreadRoute(),
}));

vi.mock("react-native", () => ({
  Platform: { OS: "ios" },
  View: (props: { readonly children?: ReactNode }) => createElement("div", null, props.children),
}));

vi.mock("react-native-safe-area-context", () => ({
  useSafeAreaInsets: () => ({ top: 0, right: 0, bottom: 0, left: 0 }),
}));

vi.mock("./ThreadScreenHost", () => ({
  ThreadScreenHost: (props: { readonly children?: ReactNode }) => {
    useEffect(() => {
      mocks.hostMounts += 1;
      return () => {
        mocks.hostUnmounts += 1;
      };
    }, []);
    return createElement("div", { "data-testid": "thread-screen-host" }, props.children);
  },
  ThreadScreenBinding: (props: {
    readonly selectedThread?: { readonly id?: string; readonly title?: string };
    readonly resolvedFromThreadId?: string | null;
    readonly connectionStateLabel?: string;
    readonly connectionError?: string | null;
    readonly header?: ReactNode;
  }) =>
    createElement(
      "div",
      {
        "data-testid": "thread-screen-binding",
        "data-phase": props.connectionStateLabel,
        "data-error": props.connectionError,
        "data-thread-id": props.selectedThread?.id ?? "",
        "data-resolved-from-thread-id": props.resolvedFromThreadId ?? "",
      },
      props.header,
    ),
}));

vi.mock("./NewTaskDraftRouteScreen", () => ({
  NewTaskDraftRouteScreen: () => createElement("div", { "data-testid": "draft-screen" }),
}));

vi.mock("./ThreadHeader", () => ({
  ThreadHeader: (props: { readonly title: string; readonly subtitle?: string; readonly gitControls: { canOpenFiles: boolean; canOpenTerminal: boolean; onOpenGitInspector?: unknown }; readonly fileInspectorSupported: boolean; readonly localWorkspaceAvailable: boolean; readonly remoteManagementReason?: string | null }) => (mocks.header = props,
    createElement(
      "div",
      { "data-testid": "thread-header" },
      `${props.title}|${props.subtitle ?? ""}`,
    )),
}));

vi.mock("./thread-route-fallback", () => ({
  ThreadHydratingShell: () => createElement("div", { "data-testid": "thread-hydrating" }),
  ThreadUnavailableScreen: () => createElement("div", { "data-testid": "thread-unavailable" }),
  UnavailableThreadDraftRedirect: () =>
    createElement("div", { "data-testid": "thread-unavailable-draft-redirect" }),
}));

vi.mock("./thread-inspector-preview", () => ({
  ThreadInspectorHeader: () => createElement("div", { "data-testid": "inspector-header" }),
  ThreadInspectorPreview: () => null,
}));

vi.mock("./GitActionProgressOverlay", () => ({ GitActionProgressOverlay: () => null }));
vi.mock("./git/GitOverviewSheet", () => ({ GitOverviewSheet: () => null }));
vi.mock("../files/thread-file-navigator-pane", () => ({ ThreadFileNavigatorPane: () => null }));
vi.mock("./thread-inspector-content-stack", () => ({ ThreadInspectorContentStack: () => null }));
vi.mock("../prompt-links/useThreadPromptLink", () => ({ useThreadPromptLink: () => {} }));
vi.mock("../workspace/useAndroidWorkspaceNavigation", () => ({
  useAndroidWorkspaceBack: () => {},
}));
vi.mock("../workspace/useSelectWorkspaceDetail", () => ({
  useSelectWorkspaceDetail: () => vi.fn(),
}));
vi.mock("../settings/settings-navigation", () => ({ openSettings: vi.fn() }));
vi.mock("../settings/appearance/AppearancePreferencesProvider", () => ({
  useAppearancePreferences: () => ({ themeVariables: { "--color-header": "#000" } }),
}));
vi.mock("../layout/AdaptiveWorkspaceLayout", () => ({
  useAdaptiveWorkspaceLayout: () => ({
    fileInspector: { supported: mocks.inspectorSupported },
    layout: { usesSplitView: false, variant: "compact" },
    panes: { auxiliaryPaneVisible: false },
    showAuxiliaryPane: vi.fn(),
    toggleAuxiliaryPane: vi.fn(),
  }),
  useRegisterWorkspaceInspector: () => {},
}));
vi.mock("./useRememberThreadProject", () => ({ useRememberThreadProject: () => {} }));
vi.mock("./useSideChatHeader", () => ({
  useSideChatHeader: () => ({ title: null, subtitle: null, actions: [] }),
}));
vi.mock("../terminal/useCloseThreadTerminals", () => ({ useCloseThreadTerminals: () => vi.fn() }));
vi.mock("./useThreadHistoryControls", () => ({ useThreadHistoryControls: () => undefined }));
vi.mock("./useOpenThreadStatusAnnouncements", () => ({
  useOpenThreadStatusAnnouncements: () => {},
}));
vi.mock("./use-worktree-setup", () => ({
  useWorktreeSetup: () => ({ snapshot: null, visible: null }),
}));
vi.mock("../../lib/uuid", () => ({ uuidv4: () => "test-uuid-1" }));
vi.mock("../../state/recover-failed-thread-draft", () => ({
  recoverFailedThreadDraft: vi.fn(),
}));
vi.mock("../../state/pending-thread-creation", () => ({
  clearPendingThreadCreationOutcome: vi.fn(),
}));
vi.mock("../../state/new-task-draft-key", () => ({
  restoredNewTaskDraftKey: (id: string) => `restored:${id}`,
}));
vi.mock("../../state/threads", () => ({
  environmentThreads: { stateAtom: vi.fn() },
  threadEnvironment: {
    interruptTurn: {},
    resumeThreadQueue: {},
    startTurn: {},
    setRuntimeMode: {},
    setInteractionMode: {},
    mergeBack: {},
  },
}));
vi.mock("../../state/vcs", () => ({
  vcsEnvironment: {
    status: vi.fn(),
    cancelWorktreeSetup: {},
  },
}));
vi.mock("../../native/useOpenPullRequest", () => ({ useOpenPullRequest: () => vi.fn() }));
vi.mock("../../native/native-glass", () => ({ NATIVE_LIQUID_GLASS_SUPPORTED: true }));
vi.mock("../../components/ui/Dialog", () => ({ alert: vi.fn() }));
vi.mock("../../i18n/safeGT", () => ({ useSafeGT: () => (s: string) => s }));
vi.mock("../../persistence/hot-shell-store", () => ({ readHotShellSnapshotSync: () => null }));
vi.mock("../../state/steadyShells", () => ({ recordMachineFocus: vi.fn() }));
vi.mock("../../state/workspace", () => ({ useConnectionsReady: () => true }));
vi.mock("../../state/shell", () => ({
  useEnvironmentShellReadiness: () => ({ cacheRead: true, status: "ready", hasError: false }),
}));
vi.mock("../../state/use-remote-environment-registry", () => ({
  useReconnectEnvironment: () => vi.fn(),
  useRemoteEnvironmentRuntime: () => ({
    connectionState: mocks.connectionState,
    connectionError: mocks.refused ? "Access denied" : null,
    connectionRefused: mocks.refused,
    serverConfig: null,
  }),
}));
vi.mock("../../state/use-thread-selection", () => ({
  useThreadSelection: () => mocks.selection,
}));
vi.mock("../../state/use-thread-detail", async () => {
  const { EMPTY_THREAD_DETAIL_META, selectThreadDetailMeta } = await import(
    "../../state/thread-detail-meta"
  );
  return {
    useSelectedThreadDetailState: () => mocks.detailState,
    useSelectedThreadDetailMeta: () =>
      selectThreadDetailMeta(
        {
          sequence: 0,
          ...mocks.detailState,
        } as Parameters<typeof selectThreadDetailMeta>[0],
        EMPTY_THREAD_DETAIL_META,
      ),
    useSelectedThreadProjection: () => {
      const data = Option.getOrNull(mocks.detailState.data);
      return data === null
        ? null
        : {
            environmentId:
              mocks.selection.selectedThreadDetailRef?.environmentId ?? EnvironmentId.make("env-1"),
            projection: data,
          };
    },
  };
});
vi.mock("../../state/session", () => ({
  readEnvironmentScope: () => true,
  useEnvironmentScope: () => true,
}));
vi.mock("../../state/query", () => ({
  useEnvironmentQuery: () => ({ data: null }),
}));
vi.mock("../../state/use-vcs-action-state", () => ({
  dismissGitActionResult: vi.fn(),
  useGitActionProgress: () => null,
}));
vi.mock("../../state/use-terminal-session", () => ({
  useKnownTerminalSessions: () => ({ sessions: [] }),
}));
vi.mock("../../state/use-atom-command", () => ({
  useAtomCommand: () => vi.fn(async () => ({ _tag: "Success", value: {} })),
}));
vi.mock("../../state/use-selected-thread-git-actions", () => ({
  useSelectedThreadGitActions: (options?: { readonly enabled?: boolean }) => (mocks.gitActionsEnabled.push(options?.enabled), {
    onPullSelectedThreadBranch: vi.fn(),
    onRunSelectedThreadGitAction: vi.fn(),
  }),
}));
vi.mock("../../state/use-selected-thread-git-state", () => ({
  useSelectedThreadGitState: (options?: { readonly enabled?: boolean }) => (mocks.gitStateEnabled.push(options?.enabled), { gitOperationLabel: null }),
}));
vi.mock("../../state/use-selected-thread-requests", () => ({
  useSelectedThreadRequests: () => ({
    activePendingApproval: null,
    activePendingApprovals: [],
    respondingApprovalId: null,
    activePendingUserInput: null,
    activePendingUserInputDrafts: {},
    activePendingUserInputAnswers: null,
    respondingUserInputId: null,
    onRespondToApproval: vi.fn(),
    onSelectUserInputOption: vi.fn(),
    onChangeUserInputCustomAnswer: vi.fn(),
    onSubmitUserInput: vi.fn(),
    onDismissUserInput: vi.fn(),
  }),
}));
vi.mock("../../state/use-selected-thread-worktree", () => ({
  useSelectedThreadWorktree: () => ({ selectedThreadCwd: mocks.cwd }),
}));
vi.mock("../../state/use-thread-composer-state", () => ({
  useThreadComposerState: () => ({
    cloudState: { showLocalWorkspace: true },
    cloudRun: null,
    cloudRunRetryAllowed: false,
    feedbackSubmissions: [],
    dismissFeedback: vi.fn(),
    selectedThreadFeed: [],
    pendingHandoff: null,
    selectedThreadActivityRun: null,
    activeWorkStartedAt: null,
    isCompacting: false,
    compactBeforeSend: null,
    runlessWorkActive: false,
    extensionStatuses: undefined,
    providerSubagentStatus: null,
    activeThreadBusy: false,
    canStopTurn: false,
    queuedRunEdit: null,
    composerDraftKey: null,
    followUpBehavior: "queue",
    canSteerActiveTurn: false,
    isSavingQueuedEdit: false,
    cancelQueuedRunEdit: vi.fn(),
    onRemoveQueuedEditAttachment: vi.fn(),
    selectedThreadQueueCount: 0,
    selectedThreadQueuedMessages: [],
    dispatchingQueuedMessageId: null,
    onChangeDraftMessage: vi.fn(),
    onPickDraftMedia: vi.fn(),
    onPickDraftFiles: vi.fn(),
    onNativePasteImages: vi.fn(),
    onNativePasteText: vi.fn(),
    onRemoveDraftImage: vi.fn(),
    canResume: false,
    resumableRunId: null,
    queueHeld: false,
    onSendMessage: vi.fn(),
    canSwitchThreadProvider: false,
    onUpdateModelSelection: vi.fn(),
    onUpdateRuntimeMode: vi.fn(),
    onUpdateInteractionMode: vi.fn(),
    modelSelection: null,
    runtimeMode: null,
    interactionMode: null,
  }),
}));

import { ThreadRouteScreen } from "./ThreadRouteScreen";

const ENV_ID = EnvironmentId.make("env-mac-1");
const PROJECT_ID = ProjectId.make("proj-goat2");
const LOCAL_THREAD_ID = ThreadId.make("local-uuid-draft-1");
const HOST_THREAD_ID = ThreadId.make("thr_host_assigned_1");
const MESSAGE_ID = MessageId.make("msg-first-1");

function makeShell(threadId: ThreadId): EnvironmentThreadShell {
  return {
    environmentId: ENV_ID,
    id: threadId,
    projectId: PROJECT_ID,
    title: "Fix mobile slide",
    modelSelection: { instanceId: "codex", model: "gpt-5" },
    runtimeMode: "full-access",
    interactionMode: "default",
    branch: "goat2",
    worktreePath: null,
    lineage: { rootThreadId: threadId, parentThreadId: null, relationshipToParent: null },
    pendingBackgroundTasks: [],
    source: { createdBy: "user", pendingRuntimeRequest: null },
  } as unknown as EnvironmentThreadShell;
}

function initSubmittedDraftStack(options?: { pushModalAbove?: boolean }) {
  const router = nav.StackRouter({});
  mocks.router = router;
  const initial = router.getInitialState(mocks.routerOptions);
  const draft = router.getStateForAction(
    initial,
    nav.CommonActions.navigate("Thread", { draft: { projectId: String(PROJECT_ID) } }),
    mocks.routerOptions,
  )!;
  if (draft.stale !== false) throw new Error("Failed to initialize draft state");
  const submitted = router.getStateForAction(
    draft,
    nav.CommonActions.setParams(submittedThreadParams(String(ENV_ID), String(LOCAL_THREAD_ID))),
    mocks.routerOptions,
  )!;
  if (submitted.stale !== false) throw new Error("Failed to initialize submitted state");
  let state: StackRouterState = submitted;
  if (options?.pushModalAbove) {
    const withModal = router.getStateForAction(
      submitted,
      nav.CommonActions.navigate("ThreadSettings", {
        environmentId: String(ENV_ID),
        threadId: String(LOCAL_THREAD_ID),
      }),
      mocks.routerOptions,
    )!;
    if (withModal.stale !== false) throw new Error("Failed to push modal state");
    state = withModal;
  }
  mocks.navState = state;
  mocks.threadRouteKey = currentThreadRoute().key;
  return state;
}

describe("ThreadRouteScreen resolved creation threadId handoff", () => {
  beforeEach(() => {
    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
    mocks.dispatchedActions = [];
    mocks.cwd = null;
    mocks.inspectorSupported = false;
    mocks.header = null;
    mocks.setParamsCalls = [];
    mocks.hostMounts = 0;
    mocks.hostUnmounts = 0;
    mocks.connectionState = "connected";
    mocks.detailState = {
      status: "ready",
      data: Option.none(),
      error: Option.none(),
      history: { hasMoreHistory: false, historyCursor: null, loading: false, error: null },
    };
    mocks.selection = {
      selectedThread: makeShell(LOCAL_THREAD_ID),
      selectedThreadRef: { environmentId: ENV_ID, threadId: LOCAL_THREAD_ID },
      selectedThreadCreation: {
        message: {
          environmentId: ENV_ID,
          threadId: LOCAL_THREAD_ID,
          messageId: MESSAGE_ID,
          creation: { projectId: PROJECT_ID, workspaceMode: "local" },
        },
        outcome: null,
      },
      selectedThreadDetailRef: null,
      selectedThreadProject: {
        id: PROJECT_ID,
        title: "goat2",
        workspaceRoot: "/repo",
        scripts: [],
      },
      selectedEnvironmentConnection: { environmentLabel: "jun's MacBook Pro" },
    };
    mocks.onStateChange = null;
  });

  afterEach(() => {
    mocks.onStateChange = null;
  });

  it("keeps the same thread binding through retry and surfaces a device refusal immediately", async () => {
    initSubmittedDraftStack();
    mocks.selection.selectedThreadCreation = null;
    const container = document.createElement("div");
    const root = createRoot(container);
    const show = () => act(async () => {
      const route = currentThreadRoute();
      root.render(createElement(ThreadRouteScreen, {
        key: route.key,
        route: route as unknown as ThreadRouteScreenProps["route"],
      }));
    });
    const binding = () => container.querySelector<HTMLElement>('[data-testid="thread-screen-binding"]');
    try {
      await show();
      const initial = binding();
      expect(initial?.dataset.phase).toBe("connected");
      mocks.connectionState = "reconnecting";
      await show();
      expect(binding()).toBe(initial);
      expect(initial?.dataset.phase).toBe("reconnecting");
      mocks.refused = true;
      await show();
      expect(initial?.dataset.phase).toBe("error");
      expect(initial?.dataset.error).toBe("Access denied");
      mocks.refused = false;
      mocks.connectionState = "connected";
      await show();
      expect(binding()).toBe(initial);
      expect(initial?.dataset.phase).toBe("connected");
      expect(mocks.dispatchedActions).toEqual([]);
    } finally {
      mocks.refused = false;
      await act(async () => root.unmount());
    }
  });

  it("updates route params in place without dispatching REPLACE or changing the route key when resolvedThreadId arrives", async () => {
    initSubmittedDraftStack();
    const initialRouteKey = currentThreadRoute().key;
    const container = document.createElement("div");
    const root = createRoot(container);

    const renderScreen = () => {
      const route = currentThreadRoute();
      // Keying by route.key mirrors React Navigation's Screen lifecycle: a REPLACE
      // changes route.key and unmounts/remounts the screen + native VC.
      root.render(
        createElement(ThreadRouteScreen, {
          key: route.key,
          route: route as unknown as ThreadRouteScreenProps["route"],
        }),
      );
    };

    try {
      await act(async () => {
        renderScreen();
      });

      expect(mocks.hostMounts).toBe(1);
      expect(mocks.hostUnmounts).toBe(0);
      expect(mocks.dispatchedActions).toHaveLength(0);

      // Host confirms thread creation and assigns a real host threadId.
      mocks.selection = {
        ...mocks.selection,
        selectedThread: makeShell(HOST_THREAD_ID),
        selectedThreadCreation: {
          message: mocks.selection.selectedThreadCreation!.message,
          outcome: {
            kind: "delivered",
            message: mocks.selection.selectedThreadCreation!.message,
            resolvedThreadId: HOST_THREAD_ID,
          },
        },
        selectedThreadDetailRef: { environmentId: ENV_ID, threadId: HOST_THREAD_ID },
      };

      await act(async () => {
        renderScreen();
      });

      // Must NOT dispatch StackActions.replace (which triggers iOS push slide animation).
      expect(mocks.dispatchedActions.filter((action) => action.type === "REPLACE")).toEqual([]);
      expect(mocks.setParamsCalls).toEqual([
        {
          environmentId: String(ENV_ID),
          threadId: String(HOST_THREAD_ID),
        },
      ]);

      // Route key stays identical and params now carry the host-assigned threadId.
      const updatedRoute = currentThreadRoute();
      expect(updatedRoute.key).toBe(initialRouteKey);
      expect(updatedRoute.params).toEqual({
        draft: undefined,
        environmentId: String(ENV_ID),
        threadId: String(HOST_THREAD_ID),
      });

      // Re-render with the updated route params and resolved selection; host never remounted.
      mocks.selection = {
        ...mocks.selection,
        selectedThreadRef: { environmentId: ENV_ID, threadId: HOST_THREAD_ID },
        selectedThreadCreation: {
          message: {
            ...mocks.selection.selectedThreadCreation!.message,
            threadId: HOST_THREAD_ID,
          },
          outcome: {
            kind: "delivered",
            message: {
              ...mocks.selection.selectedThreadCreation!.message,
              threadId: HOST_THREAD_ID,
            },
            resolvedThreadId: HOST_THREAD_ID,
          },
        },
      };

      await act(async () => {
        renderScreen();
      });

      expect(mocks.hostMounts).toBe(1);
      expect(mocks.hostUnmounts).toBe(0);
      expect(mocks.setParamsCalls).toHaveLength(1);
      expect(container.querySelector('[data-testid="thread-screen-binding"]')?.getAttribute("data-thread-id")).toBe(
        String(HOST_THREAD_ID),
      );
      expect(
        container
          .querySelector('[data-testid="thread-screen-binding"]')
          ?.getAttribute("data-resolved-from-thread-id"),
      ).toBe(String(LOCAL_THREAD_ID));
    } finally {
      await act(async () => {
        root.unmount();
      });
    }
  });

  it("updates the Thread route in place even when a modal screen is open above it", async () => {
    initSubmittedDraftStack({ pushModalAbove: true });
    const initialThreadKey = currentThreadRoute().key;
    const modalRouteBefore = mocks.navState!.routes.at(-1)!;
    const container = document.createElement("div");
    const root = createRoot(container);

    try {
      mocks.selection = {
        ...mocks.selection,
        selectedThread: makeShell(HOST_THREAD_ID),
        selectedThreadCreation: {
          message: mocks.selection.selectedThreadCreation!.message,
          outcome: {
            kind: "delivered",
            message: mocks.selection.selectedThreadCreation!.message,
            resolvedThreadId: HOST_THREAD_ID,
          },
        },
      };

      await act(async () => {
        const route = currentThreadRoute();
        root.render(
          createElement(ThreadRouteScreen, {
            key: route.key,
            route: route as unknown as ThreadRouteScreenProps["route"],
          }),
        );
      });

      expect(mocks.dispatchedActions.filter((action) => action.type === "REPLACE")).toEqual([]);
      expect(currentThreadRoute().key).toBe(initialThreadKey);
      expect(currentThreadRoute().params).toEqual({
        draft: undefined,
        environmentId: String(ENV_ID),
        threadId: String(HOST_THREAD_ID),
      });
      // Modal above Thread stays untouched with its original key and params.
      expect(mocks.navState!.routes.at(-1)).toEqual(modalRouteBefore);
    } finally {
      await act(async () => {
        root.unmount();
      });
    }
  });

  it("gives a remote thread no git status, git actions or git inspector (they would read or change the paired host's own repo at that path)", async () => {
    initSubmittedDraftStack();
    const container = document.createElement("div");
    const root = createRoot(container);
    const { vcsEnvironment } = await import("../../state/vcs");
    vi.mocked(vcsEnvironment.status).mockClear();
    mocks.cwd = "/repo";
    mocks.inspectorSupported = true;
    mocks.gitActionsEnabled = [];
    mocks.gitStateEnabled = [];
    try {
      const remote = { ...makeShell(ThreadId.make("goat2-remote:node:thread")), source: { createdBy: "user", pendingRuntimeRequest: null, remoteMachine: { nodeId: "mbp-hub", name: "jun's MacBook Pro" } } } as unknown as EnvironmentThreadShell;
      mocks.selection = {
        ...mocks.selection,
        selectedThread: remote,
        selectedThreadCreation: {
          message: mocks.selection.selectedThreadCreation!.message,
          outcome: { kind: "delivered", message: mocks.selection.selectedThreadCreation!.message, resolvedThreadId: remote.id },
        },
      };
      await act(async () => {
        const route = currentThreadRoute();
        root.render(createElement(ThreadRouteScreen, { key: route.key, route: route as unknown as ThreadRouteScreenProps["route"] }));
      });
      expect(mocks.gitActionsEnabled.length).toBeGreaterThan(0);
      expect(mocks.gitActionsEnabled.every((enabled) => enabled === false)).toBe(true);
      expect(mocks.gitStateEnabled.every((enabled) => enabled === false)).toBe(true);
      expect(vcsEnvironment.status).not.toHaveBeenCalled();
      expect(mocks.header?.localWorkspaceAvailable).toBe(false);
      expect(mocks.header?.gitControls.canOpenFiles).toBe(false);
      expect(mocks.header?.gitControls.canOpenTerminal).toBe(false);
      expect(mocks.header?.remoteManagementReason).toContain("update to GOAT 2");
    } finally {
      await act(async () => {
        root.unmount();
      });
    }
  });

  it("enables the remote Git controls when the paired host supports panels", async () => {
    const { setRemotePanelCapability, clearRemotePanelCapability } = await import("@goat2/client/remote-capabilities");
    const owner = {};
    setRemotePanelCapability(ENV_ID, owner, true);
    initSubmittedDraftStack();
    const container = document.createElement("div");
    const root = createRoot(container);
    const commits: Array<string | null> = [];
    mocks.cwd = "/repo";
    mocks.inspectorSupported = true;
    mocks.gitActionsEnabled = [];
    mocks.gitStateEnabled = [];
    const remote = { ...makeShell(ThreadId.make("goat2-remote:node:thread")), source: { createdBy: "user", pendingRuntimeRequest: null, remoteMachine: { nodeId: "node", name: "Machine" } } } as unknown as EnvironmentThreadShell;
    mocks.selection = { ...mocks.selection, selectedThread: remote, selectedThreadCreation: {
      message: mocks.selection.selectedThreadCreation!.message,
      outcome: { kind: "delivered", message: mocks.selection.selectedThreadCreation!.message, resolvedThreadId: remote.id },
    } };
    try {
      await act(async () => {
        const route = currentThreadRoute();
        root.render(
          <Profiler id="creation" onRender={() => {
            commits.push(container.querySelector('[data-testid="thread-screen-binding"]')?.getAttribute("data-thread-id") ?? null);
          }}>
            <ThreadRouteScreen key={route.key} route={route as unknown as ThreadRouteScreenProps["route"]} />
          </Profiler>,
        );
      });
      // A host id is already known. Never replace the live keyboard host with
      // a queueing shell bound to the submitted draft's old local id.
      expect(commits[0]).toBe(remote.id);
      expect(mocks.gitActionsEnabled[0]).toBe(false);
      expect(mocks.gitActionsEnabled).toContain(true);
      expect(mocks.gitStateEnabled).toContain(true);
      expect(mocks.header?.gitControls.canOpenFiles).toBe(true);
      expect(mocks.header?.gitControls.canOpenTerminal).toBe(true);
      expect(mocks.header?.gitControls.onOpenGitInspector).toBeTypeOf("function");
      expect(mocks.header?.fileInspectorSupported).toBe(true);
      expect(mocks.header?.localWorkspaceAvailable).toBe(true);
    } finally {
      await act(async () => root.unmount());
      clearRemotePanelCapability(ENV_ID, owner);
    }
  });

  it("does not update route params when rendered inside inspectorPresentation", async () => {
    initSubmittedDraftStack();
    const container = document.createElement("div");
    const root = createRoot(container);

    try {
      mocks.selection = {
        ...mocks.selection,
        selectedThread: makeShell(HOST_THREAD_ID),
        selectedThreadCreation: {
          message: mocks.selection.selectedThreadCreation!.message,
          outcome: {
            kind: "delivered",
            message: mocks.selection.selectedThreadCreation!.message,
            resolvedThreadId: HOST_THREAD_ID,
          },
        },
      };

      await act(async () => {
        const route = currentThreadRoute();
        root.render(
          createElement(ThreadRouteScreen, {
            key: route.key,
            route: route as unknown as ThreadRouteScreenProps["route"],
            inspectorPresentation: { onClose: vi.fn() },
          }),
        );
      });

      expect(mocks.dispatchedActions).toHaveLength(0);
      expect(mocks.setParamsCalls).toHaveLength(0);
    } finally {
      await act(async () => {
        root.unmount();
      });
    }
  });

  it("resets errorBeforeConnected when routeThreadKey changes in place so prior thread errors do not mask a new thread error", async () => {
    initSubmittedDraftStack();
    const sharedError = Option.some("Thread failed to load");
    mocks.connectionState = "reconnecting";
    mocks.detailState = {
      status: "synchronizing",
      data: Option.none(),
      error: sharedError,
      history: { hasMoreHistory: false, historyCursor: null, loading: false, error: null },
    };
    mocks.selection = {
      ...mocks.selection,
      selectedThread: null,
      selectedThreadCreation: null,
    };

    const container = document.createElement("div");
    const root = createRoot(container);

    const renderScreen = () => {
      const route = currentThreadRoute();
      root.render(
        createElement(ThreadRouteScreen, {
          key: route.key,
          route: route as unknown as ThreadRouteScreenProps["route"],
        }),
      );
    };

    try {
      await act(async () => {
        renderScreen();
      });

      // Switch route params in place to the host thread while connected and receiving an error.
      applyAction(
        nav.CommonActions.setParams({
          environmentId: String(ENV_ID),
          threadId: String(HOST_THREAD_ID),
        }),
      );
      mocks.connectionState = "connected";
      mocks.selection = {
        ...mocks.selection,
        selectedThread: null,
        selectedThreadRef: { environmentId: ENV_ID, threadId: HOST_THREAD_ID },
        selectedThreadCreation: null,
      };
      mocks.detailState = {
        status: "synchronizing",
        data: Option.none(),
        error: sharedError,
        history: { hasMoreHistory: false, historyCursor: null, loading: false, error: null },
      };

      await act(async () => {
        renderScreen();
      });

      // Because errorBeforeConnected reset for the new routeThreadKey, the error is treated
      // as current (not masked as stale from the prior threadId), so it does not stay stuck
      // in the hydrating shell.
      expect(container.querySelector('[data-testid="thread-hydrating"]')).toBeNull();
      expect(
        container.querySelector('[data-testid="thread-unavailable-draft-redirect"]'),
      ).not.toBeNull();
    } finally {
      await act(async () => {
        root.unmount();
      });
    }
  });
});
