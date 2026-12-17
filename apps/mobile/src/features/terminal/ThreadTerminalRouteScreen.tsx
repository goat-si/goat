import { useRetryEnvironment } from "../connection/useRetryEnvironment";
import {
  firstRouteParam,
  inferHostPlatform,
  pickRunningTerminalSessionForBootstrap,
} from "./terminalRouteHelpers";
import {
  readLiveTerminalSessions,
  TerminalClipboardReadError,
  useTerminalAccess,
} from "./terminalRouteSession";
import * as Dialog from "../../components/ui/Dialog";
import {
  AuthTerminalReadScope,
  AuthTerminalOperateScope,
  DEFAULT_TERMINAL_ID,
  EnvironmentId,
  ThreadId,
} from "@goat2/contracts";
import { TerminalHeader } from "./TerminalHeader";
import { confirmTerminalClose } from "./terminalClose";
import { useNativeColumnLayoutMetrics } from "../../native/native-layout-metrics";
import { StackActions, useNavigation, type StaticScreenProps } from "@react-navigation/native";
import { useAtomMount } from "@effect/atom-react";
import { useEffect, useMemo, useRef, useState, useSyncExternalStore } from "react";
import { Platform, View } from "react-native";
import { useSafeAreaInsets } from "react-native-safe-area-context";
import { TerminalContextSheet } from "./TerminalContextSheet";
import { TerminalComposeSheet } from "./TerminalComposeSheet";
import {
  buildTerminalToolbarActions,
  TerminalBottomControls,
  TerminalViewportStatusPills,
  type TerminalToolbarAction,
} from "./TerminalOverlayControls";
import { hasNativeTerminalSurface, supportsNativeTerminalOutput } from "./nativeTerminalModule";
import * as Clipboard from "expo-clipboard";
import { AsyncResult } from "effect/reactivity";
import { KeyboardController, useKeyboardState } from "react-native-keyboard-controller";

import { EmptyState } from "../../components/ui/EmptyState";
import { PerceivedLatencySkeleton } from "../../components/motion/PerceivedLatencySkeleton";
import { ScreenContent } from "../../components/ui/ScreenContent";
import { useEnvironmentPresentation } from "../../state/presentation";
import { terminalEnvironment } from "../../state/terminal";
import { readEnvironmentScope } from "../../state/session";
import { useAtomCommand } from "../../state/use-atom-command";
import { uuidv4 } from "../../lib/uuid";
import { useServerConfigs } from "../../state/entities";
import { useConnectionsReady } from "../../state/workspace";
import { stepTerminalFontSize } from "../../lib/appearancePreferences";
import { useAppearancePreferences } from "../settings/appearance/AppearancePreferencesProvider";
import {
  useAttachedTerminalSession,
  useKnownTerminalSessions,
  useTerminalWakeReconnect,
} from "../../state/use-terminal-session";
import { useThreadSelection } from "../../state/use-thread-selection";
import { useSelectedThreadProjection } from "../../state/use-thread-detail";
import { EnvironmentConnectionNotice } from "../connection/EnvironmentConnectionNotice";
import { TerminalSurface, type TerminalSurfaceHandle } from "./NativeTerminalSurface";
import { getMobileTerminalTheme } from "./terminalTheme";
import { terminalDebugLog } from "./terminalDebugLog";
import { useTerminalExitNavigation } from "./useTerminalExitNavigation";
import {
  useInitialTerminalLaunchLocation,
  takePendingTerminalLaunch,
  terminalLaunchAttachOptions,
  type PendingTerminalLaunch,
} from "./terminalLaunchContext";
import {
  buildTerminalMenuSessions,
  nextOpenTerminalId,
  previousLiveTerminalId,
  resolveTerminalSessionLabel,
  type TerminalMenuSession,
} from "./terminalMenu";
import {
  chunkTerminalWrite,
  hostPlatformFromOs,
  resolveModifiedTerminalInput,
  type PendingModifier,
} from "./terminalInput";
import { createTerminalPasteSession } from "./terminalPaste";
import {
  cacheTerminalGridSize,
  getCachedTerminalGridSize,
  shouldShowFitTerminalPill,
  type TerminalGridSize,
} from "./terminalUiState";
import { getKeyboardShowEpoch, subscribeKeyboardShowing } from "./terminalKeyboardShowing";
import { useSafeGT } from "../../i18n/safeGT";

const DEFAULT_TERMINAL_COLS = 80;
const DEFAULT_TERMINAL_ROWS = 24;
const TERMINAL_ACCESSORY_HEIGHT = Platform.OS === "android" ? 57 : 53;
const SHOWCASE_ENABLED = process.env.EXPO_PUBLIC_SHOWCASE === "1";

type ThreadTerminalRouteScreenProps = StaticScreenProps<{
  readonly environmentId: string;
  readonly threadId: string;
  readonly terminalId?: string;
}>;

type ThreadSelection = ReturnType<typeof useThreadSelection>;

export function ThreadTerminalRouteScreen(props: ThreadTerminalRouteScreenProps) {
  const gt = useSafeGT();
  const connectionsReady = useConnectionsReady();
  const params = props.route.params;
  const selection = useThreadSelection();
  const { selectedThread } = selection;
  const routeEnvironmentIdRaw = firstRouteParam(params.environmentId);
  const routeEnvironmentId = routeEnvironmentIdRaw
    ? EnvironmentId.make(routeEnvironmentIdRaw)
    : null;
  const access = useTerminalAccess(routeEnvironmentId);
  const knownSessions = useKnownTerminalSessions({
    environmentId: selectedThread?.environmentId ?? null,
    threadId: selectedThread?.id ?? null,
  });
  const requestedTerminalId = firstRouteParam(params.terminalId);
  // A route without a terminal shows the thread's running one. The choice is
  // made once, from the first session list that has one, so the terminal shown
  // does not change under the user as sessions come and go.
  const [bootstrapTerminalId, setBootstrapTerminalId] = useState<string | null>(null);
  const runningSession = knownSessions.sessions
    ? (pickRunningTerminalSessionForBootstrap(knownSessions.sessions) ??
      (access.canOperate ? null : (knownSessions.sessions[0] ?? null)))
    : null;
  if (
    requestedTerminalId === null &&
    bootstrapTerminalId === null &&
    runningSession !== null &&
    runningSession.target.terminalId !== DEFAULT_TERMINAL_ID
  ) {
    setBootstrapTerminalId(runningSession.target.terminalId);
  }
  const explicitTerminalId = requestedTerminalId ?? bootstrapTerminalId;
  const terminalId = explicitTerminalId ?? DEFAULT_TERMINAL_ID;

  if (!selectedThread) {
    if (!connectionsReady) {
      return (
        <View className="flex-1 justify-center bg-screen px-2">
          <PerceivedLatencySkeleton variant="terminal" label={gt("Opening terminal…")} />
        </View>
      );
    }

    return (
      <View className="flex-1 bg-screen">
        <EmptyState
          title={gt("Thread unavailable")}
          detail={gt("This terminal route needs an active thread and workspace.")}
        />
      </View>
    );
  }

  return (
    <ThreadTerminal
      key={`${selectedThread.environmentId}:${selectedThread.id}:${terminalId}`}
      params={params}
      routeEnvironmentId={routeEnvironmentId}
      selection={selection}
      thread={selectedThread}
      terminalId={terminalId}
      hasExplicitTerminalId={explicitTerminalId !== null}
      access={access}
      knownSessions={knownSessions}
    />
  );
}

function ThreadTerminal(props: {
  readonly params: ThreadTerminalRouteScreenProps["route"]["params"];
  readonly routeEnvironmentId: EnvironmentId | null;
  readonly selection: ThreadSelection;
  readonly thread: NonNullable<ThreadSelection["selectedThread"]>;
  readonly terminalId: string;
  readonly hasExplicitTerminalId: boolean;
  readonly access: ReturnType<typeof useTerminalAccess>;
  readonly knownSessions: ReturnType<typeof useKnownTerminalSessions>;
}) {
  const gt = useSafeGT();
  const { params, routeEnvironmentId, thread: selectedThread, terminalId } = props;
  const { selectedThreadProject, selectedEnvironmentConnection } = props.selection;
  const {
    session: terminalSession,
    isAuthenticated,
    canOperate: canOperateTerminal,
    canRead: canReadTerminal,
  } = props.access;
  const {
    sessions: knownSessions,
    isPending: sessionsPending,
    error: sessionsError,
  } = props.knownSessions;
  const insets = useSafeAreaInsets();
  const nativeColumnMetrics = useNativeColumnLayoutMetrics();
  const navigation = useNavigation();
  const writeTerminal = useAtomCommand(terminalEnvironment.write, "terminal write");
  const resizeTerminal = useAtomCommand(terminalEnvironment.resize, "terminal fit");
  const clearTerminal = useAtomCommand(terminalEnvironment.clear, "terminal clear");
  const closeTerminal = useAtomCommand(terminalEnvironment.close, "terminal close");
  const retryEnvironment = useRetryEnvironment();
  const selectedThreadDetail = useSelectedThreadProjection();
  const selectedThreadDetailWorktreePath =
    selectedThreadDetail?.projection.thread.worktreePath ?? null;
  const routeThreadIdRaw = firstRouteParam(params.threadId);
  const routeThreadId = routeThreadIdRaw ? ThreadId.make(routeThreadIdRaw) : null;
  const environment = useEnvironmentPresentation(routeEnvironmentId);
  const isEnvironmentReady = environment.presentation?.connection.phase === "connected";
  // Any new positive value triggers capture, even on remount. Pass one only while pending and keep increasing it.
  const captureSequenceRef = useRef(0);
  const [captureRequest, setCaptureRequest] = useState(0);
  const [capturedOutput, setCapturedOutput] = useState<string | null>(null);
  const requestCapture = () => {
    captureSequenceRef.current += 1;
    setCaptureRequest(captureSequenceRef.current);
  };
  const {
    isReady: hasResolvedFontPreference,
    appearance,
    themeAppearance: appearanceScheme,
    themeId,
    setTerminalFontSize,
    themeVariables,
  } = useAppearancePreferences();
  const fontSize = appearance.terminalFontSize;
  const terminalKey = `${selectedThread.environmentId}:${selectedThread.id}:${terminalId}`;
  const activeKnownSession = useMemo(
    () => knownSessions?.find((session) => session.target.terminalId === terminalId) ?? null,
    [knownSessions, terminalId],
  );
  const hasTerminalTarget = props.hasExplicitTerminalId || activeKnownSession !== null;
  const [pendingLaunch] = useState<PendingTerminalLaunch | null>(() =>
    takePendingTerminalLaunch({
      environmentId: selectedThread.environmentId,
      threadId: selectedThread.id,
      terminalId,
    }),
  );
  const [initialAttachGridSize] = useState(
    () =>
      (routeEnvironmentId && routeThreadId
        ? getCachedTerminalGridSize({
            environmentId: routeEnvironmentId,
            threadId: routeThreadId,
            terminalId,
          })
        : null) ?? { cols: DEFAULT_TERMINAL_COLS, rows: DEFAULT_TERMINAL_ROWS },
  );
  const [pasteSession] = useState(createTerminalPasteSession);
  const exitNavigation = useTerminalExitNavigation({
    environmentId: String(selectedThread.environmentId),
    threadId: String(selectedThread.id),
    readFallbackTerminalId: () =>
      previousLiveTerminalId({
        sessions: readLiveTerminalSessions(selectedThread.environmentId, selectedThread.id),
        exitedTerminalId: terminalId,
      }),
  });
  const opened = useRef(false);
  const [terminalSessionDriver] = useState(() =>
    terminalEnvironment.createSession({
      target: {
        environmentId: selectedThread.environmentId,
        threadId: selectedThread.id,
        terminalId,
      },
      gridSize: initialAttachGridSize,
      initialInput: pendingLaunch?.initialInput,
      canOperate: () =>
        readEnvironmentScope(selectedThread.environmentId, AuthTerminalOperateScope),
      onExit: exitNavigation.exited,
      onLiveChange: (live) => {
        if (live) exitNavigation.restarted();
        pasteSession.reset(live);
      },
      debugLog: terminalDebugLog,
    }),
  );
  const surfaceRef = useRef<TerminalSurfaceHandle>(null);
  const [keyboardFocusRequest, setKeyboardFocusRequest] = useState(0);
  const [pendingModifier, setPendingModifier] = useState<PendingModifier | null>(null);
  const [browseMode, setBrowseMode] = useState(false);
  const [composeOpen, setComposeOpen] = useState(false);
  const [localFittedGrid, setLocalFittedGrid] = useState<TerminalGridSize | null>(null);
  const launchLocation = useInitialTerminalLaunchLocation({
    targetKey: terminalKey,
    pendingLaunch,
    isAuthenticated,
    canRead: canReadTerminal,
    canOperate: canOperateTerminal,
    hasLoadedSessions: knownSessions !== null,
    location: selectedThreadProject?.workspaceRoot
      ? {
          terminalLocation: activeKnownSession?.state.summary ?? null,
          activeSessionLocation: activeKnownSession?.state.summary ?? null,
          workspaceRoot: selectedThreadProject.workspaceRoot,
          threadShellWorktreePath: selectedThread.worktreePath ?? null,
          threadDetailWorktreePath: selectedThreadDetailWorktreePath,
        }
      : null,
  });
  const [hasAttachedOnce, setHasAttachedOnce] = useState(isEnvironmentReady);
  if (isEnvironmentReady && !hasAttachedOnce) {
    setHasAttachedOnce(true);
  }
  const terminalAttachInput = useMemo(
    () =>
      launchLocation !== null && hasResolvedFontPreference && (isEnvironmentReady || hasAttachedOnce)
        ? {
            threadId: selectedThread.id,
            terminalId,
            cwd: launchLocation.cwd,
            worktreePath: launchLocation.worktreePath,
            cols: initialAttachGridSize.cols,
            rows: initialAttachGridSize.rows,
            ...terminalLaunchAttachOptions(pendingLaunch),
          }
        : null,
    [
      hasAttachedOnce,
      hasResolvedFontPreference,
      initialAttachGridSize,
      isEnvironmentReady,
      launchLocation,
      pendingLaunch,
      selectedThread.id,
      terminalId,
    ],
  );
  const observingTerminal = !canOperateTerminal && canReadTerminal && hasTerminalTarget;
  const streamingOutput = supportsNativeTerminalOutput();
  const terminal = useAttachedTerminalSession({
    materializeBuffer: !streamingOutput,
    environmentId: selectedThread.environmentId,
    terminal: canOperateTerminal
      ? terminalAttachInput
      : observingTerminal
        ? { threadId: selectedThread.id, terminalId }
        : null,
  });
  useAtomMount(
    terminalSessionDriver.driver(
      canOperateTerminal
        ? terminalAttachInput === null
          ? null
          : { kind: "attached", input: terminalAttachInput }
        : observingTerminal
          ? { kind: "observing" }
          : null,
    ),
  );
  // oxlint-disable-next-line goat/react-effect-budget -- commit a staged launch once the host reports a running shell
  useEffect(() => {
    if (terminal.status !== "running" || opened.current) return;
    opened.current = true;
    pendingLaunch?.onOpened?.();
  }, [pendingLaunch, terminal.status]);
  const isRunning = terminal.status === "running" || terminal.status === "starting";
  const isReadOnlySurface = !canOperateTerminal || browseMode;
  const showFitPill = shouldShowFitTerminalPill({
    sharedGrid: terminal.grid,
    localGrid: localFittedGrid,
    leads: terminal.leads,
    canOperate: canOperateTerminal,
    isRunning,
  });

  const cwd = terminal.summary?.cwd ?? selectedThreadProject?.workspaceRoot ?? null;
  const serverConfigs = useServerConfigs();
  const hostOs =
    routeEnvironmentId === null
      ? null
      : (serverConfigs.get(routeEnvironmentId)?.environment.platform.os ?? null);
  const hostPlatform = useMemo(
    () =>
      hostPlatformFromOs(hostOs) ??
      inferHostPlatform(selectedEnvironmentConnection?.environmentLabel ?? null),
    [hostOs, selectedEnvironmentConnection?.environmentLabel],
  );

  const terminalTheme = getMobileTerminalTheme(themeId, appearanceScheme);
  const headerSubtitle = selectedThreadProject?.title ?? "";
  const terminalToolbarActions = useMemo(
    () => buildTerminalToolbarActions(hostPlatform, gt),
    [gt, hostPlatform],
  );
  const keyboardState = useKeyboardState((state) => ({
    height: state.height,
    isVisible: state.isVisible,
  }));
  const keyboardShowEpoch = useSyncExternalStore(subscribeKeyboardShowing, getKeyboardShowEpoch);
  // The accessory follows the keyboard, except that the dismiss and show
  // buttons flip it ahead of the keyboard animation.
  const [accessory, setAccessory] = useState({ keyboardShowEpoch, dismissed: false });
  if (accessory.keyboardShowEpoch !== keyboardShowEpoch) {
    setAccessory({ keyboardShowEpoch, dismissed: keyboardShowEpoch === 0 });
  }
  const isAccessoryDismissed = accessory.dismissed;
  const isAccessoryVisible =
    canOperateTerminal && !browseMode && !composeOpen && keyboardState.isVisible && !isAccessoryDismissed;
  // Android's terminal owns an EditText; turning off autoFocus also clears its native focus.
  const terminalAutoFocus =
    browseMode || composeOpen
      ? false
      : Platform.OS === "android"
        ? !isAccessoryDismissed &&
          (!SHOWCASE_ENABLED || keyboardFocusRequest > 0 || keyboardState.isVisible)
        : !SHOWCASE_ENABLED;
  const terminalBottomInset =
    (keyboardState.isVisible ? keyboardState.height : 0) +
    (isAccessoryVisible ? TERMINAL_ACCESSORY_HEIGHT : 0);

  const terminalMenuSessions = useMemo<ReadonlyArray<TerminalMenuSession>>(
    () =>
      buildTerminalMenuSessions({
        knownSessions: knownSessions ?? [],
        workspaceRoot: selectedThreadProject?.workspaceRoot ?? null,
        currentSession: {
          terminalId,
          cwd: cwd ?? null,
          status: terminal.status,
          hasRunningSubprocess: terminal.hasRunningSubprocess,
          displayLabel: resolveTerminalSessionLabel(terminalId, terminal.summary),
          updatedAt: terminal.updatedAt,
        },
      }),
    [
      cwd,
      knownSessions,
      selectedThreadProject?.workspaceRoot,
      terminal.hasRunningSubprocess,
      terminal.summary,
      terminal.status,
      terminal.updatedAt,
      terminalId,
    ],
  );

  const writeLiveInput = async (data: string): Promise<boolean> => {
    if (
      !isRunning ||
      !readEnvironmentScope(selectedThread.environmentId, AuthTerminalOperateScope)
    ) {
      return false;
    }

    const result = await writeTerminal({
      environmentId: selectedThread.environmentId,
      input: {
        threadId: selectedThread.id,
        terminalId,
        data,
      },
    });
    return result._tag === "Success";
  };

  const wakeReconnect = useTerminalWakeReconnect({
    enabled: canOperateTerminal && hasTerminalTarget,
    isEnvironmentReady,
    isRunning,
    status: terminal.status,
    byteCursor: terminal.byteCursor,
    generation: terminal.output.generation,
    restartVersion: terminal.restartVersion,
    resumeConfirmedVersion: terminal.resumeConfirmedVersion,
    hostTerminalId: terminal.hostTerminalId,
    cursorEpoch: terminal.cursorEpoch,
    onWakeProbe: async ({ after, gapMs, reason }) => {
      terminalDebugLog("wake:probe", {
        terminalId,
        after,
        gapMs,
        reason,
      });
      if (routeEnvironmentId === null) return false;
      // retryEnvironment only signals the supervisor queue; wait for confirmed same-PTY resume/output.
      await retryEnvironment(routeEnvironmentId);
      return false;
    },
    writeLive: writeLiveInput,
  });

  const actionTailRef = useRef<Promise<void>>(Promise.resolve());
  const runSerializedAction = (expectedToken: number, action: () => Promise<void> | void) => {
    const run = async () => {
      if (wakeReconnect.getTargetToken() !== expectedToken) return;
      const surface = surfaceRef.current;
      const pendingIme =
        surface === null
          ? ""
          : await surface.flushComposition().then(
              (delta) => delta,
              () => null,
            );
      if (pendingIme === null || wakeReconnect.getTargetToken() !== expectedToken) return;
      if (pendingIme.length > 0) {
        const flushed = await writeInput(pendingIme);
        if (!flushed || wakeReconnect.getTargetToken() !== expectedToken) return;
      }
      await action();
    };
    const next = actionTailRef.current.then(run, run);
    actionTailRef.current = next.then(() => undefined, () => undefined);
    return next;
  };

  const writeInput = async (data: string): Promise<boolean> => {
    if (browseMode || (!isRunning && isEnvironmentReady) || !readEnvironmentScope(selectedThread.environmentId, AuthTerminalOperateScope)) {
      return false;
    }
    return wakeReconnect.sendInput(data);
  };

  const writeChunkedPayload = async (payload: string): Promise<boolean> => {
    const expectedToken = wakeReconnect.getTargetToken();
    let allSent = false;
    await runSerializedAction(expectedToken, async () => {
      for (const chunk of chunkTerminalWrite(payload)) {
        if (wakeReconnect.getTargetToken() !== expectedToken || !(await writeInput(chunk))) {
          allSent = false;
          return;
        }
      }
      allSent = true;
    });
    return allSent;
  };

  const pasteFromClipboard = async () => {
    await pasteSession.paste({
      readText: Clipboard.getStringAsync,
      write: writeInput,
      onReadError: (cause) => {
        console.error(new TerminalClipboardReadError({ terminalId, cause }));
      },
    });
  };

  const writeModifiedInput = (data: string) => {
    if (pendingModifier === null) {
      void writeInput(data);
      return;
    }

    setPendingModifier(null);
    const resolved = resolveModifiedTerminalInput({
      data,
      modifier: pendingModifier,
      hostPlatform,
    });
    if (resolved.kind === "paste") {
      void pasteFromClipboard();
      return;
    }
    void writeInput(resolved.data);
  };

  const handleInput = (data: string) => {
    if (data.length === 0) {
      return;
    }

    writeModifiedInput(data);
  };

  const handleResize = (size: { readonly cols: number; readonly rows: number }) => {
    terminalDebugLog("native:onResize", {
      cols: size.cols,
      rows: size.rows,
      terminalKey,
    });
    setLocalFittedGrid(size);
    if (routeEnvironmentId && routeThreadId) {
      cacheTerminalGridSize(
        {
          environmentId: routeEnvironmentId,
          threadId: routeThreadId,
          terminalId,
        },
        size,
      );
    }
    terminalSessionDriver.reportGridSize(size);
  };

  const handleFitTerminalToPhone = () => {
    if (
      !localFittedGrid ||
      !canOperateTerminal ||
      !readEnvironmentScope(selectedThread.environmentId, AuthTerminalOperateScope)
    ) {
      return;
    }
    void resizeTerminal({
      environmentId: selectedThread.environmentId,
      input: {
        threadId: selectedThread.id,
        terminalId,
        cols: localFittedGrid.cols,
        rows: localFittedGrid.rows,
      },
    });
  };

  const handleEnterBrowseMode = () => {
    const expectedToken = wakeReconnect.getTargetToken();
    void runSerializedAction(expectedToken, () => {
      setPendingModifier(null);
      setBrowseMode(true);
      setAccessory((current) => ({ ...current, dismissed: true }));
      void KeyboardController.dismiss();
    });
  };

  const handleExitBrowseMode = () => {
    setBrowseMode(false);
    if (!canOperateTerminal) return;
    setAccessory((current) => ({ ...current, dismissed: false }));
    setKeyboardFocusRequest((current) => current + 1);
    surfaceRef.current?.focusKeyboard();
  };

  const handleToggleBrowseMode = () => {
    if (browseMode) {
      handleExitBrowseMode();
    } else {
      handleEnterBrowseMode();
    }
  };

  const handleOpenComposeSheet = () => {
    if (!canOperateTerminal || !isRunning) return;
    const expectedToken = wakeReconnect.getTargetToken();
    void runSerializedAction(expectedToken, () => {
      setPendingModifier(null);
      void KeyboardController.dismiss();
      setComposeOpen(true);
    });
  };

  const handleSelectTerminal = (nextTerminalId: string) => {
    if (nextTerminalId === terminalId) {
      return;
    }

    navigation.dispatch(
      StackActions.replace("ThreadTerminal", {
        environmentId: String(selectedThread.environmentId),
        threadId: String(selectedThread.id),
        terminalId: nextTerminalId,
      }),
    );
  };

  const handleBack = () => {
    if (navigation.canGoBack()) {
      navigation.goBack();
      return;
    }
    navigation.dispatch(
      StackActions.replace("Thread", {
        environmentId: params.environmentId,
        threadId: params.threadId,
      }),
    );
  };

  const handleCloseTerminal = () =>
    confirmTerminalClose({
      environmentId: selectedThread.environmentId,
      threadId: selectedThread.id,
      terminals: [{ terminalId, label: resolveTerminalSessionLabel(terminalId, terminal.summary) }],
      canClose: () => readEnvironmentScope(selectedThread.environmentId, AuthTerminalOperateScope),
      close: async (request) => AsyncResult.isSuccess(await closeTerminal(request)),
      onClosed: exitNavigation.exited,
    });

  const handleOpenNewTerminal = () => {
    if (!readEnvironmentScope(selectedThread.environmentId, AuthTerminalOperateScope)) {
      return;
    }

    navigation.dispatch(
      StackActions.replace("ThreadTerminal", {
        environmentId: String(selectedThread.environmentId),
        threadId: String(selectedThread.id),
        terminalId: nextOpenTerminalId({
          listedTerminalIds: terminalMenuSessions.map((session) => session.terminalId),
          activeRouteTerminalId: terminalId,
          ...(knownSessions === null ||
          !readEnvironmentScope(selectedThread.environmentId, AuthTerminalReadScope)
            ? { uniqueSuffix: uuidv4() }
            : {}),
        }),
      }),
    );
  };

  const handleDecreaseFontSize = () => {
    setTerminalFontSize(stepTerminalFontSize(fontSize, -1));
  };

  const handleIncreaseFontSize = () => {
    setTerminalFontSize(stepTerminalFontSize(fontSize, 1));
  };

  const handleClearTerminal = () => {
    if (!readEnvironmentScope(selectedThread.environmentId, AuthTerminalOperateScope)) {
      return;
    }

    setPendingModifier(null);
    void clearTerminal({
      environmentId: selectedThread.environmentId,
      input: {
        threadId: selectedThread.id,
        terminalId,
      },
    });
  };

  const handleToolbarActionPress = (action: TerminalToolbarAction) => {
    if (action.kind === "browse") {
      handleEnterBrowseMode();
      return;
    }

    if (action.kind === "compose") {
      handleOpenComposeSheet();
      return;
    }

    const expectedToken = wakeReconnect.getTargetToken();
    void runSerializedAction(expectedToken, async () => {
      if (action.kind === "modifier") {
        setPendingModifier((current) => (current === action.modifier ? null : action.modifier));
        return;
      }

      if (action.kind === "clear") {
        handleClearTerminal();
        return;
      }

      if (action.kind === "paste") {
        setPendingModifier(null);
        await pasteFromClipboard();
        return;
      }

      writeModifiedInput(action.data);
    });
  };

  const handleDismissKeyboard = () => {
    setAccessory((current) => ({ ...current, dismissed: true }));
    void KeyboardController.dismiss();
  };

  const handleShowKeyboard = () => {
    if (!canOperateTerminal) return;
    setAccessory((current) => ({ ...current, dismissed: false }));
    setKeyboardFocusRequest((current) => current + 1);
    surfaceRef.current?.focusKeyboard();
  };
  const handleRetryEnvironment = () => {
    if (routeEnvironmentId !== null) {
      void retryEnvironment(routeEnvironmentId);
    }
  };

  if (!selectedThreadProject?.workspaceRoot) {
    return (
      <View className="flex-1 bg-screen">
        <EmptyState
          title={gt("Terminal unavailable")}
          detail={gt("This thread does not have a workspace root yet, so there is nowhere to open a shell.")}
        />
      </View>
    );
  }

  if (!environment.isReady && environment.presentation === null) {
    return (
      <View className="flex-1 justify-center bg-screen px-2">
        <PerceivedLatencySkeleton variant="terminal" label={gt("Opening terminal…")} />
      </View>
    );
  }

  return (
    <>
      {capturedOutput !== null ? (
        <TerminalContextSheet
          text={capturedOutput}
          environmentId={selectedThread.environmentId}
          threadId={selectedThread.id}
          terminalId={terminalId}
          terminalLabel={resolveTerminalSessionLabel(terminalId, terminal.summary)}
          onClose={() => setCapturedOutput(null)}
          onAttach={() => {
            setCapturedOutput(null);
            if (navigation.canGoBack()) navigation.goBack();
          }}
        />
      ) : null}
      {composeOpen ? (
        <TerminalComposeSheet
          palette={{
            foreground: themeVariables["--color-foreground"],
            mutedForeground: themeVariables["--color-foreground-muted"],
            border: themeVariables["--color-border"],
            surface: themeVariables["--color-card"],
          }}
          onClose={() => setComposeOpen(false)}
          onSend={writeChunkedPayload}
        />
      ) : null}
      <TerminalHeader
        canOperateTerminal={canOperateTerminal}
        browseMode={browseMode}
        subtitle={headerSubtitle}
        isEnvironmentReady={isEnvironmentReady}
        fontSize={fontSize}
        terminalId={terminalId}
        sessions={terminalMenuSessions}
        status={{
          status: terminal.status,
          hasRunningSubprocess: terminal.hasRunningSubprocess,
        }}
        workspaceRoot={selectedThreadProject.workspaceRoot}
        onBack={handleBack}
        onCloseTerminal={handleCloseTerminal}
        onDecreaseFontSize={handleDecreaseFontSize}
        onIncreaseFontSize={handleIncreaseFontSize}
        onOpenNewTerminal={handleOpenNewTerminal}
        onSelectTerminal={handleSelectTerminal}
        onToggleBrowseMode={handleToggleBrowseMode}
      />

      <ScreenContent>
        <View
          className="flex-1"
          style={{
            backgroundColor:
              Platform.OS === "android"
                ? themeVariables["--color-card-alt"]
                : terminalTheme.background,
            // ThreadTerminal uses an opaque header outside transparent iOS workspace columns.
            paddingTop: Platform.OS === "ios" ? (nativeColumnMetrics?.safeArea.top ?? 0) : 0,
            paddingBottom: !keyboardState.isVisible ? insets.bottom : 0,
          }}
        >
          {!isEnvironmentReady ? (
            <EnvironmentConnectionNotice
              environmentLabel={
                environment.presentation?.entry.target.label ??
                selectedEnvironmentConnection?.environmentLabel ??
                gt("Environment")
              }
              connection={
                environment.presentation?.connection ?? {
                  phase: "available",
                  error: null,
                  traceId: null,
                }
              }
              resourceName="terminal"
              onRetry={handleRetryEnvironment}
            />
          ) : terminalSession.data === null && terminalSession.error === null ? (
            <EmptyState
              title={gt("Checking terminal access")}
              detail={gt("Waiting for this connection's permissions.")}
            />
          ) : !canReadTerminal && !canOperateTerminal ? (
            <EmptyState
              title={
                terminalSession.error
                  ? gt("Could not check terminal access")
                  : gt("Terminal access unavailable")
              }
              detail={
                terminalSession.error ??
                gt("This connection does not have permission to view terminals.")
              }
            />
          ) : canOperateTerminal && launchLocation === null ? (
            sessionsError !== null ? (
              <EmptyState title={gt("Could not load terminals")} detail={sessionsError} />
            ) : (
              <EmptyState
                title={gt("Loading terminals")}
                detail={gt("Reading existing terminal sessions.")}
              />
            )
          ) : !canOperateTerminal && !hasTerminalTarget && sessionsPending ? (
            <EmptyState
              title={gt("Loading terminals")}
              detail={gt("Reading existing terminal sessions.")}
            />
          ) : !canOperateTerminal && !hasTerminalTarget && sessionsError !== null ? (
            <EmptyState title={gt("Could not load terminals")} detail={sessionsError} />
          ) : !canOperateTerminal && !hasTerminalTarget ? (
            <EmptyState
              title={gt("No terminal sessions")}
              detail={gt("Existing terminals will appear here when another client opens one.")}
            />
          ) : terminal.error !== null && (!canOperateTerminal || terminal.status === "error") ? (
            <EmptyState title={gt("Terminal unavailable")} detail={terminal.error} />
          ) : (
            <>
              <View
                style={{
                  flex: 1,
                  paddingBottom: terminalBottomInset,
                }}
              >
                <View
                  pointerEvents="none"
                  style={{
                    position: "absolute",
                    inset: 0,
                    backgroundColor: terminalTheme.background,
                  }}
                />
                <TerminalSurface
                  ref={surfaceRef}
                  autoFocus={canOperateTerminal && !browseMode && terminalAutoFocus}
                  readOnly={isReadOnlySurface}
                  buffer={terminal.version === 0 ? null : terminal.buffer}
                  output={terminal.version === 0 ? null : terminal.output}
                  fontSize={fontSize}
                  grid={terminal.grid}
                  isRunning={isRunning}
                  keyboardFocusRequest={keyboardFocusRequest}
                  captureRequest={captureRequest}
                  onCapture={(text) => {
                    setCaptureRequest(0);
                    if (text.trim()) setCapturedOutput(text);
                    else
                      Dialog.alert(
                        gt("No terminal output"),
                        gt("There is no visible output to attach."),
                      );
                  }}
                  onInput={handleInput}
                  onResize={handleResize}
                  style={{ flex: 1 }}
                  terminalKey={terminalKey}
                  theme={terminalTheme}
                />
                <TerminalViewportStatusPills
                  reconnecting={wakeReconnect.reconnecting}
                  queuedInputCount={wakeReconnect.queuedInputCount}
                  showFitPill={showFitPill}
                  localFittedGrid={localFittedGrid}
                  terminalTheme={terminalTheme}
                  onFit={handleFitTerminalToPhone}
                />
              </View>

              <TerminalBottomControls
                browseMode={browseMode}
                composeOpen={composeOpen}
                canOperateTerminal={canOperateTerminal}
                isRunning={isRunning}
                hasNativeSurface={hasNativeTerminalSurface()}
                isKeyboardVisible={keyboardState.isVisible}
                isAccessoryVisible={isAccessoryVisible}
                accessoryHeight={TERMINAL_ACCESSORY_HEIGHT}
                bottomInset={insets.bottom}
                pendingModifier={pendingModifier}
                toolbarActions={terminalToolbarActions}
                terminalTheme={terminalTheme}
                onExitBrowseMode={handleExitBrowseMode}
                onOpenCompose={handleOpenComposeSheet}
                onRequestCapture={requestCapture}
                onToolbarActionPress={handleToolbarActionPress}
                onDismissKeyboard={handleDismissKeyboard}
                onShowKeyboard={handleShowKeyboard}
              />
            </>
          )}
        </View>
      </ScreenContent>
    </>
  );
}
