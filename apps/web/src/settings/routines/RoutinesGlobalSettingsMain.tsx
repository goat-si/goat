import { useEffect, useId, useRef, useState, type CSSProperties, type FormEvent, type KeyboardEvent } from "react";
import { useOptionalHostClient } from "../../host/HostProvider.tsx";
import { useWebLocale } from "../../i18n/index.ts";
import { FAINT, INK, MUTED, text } from "../../providers/ui.tsx";
import {
  CARD_STYLE,
  CardHeader,
  INPUT_STYLE,
  PAGE_SHELL,
  PRIMARY_BUTTON,
  SECONDARY_BUTTON,
  SEGMENT_TRACK,
  segmentButtonStyle,
  SELECT_STYLE,
  SUBTLE_BOX_STYLE,
} from "../projects/styles.tsx";
import { getRoutinesCopy } from "./copy.ts";
import { PublicWebhookAddressCard } from "./PublicWebhookAddressCard.tsx";
import {
  CREATABLE_SCHEDULE_TYPES,
  loadRoutinesGlobalSettings,
  resetRoutinesGlobalSettings,
  saveRoutinesGlobalSettings,
  type RoutinesGlobalSettings,
} from "./globalSettings.ts";
import {
  probeRoutinesHostAvailability,
  type RoutinesHostAvailability,
} from "./hostAdapter.ts";
import {
  validateTimeOfDay,
  type RoutineNotificationPolicy,
  type RoutineScheduleType,
} from "./types.ts";
import "./routines.css";
import { useImeSafeFormProps } from "../../ui-state/imeForm.ts";

const WIDE_PAGE_COLUMN: CSSProperties = {
  boxSizing: "border-box",
  width: "100%",
  maxWidth: 960,
  padding: "28px 32px 48px",
  display: "flex",
  flexDirection: "column",
  gap: 18,
};

const FORM_GRID: CSSProperties = {
  display: "grid",
  gridTemplateColumns: "repeat(auto-fit, minmax(220px, 1fr))",
  gap: 12,
};

const FIELD_STYLE: CSSProperties = {
  display: "flex",
  flexDirection: "column",
  gap: 5,
  minWidth: 0,
};

const SCHEDULE_TYPES: readonly RoutineScheduleType[] = CREATABLE_SCHEDULE_TYPES;
const NOTIFICATION_POLICIES: readonly RoutineNotificationPolicy[] = [
  "important_updates",
  "all_runs",
  "failed_runs_only",
];

export interface RoutinesGlobalSettingsMainProps {
  readonly onOpenRoutines?: () => void;
  readonly embedded?: boolean;
}

export function RoutinesGlobalSettingsMain({
  onOpenRoutines,
  embedded = false,
}: RoutinesGlobalSettingsMainProps = {}) {
  const imeForm = useImeSafeFormProps();
  const locale = useWebLocale();
  const copy = getRoutinesCopy(locale);
  const hostClient = useOptionalHostClient();
  const idPrefix = useId();
  const scheduleRadioRefs = useRef<Array<HTMLButtonElement | null>>([]);

  const initial = loadRoutinesGlobalSettings();
  const [scheduleType, setScheduleType] = useState<RoutineScheduleType>(
    initial.defaultScheduleType,
  );
  const [intervalMinutes, setIntervalMinutes] = useState(
    String(initial.defaultIntervalMinutes),
  );
  const [timeOfDay, setTimeOfDay] = useState(initial.defaultTimeOfDay);
  const [notificationPolicy, setNotificationPolicy] =
    useState<RoutineNotificationPolicy>(initial.defaultNotificationPolicy);
  const [intervalError, setIntervalError] = useState<string | null>(null);
  const [timeError, setTimeError] = useState<string | null>(null);
  const [statusNotice, setStatusNotice] = useState<string | null>(null);
  const [hostStatus, setHostStatus] = useState<RoutinesHostAvailability | "checking">(
    "checking",
  );

  // oxlint-disable-next-line goat/react-effect-budget -- probes connected host scheduler capability on mount without dispatching unsupported WS frames
  useEffect(() => {
    let active = true;
    setHostStatus("checking");
    void probeRoutinesHostAvailability(hostClient).then((availability) => {
      if (active) setHostStatus(availability);
    });
    return () => {
      active = false;
    };
  }, [hostClient]);

  const handleSave = (event: FormEvent<HTMLFormElement>) => {
    event.preventDefault();
    const parsedInterval = Number(intervalMinutes.trim());
    const nextIntervalError =
      !Number.isFinite(parsedInterval) ||
      !Number.isInteger(parsedInterval) ||
      parsedInterval < 1 ||
      parsedInterval > 43_200
        ? copy.intervalInvalidError
        : null;
    const normalizedTime = validateTimeOfDay(timeOfDay);
    const nextTimeError = normalizedTime ? null : copy.timeInvalidError;

    setIntervalError(nextIntervalError);
    setTimeError(nextTimeError);
    if (nextIntervalError || nextTimeError || !normalizedTime) {
      setStatusNotice(null);
      return;
    }

    const saved: RoutinesGlobalSettings = saveRoutinesGlobalSettings({
      defaultScheduleType: scheduleType,
      defaultIntervalMinutes: parsedInterval,
      defaultTimeOfDay: normalizedTime,
      defaultNotificationPolicy: notificationPolicy,
    });
    setScheduleType(saved.defaultScheduleType);
    setIntervalMinutes(String(saved.defaultIntervalMinutes));
    setTimeOfDay(saved.defaultTimeOfDay);
    setNotificationPolicy(saved.defaultNotificationPolicy);
    setStatusNotice(copy.globalSavedNotice);
  };

  const handleReset = () => {
    const defaults = resetRoutinesGlobalSettings();
    setScheduleType(defaults.defaultScheduleType);
    setIntervalMinutes(String(defaults.defaultIntervalMinutes));
    setTimeOfDay(defaults.defaultTimeOfDay);
    setNotificationPolicy(defaults.defaultNotificationPolicy);
    setIntervalError(null);
    setTimeError(null);
    setStatusNotice(copy.globalResetNotice);
  };

  const intervalId = `${idPrefix}-interval`;
  const timeId = `${idPrefix}-time`;
  const policyId = `${idPrefix}-policy`;

  const hostStatusText =
    hostStatus === "checking"
      ? copy.globalHostStatusChecking
      : hostStatus === "available"
        ? copy.globalHostStatusAvailable
        : hostStatus === "disconnected"
          ? copy.globalHostStatusDisconnected
          : copy.globalHostStatusUnavailable;

  const handleScheduleKeyDown = (event: KeyboardEvent<HTMLButtonElement>, idx: number) => {
    let nextIdx: number | null = null;
    if (event.key === "ArrowRight" || event.key === "ArrowDown") nextIdx = (idx + 1) % SCHEDULE_TYPES.length;
    else if (event.key === "ArrowLeft" || event.key === "ArrowUp") nextIdx = (idx - 1 + SCHEDULE_TYPES.length) % SCHEDULE_TYPES.length;
    else if (event.key === "Home") nextIdx = 0;
    else if (event.key === "End") nextIdx = SCHEDULE_TYPES.length - 1;
    if (nextIdx === null) return;
    const nextItem = SCHEDULE_TYPES[nextIdx];
    if (!nextItem) return;
    event.preventDefault();
    setScheduleType(nextItem);
    scheduleRadioRefs.current[nextIdx]?.focus();
  };

  const innerContent = (
      <div style={embedded ? { boxSizing: "border-box", width: "100%", padding: "16px 20px 20px", display: "flex", flexDirection: "column", gap: 16 } : WIDE_PAGE_COLUMN}>
        <header
          style={{
            display: "flex",
            alignItems: "flex-start",
            justifyContent: "space-between",
            gap: 16,
            flexWrap: "wrap",
          }}
        >
          <div style={{ display: "flex", flexDirection: "column", gap: 4, minWidth: 0 }}>
            {embedded ? (
              <h2 style={{ ...text(15, INK, 600), margin: 0 }}>{copy.globalTitle}</h2>
            ) : (
              <h1 style={{ ...text(20, INK, 600), margin: 0 }}>{copy.globalTitle}</h1>
            )}
            <p style={{ ...text(13, MUTED), margin: 0, maxWidth: "65ch" }}>
              {copy.globalSubtitle}
            </p>
          </div>
          {onOpenRoutines ? (
            <button
              type="button"
              data-open-rail-routines=""
              data-routine-btn="primary"
              onClick={onOpenRoutines}
              style={PRIMARY_BUTTON}
            >
              {copy.openRoutinesButton}
            </button>
          ) : null}
        </header>

        <section
          aria-label={copy.globalManagerHintTitle}
          style={{
            ...SUBTLE_BOX_STYLE,
            padding: "12px 14px",
          }}
        >
          <div style={text(12, INK, 600)}>{copy.globalManagerHintTitle}</div>
          <p style={{ ...text(12, MUTED), margin: 0, maxWidth: "65ch" }}>
            {copy.globalManagerHintBody}
          </p>
        </section>

        {statusNotice ? (
          <div
            role="status"
            aria-live="polite"
            style={{
              ...SUBTLE_BOX_STYLE,
              flexDirection: "row",
              alignItems: "center",
              justifyContent: "space-between",
              padding: "8px 12px",
            }}
          >
            <span style={text(12, INK)}>{statusNotice}</span>
            <button
              type="button"
              data-routine-btn="secondary"
              onClick={() => setStatusNotice(null)}
              style={{ ...SECONDARY_BUTTON, padding: "2px 8px" }}
            >
              {copy.closeFormButton}
            </button>
          </div>
        ) : null}

        <section aria-label={copy.globalDefaultsTitle} style={CARD_STYLE}>
          <CardHeader
            title={copy.globalDefaultsTitle}
            description={copy.globalDefaultsSubtitle}
          />
          <form {...imeForm}
            onSubmit={handleSave}
            noValidate
            style={{ display: "flex", flexDirection: "column", gap: 14 }}
          >
            <div style={FIELD_STYLE}>
              <span style={text(12, INK, 500)}>{copy.globalDefaultTriggerLabel}</span>
              <div
                role="radiogroup"
                aria-label={copy.globalDefaultTriggerLabel}
                style={SEGMENT_TRACK}
              >
                {SCHEDULE_TYPES.map((item, idx) => {
                  const active = scheduleType === item;
                  return (
                    <button
                      key={item}
                      ref={(el) => {
                        scheduleRadioRefs.current[idx] = el;
                      }}
                      type="button"
                      role="radio"
                      aria-checked={active}
                      tabIndex={active ? 0 : -1}
                      onKeyDown={(event) => handleScheduleKeyDown(event, idx)}
                      onClick={() => setScheduleType(item)}
                      style={segmentButtonStyle(active)}
                    >
                      {copy.scheduleTypes[item]}
                    </button>
                  );
                })}
              </div>
            </div>

            <div style={FORM_GRID}>
              <div style={FIELD_STYLE}>
                <label htmlFor={intervalId} style={text(12, INK, 500)}>
                  {copy.globalDefaultIntervalLabel}
                </label>
                <input
                  id={intervalId}
                  name="defaultIntervalMinutes"
                  type="number"
                  min={1}
                  step={1}
                  value={intervalMinutes}
                  aria-invalid={intervalError !== null}
                  onChange={(event) => {
                    setIntervalMinutes(event.target.value);
                    if (intervalError) setIntervalError(null);
                  }}
                  style={{ ...INPUT_STYLE, maxWidth: 200, fontVariantNumeric: "tabular-nums" }}
                />
                {intervalError ? (
                  <div role="alert" style={text(12, "var(--goat2-danger, #D83A3A)")}>
                    {intervalError}
                  </div>
                ) : (
                  <div style={text(12, FAINT)}>{copy.intervalMinutesHint}</div>
                )}
              </div>

              <div style={FIELD_STYLE}>
                <label htmlFor={timeId} style={text(12, INK, 500)}>
                  {copy.globalDefaultTimeLabel}
                </label>
                <input
                  id={timeId}
                  name="defaultTimeOfDay"
                  type="text"
                  inputMode="numeric"
                  value={timeOfDay}
                  placeholder="09:00"
                  aria-invalid={timeError !== null}
                  onChange={(event) => {
                    setTimeOfDay(event.target.value);
                    if (timeError) setTimeError(null);
                  }}
                  style={{ ...INPUT_STYLE, maxWidth: 180, fontVariantNumeric: "tabular-nums" }}
                />
                {timeError ? (
                  <div role="alert" style={text(12, "var(--goat2-danger, #D83A3A)")}>
                    {timeError}
                  </div>
                ) : (
                  <div style={text(12, FAINT)}>{copy.timeOfDayHint}</div>
                )}
              </div>

              <div style={FIELD_STYLE}>
                <label htmlFor={policyId} style={text(12, INK, 500)}>
                  {copy.globalDefaultNotificationLabel}
                </label>
                <select
                  className="goat2-select"
                  id={policyId}
                  name="defaultNotificationPolicy"
                  value={notificationPolicy}
                  onChange={(event) =>
                    setNotificationPolicy(event.target.value as RoutineNotificationPolicy)
                  }
                  style={{ ...SELECT_STYLE, height: 32, padding: "5px 28px 5px 9px" }}
                >
                  {NOTIFICATION_POLICIES.map((policy) => (
                    <option key={policy} value={policy}>
                      {copy.notificationPolicies[policy]}
                    </option>
                  ))}
                </select>
              </div>
            </div>

            <div style={{ display: "flex", alignItems: "center", justifyContent: "flex-end", gap: 8 }}>
              <button
                type="button"
                data-routine-btn="secondary"
                onClick={handleReset}
                style={SECONDARY_BUTTON}
              >
                {copy.globalResetButton}
              </button>
              <button type="submit" data-routine-btn="primary" style={PRIMARY_BUTTON}>
                {copy.globalSaveButton}
              </button>
            </div>
          </form>
        </section>

        <PublicWebhookAddressCard />

        <section
          data-routines-host-status={hostStatus}
          aria-label={copy.globalHostStatusTitle}
          style={CARD_STYLE}
        >
          <div style={text(14, INK, 600)}>{copy.globalHostStatusTitle}</div>
          <p style={{ ...text(13, MUTED), margin: 0, maxWidth: "65ch" }}>{hostStatusText}</p>
        </section>
      </div>
  );

  if (embedded) {
    return (
      <section data-routines-global-settings="" aria-label={copy.globalTitle}>
        {innerContent}
      </section>
    );
  }

  return (
    <main data-routines-global-settings="" aria-label={copy.globalTitle} style={PAGE_SHELL}>
      {innerContent}
    </main>
  );
}
