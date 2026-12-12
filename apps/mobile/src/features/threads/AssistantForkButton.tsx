import { scopeProjectRef, scopeThreadRef } from "@goat2/client-runtime/environment";
import { canForkProjectedAssistantItem } from "@goat2/client-runtime/state/thread-workflows";
import type { EnvironmentId, OrchestrationV2ProjectedTurnItem } from "@goat2/contracts";
import { useState } from "react";
import { Platform, Pressable, type ColorValue } from "react-native";

import { AppActivityIndicator } from "../../components/ui/AppActivityIndicator";
import { SymbolView } from "../../components/ui/AppSymbol";
import { useEnvironmentServerConfig, useProject, useQuietThreadShell } from "../../state/entities";
import { useV2ItemSupport } from "../../state/v2-item-support";
import { isRemoteMachineThread } from "../fleet/threadMachine";
import {
  FORK_RESPONSE_PICKER,
  forkChoices,
  remoteThreadForkAllowed,
  responseForkChoice,
} from "./threadForkChoices";
import {
  mobileThreadForkAvailability,
  threadRunsInCloud,
  useForkThread,
  useRemoteThreadForkSupported,
} from "./useForkThread";

/**
 * Whether this reply can be forked here, and the fork action (the same choice and picker the button offers). Shared
 * by the RN button and the native feed's footer action.
 */
export function useAssistantFork(props: {
  readonly environmentId: EnvironmentId;
  readonly projectedItem: OrchestrationV2ProjectedTurnItem;
  readonly sourceTitle: string;
}): { readonly available: boolean; readonly busy: boolean; readonly fork: () => void } {
  const sourceThreadId = props.projectedItem.sourceThreadId;
  const support = useV2ItemSupport({
    environmentId: props.environmentId,
    sourceThreadId,
    sourceItemId: props.projectedItem.sourceItemId,
  });
  const shell = useQuietThreadShell(scopeThreadRef(props.environmentId, sourceThreadId));
  const project = useProject(shell ? scopeProjectRef(props.environmentId, shell.projectId) : null);
  const serverConfig = useEnvironmentServerConfig(props.environmentId);
  const { start } = useForkThread();
  const remoteForkSupported = useRemoteThreadForkSupported(props.environmentId);
  const [busy, setBusy] = useState(false);
  const canFork = canForkProjectedAssistantItem({
    projectedItem: props.projectedItem,
    capabilities: support.providerSession?.capabilities,
  });
  const runId = props.projectedItem.item.runId;

  // A reply on another Mac's thread forks on that Mac through a paired host with remoteSideChatFork; an older host
  // does not own the thread, so the button stays hidden there.
  const remote =
    sourceThreadId.startsWith("goat2-remote:") || (shell !== null && isRemoteMachineThread(shell));
  const forkHere = remoteThreadForkAllowed({ remote, threadId: sourceThreadId, remoteForkSupported });
  const available = canFork && runId !== null && forkHere;

  const fork = () => {
    if (!available || runId === null || busy) return;
    const serverForks = serverConfig?.environment.capabilities.threadForkWorkspace === true;
    const inWorktree = (shell?.worktreePath ?? null) !== null;
    const availability = mobileThreadForkAvailability({
      thread: {
        environmentId: props.environmentId,
        sideChatOf: null,
        latestRunId: runId,
        worktreePath: shell?.worktreePath ?? null,
      },
      forkWorkspaceSupported: serverForks,
      project,
      cloud: shell !== null && threadRunsInCloud(shell, serverConfig?.providers),
    });
    setBusy(true);
    void start(
      {
        environmentId: props.environmentId,
        sourceThreadId,
        sourceTitle: props.sourceTitle,
        runId,
        serverForks,
      },
      responseForkChoice({ availability, isSideChat: shell?.sideChatOf != null }),
      { ...FORK_RESPONSE_PICKER, choices: forkChoices(inWorktree, "response") },
    ).finally(() => setBusy(false));
  };
  return { available, busy, fork };
}

export function AssistantForkButton(props: {
  readonly environmentId: EnvironmentId;
  readonly iconColor: ColorValue;
  readonly buttonSize: number;
  readonly iconSize: number;
  readonly projectedItem: OrchestrationV2ProjectedTurnItem;
  readonly sourceTitle: string;
}) {
  const { available, busy, fork } = useAssistantFork(props);
  if (!available) return null;
  return (
    <Pressable
      accessibilityRole="button"
      accessibilityLabel="Fork from this response"
      disabled={busy}
      onPress={fork}
      hitSlop={8}
      className="h-7 w-7 items-center justify-center disabled:opacity-40"
      style={
        Platform.OS === "android"
          ? { width: props.buttonSize, height: props.buttonSize }
          : undefined
      }
    >
      {busy ? (
        <AppActivityIndicator size="small" />
      ) : (
        <SymbolView
          name="arrow.triangle.branch"
          size={props.iconSize}
          tintColor={props.iconColor}
          type="monochrome"
        />
      )}
    </Pressable>
  );
}
