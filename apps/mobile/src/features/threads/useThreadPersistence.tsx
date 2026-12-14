import { persistenceEnabled, supportsPersistence } from "@goat2/client/persistence";
import {
  decodeRemoteMachineThreadId,
  REMOTE_MACHINE_ID_PREFIX,
} from "@goat2/client/remote-thread-identity";
import { useEffect, useLayoutEffect, useRef, useState } from "react";
import { Pressable, View } from "react-native";
import { AppText as Text } from "../../components/ui/AppText";
import * as Dialog from "../../components/ui/Dialog";
import { useSafeGT } from "../../i18n/safeGT";
import { isModelSelectionUnavailable, serverConfigForCwd } from "../../lib/modelOptions";
import { resolveProviderOptionDescriptors } from "../../lib/providerOptions";
import { threadEnvironment } from "../../state/threads";
import { useAtomCommand } from "../../state/use-atom-command";
import type { ThreadDetailScreenProps } from "./ThreadDetailScreenProps";
import { persistenceCatalogReady, persistenceToggle } from "./threadPersistence";
import { useStableComposerEvent } from "./useStableComposerEvent";
import { threadWorkspaceCwd } from "./threadWorkspaceCwd";

type Request = {
  readonly deadline: number;
  readonly key: string;
  readonly action: "pause" | "resume" | "save";
};

// A command receipt is not a pause or a settings change. Wait for the matching shell transition,
// but release the controls on refusal, replacement, navigation, or a missing acknowledgement.
function usePersistenceRequest(key: string) {
  const gt = useSafeGT();
  const inFlight = useRef<Request | null>(null);
  const current = useRef<string | null>(null);
  const [pending, setPending] = useState<Request | null>(null);
  if (pending && pending.key !== key) setPending(null);
  // Ignore delayed native actions and command receipts after a run or thread change.
  useLayoutEffect(() => {
    current.current = key;
    return () => {
      current.current = null;
      inFlight.current = null;
    };
  }, [key]);
  const failed = useStableComposerEvent((request: Request) => {
    if (current.current !== request.key || inFlight.current !== request) return;
    inFlight.current = null;
    setPending(null);
    Dialog.alert(
      gt("Persistence mode"),
      gt("No confirmation yet. Check the thread before retrying."),
    );
  });
  // Bound the wait for a shell echo even if the transport never responds.
  useEffect(() => {
    if (!pending) return;
    // React can hide a mounted pane and later reconnect its effects.
    inFlight.current = pending;
    const timeout = setTimeout(() => failed(pending), Math.max(0, pending.deadline - Date.now()));
    return () => clearTimeout(timeout);
  }, [pending, failed]);
  const send = async (action: Request["action"], run: () => Promise<{ readonly _tag: string }>) => {
    if (inFlight.current || current.current !== key) return;
    const request = { key, action, deadline: Date.now() + 15_000 };
    inFlight.current = request;
    setPending(request);
    try {
      const result = await run();
      if (result._tag === "Failure") failed(request);
    } catch {
      failed(request);
    }
  };
  return { pending: pending?.action, send };
}

export function useThreadPersistence(
  props: ThreadDetailScreenProps,
  input: {
    goalPending: boolean;
    locked: boolean;
    stopping: boolean;
    queued: boolean;
    stop: () => void;
  },
) {
  const gt = useSafeGT();
  const thread = props.selectedThread;
  const draft = props.draftMode !== undefined;
  const selection = draft
    ? thread.modelSelection
    : (thread.source.modelSelection ?? thread.modelSelection);
  const enabled = persistenceEnabled(selection);
  const config = serverConfigForCwd(
    props.serverConfig,
    threadWorkspaceCwd({
      threadCwd: props.threadCwd,
      projectWorkspaceRoot: props.projectWorkspaceRoot,
      isDraft: draft,
    }),
  );
  const provider = config?.providers.find((entry) => entry.instanceId === selection.instanceId);
  const model = provider?.models.find((entry) => entry.slug === selection.model);
  const ready =
    persistenceCatalogReady(provider) &&
    !isModelSelectionUnavailable(config, selection, thread.projectId);
  const descriptors = resolveProviderOptionDescriptors({
    capabilities: ready ? model?.capabilities : null,
    selections: selection.options,
  });
  const supported = supportsPersistence(descriptors);
  const status = thread.source.status;
  const active = thread.source.activeRunId;
  const running = status === "running" && active != null && thread.runtime?.activeRunId === active;
  const matchesDetail = !props.activityRun || props.activityRun.runId === active;
  const paused = !draft && enabled && !active ? thread.persistencePausedRunId : null;
  const needsInput =
    status === "waiting" ||
    thread.hasPendingApprovals ||
    thread.hasPendingUserInput ||
    !!props.activePendingApproval ||
    !!props.activePendingUserInput;
  const goal = thread.goal?.status === "active" || input.goalPending;
  const remote = decodeRemoteMachineThreadId(thread.id);
  const scoped = thread.source.remoteMachine
    ? remote?.nodeId === thread.source.remoteMachine.nodeId
    : !thread.id.startsWith(REMOTE_MACHINE_ID_PREFIX);
  const live =
    scoped &&
    props.connectionStateLabel === "connected" &&
    !props.threadCatchingUp &&
    !props.persistenceLocked &&
    !input.locked &&
    props.canOperateThread &&
    !props.draftMode?.interactionLocked &&
    !props.creationState &&
    !props.queuedRunEdit &&
    !props.cloudState.composerBlockReason &&
    !thread.archivedAt &&
    !thread.deletedAt &&
    !thread.source.botSession &&
    !props.isCompacting &&
    !props.pendingHandoff;
  const editable =
    live &&
    !needsInput &&
    !input.stopping &&
    !input.goalPending &&
    !props.selectedThreadQueueCount &&
    (draft ||
      ((status === "idle" || status === "failed") &&
        !active &&
        !props.activeThreadBusy &&
        !props.canStopThread));
  const key = JSON.stringify([
    props.environmentId,
    thread.id,
    thread.activeProviderThreadId,
    selection,
    active,
    paused,
  ]);
  const { pending, send } = usePersistenceRequest(key);
  const control = useAtomCommand(threadEnvironment.persistenceControl, { reportFailure: false });
  // updateMetadata issues the same change_thread as setModelSelection without its optimistic overlay.
  const save = useAtomCommand(threadEnvironment.updateMetadata, { reportFailure: false });

  const apply = useStableComposerEvent((owner: string, next: typeof selection) => {
    if (owner !== key || !editable || pending || (!enabled && !supported)) return;
    if (draft) props.onUpdateThreadModelSelection(next);
    else
      void send("save", () =>
        save({
          environmentId: props.environmentId,
          input: { threadId: thread.id, modelSelection: next },
        }),
      );
  });
  const toggle = persistenceToggle(selection, descriptors, !editable || !!pending, (next) =>
    apply(key, next),
  );
  const canControl =
    !draft && live && supported && !goal && !needsInput && !input.stopping && !pending;
  const pause =
    canControl && running && props.canStopThread && props.activeThreadBusy && matchesDetail;
  const resume =
    canControl &&
    status === "idle" &&
    editable &&
    paused &&
    thread.activeProviderThreadId &&
    !input.queued;
  const statusLabel = () => {
    if (pending === "save") return gt("Saving…");
    if (pending === "pause") return gt("Pausing…");
    if (pending === "resume") return gt("Resuming…");
    if (input.stopping) return gt("Stopping…");
    if (
      !draft &&
      (props.threadCatchingUp ||
        props.connectionStateLabel !== "connected" ||
        (running && !matchesDetail))
    ) {
      return gt("Syncing…");
    }
    if (needsInput) return gt("Needs input");
    if (!supported) return gt("Unavailable for this model. Turn it off or change models.");
    if (goal) return gt("Use the goal controls");
    if (paused) return gt("Paused");
    if (running) return gt("Running");
    if (status === "queued" || props.activeThreadBusy) return gt("Waiting");
    if (status === "failed") return gt("Failed");
    const outcome = props.activityRun?.status ?? thread.latestRun?.status;
    if (status === "interrupted" || outcome === "interrupted" || outcome === "cancelled")
      return gt("Stopped");
    return outcome === "completed" ? gt("Completed") : gt("On");
  };
  const banner =
    (enabled || pending) && !thread.source.botSession ? (
      <View className="mx-4 mb-1 flex-row flex-wrap items-center gap-x-2 rounded-2xl bg-card-alt px-3 py-1">
        <Text
          accessibilityLiveRegion="polite"
          className="min-w-0 flex-1 text-xs font-goat-medium text-foreground"
        >
          {gt("Persistence mode")} · {statusLabel()}
        </Text>
        {pause || resume ? (
          <Action
            label={pause ? gt("Pause") : gt("Resume")}
            onPress={() => {
              const action = pause ? "pause" : "resume";
              const expectedRunId = pause ? active : paused;
              if (expectedRunId)
                void send(action, () =>
                  control({
                    environmentId: props.environmentId,
                    input: { threadId: thread.id, action, expectedRunId },
                  }),
                );
            }}
          />
        ) : null}
        {live && running && matchesDetail && props.canStopThread && !input.stopping && (!pending || pending === "pause") ? (
          <Action label={gt("Stop")} onPress={input.stop} />
        ) : null}
      </View>
    ) : null;
  return { toggle: thread.source.botSession ? undefined : toggle, pending, banner, paused };
}

function Action(props: { readonly label: string; readonly onPress: () => void }) {
  return (
    <Pressable
      accessibilityRole="button"
      accessibilityLabel={props.label}
      onPress={props.onPress}
      className="min-h-12 min-w-12 items-center justify-center px-1 active:opacity-60"
    >
      <Text className="text-sm font-goat-medium text-foreground">{props.label}</Text>
    </Pressable>
  );
}
