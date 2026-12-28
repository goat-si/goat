// Stop, held turn, background work and goal controls of a thread column (split from ThreadMode.tsx).
import { useState } from "react";
import { buildGoalControlCommand } from "@goat2/client/goal-control";
import type { ServerProviderEntry } from "@goat2/contracts-rs";
import { stopParentBackgroundWork } from "../../surfaces.ts";
import { useLocalNodeId } from "../../fleet/fleetSnapshot.ts";
import { deriveHostRunStop, usePersistentComposerStop, type RunStopProviderDriver } from "../usePersistentComposerStop.ts";
import type { ThreadCard } from "../../host/wire.ts";
import type { ThreadColumnRun } from "./threadColumnHelpers.ts";
import { webT } from "../../i18n/index.ts";

/** The composer's Stop (persistent while the host stops the run), a held Codex turn's stop, Stop background work and goal control. */
export function useThreadRunControls({ card, viewId, activeRunId, running, fenced, run, mounted, setError, effectiveCards, remoteMoreCommands, providerDriver, providerEntry }: {
  readonly card: ThreadCard | null;
  readonly viewId: string | null;
  readonly activeRunId: string | null;
  readonly running: boolean;
  readonly fenced: boolean;
  readonly run: ThreadColumnRun;
  readonly mounted: { readonly current: boolean };
  readonly setError: (message: string | null) => void;
  readonly effectiveCards: Readonly<Record<string, ThreadCard>>;
  readonly remoteMoreCommands: boolean;
  readonly providerDriver?: RunStopProviderDriver | null | undefined;
  readonly providerEntry?: Pick<ServerProviderEntry, "driver" | "capabilities"> | null | undefined;
}) {
  const [stoppingHeldTurn, setStoppingHeldTurn] = useState(false);
  const [forceStopping, setForceStopping] = useState(false);
  const [goalControlPending, setGoalControlPending] = useState(false);
  const [stoppingBackgroundWork, setStoppingBackgroundWork] = useState(false);
  const localNodeId = useLocalNodeId();
  const effectiveDriver = providerDriver ?? providerEntry?.driver ?? card?.engineRef?.driver ?? null;
  const stopState = usePersistentComposerStop({
    threadKey: viewId,
    rawThreadId: card?.id ?? null,
    activeRunId,
    running,
    fenced,
    providerDriver: effectiveDriver,
    providerEntry,
    onStop: () => (card ? run({ type: "stop_thread", threadId: card.id, ...(activeRunId ? { expectedRunId: activeRunId } : {}), ...(card.machine ? { machine: card.machine } : {}) }) : Promise.resolve({ ok: false })),
  });
  const heldNativeTurnId =
    card && (!card.machine || remoteMoreCommands) && card.startHold?.reason === "unowned_turn"
      ? (card.startHold.nativeTurnId ?? null)
      : null;
  const handleStopHeldTurn = async (nativeTurnId: string) => {
    if (!card || (card.machine && !remoteMoreCommands) || stoppingHeldTurn) return;
    setStoppingHeldTurn(true);
    try {
      const r = await run({ type: "stop_held_turn", threadId: card.id, nativeTurnId, ...(card.machine ? { machine: card.machine } : {}) });
      if (mounted.current) {
        if (!r.ok) setError(r.error?.message || webT("botChat.stopTurnFailed"));
        else if (r.value?.stopHeldTurnOutcome === "none") setError(webT("botChat.turnLostThread"));
      }
    } catch (error) {
      if (mounted.current) setStoppingHeldTurn(false);
      throw error;
    }
    if (mounted.current) setStoppingHeldTurn(false);
  };
  const handleStopBackgroundWork = async () => {
    if (!card || stoppingBackgroundWork || running || fenced) return;
    setStoppingBackgroundWork(true);
    try {
      await stopParentBackgroundWork({
        parentCard: card,
        cards: effectiveCards,
        localNodeId,
        run,
      });
    } catch (error) {
      if (mounted.current) setStoppingBackgroundWork(false);
      throw error;
    }
    if (mounted.current) setStoppingBackgroundWork(false);
  };
  const handleGoalControl = async (action: import("@goat2/contracts-rs").GoalControlAction, failureMessage: string) => {
    if (!card || goalControlPending) return;
    setGoalControlPending(true);
    try {
      const r = await run(
        buildGoalControlCommand({
          threadId: card.id,
          action,
          machine: card.machine,
        }),
      );
      if (mounted.current) setError(r.ok ? null : r.error?.message || failureMessage);
    } catch (error) {
      if (mounted.current) setGoalControlPending(false);
      throw error;
    }
    if (mounted.current) setGoalControlPending(false);
  };
  const hostRunStop = deriveHostRunStop({
    card,
    activeRunId,
    running,
    fenced,
    providerDriver: effectiveDriver,
    providerEntry,
  });
  const activeRunStop =
    hostRunStop !== null
      ? stopState.runStop?.state === "unresponsive" &&
        stopState.runStop.runId === hostRunStop.runId &&
        hostRunStop.state !== "unresponsive"
        ? { ...hostRunStop, state: "unresponsive" as const }
        : hostRunStop
      : stopState.runStop;
  // Host `orchestration_change` force_stop kills local engine processes; remote machines relay `stop_thread` (matching LiveRescueMenu & iOS).
  const canForceStopHostRun =
    !fenced &&
    card !== null &&
    !card.machine &&
    hostRunStop?.state === "unresponsive" &&
    hostRunStop.forceStopSupported;
  const handleForceStop = async () => {
    if (!canForceStopHostRun || !card || !hostRunStop || forceStopping) return;
    setForceStopping(true);
    try {
      const r = await run({
        type: "orchestration_change",
        request: {
          op: "force_stop",
          input: { threadId: card.id, runId: hostRunStop.runId, reason: webT("threadView.forceStop") },
        },
      });
      if (mounted.current && !r.ok) {
        setError(r.error?.message || webT("botChat.stopTurnFailed"));
      }
    } catch (error) {
      if (mounted.current) setForceStopping(false);
      throw error;
    }
    if (mounted.current) setForceStopping(false);
  };
  const effectiveStopButton = {
    isStopping:
      activeRunStop?.state === "unresponsive"
        ? false
        : stopState.isStopping || hostRunStop?.state === "stopping",
    requestStop:
      hostRunStop?.state === "unresponsive" && card
        ? () => void run({ type: "stop_thread", threadId: card.id, expectedRunId: hostRunStop.runId, ...(card.machine ? { machine: card.machine } : {}) })
        : stopState.requestStop,
  };
  return {
    heldNativeTurnId,
    stoppingHeldTurn,
    handleStopHeldTurn,
    stoppingBackgroundWork,
    handleStopBackgroundWork,
    goalControlPending,
    handleGoalControl,
    activeRunStop,
    effectiveStopButton,
    forceStopping,
    handleForceStop: canForceStopHostRun ? handleForceStop : undefined,
  };
}
