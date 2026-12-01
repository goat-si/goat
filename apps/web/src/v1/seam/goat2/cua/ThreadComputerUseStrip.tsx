// Self-contained thread status strip for live Computer Use state, Esc emergency stop banner,
// and active-session Escape listener. Renders null when idle so non-CUA threads stay uncluttered.
import { useRef, useState } from "react";
import type { AgentCursorPhase } from "@goat2/contracts-rs";
import { ComputerUseEscStopNotice, useEscEmergencyStop } from "./ComputerUseEscStopNotice.tsx";
import { ComputerUseStatusPill } from "./ComputerUseStatusPill.tsx";
import type { ComputerUseSessionStatus, CuaLocale } from "./cuaCopy.ts";

export type ThreadComputerUseDockState =
  | "idle"
  | "approval"
  | "permission_needed"
  | "human_paused";

export interface ThreadComputerUseStripProps {
  readonly emergencyStopped: boolean;
  readonly emergencyReason?: string | null;
  readonly stoppedAt?: number | null;
  readonly cursorPhase?: AgentCursorPhase | null;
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

export function deriveThreadComputerUseStatus(input: {
  readonly emergencyStopped: boolean;
  readonly cursorPhase?: AgentCursorPhase | null;
  readonly cursorNeedsYou?: boolean;
  readonly dockState?: ThreadComputerUseDockState;
}): {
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
  if (input.cursorNeedsYou === true) {
    return { status: "waiting_for_you", pausedByHumanInput: false };
  }
  switch (input.cursorPhase) {
    case "moving":
    case "acting":
    case "thinking":
    case "resting":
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

export function hasActiveComputerUseStrip(input: {
  readonly emergencyStopped: boolean;
  readonly cursorPhase?: AgentCursorPhase | null;
  readonly cursorNeedsYou?: boolean;
  readonly dockState?: ThreadComputerUseDockState;
}): boolean {
  return deriveThreadComputerUseStatus(input).status !== null;
}

export function ThreadComputerUseStrip({
  emergencyStopped,
  emergencyReason,
  stoppedAt,
  cursorPhase,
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
  const stopSeqRef = useRef(0);
  const resumeSeqRef = useRef(0);

  const derived = deriveThreadComputerUseStatus({
    emergencyStopped,
    cursorPhase: cursorPhase ?? null,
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

  // Active-session Escape triggers immediate emergency stop without stealing Esc from modals or text inputs.
  const escActive =
    !emergencyStopped &&
    (derived.status === "agent_controlling" ||
      derived.status === "user_controlling" ||
      derived.status === "waiting_for_you" ||
      derived.status === "private_paused");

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
        busy={stopping || resuming}
        {...(botName !== undefined ? { botName } : {})}
        {...(derived.status === "agent_controlling"
          ? { onStop: () => handleStop(DEFAULT_ESC_STOP_REASON) }
          : {})}
        {...(onReturnToBot ? { onReturnToBot } : {})}
        {...(onResumePause ? { onResume: onResumePause } : {})}
        {...(onOpenSettings ? { onOpenSettings } : {})}
        {...(locale !== undefined ? { locale } : {})}
      />
    </div>
  );
}
