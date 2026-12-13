import type { EnvironmentId } from "@goat2/contracts";
import { AsyncResult } from "effect/reactivity";
import { useCallback, useEffect, useRef, useState } from "react";

import type { BotThreadShellLike } from "./deferredProviderSwitch";
import type { StopBotTurn } from "./GoatBotDeferredSwitch";

type StopPhase = "pending" | "timedOut" | "landed" | null;

const ACTIVE_RUN_STATUSES = new Set(["preparing", "queued", "starting", "running", "waiting"]);
const STOP_RETRY_TIMEOUT_MS = 10_000;
const POST_STOP_TAP_GUARD_MS = 500;

export interface GoatBotComposerStopControl {
  readonly showStop: boolean;
  readonly disabled: boolean;
  readonly pending: boolean;
  readonly replacementBlocked: boolean;
  readonly onStop: () => void;
}

export interface GoatBotActivityRunLike {
  readonly runId: string;
  readonly turnEnded?: boolean;
}

function activeInterruptibleRunId(shell: BotThreadShellLike | null): string | null {
  const runtime = shell?.runtime;
  if (!runtime || !ACTIVE_RUN_STATUSES.has(runtime.status)) return null;
  return runtime.activeRunId ? runtime.activeRunId : null;
}

function isFailedStopResult(value: unknown): boolean {
  if (AsyncResult.isAsyncResult(value) && AsyncResult.isFailure(value)) return true;
  return (
    typeof value === "object" &&
    value !== null &&
    "ok" in value &&
    (value as { readonly ok?: unknown }).ok === false
  );
}

/**
 * Coordinates stopping a GOAT Bot chat's active turn across both the composer Stop button and
 * `GoatBotDeferredSwitch` ("Switch now"). Keeps at most one interrupt request in flight per
 * `(environmentId, threadId, runId)`, re-enables immediately on `AsyncResult.failure` / rejection
 * or after 10 s if the run never settles, and briefly guards Send after the run settles so a late
 * second tap never submits accidentally.
 */
export function useGoatBotTurnStop(input: {
  readonly enabled: boolean;
  readonly environmentId: EnvironmentId | null;
  readonly threadId: string | null;
  readonly shell: BotThreadShellLike | null;
  readonly activityRun?: GoatBotActivityRunLike | null | undefined;
  readonly mayStop: boolean;
  readonly onStopTurn: StopBotTurn | null;
}): {
  readonly composer: GoatBotComposerStopControl | null;
  readonly stopping: boolean;
  readonly stopTarget: StopBotTurn | null;
} {
  const activeRunId = activeInterruptibleRunId(input.shell);
  const turnEnded =
    activeRunId !== null &&
    input.activityRun?.runId === activeRunId &&
    input.activityRun.turnEnded === true;
  const activeTarget =
    input.onStopTurn !== null &&
    input.environmentId !== null &&
    input.threadId !== null &&
    activeRunId !== null
      ? {
          environmentId: input.environmentId,
          threadId: input.threadId,
          runId: activeRunId,
        }
      : null;
  const composerTarget = input.enabled && !turnEnded ? activeTarget : null;
  const hasActiveRun = activeTarget !== null;
  const canStopComposer = composerTarget !== null;
  const owner = `${input.environmentId ?? ""}:${input.threadId ?? ""}:${input.enabled ? "chat" : "off"}`;

  const [phase, setPhase] = useState<StopPhase>(null);
  const [tracked, setTracked] = useState<{ readonly owner: string; readonly runId: string | null }>(
    { owner, runId: activeRunId },
  );
  if (owner !== tracked.owner || (activeRunId !== null && activeRunId !== tracked.runId)) {
    setTracked({ owner, runId: activeRunId });
    setPhase(null);
  } else if ((phase === "pending" || phase === "timedOut") && !hasActiveRun) {
    setPhase("landed");
  } else if (phase === "landed" && hasActiveRun) {
    setPhase(null);
  }

  const inFlightRef = useRef<{ readonly key: string; readonly token: number } | null>(null);
  const tokenRef = useRef(0);

  // oxlint-disable-next-line goat/react-effect-budget -- Re-enable stop after timeout if host never settles, and clear post-stop tap guard.
  useEffect(() => {
    if (phase === null || phase === "landed") {
      inFlightRef.current = null;
    }
    if (phase !== "pending" && phase !== "landed") return;
    const timeout =
      phase === "pending"
        ? setTimeout(() => {
            inFlightRef.current = null;
            setPhase("timedOut");
          }, STOP_RETRY_TIMEOUT_MS)
        : setTimeout(() => setPhase(null), POST_STOP_TAP_GUARD_MS);
    return () => clearTimeout(timeout);
  }, [phase]);

  const stopDisabled = !input.mayStop || phase === "pending" || phase === "landed";
  const onStopTurn = input.onStopTurn;

  const dispatchStop = useCallback(
    (stopTarget: {
      readonly environmentId: EnvironmentId;
      readonly threadId: string;
      readonly runId: string;
    }) => {
      if (stopDisabled || onStopTurn === null) return;
      const key = `${stopTarget.environmentId}:${stopTarget.threadId}:${stopTarget.runId}`;
      if (inFlightRef.current?.key === key) return;
      const token = ++tokenRef.current;
      inFlightRef.current = { key, token };
      setPhase("pending");
      const handleFailure = () => {
        if (inFlightRef.current?.token !== token) return;
        inFlightRef.current = null;
        setPhase((current) => (current === "pending" ? null : current));
      };
      let result: Promise<unknown> | void;
      try {
        result = onStopTurn(stopTarget);
      } catch {
        handleFailure();
        return;
      }
      void Promise.resolve(result).then(
        (value) => {
          if (isFailedStopResult(value)) handleFailure();
        },
        () => {
          handleFailure();
        },
      );
    },
    [onStopTurn, stopDisabled],
  );

  const onStop = useCallback(() => {
    if (composerTarget === null) return;
    dispatchStop(composerTarget);
  }, [composerTarget, dispatchStop]);

  const showStop =
    input.enabled && !turnEnded && (canStopComposer || phase === "pending" || phase === "timedOut");

  return {
    composer:
      input.enabled && onStopTurn !== null
        ? {
            showStop,
            disabled: stopDisabled,
            pending: phase === "pending",
            replacementBlocked: phase === "landed",
            onStop,
          }
        : null,
    stopping: phase === "pending",
    stopTarget: onStopTurn !== null ? dispatchStop : null,
  };
}
