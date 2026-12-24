import { useLatestRef } from "../lib/useLatest";
// Physical Esc emergency-stop keyboard listener hook and concise single-line thread history record
// with explicit-only resume (never auto-resumes).
import { useEffect } from "react";
import { useCuaCopy, type CuaLocale } from "./cuaCopy.ts";
import { registerEscapeLayer } from "./escapeCoordinator.ts";
import { StopSquareGlyph } from "./cuaIcons.tsx";

export const CUA_EMERGENCY_STOP_EVENT = "goat2:cua-emergency-stop";

export type EmergencyStopSource = "keyboard";

export interface UseEscEmergencyStopOptions {
  /** Only active while agent screen automation is controlling a surface. */
  readonly active: boolean;
  /** Called once when a non-conflicting panic chord triggers stop. */
  readonly onEmergencyStop: (source: EmergencyStopSource) => void;
  /** Optional custom event target for tests; defaults to window. */
  readonly target?: EventTarget | null;
  /**
   * Kept for callers: the Escape coordinator (escapeCoordinator.ts) always listens in the capture
   * phase, so the emergency stop runs before bubble shortcuts (e.g. stop_turn).
   */
  readonly capture?: boolean;
}

function isPeriodPanicChord(event: KeyboardEvent): boolean {
  return (
    (event.metaKey || event.ctrlKey) &&
    !event.altKey &&
    !event.shiftKey &&
    (event.key === "." || event.code === "Period")
  );
}

function isShiftEscapePanicChord(event: KeyboardEvent): boolean {
  return (
    (event.metaKey || event.ctrlKey) &&
    event.shiftKey &&
    !event.altKey &&
    (event.key === "Escape" || event.code === "Escape")
  );
}

/**
 * Listens for active-session panic chords (`Cmd/Ctrl+.` and `Cmd/Ctrl+Shift+Escape`).
 * Never intercepts bare `Escape` so dialogs, menus, editors, and browser popups remain unaffected,
 * and stays completely inert when inactive.
 */
export function useEscEmergencyStop({
  active,
  onEmergencyStop,
  target,
}: UseEscEmergencyStopOptions): void {
  const onStopRef = useLatestRef(onEmergencyStop);

  // oxlint-disable-next-line goat/react-effect-budget -- Registers the emergency-stop tier with the Escape coordinator only while computer use is active.
  useEffect(() => {
    if (!active) return;
    const eventTarget: EventTarget | null =
      target !== undefined ? target : typeof window !== "undefined" ? window : null;
    return registerEscapeLayer(
      {
        tier: "emergencyStop",
        claims: (event) => isPeriodPanicChord(event) || isShiftEscapePanicChord(event),
        onEscape: () => onStopRef.current("keyboard"),
      },
      eventTarget,
    );
  }, [active, target]);
}

export interface ComputerUseEscStopHistoryLineProps {
  readonly targetSummary?: string | null;
  readonly timestampLabel?: string | null;
  readonly onResume?: () => void;
  readonly resuming?: boolean;
  readonly locale?: CuaLocale;
  readonly className?: string;
}

/** Concise single-line thread history record for an Esc emergency stop event. */
export function ComputerUseEscStopHistoryLine({
  targetSummary,
  timestampLabel,
  onResume,
  resuming = false,
  locale,
  className,
}: ComputerUseEscStopHistoryLineProps) {
  const copy = useCuaCopy(locale);

  return (
    <div
      data-cua-esc-history-line=""
      className={className}
      style={{
        display: "flex",
        alignItems: "center",
        gap: 8,
        minWidth: 0,
        padding: "4px 0",
        color: "var(--goat2-muted, #5D5D5D)",
        fontSize: 12,
        lineHeight: "17px",
      }}
    >
      <span
        style={{
          display: "inline-flex",
          alignItems: "center",
          color: "var(--goat2-ink, #0D0D0D)",
        }}
      >
        <StopSquareGlyph size={10} />
      </span>
      <span
        style={{
          color: "var(--goat2-ink, #0D0D0D)",
          fontWeight: 500,
          overflow: "hidden",
          textOverflow: "ellipsis",
          whiteSpace: "nowrap",
        }}
      >
        {copy.escStop.historyLine(targetSummary)}
      </span>
      {timestampLabel ? (
        <span
          data-cua-esc-timestamp=""
          style={{
            color: "var(--goat2-faint, #8F8F8F)",
            fontSize: 12,
            fontVariantNumeric: "tabular-nums",
            flexShrink: 0,
          }}
        >
          {timestampLabel}
        </span>
      ) : null}
      {onResume ? (
        <button
          type="button"
          data-cua-esc-history-resume=""
          disabled={resuming}
          onClick={onResume}
          style={{
            marginLeft: "auto",
            height: 22,
            padding: "0 9px",
            borderRadius: "var(--radius-mark)",
            border: "1px solid var(--goat2-border-strong, #DADADA)",
            backgroundColor: "var(--goat2-surface, #FFFFFF)",
            color: "var(--goat2-ink, #0D0D0D)",
            fontSize: 12,
            fontWeight: 500,
            cursor: resuming ? "default" : "pointer",
            opacity: resuming ? 0.55 : 1,
            flexShrink: 0,
          }}
        >
          {resuming ? copy.escStop.resuming : copy.escStop.resume}
        </button>
      ) : null}
    </div>
  );
}
