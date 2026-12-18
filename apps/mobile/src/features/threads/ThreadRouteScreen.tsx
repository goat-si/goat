import { useGitPullCapability } from "./git/useGitPullCapability";
import {
  InspectorPaneRoleActivation,
  type ThreadInspectorSelection,
  type ThreadRouteScreenProps,
} from "./thread-route-types";
import { useDelayedStatus } from "../../lib/useDelayedStatus";
import { RECONNECT_ERROR_DELAY_MS } from "./threadDetailTiming";
import { connectionRetryLabel } from "./thread-connection-retry";
import { firstRouteParam } from "../terminal/terminalRouteHelpers.ts";
import { useRememberThreadProject } from "./useRememberThreadProject";
import { useThreadHistoryControls } from "./useThreadHistoryControls";
import { useThreadPullRefresh } from "../../state/use-environment-pull-refresh";
import * as Dialog from "../../components/ui/Dialog";
import { useOpenPullRequest } from "../../native/useOpenPullRequest";
import { makeTurnCommandMetadata } from "../../lib/commandMetadata";
import { buildProjectThreadStartTurnInput } from "../../lib/projectThreadStartTurn";
import { useWorktreeSetup } from "./use-worktree-setup";
import { worktreeSetupAgentStarted } from "@goat2/client-runtime/worktree-setup";
import { StackActions, useNavigation, useRoute } from "@react-navigation/native";
import { useEffect, useDeferredValue, useEffectEvent, useRef, useState, useSyncExternalStore, type ReactNode } from "react";
import { remotePanelCapability, subscribeRemotePanelCapability } from "@goat2/client/remote-capabilities";
import * as Option from "effect/Option";
import {
  AuthOrchestrationOperateScope,
  AuthTerminalOperateScope,
  AuthTerminalReadScope,
  CommandId,
  DEFAULT_SERVER_SETTINGS,
  EnvironmentId,
  MessageId,
  ThreadId,
  type ProjectScript,
} from "@goat2/contracts";
import {
  projectScriptCwd,
  projectScriptRuntimeEnv,
  projectScriptTerminalInput,
  resolveProjectScripts,
} from "@goat2/shared/projectScripts";
import { Platform } from "react-native";
import { useSafeAreaInsets } from "react-native-safe-area-context";
import { useConnectionsReady } from "../../state/workspace";
import { useEnvironmentShellReadiness } from "../../state/shell";
import { recordMachineFocus } from "../../state/steadyShells";
import { readHotShellSnapshotSync } from "../../persistence/hot-shell-store";
import { restoredNewTaskDraftKey } from "../../state/new-task-draft-key";
import { clearPendingThreadCreationOutcome } from "../../state/pending-thread-creation";
import { recoverFailedThreadDraft } from "../../state/recover-failed-thread-draft";
import { useEnvironmentQuery } from "../../state/query";
import { dismissGitActionResult, useGitActionProgress } from "../../state/use-vcs-action-state";
import { vcsEnvironment } from "../../state/vcs";
import { scopedThreadKey } from "../../lib/scopedEntities";
import { NATIVE_LIQUID_GLASS_SUPPORTED } from "../../native/native-glass";
import { connectionTone } from "../connection/connectionTone";
import {
  useReconnectEnvironment,
  useRemoteEnvironmentRuntime,
} from "../../state/use-remote-environment-registry";
import { useKnownTerminalSessions } from "../../state/use-terminal-session";
import { uuidv4 } from "../../lib/uuid";
import {
  isAtomCommandInterrupted,
  squashAtomCommandFailure,
} from "@goat2/client-runtime/state/runtime";
import { readEnvironmentScope, useEnvironmentScope } from "../../state/session";
import {
  useSelectedThreadDetailMeta,
  useSelectedThreadProjection,
} from "../../state/use-thread-detail";
import { useThreadSelection } from "../../state/use-thread-selection";
import { isRemoteMachineThread } from "../fleet/threadMachine";
import { useSafeGT } from "../../i18n/safeGT";
import { GitActionProgressOverlay } from "./GitActionProgressOverlay";
import {
  buildTerminalMenuSessions,
  nextOpenTerminalId,
  resolveProjectScriptTerminalId,
} from "../terminal/terminalMenu";
import {
  resolvePreferredThreadWorktreePath,
  stagePendingTerminalLaunch,
} from "../terminal/terminalLaunchContext";
import { terminalDebugLog } from "../terminal/terminalDebugLog";
import { useCloseThreadTerminals } from "../terminal/useCloseThreadTerminals";
import { useSideChatHeader } from "./useSideChatHeader";
import type { ThreadDetailScreenProps } from "./ThreadDetailScreen";
import { ThreadScreenBinding, ThreadScreenHost } from "./ThreadScreenHost";
import { draftRouteIdentity } from "./thread-route-state";
import { NewTaskDraftRouteScreen } from "./NewTaskDraftRouteScreen";
import { GitOverviewSheet } from "./git/GitOverviewSheet";
import { useAtomCommand } from "../../state/use-atom-command";
import { useSelectedThreadGitActions } from "../../state/use-selected-thread-git-actions";
import { useSelectedThreadGitState } from "../../state/use-selected-thread-git-state";
import { useSelectedThreadRequests } from "../../state/use-selected-thread-requests";
import { useSelectedThreadWorktree } from "../../state/use-selected-thread-worktree";
import { useThreadComposerState } from "../../state/use-thread-composer-state";
import { resolveMergeBackTargetThreadId } from "@goat2/client-runtime/state/thread-relationships";
import { resolveLatestMergeBackRun } from "@goat2/client-runtime/state/thread-workflows";
import { appAtomRegistry } from "../../state/atom-registry";
import { environmentThreads, threadEnvironment } from "../../state/threads";
import {
  projectThreadContentPresentation,
  THREAD_CONTENT_READY,
  threadSyncStatusLabel,
} from "./threadContentPresentation";
import { useAppearancePreferences } from "../settings/appearance/AppearancePreferencesProvider";
import {
  useAdaptiveWorkspaceLayout,
  useRegisterWorkspaceInspector,
} from "../layout/AdaptiveWorkspaceLayout";
import { ThreadFileNavigatorPane } from "../files/thread-file-navigator-pane";
import { ThreadInspectorContentStack } from "./thread-inspector-content-stack";
import {
  threadDetailErrorIsCurrent,
  threadRouteIsHydrating,
  threadRouteOpensDraft,
} from "./thread-route-hydration";
import { resumeThread } from "./resume-thread";
import {
  ThreadHydratingShell,
  ThreadUnavailableScreen,
  UnavailableThreadDraftRedirect,
} from "./thread-route-fallback";
import { useThreadPromptLink } from "../prompt-links/useThreadPromptLink";
import { ThreadHeader } from "./ThreadHeader";
import { usesOneTapTerminalButton } from "./ThreadGitControls.logic";
import { useAndroidWorkspaceBack } from "../workspace/useAndroidWorkspaceNavigation";
import { openSettings } from "../settings/settings-navigation";
import { ThreadInspectorHeader, ThreadInspectorPreview } from "./thread-inspector-preview";
import { routeThreadIdentity } from "./thread-inspector-navigation";
import { useOpenThreadStatusAnnouncements } from "./useOpenThreadStatusAnnouncements";
import { useRelayedThreadMachineInterest } from "./useRelayedThreadMachineInterest";
import { shouldLoadThreadAuxiliaryQueries } from "./threadStreamingPerf";
import { useSelectWorkspaceDetail } from "../workspace/useSelectWorkspaceDetail";

export function ThreadRouteScreen(props: ThreadRouteScreenProps) {
  return (
    <ThreadScreenHost>
      {props.route.params?.draft ? (
        <NewTaskDraftRouteScreen
          key={draftRouteIdentity(props.route.params.draft)}
          route={{ ...props.route, params: props.route.params.draft }}
        />
      ) : (
        <LiveThreadRouteController {...props} />
      )}
    </ThreadScreenHost>
  );
}

function LiveThreadRouteController(props: ThreadRouteScreenProps) {
  useAndroidWorkspaceBack();
  const connectionsReady = useConnectionsReady();
  const { selectedThread, selectedThreadRef, selectedThreadCreation, hasThreadShell } = useThreadSelection();
  const params = props.route.params ?? {};
  const environmentIdRaw = firstRouteParam(params.environmentId);
  const threadIdRaw = firstRouteParam(params.threadId);
  const environmentId = environmentIdRaw ? EnvironmentId.make(environmentIdRaw) : null;
  const cachedHotThreadTitle =
    selectedThread?.title ??
    (environmentIdRaw !== null && threadIdRaw !== null
      ? readHotShellSnapshotSync()?.cards.find(
          (card) => card.environmentId === environmentIdRaw && card.threadId === threadIdRaw,
        )?.title
      : undefined);
  // oxlint-disable-next-line goat/react-effect-budget -- promotes tapped thread's machine into the MAX_LIVE_MACHINES = 3 focus window
  useEffect(() => {
    if (environmentId !== null) {
      recordMachineFocus(appAtomRegistry, environmentId);
    }
  }, [environmentId]);
  useRelayedThreadMachineInterest(environmentId, threadIdRaw);
  const routeEnvironmentRuntime = useRemoteEnvironmentRuntime(environmentId);
  const routeEnvironmentShellState = useEnvironmentShellReadiness(environmentId);
  const onReconnectEnvironment = useReconnectEnvironment();
  const navigation = useNavigation();
  const routeName = useRoute().name;
  const resolvedCreationThreadId =
    selectedThreadRef !== null &&
    selectedThreadCreation?.outcome?.kind === "delivered" &&
    selectedThreadCreation.outcome.resolvedThreadId !== undefined &&
    selectedThreadCreation.outcome.resolvedThreadId !== selectedThreadRef.threadId
      ? selectedThreadCreation.outcome.resolvedThreadId
      : null;
  const [resolvedThreadHandoff, setResolvedThreadHandoff] = useState<{
    readonly environmentId: EnvironmentId;
    readonly fromThreadId: ThreadId;
    readonly toThreadId: ThreadId;
  } | null>(null);
  let activeResolvedHandoff = resolvedThreadHandoff;
  if (resolvedCreationThreadId !== null && selectedThreadRef !== null) {
    if (
      activeResolvedHandoff === null ||
      activeResolvedHandoff.environmentId !== selectedThreadRef.environmentId ||
      activeResolvedHandoff.toThreadId !== resolvedCreationThreadId
    ) {
      activeResolvedHandoff = {
        environmentId: selectedThreadRef.environmentId,
        fromThreadId: selectedThreadRef.threadId,
        toThreadId: resolvedCreationThreadId,
      };
      setResolvedThreadHandoff(activeResolvedHandoff);
    }
  } else if (
    activeResolvedHandoff !== null &&
    environmentId !== null &&
    threadIdRaw !== null &&
    (activeResolvedHandoff.environmentId !== environmentId ||
      (activeResolvedHandoff.fromThreadId !== threadIdRaw &&
        activeResolvedHandoff.toThreadId !== threadIdRaw))
  ) {
    activeResolvedHandoff = null;
    setResolvedThreadHandoff(null);
  }
  const redirectedCreationRef = useRef<string | null>(null);
  const syncResolvedThreadParams = useEffectEvent(
    (targetEnvironmentId: EnvironmentId, targetThreadId: ThreadId) => {
      navigation.setParams({
        environmentId: String(targetEnvironmentId),
        threadId: String(targetThreadId),
      });
    },
  );
  // oxlint-disable-next-line goat/react-effect-budget -- Updates the local-UUID route params in place with the host-assigned threadId after creation succeeds.
  useEffect(() => {
    if (resolvedCreationThreadId === null) {
      redirectedCreationRef.current = null;
      return;
    }
    if (
      selectedThreadRef === null ||
      routeName !== "Thread" ||
      props.inspectorPresentation !== undefined
    ) {
      return;
    }
    const transitionKey = `${selectedThreadRef.environmentId}:${selectedThreadRef.threadId}->${resolvedCreationThreadId}`;
    if (redirectedCreationRef.current === transitionKey) {
      return;
    }
    redirectedCreationRef.current = transitionKey;
    syncResolvedThreadParams(selectedThreadRef.environmentId, resolvedCreationThreadId);
  }, [props.inspectorPresentation, resolvedCreationThreadId, routeName, selectedThreadRef]);
  const routeConnectionState = routeEnvironmentRuntime?.connectionRefused
    ? "error"
    : (routeEnvironmentRuntime?.connectionState ?? "available");
  const routeThreadKey = routeThreadIdentity(environmentId, threadIdRaw);
  const selectedThreadKey =
    selectedThread === null
      ? null
      : scopedThreadKey(selectedThread.environmentId, selectedThread.id);
  const selectedThreadDetailMeta = useSelectedThreadDetailMeta();
  useThreadPromptLink(params, routeThreadKey);
  const detailError = selectedThreadDetailMeta.error;
  const [errorBeforeConnectedState, setErrorBeforeConnectedState] = useState(() => ({
    routeThreadKey,
    error: routeConnectionState === "connected" ? Option.none<string>() : detailError,
  }));
  const errorBeforeConnected =
    errorBeforeConnectedState.routeThreadKey === routeThreadKey
      ? errorBeforeConnectedState.error
      : routeConnectionState === "connected"
        ? Option.none<string>()
        : detailError;
  if (
    errorBeforeConnectedState.routeThreadKey !== routeThreadKey ||
    (routeConnectionState !== "connected" && errorBeforeConnectedState.error !== detailError)
  ) {
    setErrorBeforeConnectedState({
      routeThreadKey,
      error: routeConnectionState === "connected" ? Option.none<string>() : detailError,
    });
  }
  const withInspectorHeader = (content: ReactNode) => (
    <>
      {props.inspectorPresentation ? (
        <ThreadInspectorHeader
          title={selectedThread?.title ?? "Thread"}
          {...{ environmentId, threadId: threadIdRaw === null ? null : ThreadId.make(threadIdRaw) }}
          {...props.inspectorPresentation}
        />
      ) : null}
      {content}
    </>
  );

  if (environmentId === null || threadIdRaw === null) {
    return withInspectorHeader(
      <ThreadHydratingShell
        title={cachedHotThreadTitle}
        environmentId={environmentId}
        threadId={threadIdRaw}
      />,
    );
  }

  if (
    selectedThread !== null &&
    (selectedThreadKey === routeThreadKey ||
      (resolvedCreationThreadId !== null &&
        selectedThreadRef !== null &&
        selectedThreadKey ===
          scopedThreadKey(selectedThreadRef.environmentId, resolvedCreationThreadId)))
  ) {
    const resolvedFromThreadId =
      activeResolvedHandoff !== null &&
      activeResolvedHandoff.environmentId === selectedThread.environmentId &&
      activeResolvedHandoff.toThreadId === selectedThread.id
        ? activeResolvedHandoff.fromThreadId
        : null;
    return (
      <ThreadRouteContent
        {...props}
        shellLive={hasThreadShell && routeEnvironmentShellState.status === "live" && !routeEnvironmentShellState.hasError}
        selectedThreadDetailMeta={selectedThreadDetailMeta}
        resolvedFromThreadId={resolvedFromThreadId}
      />
    );
  }

  const stillHydrating = threadRouteIsHydrating({
    isLoadingConnections: !connectionsReady,
    environmentRegistered: routeEnvironmentRuntime !== null,
    localCacheRead:
      routeEnvironmentShellState.cacheRead && selectedThreadDetailMeta.cacheRead,
    connectionState: routeConnectionState,
    shellStatus: routeEnvironmentShellState.status,
    shellHasError: routeEnvironmentShellState.hasError,
    detailStatus: selectedThreadDetailMeta.status,
    detailHasError: threadDetailErrorIsCurrent({
      connectionState: routeConnectionState,
      error: detailError,
      errorBeforeConnected,
    }),
  });

  if (stillHydrating && !routeEnvironmentRuntime?.connectionRefused) {
    return withInspectorHeader(
      <ThreadHydratingShell
        title={cachedHotThreadTitle}
        environmentId={environmentId}
        threadId={threadIdRaw}
      />,
    );
  }

  if (
    routeName === "Thread" &&
    !routeEnvironmentRuntime?.connectionRefused &&
    !props.inspectorPresentation &&
    threadRouteOpensDraft({
      connectionState: routeConnectionState,
      detailStatus: selectedThreadDetailMeta.status,
      threadId: threadIdRaw,
    })
  ) {
    return <UnavailableThreadDraftRedirect environmentId={environmentId} />;
  }

  return withInspectorHeader(
    <ThreadUnavailableScreen
      reason={routeEnvironmentRuntime?.connectionRefused ? routeEnvironmentRuntime.connectionError : null}
      actionLabel={
        routeEnvironmentRuntime === null ? "Manage environments" : "Reconnect environment"
      }
      onAction={() => {
        if (routeEnvironmentRuntime !== null) {
          onReconnectEnvironment(environmentId);
          return;
        }
        openSettings(navigation, "SettingsEnvironments");
      }}
    />,
  );
}

// Isolated sibling child so useIsFocused() + useAppActive() inside useOpenThreadStatusAnnouncements
// never re-render ThreadRouteContent / ThreadDetailBody across AppState transitions.
function ThreadStatusAnnouncementsEffect(props: {
  readonly thread: Parameters<typeof useOpenThreadStatusAnnouncements>[0];
  readonly inspectorPresentation: Parameters<typeof useOpenThreadStatusAnnouncements>[1];
  readonly requests: Parameters<typeof useOpenThreadStatusAnnouncements>[2];
  readonly composer: Parameters<typeof useOpenThreadStatusAnnouncements>[3];
}) {
  useOpenThreadStatusAnnouncements(
    props.thread,
    props.inspectorPresentation,
    props.requests,
    props.composer,
  );
  return null;
}

function ThreadRouteContent(
  props: ThreadRouteScreenProps & {
    readonly shellLive: boolean;
    readonly selectedThreadDetailMeta: ReturnType<typeof useSelectedThreadDetailMeta>;
    readonly resolvedFromThreadId: ThreadId | null;
  },
) {
  const gt = useSafeGT();
  const { themeVariables } = useAppearancePreferences();
  const headerColor = themeVariables["--color-header"];
  const { fileInspector, layout, panes, showAuxiliaryPane, toggleAuxiliaryPane } =
    useAdaptiveWorkspaceLayout();
  const onReconnectEnvironment = useReconnectEnvironment();
  const {
    selectedThread,
    selectedThreadCreation,
    selectedThreadDetailRef,
    selectedThreadProject,
    selectedEnvironmentConnection,
  } = useThreadSelection();
  useRememberThreadProject(selectedThreadProject);
  const canOperateThread = useEnvironmentScope(
    selectedThread?.environmentId ?? null,
    AuthOrchestrationOperateScope,
  );
  const canReadTerminal = useEnvironmentScope(
    selectedThread?.environmentId ?? null,
    AuthTerminalReadScope,
  );
  const canOperateTerminal = useEnvironmentScope(
    selectedThread?.environmentId ?? null,
    AuthTerminalOperateScope,
  );
  const selectedThreadDetailMeta = props.selectedThreadDetailMeta;
  const selectedThreadDetail = useSelectedThreadProjection()?.projection ?? null;
  // A resolved creation can still have the local id in route.params. Publish
  // the resolved binding immediately so the draft editor survives the handoff.
  const auxiliaryReady = useDeferredValue(true, false);
  const auxiliaryQueriesEnabled = auxiliaryReady && shouldLoadThreadAuxiliaryQueries({
    hasDetail: selectedThreadDetailMeta.hasDetail,
    hasPendingCreation: selectedThreadCreation !== null,
  });
  const { selectedThreadCwd } = useSelectedThreadWorktree();
  const remoteThread = selectedThread !== null && isRemoteMachineThread(selectedThread);
  const remotePanels = useSyncExternalStore(
    subscribeRemotePanelCapability,
    () => remotePanelCapability(selectedThread?.environmentId ?? null),
    () => false,
  );
  const panelsAvailable = !remoteThread || (remotePanels && selectedThread.id?.startsWith("goat2-remote:"));
  const remoteManagementReason = remoteThread
    ? remotePanels
      ? gt("Manage this thread on {machine}.", {
          machine: selectedThread?.source.remoteMachine?.name ?? gt("the remote Mac"),
        })
      : gt("Files, Git and Terminal on {machine} require an update to GOAT 2 on the paired host.", {
          machine: selectedThread?.source.remoteMachine?.name ?? gt("the remote Mac"),
        })
    : null;
  const composer = useThreadComposerState();
  const gitState = useSelectedThreadGitState({ enabled: auxiliaryQueriesEnabled && panelsAvailable });
  const gitActions = useSelectedThreadGitActions({ enabled: auxiliaryQueriesEnabled && panelsAvailable });
  const requests = useSelectedThreadRequests();
  const interruptThreadTurn = useAtomCommand(threadEnvironment.interruptTurn, "thread interrupt");
  const resumeThreadQueue = useAtomCommand(threadEnvironment.resumeThreadQueue, {
    label: "resume queue",
    reportFailure: false,
  });
  const continueThreadRun = useAtomCommand(threadEnvironment.startTurn, {
    label: "continue thread",
    reportFailure: false,
  });
  const setThreadRuntimeMode = useAtomCommand(threadEnvironment.setRuntimeMode, {
    label: "set thread runtime mode",
    reportFailure: false,
  });
  const setThreadInteractionMode = useAtomCommand(threadEnvironment.setInteractionMode, {
    label: "set thread interaction mode",
    reportFailure: false,
  });
  const historyControls = useThreadHistoryControls(
    selectedThread,
    selectedThreadDetailMeta.history,
  );
  // A pull checks the thread's machine, then catches the conversation up.
  const pullRefresh = useThreadPullRefresh(
    selectedThread?.environmentId ?? null,
    selectedThread?.id ?? null,
  );
  const navigation = useNavigation();
  const selectDetail = useSelectWorkspaceDetail();
  const openPullRequest = useOpenPullRequest();
  const mergeBack = useAtomCommand(threadEnvironment.mergeBack, "merge thread back");
  const mergeBackTargetThreadId = resolveMergeBackTargetThreadId(selectedThreadDetail);
  const mergeBackRun =
    selectedThreadDetail === null ? null : resolveLatestMergeBackRun(selectedThreadDetail);
  const mergeBackBusyRef = useRef(false);
  const handleMergeBack = () => {
    if (
      !composer.cloudState.showLocalWorkspace ||
      mergeBackBusyRef.current ||
      !selectedThread ||
      mergeBackTargetThreadId === null ||
      mergeBackRun === null
    ) {
      return;
    }
    mergeBackBusyRef.current = true;
    const environmentId = selectedThread.environmentId;
    const sourceThreadId = selectedThread.id;
    const targetThreadId = mergeBackTargetThreadId;
    const runId = mergeBackRun.id;
    return Promise.resolve()
      .then(() =>
        mergeBack({
          environmentId,
          input: {
            sourceThreadId,
            targetThreadId,
            runId,
            creationSource: "mobile",
          },
        }),
      )
      .then((result) => {
        if (result._tag !== "Success") return;
        selectDetail({
          name: "Thread",
          params: { environmentId, threadId: targetThreadId },
        });
      })
      .finally(() => {
        mergeBackBusyRef.current = false;
      });
  };
  const params = props.route.params ?? {};
  const environmentIdRaw = firstRouteParam(params.environmentId);
  const environmentId = environmentIdRaw ? EnvironmentId.make(environmentIdRaw) : null;
  const threadId = firstRouteParam(params.threadId);
  const routeThreadIdentity =
    environmentIdRaw !== null && threadId !== null ? `${environmentIdRaw}:${threadId}` : null;
  const [inspectorSelection, setInspectorSelection] = useState<ThreadInspectorSelection | null>(
    () => (props.renderInspector ? { routeThreadIdentity, mode: "route" } : null),
  );
  const previewTarget = props.inspectorPresentation ? undefined : params.inspector;
  const inspectorMode = (() => {
    if (previewTarget) return "preview";
    if (inspectorSelection?.routeThreadIdentity === routeThreadIdentity) {
      if (inspectorSelection.mode === "git" && !composer.cloudState.showLocalWorkspace) {
        return null;
      }
      if (inspectorSelection.mode === "files" && selectedThreadCwd === null) {
        return null;
      }
      return inspectorSelection.mode;
    }
    return null;
  })();
  useEffect(() => {
    if (
      props.inspectorPresentation === undefined &&
      fileInspector.supported &&
      selectedThreadCwd === null &&
      inspectorMode === null &&
      panes.auxiliaryPaneVisible
    ) {
      toggleAuxiliaryPane();
    }
  }, [
    fileInspector.supported,
    inspectorMode,
    panes.auxiliaryPaneVisible,
    props.inspectorPresentation,
    selectedThreadCwd,
    toggleAuxiliaryPane,
  ]);

  useEffect(() => {
    // oxlint-disable-next-line react/set-state-in-effect -- Inspector selection follows route ownership but keeps an inspector the user opened.
    setInspectorSelection((current) => {
      if (props.renderInspector === undefined) {
        if (current === null || current.mode === "route") {
          return null;
        }
        return { ...current, routeThreadIdentity };
      }

      if (current === null || current.mode === "route") {
        return { routeThreadIdentity, mode: "route" };
      }

      return { ...current, routeThreadIdentity };
    });
  }, [props.renderInspector, routeThreadIdentity]);

  const revealPreview = useEffectEvent(() => showAuxiliaryPane("inspector"));
  useEffect(() => {
    if (previewTarget) revealPreview();
  }, [previewTarget]);
  const routeEnvironmentRuntime = useRemoteEnvironmentRuntime(environmentId);
  const routeConnectionState = routeEnvironmentRuntime?.connectionRefused
    ? "error"
    : (routeEnvironmentRuntime?.connectionState ?? "available");
  const routeConnectionError = routeEnvironmentRuntime?.connectionError ??
    (routeEnvironmentRuntime?.connectionRefused ? gt("Access denied") : null);
  const selectedThreadWithDraftSettings = selectedThread
    ? (composer.modelSelection === null ||
        composer.modelSelection === selectedThread.modelSelection) &&
      (composer.runtimeMode === null || composer.runtimeMode === selectedThread.runtimeMode) &&
      (composer.interactionMode === null ||
        composer.interactionMode === selectedThread.interactionMode)
      ? selectedThread
      : {
          ...selectedThread,
          modelSelection: composer.modelSelection ?? selectedThread.modelSelection,
          runtimeMode: composer.runtimeMode ?? selectedThread.runtimeMode,
          interactionMode: composer.interactionMode ?? selectedThread.interactionMode,
        }
    : null;

  const usesNativeHeaderGlass = NATIVE_LIQUID_GLASS_SUPPORTED;
  const headerSubtitle = [
    selectedThreadProject?.title ?? null,
    selectedThread?.source?.remoteMachine?.name ??
      selectedEnvironmentConnection?.environmentLabel ??
      null,
  ]
    .filter(Boolean)
    .join(" · ");
  const gitStatus = useEnvironmentQuery(
    auxiliaryQueriesEnabled && panelsAvailable && selectedThread !== null && selectedThreadCwd !== null
      ? vcsEnvironment.status({
          environmentId: selectedThread.environmentId,
          input: { cwd: selectedThreadCwd, ...(selectedThread.id?.startsWith("goat2-remote:") ? { threadId: selectedThread.id } : {}) },
        })
      : null,
  );
  const { sessions: knownTerminalSessions } = useKnownTerminalSessions({
    environmentId: auxiliaryQueriesEnabled ? (selectedThread?.environmentId ?? null) : null,
    threadId: auxiliaryQueriesEnabled ? (selectedThread?.id ?? null) : null,
  });
  const terminalMenuSessions = buildTerminalMenuSessions({
    knownSessions: knownTerminalSessions ?? [],
    workspaceRoot: selectedThreadProject?.workspaceRoot ?? null,
  });
  const closeThreadTerminals = useCloseThreadTerminals({
    environmentId: selectedThread?.environmentId ?? null,
    threadId: selectedThread?.id ?? null,
    sessions: terminalMenuSessions,
  });
  const sideChatHeader = useSideChatHeader({
    thread: selectedThread,
    canOperateThread,
    connected: routeConnectionState === "connected",
  });
  const selectedThreadDetailWorktreePath = selectedThreadDetail?.thread.worktreePath ?? null;
  const handleReconnectEnvironment = () => {
    if (!environmentId) {
      return;
    }
    onReconnectEnvironment(environmentId);
  };
  const handleRetryLoad = () => {
    if (!environmentId) {
      return;
    }
    if (routeConnectionState === "connected" && selectedThread) {
      appAtomRegistry.refresh(environmentThreads.stateAtom(environmentId, selectedThread.id));
      return;
    }
    onReconnectEnvironment(environmentId);
  };

  const gitActionProgressTarget = {
    environmentId: selectedThread?.environmentId ?? null,
    cwd: selectedThreadCwd,
  };
  const gitActionProgress = useGitActionProgress(gitActionProgressTarget);

  const handleOpenGitInspector = () => {
    if (!composer.cloudState.showLocalWorkspace) return;
    if (!fileInspector.supported) {
      if (selectedThread === null) {
        return;
      }
      navigation.navigate("GitOverview", {
        environmentId: String(selectedThread.environmentId),
        threadId: String(selectedThread.id),
      });
      return;
    }
    navigation.setParams({ inspector: undefined });
    setInspectorSelection({ routeThreadIdentity, mode: "git" });
    showAuxiliaryPane("inspector");
  };
  const handleOpenFilesInspector = () => {
    if (selectedThread === null || selectedThreadCwd === null) {
      return;
    }
    if (!fileInspector.supported) {
      navigation.navigate("ThreadFiles", {
        environmentId: String(selectedThread.environmentId),
        threadId: String(selectedThread.id),
      });
      return;
    }
    navigation.setParams({ inspector: undefined });
    setInspectorSelection({
      routeThreadIdentity,
      mode: props.renderInspector === undefined ? "files" : "route",
    });
    showAuxiliaryPane("inspector");
  };
  const handleToggleInspector = () => {
    if (inspectorMode === null) {
      handleOpenFilesInspector();
      return;
    }
    toggleAuxiliaryPane();
  };
  const handleSelectInspectorFile = (path: string) => {
    if (selectedThread === null) {
      return;
    }
    const params = {
      environmentId: String(selectedThread.environmentId),
      threadId: String(selectedThread.id),
      path: path.split("/").filter((segment) => segment.length > 0),
    };
    if (fileInspector.supported) {
      navigation.navigate("ThreadFile", params);
      return;
    }
    navigation.navigate("ThreadFile", params);
  };
  const safeAreaInsets = useSafeAreaInsets();
  const inspectorHeaderInset = Platform.OS === "ios" ? 0 : safeAreaInsets.top;
  const renderGitInspector = () => (
    <GitOverviewSheet
      headerInset={inspectorHeaderInset}
      presentation="inspector"
      route={{ params: { environmentId: environmentId!, threadId: threadId! } }}
    />
  );
  const renderFilesInspector = () =>
    selectedThread !== null && selectedThreadCwd !== null ? (
      <ThreadFileNavigatorPane
        cwd={selectedThreadCwd}
        threadId={selectedThread.id}
        environmentId={selectedThread.environmentId}
        headerInset={inspectorHeaderInset}
        projectName={selectedThreadProject?.title ?? "Files"}
        selectedPath={null}
        onSelectFile={handleSelectInspectorFile}
      />
    ) : null;
  const renderRouteInspector = () => props.renderInspector?.(inspectorHeaderInset);
  const renderPreviewInspector = () =>
    previewTarget && panes.auxiliaryPaneVisible ? (
      <ThreadInspectorPreview
        target={previewTarget}
        renderThread={(screen) => <ThreadRouteScreen {...screen} />}
        onClose={toggleAuxiliaryPane}
        onOpen={(inspector) => {
          if (
            inspector.type === "thread" &&
            inspector.environmentId === environmentId &&
            inspector.threadId === threadId
          ) {
            toggleAuxiliaryPane();
            return;
          }
          navigation.setParams({ inspector });
        }}
      />
    ) : null;
  const renderInspectorStack = () =>
    inspectorMode === null ? null : (
      <ThreadInspectorContentStack
        renderPreview={renderPreviewInspector}
        renderFiles={renderFilesInspector}
        renderGit={composer.cloudState.showLocalWorkspace ? renderGitInspector : undefined}
        mode={inspectorMode}
        resetKeys={[routeThreadIdentity, selectedThreadCwd]}
        renderRoute={props.renderInspector ? renderRouteInspector : undefined}
      />
    );
  const activeInspectorRenderer =
    props.inspectorPresentation || inspectorMode === null ? undefined : renderInspectorStack;
  useRegisterWorkspaceInspector(activeInspectorRenderer);

  const handleOpenConnectionEditor = () => {
    void navigation.navigate("Connections");
  };
  const handleStopThread = () => {
    if (
      !selectedThread ||
      !readEnvironmentScope(selectedThread.environmentId, AuthOrchestrationOperateScope) ||
      composer.interruptibleRunId === null
    ) {
      return;
    }
    return interruptThreadTurn({
      environmentId: selectedThread.environmentId,
      input: {
        threadId: selectedThread.id,
        runId: composer.interruptibleRunId,
      },
    });
  };

  const handleResumeQueue = async () => {
    if (!selectedThread) return;
    const result = await resumeThread({
      thread: selectedThread,
      resumableRunId: composer.resumableRunId,
      queueHeld: composer.queueHeld,
      runtimeMode: composer.runtimeMode ?? selectedThread.runtimeMode,
      interactionMode: composer.interactionMode ?? selectedThread.interactionMode,
      modelSelection: composer.modelSelection,
      messageId: MessageId.make(uuidv4()),
      createdAt: new Date().toISOString(),
      setRuntimeMode: setThreadRuntimeMode,
      setInteractionMode: setThreadInteractionMode,
      startTurn: continueThreadRun,
      resumeQueue: resumeThreadQueue,
    });
    if (result._tag === "Failure" && !isAtomCommandInterrupted(result)) {
      const error = squashAtomCommandFailure(result);
      Dialog.alert(
        "Could not resume thread",
        error instanceof Error ? error.message : "Try again.",
      );
    }
  };

  const handleOpenTerminal = (nextTerminalId?: string | null) => {
    terminalDebugLog("terminal-menu:open-existing", {
      terminalId: nextTerminalId ?? null,
      hasThread: Boolean(selectedThread),
      hasWorkspaceRoot: Boolean(selectedThreadProject?.workspaceRoot),
    });

    if (
      !selectedThread ||
      !selectedThreadProject?.workspaceRoot ||
      (!readEnvironmentScope(selectedThread.environmentId, AuthTerminalReadScope) &&
        !readEnvironmentScope(selectedThread.environmentId, AuthTerminalOperateScope))
    ) {
      return;
    }

    void navigation.navigate("ThreadTerminal", {
      environmentId: String(selectedThread.environmentId),
      threadId: String(selectedThread.id),
      ...(nextTerminalId ? { terminalId: nextTerminalId } : {}),
    });
  };

  const handleOpenNewTerminal = () => {
    terminalDebugLog("terminal-menu:open-new", {
      hasThread: Boolean(selectedThread),
      hasWorkspaceRoot: Boolean(selectedThreadProject?.workspaceRoot),
      listedTerminalIds: terminalMenuSessions.map((session) => session.terminalId),
    });

    if (
      !selectedThread ||
      !selectedThreadProject?.workspaceRoot ||
      !readEnvironmentScope(selectedThread.environmentId, AuthTerminalOperateScope)
    ) {
      return;
    }

    const nextId = nextOpenTerminalId({
      listedTerminalIds: terminalMenuSessions.map((session) => session.terminalId),
      ...(knownTerminalSessions === null ||
      !readEnvironmentScope(selectedThread.environmentId, AuthTerminalReadScope)
        ? { uniqueSuffix: uuidv4() }
        : {}),
    });
    void navigation.navigate("ThreadTerminal", {
      environmentId: String(selectedThread.environmentId),
      threadId: String(selectedThread.id),
      terminalId: nextId,
    });
  };

  const handleRunProjectScript = async (script: ProjectScript) => {
    terminalDebugLog("project-script:press", {
      scriptId: script.id,
      command: script.command,
      hasThread: Boolean(selectedThread),
      hasWorkspaceRoot: Boolean(selectedThreadProject?.workspaceRoot),
    });

    if (
      !selectedThread ||
      !selectedThreadProject?.workspaceRoot ||
      !readEnvironmentScope(selectedThread.environmentId, AuthTerminalOperateScope)
    ) {
      terminalDebugLog("project-script:abort", {
        scriptId: script.id,
        reason: "no-thread-workspace-or-terminal-access",
      });
      return;
    }

    const targetTerminalId = resolveProjectScriptTerminalId({
      existingTerminalIds: terminalMenuSessions.map((session) => session.terminalId),
      ...(knownTerminalSessions === null ||
      !readEnvironmentScope(selectedThread.environmentId, AuthTerminalReadScope)
        ? { uniqueSuffix: uuidv4() }
        : {}),
      hasRunningTerminal: terminalMenuSessions.some(
        (session) => session.status === "running" || session.status === "starting",
      ),
    });
    const preferredWorktreePath = resolvePreferredThreadWorktreePath({
      threadShellWorktreePath: selectedThread.worktreePath ?? null,
      threadDetailWorktreePath: selectedThreadDetailWorktreePath,
    });
    const cwd = projectScriptCwd({
      project: { cwd: selectedThreadProject.workspaceRoot },
      worktreePath: preferredWorktreePath,
    });
    const env = projectScriptRuntimeEnv({
      project: { cwd: selectedThreadProject.workspaceRoot },
      worktreePath: preferredWorktreePath,
    });
    stagePendingTerminalLaunch({
      target: {
        environmentId: selectedThread.environmentId,
        threadId: selectedThread.id,
        terminalId: targetTerminalId,
      },
      launch: {
        cwd,
        worktreePath: preferredWorktreePath,
        env,
        initialInput: projectScriptTerminalInput(script.command),
        stopOnSettle: script.stopOnSettle ?? false,
      },
    });
    terminalDebugLog("project-script:staged", {
      scriptId: script.id,
      terminalId: targetTerminalId,
      cwd,
      worktreePath: preferredWorktreePath,
    });

    void navigation.navigate("ThreadTerminal", {
      environmentId: String(selectedThread.environmentId),
      threadId: String(selectedThread.id),
      terminalId: targetTerminalId,
    });
  };
  const gitPullSupported = useGitPullCapability(environmentIdRaw ?? "");
  const projectScripts =
    selectedThreadProject && !remoteThread
      ? resolveProjectScripts(
          routeEnvironmentRuntime?.serverConfig?.settings ?? DEFAULT_SERVER_SETTINGS,
          selectedThreadProject,
        )
      : [];
  const threadGitControlProps = {
    gitPullSupported,
    environmentId: environmentIdRaw ?? "",
    threadId: threadId ?? "",
    auxiliaryPaneControl:
      !layout.usesSplitView && fileInspector.supported && selectedThreadCwd !== null
        ? {
            accessibilityLabel: "Toggle inspector",
            onPress: handleToggleInspector,
          }
        : undefined,
    onOpenFilesInspector:
      panelsAvailable && fileInspector.supported && selectedThreadCwd !== null ? handleOpenFilesInspector : undefined,
    onOpenGitInspector: panelsAvailable && fileInspector.supported ? handleOpenGitInspector : undefined,
    onMergeBack:
      !remoteThread && mergeBackTargetThreadId !== null && mergeBackRun !== null
        ? () => void handleMergeBack()
        : undefined,
    currentBranch: selectedThread?.branch ?? null,
    gitStatus: gitStatus.data,
    gitOperationLabel: gitState.gitOperationLabel,
    canOpenTerminal:
      panelsAvailable &&
      Boolean(selectedThreadProject?.workspaceRoot) &&
      (canReadTerminal || canOperateTerminal),
    canOperateTerminal,
    canOpenFiles: panelsAvailable && Boolean(selectedThreadProject?.workspaceRoot),
    projectScripts,
    terminalSessions: terminalMenuSessions,
    showDirectFileControl: layout.usesSplitView,
    onOpenTerminal: handleOpenTerminal,
    onOpenNewTerminal: handleOpenNewTerminal,
    onCloseTerminals: closeThreadTerminals,
    onRunProjectScript: handleRunProjectScript,
    // Phones: the header's [>_] opens the thread's terminal screen in one tap (scripts move to the thread's [...] menu).
    ...(usesOneTapTerminalButton(Platform)
      ? {
          terminalButton: {
            liveCount: terminalMenuSessions.filter(
              (session) => session.status === "running" || session.status === "starting",
            ).length,
            onPress: () => handleOpenTerminal(null),
          },
        }
      : {}),
    onPull: gitActions.onPullSelectedThreadBranch,
    onRunAction: gitActions.onRunSelectedThreadGitAction,
  };
  const handleEditFailedCreation = async () => {
    const creation = selectedThreadCreation?.message;
    if (!creation?.creation || routeThreadIdentity === null) {
      return;
    }
    // Open recovery by draft id or the sheet creates an empty draft and strands restored content.
    try {
      await recoverFailedThreadDraft(creation);
    } catch (error) {
      Dialog.alert(
        "Could not restore draft",
        error instanceof Error ? error.message : String(error),
      );
      return;
    }
    clearPendingThreadCreationOutcome(routeThreadIdentity);
    navigation.dispatch(
      StackActions.replace("Thread", {
        draft: {
          draftId: restoredNewTaskDraftKey(creation.messageId),
          environmentId: String(creation.environmentId),
          projectId: String(creation.creation.projectId),
          ...(selectedThreadProject ? { title: selectedThreadProject.title } : {}),
        },
      }),
    );
  };
  const setupTurnStartedAt = composer.selectedThreadActivityRun?.startedAt ?? null;
  const { snapshot: worktreeSetupSnapshot, visible: worktreeSetup } = useWorktreeSetup({
    environmentId: selectedThread?.environmentId ?? null,
    threadId: selectedThread?.id ?? null,
    preparing:
      composer.selectedThreadActivityRun?.status === "preparing" ||
      selectedThread?.runtime?.status === "preparing" ||
      selectedThread?.worktreePath != null ||
      (selectedThreadCreation?.message.creation?.workspaceMode === "worktree" &&
        selectedThreadCreation.outcome == null),
    runs: selectedThreadDetail?.runs ?? [],
    followUpSent:
      composer.selectedThreadFeed.filter(
        (entry) => entry.type === "message" && entry.message.role === "user",
      ).length +
        composer.selectedThreadQueueCount >
      1,
  });
  const awaitingBootstrapTurn =
    worktreeSetup !== null
      ? worktreeSetup.phase === "running" && !worktreeSetupAgentStarted(worktreeSetup)
      : (selectedThreadDetail?.runs.some((run) => run.status === "preparing") ?? false);
  const cancelWorktreeSetup = useAtomCommand(vcsEnvironment.cancelWorktreeSetup);
  const handleCancelWorktreeSetup = () => {
    if (!selectedThread) return;
    void cancelWorktreeSetup({
      environmentId: selectedThread.environmentId,
      input: { threadId: selectedThread.id },
    });
  };
  const startLocalThread = useAtomCommand(threadEnvironment.startTurn, "work locally");
  const retryCloudRunCommand = useAtomCommand(threadEnvironment.startTurn, "retry the cloud run");
  const retryingCloudRun = useRef(false);
  const cloudRetry = composer.cloudRun?.retry ?? null;
  // Operate scope here; the run's own provider must be usable and accept a follow-up.
  const handleRetryCloudRun =
    selectedThread && cloudRetry && canOperateThread && composer.cloudRunRetryAllowed
      ? async () => {
          if (retryingCloudRun.current) return;
          retryingCloudRun.current = true;
          const metadata = makeTurnCommandMetadata();
          await retryCloudRunCommand({
            environmentId: selectedThread.environmentId,
            input: {
              commandId: CommandId.make(metadata.commandId),
              creationSource: "mobile",
              threadId: selectedThread.id,
              message: {
                messageId: MessageId.make(metadata.messageId),
                role: "user",
                text: cloudRetry.text,
                attachments: cloudRetry.attachments,
              },
              modelSelection: cloudRetry.modelSelection,
              runtimeMode: selectedThread.runtimeMode,
              interactionMode: selectedThread.interactionMode,
              dispatchMode: "start",
            },
          }).finally(() => {
            retryingCloudRun.current = false;
          });
        }
      : null;
  const localResendBusy = useRef(false);
  const setupMessage = selectedThreadDetail?.messages.find((message) => message.role === "user");
  const handleWorkLocally = async () => {
    if (!selectedThread || !selectedThreadProject || !setupMessage || localResendBusy.current)
      return;
    localResendBusy.current = true;
    const result = await cancelWorktreeSetup({
      environmentId: selectedThread.environmentId,
      input: { threadId: selectedThread.id },
    });
    if (result._tag !== "Success" || !result.value.cancelled) {
      localResendBusy.current = false;
      return;
    }
    // V2 accepts launch before setup; cancellation cannot reject that delivery, so reuse server-owned prompt and uploads.
    const metadata = makeTurnCommandMetadata();
    const launched = await startLocalThread({
      environmentId: selectedThread.environmentId,
      input: buildProjectThreadStartTurnInput({
        ...metadata,
        projectId: selectedThread.projectId,
        projectCwd: selectedThreadProject.workspaceRoot,
        text: setupMessage.text,
        titleText: selectedThread.title,
        ...(setupMessage.context ? { context: setupMessage.context } : {}),
        uploadedAttachments: setupMessage.attachments,
        modelSelection: selectedThread.modelSelection,
        runtimeMode: selectedThread.runtimeMode,
        interactionMode: selectedThread.interactionMode,
        workspaceMode: "local",
        branch: null,
        worktreePath: null,
        startFromOrigin: false,
        worktreeBranchName: "",
      }),
    });
    localResendBusy.current = false;
    if (launched._tag !== "Success") return;
    const createdThreadId =
      "threadId" in launched.value && launched.value.threadId
        ? launched.value.threadId
        : metadata.threadId;
    navigation.dispatch(
      StackActions.replace("Thread", {
        environmentId: String(selectedThread.environmentId),
        threadId: String(createdThreadId),
      }),
    );
  };
  const creationState = ((): ThreadDetailScreenProps["creationState"] => {
    if (selectedThreadCreation === null) {
      return awaitingBootstrapTurn
        ? { kind: "preparing", preparingWorktree: true, serverOwned: true }
        : null;
    }
    if (selectedThreadCreation.outcome?.kind === "failed") {
      return {
        kind: "failed",
        reason: selectedThreadCreation.outcome.reason,
        onEditTask: handleEditFailedCreation,
      };
    }
    return {
      kind: "preparing",
      preparingWorktree: selectedThreadCreation.message.creation?.workspaceMode === "worktree",
      serverOwned: false,
    };
  })();
  // Queued creation displays its prompt before server creation; temporary not-found is expected.
  const contentPresentation =
    creationState !== null
      ? THREAD_CONTENT_READY
      : projectThreadContentPresentation({
          hasDetail: selectedThreadDetailMeta.hasDetail,
          detailError: Option.getOrNull(selectedThreadDetailMeta.error),
          detailDeleted: selectedThreadDetailMeta.status === "deleted",
          connectionState: routeConnectionState,
        });
  const connectionRetrying =
    routeConnectionState === "connecting" || routeConnectionState === "reconnecting";
  const retryConnectionError = useDelayedStatus(
    `${environmentId}:${connectionRetrying && routeConnectionError !== null}`,
    connectionRetrying ? routeConnectionError : null,
    RECONNECT_ERROR_DELAY_MS,
  );
  const retryLabel = connectionRetryLabel({
    connectionError: retryConnectionError,
    connectionState: routeConnectionState,
  });
  const threadSyncLabel = useDelayedStatus(
    selectedThread === null ? "" : scopedThreadKey(selectedThread.environmentId, selectedThread.id),
    retryLabel ??
      (creationState === null
        ? threadSyncStatusLabel(selectedThreadDetailMeta.status, contentPresentation.kind)
        : null),
  );
  const inspectorHeader = props.inspectorPresentation ? (
    <ThreadInspectorHeader
      title={sideChatHeader.title ?? selectedThread?.title ?? "Thread"}
      subtitle={threadSyncLabel ?? sideChatHeader.subtitle ?? undefined}
      environmentId={environmentId}
      threadId={selectedThread?.id ?? null}
      {...props.inspectorPresentation}
    />
  ) : null;
  if (!environmentId || !threadId || !selectedThread)
    return (
      <>
        {inspectorHeader}
        <ThreadHydratingShell
          title={selectedThread?.title}
          environmentId={environmentId}
          threadId={threadId}
        />
      </>
    );
  const serverConfig = routeEnvironmentRuntime?.serverConfig ?? null;

  return (
    <>
      {inspectorHeader}
      {activeInspectorRenderer ? <InspectorPaneRoleActivation /> : null}
      <GitActionProgressOverlay
        progress={gitActionProgress}
        onDismiss={dismissGitActionResult}
        onOpenPullRequest={openPullRequest}
      />
      <ThreadScreenBinding
        header={
          props.inspectorPresentation ? null : (
            <ThreadHeader
              title={sideChatHeader.title ?? selectedThread.title}
              subtitle={
                threadSyncLabel ?? remoteManagementReason ?? sideChatHeader.subtitle ?? headerSubtitle
              }
              sideChatActions={sideChatHeader.actions}
              headerColor={headerColor}
              usesNativeHeaderGlass={usesNativeHeaderGlass}
              localWorkspaceAvailable={panelsAvailable && (remoteThread || composer.cloudState.showLocalWorkspace)}
              remoteManagementReason={remoteManagementReason}
              gitControls={threadGitControlProps}
              hasThreadCwd={panelsAvailable && selectedThreadCwd !== null}
              hasWorkspaceRoot={Boolean(selectedThreadProject?.workspaceRoot)}
              fileInspectorSupported={panelsAvailable && fileInspector.supported}
              inspectorMode={inspectorMode}
              onToggleInspector={handleToggleInspector}
              onOpenGitInspector={handleOpenGitInspector}
              onOpenFilesInspector={handleOpenFilesInspector}
              onReturnToThread={props.onReturnToThread}
            />
          )
        }
        canOperateThread={canOperateThread}
        selectedThread={selectedThreadWithDraftSettings ?? selectedThread}
        resolvedFromThreadId={props.resolvedFromThreadId}
        selectedThreadDetailRef={selectedThreadDetailRef}
        contentPresentation={contentPresentation}
        screenTone={connectionTone(routeConnectionState)}
        connectionError={routeConnectionError}
        connectionRefused={routeEnvironmentRuntime?.connectionRefused === true}
        environmentLabel={selectedEnvironmentConnection?.environmentLabel ?? null}
        feedbackSubmissions={composer.feedbackSubmissions}
        onDismissFeedback={composer.dismissFeedback}
        cloudState={composer.cloudState}
        cloudRun={composer.cloudRun}
        onRetryCloudRun={handleRetryCloudRun}
        selectedThreadFeed={composer.selectedThreadFeed}
        pendingHandoff={composer.pendingHandoff}
        activityRun={composer.selectedThreadActivityRun}
        activeWorkStartedAt={
          creationState?.kind === "preparing" ||
          (worktreeSetup !== null && setupTurnStartedAt === null)
            ? null
            : composer.activeWorkStartedAt
        }
        isCompacting={composer.isCompacting}
        compactBeforeSend={composer.compactBeforeSend}
        runlessWorkActive={composer.runlessWorkActive}
        extensionStatuses={composer.extensionStatuses}
        providerSubagentStatus={composer.providerSubagentStatus}
        creationState={creationState}
        worktreeSetupDetails={
          worktreeSetupSnapshot
            ? {
                snapshot: worktreeSetupSnapshot,
                turnStarted: setupTurnStartedAt !== null,
                onCancel: handleCancelWorktreeSetup,
                onWorkLocally: setupMessage && selectedThreadProject ? handleWorkLocally : null,
              }
            : null
        }
        worktreeSetup={
          worktreeSetup
            ? {
                snapshot: worktreeSetup,
                turnStarted: setupTurnStartedAt !== null,
                onCancel: handleCancelWorktreeSetup,
                onWorkLocally: setupMessage && selectedThreadProject ? handleWorkLocally : null,
              }
            : null
        }
        activePendingApproval={requests.activePendingApproval}
        activePendingApprovals={requests.activePendingApprovals}
        approvalIndex={requests.approvalIndex}
        approvalCount={requests.approvalCount}
        onSelectPrevApproval={requests.onSelectPrevApproval}
        onSelectNextApproval={requests.onSelectNextApproval}
        respondingApprovalId={requests.respondingApprovalId}
        activePendingUserInput={requests.activePendingUserInput}
        activePendingUserInputs={requests.activePendingUserInputs}
        userInputIndex={requests.userInputIndex}
        userInputCount={requests.userInputCount}
        onSelectPrevUserInput={requests.onSelectPrevUserInput}
        onSelectNextUserInput={requests.onSelectNextUserInput}
        activePendingUserInputDrafts={requests.activePendingUserInputDrafts}
        activePendingUserInputAnswers={requests.activePendingUserInputAnswers}
        respondingUserInputId={requests.respondingUserInputId}
        connectionStateLabel={routeConnectionState}
        persistenceLocked={!props.shellLive || composer.hasDraftModelSelection || composer.selectedThreadDetailBehindShell}
        threadCatchingUp={
          routeConnectionState !== "connected" || selectedThreadDetailMeta.status !== "live"
        }
        historyControls={historyControls}
        pullRefresh={pullRefresh}
        activeThreadBusy={composer.activeThreadBusy}
        canStopThread={awaitingBootstrapTurn || composer.canStopTurn}
        queuedRunEdit={composer.queuedRunEdit}
        composerDraftKey={composer.composerDraftKey}
        followUpBehavior={composer.followUpBehavior}
        canSteerActiveTurn={composer.canSteerActiveTurn}
        isSavingQueuedEdit={composer.isSavingQueuedEdit}
        onCancelQueuedRunEdit={composer.cancelQueuedRunEdit}
        onRemoveQueuedEditAttachment={composer.onRemoveQueuedEditAttachment}
        environmentId={selectedThread.environmentId}
        projectWorkspaceRoot={selectedThreadProject?.workspaceRoot ?? null}
        threadCwd={selectedThreadCwd}
        selectedThreadQueueCount={composer.selectedThreadQueueCount}
        queuedMessages={
          selectedThreadCreation && selectedThreadCreation.outcome?.kind !== "delivered"
            ? [selectedThreadCreation.message, ...composer.selectedThreadQueuedMessages]
            : composer.selectedThreadQueuedMessages
        }
        dispatchingMessageId={composer.dispatchingQueuedMessageId}
        layoutVariant={layout.variant}
        usesAutomaticContentInsets={Platform.OS === "ios"}
        onOpenConnectionEditor={handleOpenConnectionEditor}
        onChangeDraftMessage={composer.onChangeDraftMessage}
        onPickDraftMedia={composer.onPickDraftMedia}
        onPickDraftFiles={composer.onPickDraftFiles}
        onCaptureDraftPhoto={composer.onCaptureDraftPhoto}
        onNativePasteImages={composer.onNativePasteImages}
        onNativePasteText={composer.onNativePasteText}
        onRemoveDraftImage={composer.onRemoveDraftImage}
        serverConfig={serverConfig}
        onStopThread={awaitingBootstrapTurn ? handleCancelWorktreeSetup : handleStopThread}
        onResumeQueue={!remoteThread && composer.canResume ? handleResumeQueue : null}
        onSendMessage={composer.onSendMessage}
        onReconnectEnvironment={handleReconnectEnvironment}
        onRetryLoad={handleRetryLoad}
        canSwitchThreadProvider={composer.canSwitchThreadProvider}
        onUpdateThreadModelSelection={composer.onUpdateModelSelection}
        onUpdateThreadRuntimeMode={composer.onUpdateRuntimeMode}
        onUpdateThreadInteractionMode={composer.onUpdateInteractionMode}
        onRespondToApproval={requests.onRespondToApproval}
        onSelectUserInputOption={requests.onSelectUserInputOption}
        onChangeUserInputCustomAnswer={requests.onChangeUserInputCustomAnswer}
        onSubmitUserInput={requests.onSubmitUserInput}
        onDismissUserInput={requests.onDismissUserInput}
      />
      <ThreadStatusAnnouncementsEffect
        thread={selectedThread}
        inspectorPresentation={props.inspectorPresentation}
        requests={requests}
        composer={composer}
      />
    </>
  );
}
