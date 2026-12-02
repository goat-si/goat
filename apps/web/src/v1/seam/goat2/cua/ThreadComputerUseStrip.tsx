// Self-contained thread status strip for live Computer Use state, Esc emergency stop banner,
// and active-session Escape listener. Renders null when idle so non-CUA threads stay uncluttered.
import { useRef, useState } from "react";
import type { AgentCursorPhase, AgentCursorSnapshot } from "@goat2/contracts-rs";
import { ComputerUseEscStopNotice, useEscEmergencyStop } from "./ComputerUseEscStopNotice.tsx";
import { ComputerUseStatusPill } from "./ComputerUseStatusPill.tsx";
import type { ComputerUseSessionStatus, CuaLocale } from "./cuaCopy.ts";

export type ThreadComputerUseDockState =
  | "idle"
  | "approval"
  | "permission_needed"
  | "human_paused";

export interface ThreadComputerUseStatusInput {
  readonly emergencyStopped: boolean;
  readonly cursor?: AgentCursorSnapshot | null;
  readonly cursorPhase?: AgentCursorPhase | null;
  readonly cursorTargetId?: string | null;
  readonly cursorNeedsYou?: boolean;
  readonly dockState?: ThreadComputerUseDockState;
}

export interface ThreadComputerUseStripProps {
  readonly emergencyStopped: boolean;
  readonly emergencyReason?: string | null;
  readonly stoppedAt?: number | null;
  readonly cursor?: AgentCursorSnapshot | null;
  readonly cursorPhase?: AgentCursorPhase | null;
  readonly cursorTargetId?: string | null;
  readonly cursorNeedsYou?: boolean;
  readonly dockState?: ThreadComputerUseDockState;
  readonly botName?: string | null;
  readonly onStopComputerUse: (reason?: string) => void | Promise<unknown>;
  readonly onResumeComputerUse: () => void | Promise<unknown>;
  readonly onReturnToBot?: () => void;
  readonly onResumePause?: () => void;
  readonly onOpenSettings?: () => void;
  readonly locale?: CuaLocale;
  readonly className?: string;
}

const DEFAULT_ESC_STOP_REASON = "Stopped computer use (Esc)";

export function isBrowserTabCursorTargetId(targetId: string | null | undefined): boolean {
  if (typeof targetId !== "string") return false;
  const normalized = targetId.trim().toLowerCase();
  if (normalized.length === 0) return false;
  return (
    normalized === "tab" ||
    normalized.startsWith("tab:") ||
    normalized.startsWith("tab_") ||
    normalized.startsWith("tab-") ||
    normalized.startsWith("browser:") ||
    normalized.startsWith("browser_") ||
    normalized.startsWith("browser-") ||
    normalized.startsWith("page:") ||
    normalized.startsWith("webview:")
  );
}

/**
 * Returns true only for an active desktop Computer Use cursor snapshot.
 * Browser tab cursors and hidden/resting phases never count as active desktop control.
 */
export function isDesktopComputerUseCursor(
  cursor: Pick<AgentCursorSnapshot, "identity" | "phase"> | null | undefined,
): boolean {
  if (!cursor) return false;
  const targetId = cursor.identity?.targetId;
  if (typeof targetId !== "string" || targetId.trim().length === 0) return false;
  if (isBrowserTabCursorTargetId(targetId)) return false;
  if (cursor.phase === "hidden" || cursor.phase === "resting") return false;
  return true;
}

export function deriveThreadComputerUseStatus(input: ThreadComputerUseStatusInput): {
  readonly status: ComputerUseSessionStatus | null;
  readonly pausedByHumanInput: boolean;
} {
  if (input.emergencyStopped) {
    return { status: "stopped", pausedByHumanInput: false };
  }
  switch (input.dockState) {
    case "permission_needed":
      return { status: "permission_needed", pausedByHumanInput: false };
    case "human_paused":
      return { status: "private_paused", pausedByHumanInput: true };
    case "approval":
      return { status: "waiting_for_you", pausedByHumanInput: false };
    default:
      break;
  }

  let phase: AgentCursorPhase | null;
  let needsYou: boolean;
  if (input.cursor !== undefined) {
    if (!isDesktopComputerUseCursor(input.cursor)) {
      return { status: null, pausedByHumanInput: false };
    }
    phase = input.cursor?.phase ?? null;
    needsYou = input.cursor?.needsYou === true;
  } else {
    if (isBrowserTabCursorTargetId(input.cursorTargetId)) {
      return { status: null, pausedByHumanInput: false };
    }
    phase = input.cursorPhase ?? null;
    if (phase === "hidden" || phase === "resting") {
      return { status: null, pausedByHumanInput: false };
    }
    needsYou = input.cursorNeedsYou === true;
  }

  if (needsYou) {
    return { status: "waiting_for_you", pausedByHumanInput: false };
  }
  switch (phase) {
    case "moving":
    case "acting":
    case "thinking":
      return { status: "agent_controlling", pausedByHumanInput: false };
    case "yielded":
      return { status: "user_controlling", pausedByHumanInput: false };
    case "screen_locked":
      return { status: "screen_locked", pausedByHumanInput: false };
    case "private_paused":
      return { status: "private_paused", pausedByHumanInput: false };
    default:
      return { status: null, pausedByHumanInput: false };
  }
}

export function hasActiveComputerUseStrip(input: ThreadComputerUseStatusInput): boolean {
  return deriveThreadComputerUseStatus(input).status !== null;
}

export function ThreadComputerUseStrip({
  emergencyStopped,
  emergencyReason,
  stoppedAt,
  cursor,
  cursorPhase,
  cursorTargetId,
  cursorNeedsYou = false,
  dockState = "idle",
  botName,
  onStopComputerUse,
  onResumeComputerUse,
  onReturnToBot,
  onResumePause,
  onOpenSettings,
  locale,
  className,
}: ThreadComputerUseStripProps) {
  const [stopping, setStopping] = useState(false);
  const [resuming, setResuming] = useState(false);
  const [returning, setReturning] = useState(false);
  const returningRef = useRef(false);
  const stopSeqRef = useRef(0);
  const resumeSeqRef = useRef(0);
  const returnSeqRef = useRef(0);

  const derived = deriveThreadComputerUseStatus({
    emergencyStopped,
    ...(cursor !== undefined ? { cursor } : {}),
    cursorPhase: cursorPhase ?? null,
    ...(cursorTargetId !== undefined ? { cursorTargetId } : {}),
    cursorNeedsYou,
    dockState,
  });

  const handleStop = (reason: string = DEFAULT_ESC_STOP_REASON) => {
    if (stopping) return;
    const seq = stopSeqRef.current + 1;
    stopSeqRef.current = seq;
    setStopping(true);
    void Promise.resolve(onStopComputerUse(reason)).finally(() => {
      if (stopSeqRef.current === seq) {
        setStopping(false);
      }
    });
  };

  const handleResume = () => {
    if (resuming) return;
    const seq = resumeSeqRef.current + 1;
    resumeSeqRef.current = seq;
    setResuming(true);
    void Promise.resolve(onResumeComputerUse()).finally(() => {
      if (resumeSeqRef.current === seq) {
        setResuming(false);
      }
    });
  };

  const handleReturnToBot = () => {
    if (!onReturnToBot || returning || returningRef.current) return;
    returningRef.current = true;
    const seq = returnSeqRef.current + 1;
    returnSeqRef.current = seq;
    setReturning(true);
    void Promise.resolve(onReturnToBot())
      .catch(() => {})
      .finally(() => {
        returningRef.current = false;
        if (returnSeqRef.current === seq) {
          setReturning(false);
        }
      });
  };

  // Arm host-wide Escape emergency stop only while desktop computer use is actively controlling.
  const escActive = !emergencyStopped && derived.status === "agent_controlling";

  useEscEmergencyStop({
    active: escActive,
    onEmergencyStop: (source) => {
      if (source === "keyboard") {
        handleStop(DEFAULT_ESC_STOP_REASON);
      }
    },
  });

  if (derived.status === null) {
    return null;
  }

  if (emergencyStopped) {
    return (
      <div
        data-cua-thread-strip="stopped"
        data-cua-stopped-at={stoppedAt ?? undefined}
        className={className}
        style={{
          display: "flex",
          flexDirection: "column",
          gap: 8,
          width: "100%",
          minWidth: 0,
        }}
      >
        <ComputerUseStatusPill
          status="stopped"
          {...(botName !== undefined ? { botName } : {})}
          {...(locale !== undefined ? { locale } : {})}
        />
        <ComputerUseEscStopNotice
          onResume={handleResume}
          resuming={resuming}
          targetSummary={emergencyReason ?? null}
          {...(locale !== undefined ? { locale } : {})}
        />
      </div>
    );
  }

  return (
    <div
      data-cua-thread-strip={derived.status}
      className={className}
      style={{
        display: "flex",
        alignItems: "center",
        flexWrap: "wrap",
        gap: 8,
        width: "100%",
        minWidth: 0,
      }}
    >
      <ComputerUseStatusPill
        status={derived.status}
        pausedByHumanInput={derived.pausedByHumanInput}
        busy={stopping || resuming || returning}
        {...(botName !== undefined ? { botName } : {})}
        {...(derived.status === "agent_controlling"
          ? { onStop: () => handleStop(DEFAULT_ESC_STOP_REASON) }
          : {})}
        {...(onReturnToBot ? { onReturnToBot: handleReturnToBot } : {})}
        {...(onResumePause ? { onResume: onResumePause } : {})}
        {...(onOpenSettings ? { onOpenSettings } : {})}
        {...(locale !== undefined ? { locale } : {})}
      />
    </div>
  );
}
