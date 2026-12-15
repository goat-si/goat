import { CardPreview } from "../../CardPreview.tsx";
import { HostErrorText } from "../../i18n/HostErrorText";
import { useRef, useState, type CSSProperties } from "react";
import { useWebLocale } from "../../i18n/index.ts";
import { FAINT, INK, LINE, MUTED, text } from "../../providers/ui.tsx";
import {
  CARD_STYLE,
  disabledStyle,
  PRIMARY_BUTTON,
  SECONDARY_BUTTON,
  StatusPill,
} from "../projects/styles.tsx";
import { getRoutinesCopy } from "./copy.ts";
import "./routines.css";
import {
  formatRoutineSchedule,
  formatRoutineTimestamp,
  type RoutineEntry,
} from "./types.ts";

const META_GRID: CSSProperties = {
  display: "grid",
  gridTemplateColumns: "repeat(auto-fit, minmax(160px, 1fr))",
  gap: "6px 14px",
  paddingTop: 8,
  borderTop: `1px solid ${LINE}`,
};

const INLINE_LINK_BUTTON: CSSProperties = {
  background: "none",
  border: "none",
  padding: 0,
  cursor: "pointer",
  ...text(12, "var(--signal-needs, #0169CC)", 500),
};

export interface RoutineCreationCardProps {
  readonly routine: RoutineEntry;
  readonly onToggleEnabled?: (routineId: string, enabled: boolean) => Promise<void> | void;
  readonly onRunNow?: (routineId: string) => Promise<void> | void;
  readonly onOpenSettings?: (routineId: string) => void;
  readonly onOpenThread?: (threadId: string) => void;
}

/**
 * Immediate timeline card shown inside a conversation right after an agent creates a routine.
 * Surfaces the schedule, next run, attribution, and quick actions without leaving the thread.
 */
export function RoutineCreationCard({
  routine,
  onToggleEnabled,
  onRunNow,
  onOpenSettings,
  onOpenThread,
}: RoutineCreationCardProps) {
  const locale = useWebLocale();
  const copy = getRoutinesCopy(locale);

  const [toggling, setToggling] = useState(false);
  const [running, setRunning] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const inFlightRef = useRef(false);

  const busy = toggling || running;
  const scheduleText = formatRoutineSchedule(routine.schedule, locale);
  const nextRunText = !routine.enabled
    ? copy.pausedText
    : routine.schedule.type === "webhook"
      ? copy.webhookTriggerText
      : formatRoutineTimestamp(routine.nextRunAt, locale);

  const handleToggle = async () => {
    if (!onToggleEnabled || busy || inFlightRef.current) return;
    inFlightRef.current = true;
    setToggling(true);
    setError(null);
    await (async () => {
      try {
        await onToggleEnabled(routine.id, !routine.enabled);
      } catch {
        setError(copy.genericToggleError);
      }
    })().finally(() => {
      inFlightRef.current = false;
      setToggling(false);
    });
  };

  const handleRunNow = async () => {
    if (!onRunNow || busy || inFlightRef.current) return;
    inFlightRef.current = true;
    setRunning(true);
    setError(null);
    await (async () => {
      try {
        await onRunNow(routine.id);
      } catch {
        setError(copy.genericRunNowError);
      }
    })().finally(() => {
      inFlightRef.current = false;
      setRunning(false);
    });
  };

  return (
    <section
      data-routine-creation-card={routine.id}
      aria-label={`${copy.cardCreatedBadge}: ${routine.title}`}
      style={{
        ...CARD_STYLE,
        gap: 10,
        maxWidth: 680,
      }}
    >
      <div
        style={{
          display: "flex",
          alignItems: "flex-start",
          justifyContent: "space-between",
          gap: 10,
          flexWrap: "wrap",
        }}
      >
        <div style={{ display: "flex", flexDirection: "column", gap: 4, minWidth: 0 }}>
          <div style={{ display: "flex", alignItems: "center", gap: 6, flexWrap: "wrap" }}>
            <StatusPill label={copy.cardCreatedBadge} tone="info" dot />
            <StatusPill
              label={routine.enabled ? copy.enabledText : copy.pausedText}
              tone={routine.enabled ? "ready" : "muted"}
              dot
            />
          </div>
          <h3 style={{ ...text(14, INK, 600), margin: 0 }}>{routine.title}</h3>
        </div>

        {routine.createdBy === "agent" ? (
          <div
            style={{
              display: "inline-flex",
              alignItems: "center",
              gap: 6,
              flexWrap: "wrap",
              ...text(12, MUTED),
            }}
          >
            <span>{copy.createdByAgentPrefix}</span>
            {routine.createdByThreadId && onOpenThread ? (
              <>
                <span aria-hidden="true">·</span>
                <button
                  type="button"
                  data-routine-btn="link"
                  onClick={() => onOpenThread(routine.createdByThreadId ?? "")}
                  style={INLINE_LINK_BUTTON}
                >
                  {routine.createdByThreadTitle ?? copy.fallbackThreadLabel}
                </button>
              </>
            ) : null}
          </div>
        ) : null}
      </div>

      <p style={{ ...text(12, MUTED), margin: 0, maxWidth: "65ch" }}><CardPreview text={routine.prompt} /></p>

      <div style={META_GRID}>
        <div style={{ display: "flex", flexDirection: "column", gap: 2, minWidth: 0 }}>
          <span style={text(12, FAINT, 500)}>{copy.cardScheduleLabel}</span>
          <span style={{ ...text(12, INK, 500), fontVariantNumeric: "tabular-nums" }}>
            {scheduleText}
          </span>
        </div>
        <div style={{ display: "flex", flexDirection: "column", gap: 2, minWidth: 0 }}>
          <span style={text(12, FAINT, 500)}>{copy.nextRunLabel}</span>
          <span
            style={{
              ...text(12, routine.enabled ? INK : MUTED),
              fontVariantNumeric: "tabular-nums",
            }}
          >
            {nextRunText}
          </span>
        </div>
      </div>

      {error ? (
        <div role="alert" style={text(12, "var(--goat2-danger, #D83A3A)")}>
          <HostErrorText message={error} />
        </div>
      ) : null}

      <div style={{ display: "flex", alignItems: "center", gap: 8, flexWrap: "wrap" }}>
        {onToggleEnabled ? (
          <button
            type="button"
            data-routine-btn="secondary"
            disabled={busy}
            onClick={() => void handleToggle()}
            style={{ ...SECONDARY_BUTTON, ...disabledStyle(busy) }}
          >
            {routine.enabled ? copy.pauseButton : copy.resumeButton}
          </button>
        ) : null}
        {onRunNow ? (
          <button
            type="button"
            data-routine-btn="secondary"
            disabled={busy}
            onClick={() => void handleRunNow()}
            style={{ ...SECONDARY_BUTTON, ...disabledStyle(busy) }}
          >
            {running ? copy.runningNowButton : copy.runNowButton}
          </button>
        ) : null}
        {onOpenSettings ? (
          <button
            type="button"
            disabled={busy}
            onClick={() => onOpenSettings(routine.id)}
            style={{ ...PRIMARY_BUTTON, ...disabledStyle(busy) }}
          >
            {copy.cardOpenInSettingsButton}
          </button>
        ) : null}
      </div>
    </section>
  );
}
