import { StackActions, useNavigation } from "@react-navigation/native";
import { deriveCloudTaskState } from "@goat2/client-runtime/state/cloud-task";
import { Platform } from "react-native";
import {
  resolveThreadReferenceCopyTarget,
  threadChipCopyTarget,
} from "@goat2/client-runtime/thread-reference";
import {
  createContext,
  use,
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
  useSyncExternalStore,
  type PropsWithChildren,
  type ReactNode,
} from "react";

import {
  firstWorkspaceDetailOpen,
  workspaceHasColumns,
} from "../workspace/workspace-selection-store";
import { GoatKeyboardCommands } from "../../native/GoatKeyboardCommands";
import { useThreadShell } from "../../state/entities";
import { useThreadProjection } from "../../state/use-thread-detail";
import { useRemoteEnvironmentRuntime } from "../../state/use-remote-environment-registry";
import type { GitActionProgress } from "../../state/use-vcs-action-state";
import {
  dispatchHardwareKeyboardCommand,
  getHardwareKeyboardCommandRegistrationVersion,
  getRegisteredHardwareKeyboardCommands,
  parseActiveThreadPath,
  subscribeToHardwareKeyboardCommandRegistrations,
  type HardwareKeyboardCommand,
} from "./hardwareKeyboardCommands";
import { selectWorkspaceDetail } from "../workspace/workspace-detail-selection";
import { deferredScreen } from "../layout/deferredRouteScreen";

const EMPTY_COPY_FEEDBACK: GitActionProgress = {
  phase: "idle",
  label: null,
  description: null,
};
const COPY_FEEDBACK_DISMISS_MS = 3_000;

type CommandPaletteModule = typeof import("./CommandPalette");
type GitActionProgressOverlayModule = typeof import("../threads/GitActionProgressOverlay");
type CopyThreadReferenceModule = typeof import("../../lib/copyThreadReference");

// The palette, the copy toast and the clipboard writer load the first time a shortcut needs them.
let commandPaletteModule: CommandPaletteModule | undefined;
function loadCommandPalette() {
  commandPaletteModule ??= require("./CommandPalette") as CommandPaletteModule;
  return commandPaletteModule.CommandPalette;
}
let gitActionProgressOverlayModule: GitActionProgressOverlayModule | undefined;
function loadGitActionProgressOverlay() {
  gitActionProgressOverlayModule ??=
    require("../threads/GitActionProgressOverlay") as GitActionProgressOverlayModule;
  return gitActionProgressOverlayModule.GitActionProgressOverlay;
}
const DeferredCommandPalette = deferredScreen(loadCommandPalette);
const DeferredGitActionProgressOverlay = deferredScreen(loadGitActionProgressOverlay);
let copyThreadReferenceModule: CopyThreadReferenceModule | undefined;
function loadCopyThreadReference() {
  copyThreadReferenceModule ??=
    require("../../lib/copyThreadReference") as CopyThreadReferenceModule;
  return copyThreadReferenceModule.copyThreadReference;
}

const CommandPaletteContext = createContext<ReactNode>(null);

/** Render inside the workspace so palette actions share its navigation and pane state. */
export function HardwareKeyboardCommandOverlay() {
  return use(CommandPaletteContext);
}

export function HardwareKeyboardCommandProvider({
  children,
  pathname,
}: PropsWithChildren<{ readonly pathname: string }>) {
  const navigation = useNavigation();
  const [paletteOpen, setPaletteOpen] = useState(false);
  const closePalette = useCallback(() => setPaletteOpen(false), []);
  const activeThreadRef = useMemo(() => parseActiveThreadPath(pathname), [pathname]);
  const activeThread = useThreadShell(activeThreadRef);
  const projection = useThreadProjection({
    environmentId: activeThreadRef?.environmentId ?? null,
    threadId: activeThreadRef?.threadId ?? null,
  });
  const runtime = useRemoteEnvironmentRuntime(activeThreadRef?.environmentId ?? null);
  const provider = runtime?.serverConfig?.providers.find(
    (candidate) =>
      candidate.instanceId ===
      (projection?.projection.thread.providerInstanceId ?? activeThread?.providerInstanceId),
  );
  const { showLocalWorkspace } = deriveCloudTaskState(projection?.projection, provider);
  const copyTarget = useMemo(
    () =>
      activeThreadRef === null
        ? null
        : resolveThreadReferenceCopyTarget({
            threadId: activeThread?.id ?? activeThreadRef.threadId,
            pullRequests: activeThread?.pullRequests,
            linkedPullRequestUrl:
              (activeThread?.linkedPullRequest ?? activeThread?.branchPullRequest)?.url ?? null,
          }),
    [activeThread, activeThreadRef],
  );
  const [copyFeedback, setCopyFeedback] = useState<GitActionProgress>(EMPTY_COPY_FEEDBACK);
  const copyRequestIdRef = useRef(0);
  const copyFeedbackTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);
  const dismissCopyFeedback = useCallback(() => {
    if (copyFeedbackTimerRef.current !== null) {
      clearTimeout(copyFeedbackTimerRef.current);
      copyFeedbackTimerRef.current = null;
    }
    setCopyFeedback(EMPTY_COPY_FEEDBACK);
  }, []);
  const showCopyFeedback = useCallback((feedback: GitActionProgress) => {
    if (copyFeedbackTimerRef.current !== null) {
      clearTimeout(copyFeedbackTimerRef.current);
    }
    setCopyFeedback(feedback);
    copyFeedbackTimerRef.current = setTimeout(() => {
      copyFeedbackTimerRef.current = null;
      setCopyFeedback(EMPTY_COPY_FEEDBACK);
    }, COPY_FEEDBACK_DISMISS_MS);
  }, []);
  useEffect(
    () => () => {
      if (copyFeedbackTimerRef.current !== null) {
        clearTimeout(copyFeedbackTimerRef.current);
      }
    },
    [],
  );
  const registrationVersion = useSyncExternalStore(
    subscribeToHardwareKeyboardCommandRegistrations,
    getHardwareKeyboardCommandRegistrationVersion,
    getHardwareKeyboardCommandRegistrationVersion,
  );
  const enabledCommands = useMemo(() => {
    const commands = new Set<HardwareKeyboardCommand>(getRegisteredHardwareKeyboardCommands());
    commands.add("newTask");
    commands.add("commandPalette");
    if (pathname !== "/" && !pathname.startsWith("/threads/")) {
      for (const command of commands) {
        if (command.startsWith("thread.jump.")) commands.delete(command);
      }
    }
    if (pathname !== "/" || navigation.canGoBack()) commands.add("back");
    if (activeThreadRef !== null) {
      commands.add("files");
      commands.add("terminal");
      if (showLocalWorkspace) commands.add("review");
      if (pathname.split("/")[4] !== "terminal") commands.add("copyThreadReference");
    }
    if (!showLocalWorkspace) commands.delete("review");
    return [...commands];
    // oxlint-disable-next-line react/memo-dependencies -- Registration changes invalidate the imperative command snapshot.
  }, [activeThreadRef, pathname, registrationVersion, navigation, showLocalWorkspace]);

  const onCommand = useCallback(
    (command: HardwareKeyboardCommand) => {
      if (command === "review" && !showLocalWorkspace) return;
      if (command === "commandPalette") {
        setPaletteOpen(true);
        return;
      }
      if (dispatchHardwareKeyboardCommand(command)) return;

      if (command === "copyThreadReference") {
        if (copyTarget === null) return;
        const requestId = ++copyRequestIdRef.current;
        const target =
          copyTarget.kind === "thread" && activeThreadRef !== null
            ? threadChipCopyTarget(activeThreadRef, activeThread?.title ?? "Thread")
            : copyTarget;
        void loadCopyThreadReference()(target).then((didCopy) => {
          if (requestId !== copyRequestIdRef.current) return;
          showCopyFeedback(
            didCopy
              ? {
                  phase: "success",
                  label: copyTarget.successTitle,
                  description: copyTarget.value,
                }
              : {
                  phase: "error",
                  label: copyTarget.failureTitle,
                  description: "Try again.",
                },
          );
        });
        return;
      }

      if (command === "newTask") {
        navigation.dispatch(selectWorkspaceDetail({ name: "Thread", params: { draft: {} } }));
        return;
      }
      if (command === "back") {
        // Beside a visible list, the first detail page has nothing to go back to.
        if (Platform.OS === "ios" && workspaceHasColumns() && firstWorkspaceDetailOpen(navigation))
          return;
        if (navigation.canGoBack()) {
          navigation.goBack();
        } else {
          navigation.dispatch(StackActions.replace("Home"));
        }
        return;
      }

      const thread = parseActiveThreadPath(pathname);
      if (!thread) return;
      if (command === "files" && !/\/files(?:\/|$)/.test(pathname)) {
        navigation.navigate("ThreadFiles", thread);
      }
      if (command === "terminal" && !/\/terminal(?:\/|$)/.test(pathname)) {
        navigation.navigate("ThreadTerminal", thread);
      }
      if (command === "review" && !/\/review(?:\/|$)/.test(pathname)) {
        navigation.navigate("ThreadReview", thread);
      }
    },
    [
      activeThread,
      activeThreadRef,
      copyTarget,
      navigation,
      pathname,
      showCopyFeedback,
      showLocalWorkspace,
    ],
  );

  const palette = useMemo(
    () =>
      paletteOpen
        ? <DeferredCommandPalette pathname={pathname} onClose={closePalette} onCommand={onCommand} />
        : null,
    [closePalette, onCommand, paletteOpen, pathname],
  );

  return (
    <CommandPaletteContext value={palette}>
      <GoatKeyboardCommands enabledCommands={enabledCommands} onCommand={onCommand}>
        {children}
      </GoatKeyboardCommands>
      {copyFeedback.phase === "idle" ? null : (
        <DeferredGitActionProgressOverlay progress={copyFeedback} onDismiss={dismissCopyFeedback} />
      )}
    </CommandPaletteContext>
  );
}
