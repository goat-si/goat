import {
  combineTerminalSessionState,
  EMPTY_TERMINAL_BUFFER_STATE,
  EMPTY_TERMINAL_SESSION_STATE,
  terminalOutputReplay,
  type KnownTerminalSession,
  type TerminalSessionState,
} from "@goat2/client-runtime/state/terminal";
import {
  createTerminalPendingInputQueue,
  createTerminalWakeDetector,
  TERMINAL_WAKE_POLL_INTERVAL_MS,
  type TerminalPendingInputSnapshot,
  type TerminalWakeEvent,
} from "./terminalWakeRecovery";
import {
  AuthTerminalReadScope,
  AuthTerminalOperateScope,
  ThreadId,
  type EnvironmentId,
  type TerminalAttachInput,
} from "@goat2/contracts";
import { useEffect, useMemo, useRef, useState } from "react";
import { AppState } from "react-native";

import { usePaneVisible } from "../lib/paneVisibility";
import { useOptionalRouteFocused as useRouteFocused } from "../lib/routeFocusContext";
import { useEnvironmentQuery } from "./query";
import { terminalEnvironment } from "./terminal";
import { useEnvironmentScope } from "./session";

type LegacyTerminalSessionState = TerminalSessionState & { readonly buffer: string };
const EMPTY_LEGACY_TERMINAL_SESSION_STATE: LegacyTerminalSessionState = {
  ...EMPTY_TERMINAL_SESSION_STATE,
  buffer: "",
};

export function useAttachedTerminalSession(input: {
  readonly environmentId: EnvironmentId | null;
  readonly terminal: TerminalAttachInput | null;
  readonly materializeBuffer?: boolean;
}): LegacyTerminalSessionState {
  const canRead = useEnvironmentScope(input.environmentId, AuthTerminalReadScope);
  const canOperate = useEnvironmentScope(input.environmentId, AuthTerminalOperateScope);
  const attach = useEnvironmentQuery(
    input.environmentId !== null && input.terminal !== null
      ? canOperate
        ? terminalEnvironment.attach({
            environmentId: input.environmentId,
            input: input.terminal,
          })
        : canRead
          ? terminalEnvironment.observe({
              environmentId: input.environmentId,
              input: { threadId: input.terminal.threadId, terminalId: input.terminal.terminalId },
            })
          : null
      : null,
  );
  const metadata = useEnvironmentQuery(
    input.environmentId === null || !canRead
      ? null
      : terminalEnvironment.metadata({
          environmentId: input.environmentId,
          input: null,
        }),
  );
  const output = attach.data?.output ?? EMPTY_TERMINAL_BUFFER_STATE.output;
  const materializeBuffer = input.materializeBuffer ?? true;
  // Older installed binaries are fed this as initialBuffer; clearing it would recreate their emulator.
  const buffer = useMemo(
    () => (materializeBuffer ? terminalOutputReplay(output) : ""),
    [materializeBuffer, output],
  );

  return useMemo(() => {
    if (input.environmentId === null || input.terminal === null) {
      return EMPTY_LEGACY_TERMINAL_SESSION_STATE;
    }
    const summary =
      metadata.data?.find(
        (terminal) =>
          terminal.threadId === input.terminal?.threadId &&
          terminal.terminalId === input.terminal?.terminalId,
      ) ?? null;
    const state = {
      ...combineTerminalSessionState(summary, attach.data ?? EMPTY_TERMINAL_BUFFER_STATE),
      buffer,
    };
    return attach.error === null ? state : { ...state, error: attach.error, status: "error" };
  }, [attach.data, attach.error, buffer, input.environmentId, input.terminal, metadata.data]);
}

export function useKnownTerminalSessions(input: {
  readonly environmentId: EnvironmentId | null;
  readonly threadId: ThreadId | null;
}) {
  const canRead = useEnvironmentScope(input.environmentId, AuthTerminalReadScope);
  const metadata = useEnvironmentQuery(
    input.environmentId === null || !canRead
      ? null
      : terminalEnvironment.metadata({
          environmentId: input.environmentId,
          input: null,
        }),
  );
  const sessions = useMemo((): ReadonlyArray<KnownTerminalSession> | null => {
    if (input.environmentId === null || metadata.data === null || metadata.error !== null) {
      return null;
    }
    return metadata.data
      .filter((summary) => input.threadId === null || summary.threadId === input.threadId)
      .map((summary) => ({
        target: {
          environmentId: input.environmentId!,
          threadId: ThreadId.make(summary.threadId),
          terminalId: summary.terminalId,
        },
        state: combineTerminalSessionState(summary, EMPTY_TERMINAL_BUFFER_STATE),
      }))
      .sort((left, right) =>
        left.target.terminalId.localeCompare(right.target.terminalId, undefined, {
          numeric: true,
        }),
      );
  }, [input.environmentId, input.threadId, metadata.data, metadata.error]);
  return { sessions, isPending: metadata.isPending, error: metadata.error };
}

const INITIAL_PENDING_INPUT_SNAPSHOT: TerminalPendingInputSnapshot = {
  holding: false,
  flushing: false,
  pendingCount: 0,
  pendingBytes: 0,
  droppedCount: 0,
};

/**
 * Watches an active terminal session for phone sleep / Wi-Fi↔5G roaming via a 2s clock-jump
 * detector and AppState foreground transitions. On wake, probes/re-attaches immediately using
 * the terminal's exact byte cursor (`after`) and holds newly typed keystrokes in a bounded FIFO
 * queue without ever re-sending ambiguous mid-flight writes. Never flushes on an unconfirmed
 * retry signal and discards queued input if the terminal exits, restarts, changes cursor epoch,
 * or is replaced by another PTY.
 */
export function useTerminalWakeReconnect(input: {
  readonly enabled: boolean;
  readonly isEnvironmentReady: boolean;
  readonly isRunning: boolean;
  readonly status: TerminalSessionState["status"];
  readonly byteCursor: number;
  readonly generation: number;
  readonly restartVersion: number;
  readonly resumeConfirmedVersion: number;
  readonly hostTerminalId?: string | undefined;
  readonly cursorEpoch?: number | undefined;
  readonly onWakeProbe: (details: {
    readonly after: number;
    readonly gapMs: number;
    readonly reason: TerminalWakeEvent["reason"];
  }) => Promise<boolean>;
  readonly writeLive: (data: string) => Promise<boolean>;
}) {
  const [queueState, setQueueState] = useState<TerminalPendingInputSnapshot>(
    INITIAL_PENDING_INPUT_SNAPSHOT,
  );
  const [probing, setProbing] = useState(false);
  const [awaitingConfirmedReconnect, setAwaitingConfirmedReconnect] = useState(false);
  const [queue] = useState(() =>
    createTerminalPendingInputQueue({
      onChange: (snapshot) => setQueueState(snapshot),
    }),
  );
  const [wakeDetector] = useState(() =>
    createTerminalWakeDetector({ initialNowMs: Date.now() }),
  );
  const latestRef = useRef({
    byteCursor: input.byteCursor,
    isEnvironmentReady: input.isEnvironmentReady,
    isRunning: input.isRunning,
    onWakeProbe: input.onWakeProbe,
    writeLive: input.writeLive,
  });
  const mountedRef = useRef(true);
  const probeEpochRef = useRef(0);
  const targetTokenRef = useRef(0);
  const lastTargetIdentityRef = useRef<{
    readonly restartVersion: number;
    readonly hostTerminalId: string | undefined;
    readonly cursorEpoch: number | undefined;
    readonly resumeConfirmedVersion: number;
    readonly generation: number;
    readonly wasReady: boolean;
  }>({
    restartVersion: input.restartVersion,
    hostTerminalId: input.hostTerminalId,
    cursorEpoch: input.cursorEpoch,
    resumeConfirmedVersion: input.resumeConfirmedVersion,
    generation: input.generation,
    wasReady: input.isEnvironmentReady,
  });

  // oxlint-disable-next-line goat/react-effect-budget -- keeps latest wake-probe and writer callbacks visible to timer/AppState listeners without restarting timers
  useEffect(() => {
    latestRef.current = {
      byteCursor: input.byteCursor,
      isEnvironmentReady: input.isEnvironmentReady,
      isRunning: input.isRunning,
      onWakeProbe: input.onWakeProbe,
      writeLive: input.writeLive,
    };
  }, [
    input.byteCursor,
    input.isEnvironmentReady,
    input.isRunning,
    input.onWakeProbe,
    input.writeLive,
  ]);

  const routeFocused = useRouteFocused();
  const paneVisible = usePaneVisible();
  const screenVisible = routeFocused && paneVisible;
  const wasHiddenRef = useRef(false);

  // oxlint-disable-next-line goat/react-effect-budget -- cleans up pending FIFO input when the terminal route unmounts
  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
      targetTokenRef.current += 1;
      queue.clear();
    };
  }, [queue]);

  // oxlint-disable-next-line goat/react-effect-budget -- 2s wake timer and AppState subscription trigger immediate link probes after sleep or roaming
  useEffect(() => {
    if (!input.enabled) {
      wasHiddenRef.current = false;
      targetTokenRef.current += 1;
      queue.clear();
      setProbing(false);
      setAwaitingConfirmedReconnect(false);
      return;
    }

    if (!screenVisible) {
      wasHiddenRef.current = true;
      wakeDetector.markBackground(Date.now());
      return;
    }

    const returningFromHidden = wasHiddenRef.current;
    wasHiddenRef.current = false;
    if (!returningFromHidden) {
      wakeDetector.reset(Date.now());
    }

    const triggerWake = (event: TerminalWakeEvent) => {
      const epoch = ++probeEpochRef.current;
      queue.hold();
      setProbing(true);
      setAwaitingConfirmedReconnect(true);
      void Promise.resolve(
        latestRef.current.onWakeProbe({
          after: latestRef.current.byteCursor,
          gapMs: event.gapMs,
          reason: event.reason,
        }),
      )
        .then((confirmedByProbe) => {
          if (!mountedRef.current || probeEpochRef.current !== epoch) return;
          setProbing(false);
          // Only release hold if the probe itself confirmed live PTY continuity; a transport
          // retry nudge returns false and waits for confirmed same-PTY resume/output.
          if (confirmedByProbe) {
            setAwaitingConfirmedReconnect(false);
          }
        })
        .catch(() => {
          if (!mountedRef.current || probeEpochRef.current !== epoch) return;
          setProbing(false);
        });
    };

    let interval: ReturnType<typeof setInterval> | null = null;
    const stopTimer = () => {
      if (interval !== null) {
        clearInterval(interval);
        interval = null;
      }
    };
    const startTimer = () => {
      if (interval !== null) return;
      interval = setInterval(() => {
        const wake = wakeDetector.tick(Date.now());
        if (wake !== null) triggerWake(wake);
      }, TERMINAL_WAKE_POLL_INTERVAL_MS);
    };

    if (AppState.currentState === "active") {
      if (returningFromHidden) {
        const wake = wakeDetector.onForeground(Date.now());
        if (wake !== null) triggerWake(wake);
      }
      startTimer();
    } else {
      wakeDetector.markBackground(Date.now());
    }

    const appStateSubscription = AppState.addEventListener("change", (nextState) => {
      if (nextState === "background" || nextState === "inactive") {
        // Strictly 0 background timers while app is backgrounded or inactive.
        stopTimer();
        wakeDetector.markBackground(Date.now());
      } else if (nextState === "active") {
        const wake = wakeDetector.onForeground(Date.now());
        if (wake !== null) triggerWake(wake);
        startTimer();
      }
    });

    return () => {
      stopTimer();
      appStateSubscription.remove();
    };
  }, [input.enabled, queue, screenVisible, wakeDetector]);

  // Invalidate pending input on confirmed exit, restart, epoch change, or host PTY replacement;
  // preserve pending input across transient transport disconnects and flush only after the SAME
  // live PTY confirms continuity (terminal_resume or live output/reattach on same host+epoch).
  // oxlint-disable-next-line goat/react-effect-budget -- synchronizes pending input invalidation and flush with confirmed PTY identity and connection readiness
  useEffect(() => {
    const previous = lastTargetIdentityRef.current;
    const hostReplaced =
      previous.hostTerminalId !== undefined &&
      input.hostTerminalId !== undefined &&
      previous.hostTerminalId !== input.hostTerminalId;
    const epochChanged =
      previous.cursorEpoch !== undefined &&
      input.cursorEpoch !== undefined &&
      previous.cursorEpoch !== input.cursorEpoch;
    const restarted = previous.restartVersion !== input.restartVersion;
    const ptyInvalidated = hostReplaced || epochChanged || restarted;
    const confirmedSamePty =
      input.isEnvironmentReady &&
      input.isRunning &&
      !ptyInvalidated &&
      (previous.resumeConfirmedVersion !== input.resumeConfirmedVersion ||
        previous.generation !== input.generation);

    lastTargetIdentityRef.current = {
      restartVersion: input.restartVersion,
      hostTerminalId: input.hostTerminalId ?? previous.hostTerminalId,
      cursorEpoch: input.cursorEpoch ?? previous.cursorEpoch,
      resumeConfirmedVersion: input.resumeConfirmedVersion,
      generation: input.generation,
      wasReady: input.isEnvironmentReady,
    };

    if (!input.enabled) return;

    const confirmedEnded =
      input.status === "exited" ||
      input.status === "error" ||
      (input.isEnvironmentReady && !input.isRunning);

    if (ptyInvalidated || confirmedEnded) {
      targetTokenRef.current += 1;
      queue.clear();
      setProbing(false);
      setAwaitingConfirmedReconnect(false);
      return;
    }

    if (!input.isEnvironmentReady) {
      queue.hold();
      setAwaitingConfirmedReconnect(true);
      return;
    }

    if (probing) return;

    if (awaitingConfirmedReconnect) {
      if (!confirmedSamePty) {
        return;
      }
      setAwaitingConfirmedReconnect(false);
    }

    const snap = queue.getSnapshot();
    if (!snap.holding && snap.pendingCount === 0) return;
    const flushToken = targetTokenRef.current;
    void queue.flush((chunk) => {
      if (targetTokenRef.current !== flushToken || !latestRef.current.isRunning) {
        return Promise.resolve(false);
      }
      return latestRef.current.writeLive(chunk);
    });
  }, [
    awaitingConfirmedReconnect,
    input.cursorEpoch,
    input.enabled,
    input.generation,
    input.hostTerminalId,
    input.isEnvironmentReady,
    input.isRunning,
    input.restartVersion,
    input.resumeConfirmedVersion,
    input.status,
    probing,
    queue,
  ]);

  const sendInput = async (data: string): Promise<boolean> => {
    if (data.length === 0) return false;
    const snap = queue.getSnapshot();
    const shouldHold =
      probing ||
      awaitingConfirmedReconnect ||
      snap.holding ||
      snap.flushing ||
      !latestRef.current.isEnvironmentReady;
    if (shouldHold) {
      if (!snap.holding && !snap.flushing) {
        queue.hold();
      }
      return queue.enqueue(data);
    }
    if (!latestRef.current.isRunning) return false;
    const ok = await latestRef.current.writeLive(data);
    if (!ok && !latestRef.current.isEnvironmentReady) {
      // Do NOT re-enqueue `data` because delivery on a broken write is ambiguous; only hold subsequent input.
      queue.hold();
      setAwaitingConfirmedReconnect(true);
    }
    return ok;
  };

  const reconnecting =
    input.enabled &&
    (probing ||
      awaitingConfirmedReconnect ||
      queueState.holding ||
      queueState.flushing ||
      !input.isEnvironmentReady);

  return {
    sendInput,
    reconnecting,
    queuedInputCount: queueState.pendingCount,
    getTargetToken: () => targetTokenRef.current,
    clearPendingInput: () => {
      targetTokenRef.current += 1;
      queue.clear();
    },
  };
}
