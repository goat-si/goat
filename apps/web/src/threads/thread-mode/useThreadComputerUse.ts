// Computer Use stop, resume and return to bot for a thread column (split from ThreadMode.tsx).
import { useRef, useState } from "react";
import { useThread } from "../../host/HostProvider.tsx";
import { threadKey, threadKeyParts } from "../../host/threadIdentity.ts";
import { hasActiveComputerUseStrip } from "../../surfaces.ts";
import type { CommandResult, ThreadCard } from "../../host/wire.ts";
import { useComposerDock } from "../../requests/useDock.tsx";
import { useWebLocale, webT } from "../../i18n/index.ts";
import { useDesktopAgentCursor } from "../../host/useDesktopAgentCursor.ts";
import { executeReturnToBotAction, resolveThreadEmergencyStopState, sendComputerUseControl, type ScopedRemoteCuaStop } from "./computerUse.ts";
import type { HostClient } from "../../host/client.ts";
import type { HostSnapshot } from "@goat2/client";
import type { ThreadColumnRun } from "./threadColumnHelpers.ts";

/** A thread column's Computer Use emergency stop state (scoped per remote machine), its stop and resume, and Return to bot. */
export function useThreadComputerUse({ card, viewId, client, snap, desktopCursor, dock, thread, run, setError, locale }: {
  readonly card: ThreadCard | null;
  readonly viewId: string | null;
  readonly client: HostClient;
  readonly snap: { readonly computerUseState: NonNullable<HostSnapshot["computerUseState"]> };
  readonly desktopCursor: ReturnType<typeof useDesktopAgentCursor>;
  readonly dock: Pick<ReturnType<typeof useComposerDock>, "cuaState" | "resumeComputerUsePause">;
  readonly thread: Pick<ReturnType<typeof useThread>, "openRequests">;
  readonly run: ThreadColumnRun;
  readonly setError: (message: string | null) => void;
  readonly locale: ReturnType<typeof useWebLocale>;
}) {
  const isRemoteThread = card?.machine != null || (viewId !== null && threadKeyParts(viewId) !== null);
  const cuaScopeKey = card?.machine ? `${viewId ?? card.id}:${card.machine.nodeId}` : (viewId ?? "");
  const [remoteCuaStop, setRemoteCuaStop] = useState<ScopedRemoteCuaStop | null>(null);
  const effectiveCuaStop = resolveThreadEmergencyStopState({
    isRemoteThread,
    scopeKey: cuaScopeKey,
    localState: snap.computerUseState,
    remoteStop: remoteCuaStop,
  });
  const handleStopComputerUse = async (reason?: string): Promise<CommandResult> => {
    const targetMachine = card?.machine;
    const targetScopeKey = cuaScopeKey;
    const result = await sendComputerUseControl(client, "stop", targetMachine, reason);
    if (targetMachine && result.ok) {
      const trimmedReason = reason !== undefined && reason.trim().length > 0 ? reason.trim() : null;
      setRemoteCuaStop({
        scopeKey: targetScopeKey,
        reason: trimmedReason,
        stoppedAt: Date.now(),
      });
    }
    return result;
  };
  const handleResumeComputerUse = async (): Promise<CommandResult> => {
    const targetMachine = card?.machine;
    const targetScopeKey = cuaScopeKey;
    const result = await sendComputerUseControl(client, "resume", targetMachine);
    if (targetMachine && result.ok) {
      setRemoteCuaStop((prev) => (prev?.scopeKey === targetScopeKey ? null : prev));
    }
    return result;
  };
  const showCuaStrip = hasActiveComputerUseStrip({
    emergencyStopped: effectiveCuaStop.emergencyStopped,
    cursorPhase: desktopCursor?.phase ?? null,
    cursorTargetId: desktopCursor?.targetId ?? null,
    cursorNeedsYou: desktopCursor?.needsYou === true,
    dockState: dock.cuaState,
  });
  const returningToBotRef = useRef(false);
  const handleReturnToBot = async () => {
    if (returningToBotRef.current) return;
    returningToBotRef.current = true;
    try {
      const openHandoff = card
        ? thread.openRequests.find((req) => req.kind === "handoff")
        : undefined;
      await executeReturnToBotAction({
        cardId: card?.id ?? null,
        cursorThreadKey: viewId,
        resumeComputerUsePause: dock.resumeComputerUsePause,
        openHandoffRequestId: openHandoff?.requestId ?? null,
        emergencyStopped: effectiveCuaStop.emergencyStopped,
        resolveHandoff: (threadId, requestId) =>
          run({ type: "resolve_request", threadId, requestId, outcome: "accept", ...(card?.machine ? { machine: card.machine } : {}) }),
        resumeComputerUse: handleResumeComputerUse,
        clearThreadAgentCursor: (threadKey) => client.clearThreadAgentCursor(threadKey),
        setError,
        translate: (key) => webT(key, undefined, locale),
      });
    } catch (error) {
      returningToBotRef.current = false;
      throw error;
    }
    returningToBotRef.current = false;
  };
  return { effectiveCuaStop, handleStopComputerUse, handleResumeComputerUse, showCuaStrip, handleReturnToBot };
}
