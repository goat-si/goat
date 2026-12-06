// Self-contained thread status strip for live Computer Use state and Esc emergency stop banner.
// Keyboard Escape emergency-stop listening is owned solely by the app-root ComputerUseEmergencyStopCoordinator.
// Renders null when idle so non-CUA threads stay uncluttered.
import { useRef, useState, type CSSProperties } from "react";
import type { AgentCursorPhase, AgentCursorSnapshot } from "@goat2/contracts-rs";
import {
  isBrowserTabCursorTargetId,
  isDesktopComputerUseCursor,
} from "../../../../host/agentCursor.ts";
import { ComputerUseStatusPill } from "./ComputerUseStatusPill.tsx";
import { useCuaCopy, type ComputerUseSessionStatus, type CuaLocale } from "./cuaCopy.ts";
import { StopSquareGlyph } from "./cuaIcons.tsx";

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
  /** True when the composer request drawer is open immediately below this cap, suppressing duplicate Resume / Open settings buttons. */
  readonly hasActiveDockDrawer?: boolean;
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

export { isBrowserTabCursorTargetId, isDesktopComputerUseCursor };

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

const ATTACHED_CAP_STYLE: CSSProperties = {
  display: "flex",
  alignItems: "center",
  justifyContent: "space-between",
  flexWrap: "nowrap",
  gap: 8,
  width: "100%",
  minWidth: 0,
  minHeight: 32,
  padding: "0 10px",
  borderRadius: 8,
  backgroundColor: "var(--goat2-surface-muted, #F3F3F3)",
  border: "1px solid var(--goat2-border, #ECECEC)",
  color: "var(--goat2-ink, #0D0D0D)",
  boxSizing: "border-box",
};

const STOPPED_RESUME_BUTTON_STYLE: CSSProperties = {
  display: "inline-flex",
  alignItems: "center",
  justifyContent: "center",
  height: 22,
  padding: "0 10px",
  borderRadius: 6,
  border: "1px solid var(--goat2-ink, #0D0D0D)",
  backgroundColor: "var(--goat2-ink, #0D0D0D)",
  color: "var(--goat2-primary-ink, #FFFFFF)",
  fontSize: 12,
  fontWeight: 500,
  lineHeight: "16px",
  cursor: "pointer",
  whiteSpace: "nowrap",
  flexShrink: 0,
};

export function ThreadComputerUseStrip({
  emergencyStopped,
  emergencyReason,
  stoppedAt,
  cursor,
  cursorPhase,
  cursorTargetId,
  cursorNeedsYou = false,
  dockState = "idle",
  hasActiveDockDrawer = false,
  botName,
  onStopComputerUse,
  onResumeComputerUse,
  onReturnToBot,
  onResumePause,
  onOpenSettings,
  locale,
  className,
}: ThreadComputerUseStripProps) {
  const copy = useCuaCopy(locale);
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

  if (derived.status === null) {
    return null;
  }

  if (emergencyStopped) {
    const trimmedReason = emergencyReason?.trim() || null;
    return (
      <div
        role="status"
        aria-live="polite"
        data-cua-thread-strip="stopped"
        data-cua-esc-stop-notice=""
        data-cua-stopped-at={stoppedAt ?? undefined}
        className={className}
        style={ATTACHED_CAP_STYLE}
      >
        <span
          data-cua-status-pill="stopped"
          style={{
            display: "inline-flex",
            alignItems: "center",
            gap: 6,
            minWidth: 0,
            fontSize: 12,
            fontWeight: 500,
            lineHeight: "16px",
            color: "var(--goat2-ink, #0D0D0D)",
            overflow: "hidden",
            whiteSpace: "nowrap",
            textOverflow: "ellipsis",
          }}
        >
          <StopSquareGlyph size={10} />
          <span style={{ overflow: "hidden", textOverflow: "ellipsis" }}>
            {copy.escStop.headline}
          </span>
          {trimmedReason ? (
            <span
              style={{
                color: "var(--goat2-muted, #5D5D5D)",
                fontWeight: 400,
                overflow: "hidden",
                textOverflow: "ellipsis",
              }}
            >
              · {trimmedReason}
            </span>
          ) : null}
        </span>
        <button
          type="button"
          data-cua-esc-resume=""
          disabled={resuming}
          onClick={handleResume}
          style={{
            ...STOPPED_RESUME_BUTTON_STYLE,
            opacity: resuming ? 0.55 : 1,
            cursor: resuming ? "default" : "pointer",
          }}
        >
          {resuming ? copy.escStop.resuming : copy.escStop.resume}
        </button>
      </div>
    );
  }

  return (
    <div
      data-cua-thread-strip={derived.status}
      className={className}
      style={ATTACHED_CAP_STYLE}
    >
      <ComputerUseStatusPill
        status={derived.status}
        attached
        hideDuplicateActions={hasActiveDockDrawer}
        pausedByHumanInput={derived.pausedByHumanInput}
        busy={stopping || resuming || returning}
        {...(botName !== undefined ? { botName } : {})}
        {...(derived.status === "agent_controlling"
          ? { onStop: () => handleStop(DEFAULT_ESC_STOP_REASON) }
          : {})}
        {...(onReturnToBot ? { onReturnToBot: handleReturnToBot } : {})}
        {...(onResumePause && !hasActiveDockDrawer ? { onResume: onResumePause } : {})}
        {...(onOpenSettings && !hasActiveDockDrawer ? { onOpenSettings } : {})}
        {...(locale !== undefined ? { locale } : {})}
      />
    </div>
  );
}
