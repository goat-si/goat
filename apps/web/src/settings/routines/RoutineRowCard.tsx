import { CardPreview } from "../../CardPreview.tsx";
import { HostErrorText } from "../../i18n/HostErrorText";
import { useRef, useState, type CSSProperties, type ReactNode } from "react";
import type { AppEventAttemptView } from "@goat2/contracts-rs";
import { useOptionalHostClient } from "../../host/HostProvider.tsx";
import type { WebLocale } from "../../i18n/index.ts";
import { FAINT, INK, LINE, MUTED, Toggle, text } from "../../providers/ui.tsx";
import {
  CARD_STYLE,
  disabledStyle,
  SECONDARY_BUTTON,
  SELECT_STYLE,
  StatusPill,
  SUBTLE_BOX_STYLE,
  type PillTone,
} from "../projects/styles.tsx";
import type { RoutinesCopy } from "./copy.ts";
import { AppEventAttemptsDrawer } from "./AppEventAttemptsDrawer.tsx";
import { listAppEventAttempts } from "./appEventHost.ts";
import {
  formatRoutineSchedule,
  formatRoutineTimestamp,
  routineBotChoices,
  type RoutineBotOption,
  type RoutineEntry,
  type RoutineLastRunStatus,
  type RoutinesMutationResult,
  type UpdateRoutineInput,
  type WebhookDeliveriesListResult,
} from "./types.ts";
import { WebhookRoutinePanel } from "./WebhookRoutinePanel.tsx";
import type {
  WebhookDeliveryRecord,
  WebhookSecretRotateResult,
  WebhookTestEventResult,
} from "./webhookPresets.ts";

const TABULAR_VALUE: CSSProperties = {
  ...text(12, INK),
  fontVariantNumeric: "tabular-nums",
};

const DANGER_BUTTON: CSSProperties = {
  ...SECONDARY_BUTTON,
  border: "1px solid var(--goat2-danger-border, #F2C9C9)",
  color: "var(--goat2-danger, #D83A3A)",
};

const INLINE_LINK_BUTTON: CSSProperties = {
  background: "none",
  border: "none",
  padding: 0,
  cursor: "pointer",
  ...text(12, "var(--fg-link)", 500),
};

export function lastRunTone(status: RoutineLastRunStatus): PillTone {
  switch (status) {
    case "succeeded":
      return "ready";
    case "running":
      return "info";
    case "failed":
      return "danger";
    default:
      return "muted";
  }
}

export interface RoutineRowCardProps {
  readonly routine: RoutineEntry;
  readonly locale: WebLocale;
  readonly copy: RoutinesCopy;
  readonly onToggleEnabled: (
    id: string,
    enabled: boolean,
  ) => Promise<RoutinesMutationResult<RoutineEntry>>;
  readonly onRunNow: (id: string) => Promise<RoutinesMutationResult<RoutineEntry>>;
  readonly onDelete: (id: string) => Promise<RoutinesMutationResult>;
  readonly onOpenThread?: (threadId: string) => void;
  /** Bots the routine can belong to. */
  readonly bots?: readonly RoutineBotOption[];
  /** Moves the routine to another bot's chat, or to no bot (a new thread per run). */
  readonly onChangeBot?: (id: string, input: UpdateRoutineInput) => Promise<RoutinesMutationResult<RoutineEntry>>;
  readonly onRotateWebhookSecret?: (
    id: string,
  ) => Promise<RoutinesMutationResult<WebhookSecretRotateResult>>;
  readonly onReplaceWebhookSigningSecret?: (
    id: string,
    secret: string,
  ) => Promise<RoutinesMutationResult<RoutineEntry>>;
  readonly onToggleCaptureMode?: (
    id: string,
    captureMode: boolean,
  ) => Promise<RoutinesMutationResult<RoutineEntry>>;
  readonly onSendWebhookTestEvent?: (
    id: string,
  ) => Promise<RoutinesMutationResult<WebhookTestEventResult>>;
  readonly onListWebhookDeliveries?: (
    id: string,
    limit?: number,
  ) => Promise<WebhookDeliveriesListResult>;
  readonly onGetWebhookDelivery?: (
    id: string,
    deliveryId: string,
  ) => Promise<RoutinesMutationResult<WebhookDeliveryRecord>>;
  readonly onReplayWebhookDelivery?: (
    id: string,
    deliveryId: string,
  ) => Promise<RoutinesMutationResult<WebhookDeliveryRecord>>;
  /** Optional single mount slot for routine pre-check configuration (`GateScriptSection`). */
  readonly preCheckSlot?: ReactNode;
}

export function RoutineRowCard({
  routine,
  locale,
  copy,
  onToggleEnabled,
  onRunNow,
  onDelete,
  onOpenThread,
  bots = [],
  onChangeBot,
  onRotateWebhookSecret,
  onReplaceWebhookSigningSecret,
  onToggleCaptureMode,
  onSendWebhookTestEvent,
  onListWebhookDeliveries,
  onGetWebhookDelivery,
  onReplayWebhookDelivery,
  preCheckSlot,
}: RoutineRowCardProps) {
  const hostClient = useOptionalHostClient();
  const [togglePending, setTogglePending] = useState(false);
  const [runPending, setRunPending] = useState(false);
  const [botPending, setBotPending] = useState(false);
  const [confirmingDelete, setConfirmingDelete] = useState(false);
  const [deletePending, setDeletePending] = useState(false);
  const [actionError, setActionError] = useState<string | null>(null);
  const [attemptsOpen, setAttemptsOpen] = useState(false);
  const [attemptsOpening, setAttemptsOpening] = useState(false);
  const [drawerInitial, setDrawerInitial] = useState<{
    readonly initialAttempts: readonly AppEventAttemptView[];
    readonly initialLoadState: "ready" | "disconnected" | "unavailable" | "error";
  } | null>(null);
  const inFlightRef = useRef(false);

  const busy = togglePending || runPending || deletePending || botPending || attemptsOpening;

  const openAttempts = async () => {
    if (attemptsOpening) return;
    setAttemptsOpening(true);
    const result = await listAppEventAttempts(hostClient, routine.id);
    setDrawerInitial(result.ok
      ? { initialAttempts: result.value, initialLoadState: "ready" }
      : { initialAttempts: [], initialLoadState: result.kind });
    setAttemptsOpening(false);
    setAttemptsOpen(true);
  };

  const handleChangeBot = async (value: string) => {
    if (!onChangeBot || busy || inFlightRef.current) return;
    const next = value.length > 0 ? value : null;
    if (next === routine.boundThreadId) return;
    inFlightRef.current = true;
    setBotPending(true);
    setActionError(null);
    await (async () => {
      try {
        // Important updates post into a chat: the host refuses to unbind such a routine unless the policy changes too.
        const input: UpdateRoutineInput =
          next === null && routine.notificationPolicy === "important_updates"
            ? { boundThreadId: null, notificationPolicy: "all_runs" }
            : { boundThreadId: next };
        const result = await onChangeBot(routine.id, input);
        if (!result.ok) {
          setActionError(result.message || copy.genericBotUpdateError);
        }
      } catch {
        setActionError(copy.genericBotUpdateError);
      }
    })().finally(() => {
      inFlightRef.current = false;
      setBotPending(false);
    });
  };
  const botChoices = routineBotChoices(bots, routine.boundThreadId, { none: copy.botNone, otherThread: copy.botOtherThread });
  const ownerLabel = botChoices.find((choice) => choice.value === (routine.boundThreadId ?? ""))?.label ?? copy.botNone;

  const handleToggle = async (nextEnabled: boolean) => {
    if (busy || inFlightRef.current) return;
    inFlightRef.current = true;
    setTogglePending(true);
    setActionError(null);
    await (async () => {
      try {
        const result = await onToggleEnabled(routine.id, nextEnabled);
        if (!result.ok) {
          setActionError(result.message || copy.genericToggleError);
        }
      } catch {
        setActionError(copy.genericToggleError);
      }
    })().finally(() => {
      inFlightRef.current = false;
      setTogglePending(false);
    });
  };

  const handleRunNow = async () => {
    if (busy || inFlightRef.current) return;
    inFlightRef.current = true;
    setRunPending(true);
    setActionError(null);
    await (async () => {
      try {
        const result = await onRunNow(routine.id);
        if (!result.ok) {
          setActionError(result.message || copy.genericRunNowError);
        }
      } catch {
        setActionError(copy.genericRunNowError);
      }
    })().finally(() => {
      inFlightRef.current = false;
      setRunPending(false);
    });
  };

  const handleConfirmDelete = async () => {
    if (deletePending || inFlightRef.current) return;
    inFlightRef.current = true;
    setDeletePending(true);
    setActionError(null);
    await (async () => {
      try {
        const result = await onDelete(routine.id);
        if (!result.ok) {
          setActionError(result.message || copy.genericDeleteError);
        }
      } catch {
        setActionError(copy.genericDeleteError);
      }
    })().finally(() => {
      inFlightRef.current = false;
      setDeletePending(false);
    });
  };

  const scheduleSummary = formatRoutineSchedule(routine.schedule, locale);
  const nextRunText = !routine.enabled
    ? copy.pausedText
    : routine.schedule.type === "webhook" || routine.schedule.type === "app_event"
      ? routine.schedule.type === "webhook" ? copy.webhookTriggerText : copy.appEvent.triggerText
      : formatRoutineTimestamp(routine.nextRunAt, locale);

  return (
    <article
      aria-label={routine.title}
      data-routine-row={routine.id}
      style={{
        ...CARD_STYLE,
        gap: 10,
      }}
    >
      <div
        style={{
          display: "flex",
          alignItems: "flex-start",
          justifyContent: "space-between",
          gap: 12,
          flexWrap: "wrap",
        }}
      >
        <div style={{ flex: "1 1 320px", minWidth: 0, display: "flex", flexDirection: "column", gap: 6 }}>
          <div style={{ display: "flex", alignItems: "center", gap: 8, flexWrap: "wrap" }}>
            <span style={text(14, INK, 600)}><CardPreview text={routine.title} /></span>
            <StatusPill label={scheduleSummary} />
            {routine.projectTitle ? <span className="rt-project" style={text(12, MUTED, 500)}><CardPreview text={routine.projectTitle} /></span> : null}
          </div>

          <p style={{ ...text(12, MUTED), margin: 0, maxWidth: "65ch" }}><CardPreview text={routine.prompt} /></p>

          {routine.createdBy === "agent" ? (
            <div
              data-routine-attribution={routine.id}
              style={{ display: "inline-flex", alignItems: "center", gap: 6, flexWrap: "wrap", ...text(12, MUTED) }}
            >
              <span>{copy.createdByAgentPrefix}</span>
              {routine.createdByThreadId ? (
                <>
                  <span aria-hidden="true">·</span>
                  {onOpenThread ? (
                    <button
                      type="button"
                      data-routine-btn="link"
                      onClick={() => onOpenThread(routine.createdByThreadId ?? "")}
                      style={INLINE_LINK_BUTTON}
                    >
                      {routine.createdByThreadTitle ?? copy.fallbackThreadLabel}
                    </button>
                  ) : (
                    <span>{routine.createdByThreadTitle ?? copy.fallbackThreadLabel}</span>
                  )}
                </>
              ) : null}
            </div>
          ) : null}
        </div>

        <div style={{ display: "flex", alignItems: "center", gap: 10, maxWidth: "100%", flexWrap: "wrap" }}>
          <Toggle
            on={routine.enabled}
            disabled={busy}
            label={copy.toggleLabel(routine.title)}
            onChange={(next) => void handleToggle(next)}
          />
          {/* Another computer's attempts are read there: that command does not cross. */}
          {routine.schedule.type === "app_event" && routine.computer?.isLocal !== false ? (
            <button type="button" data-app-event-attempts-open="" disabled={busy} onClick={() => void openAttempts()} style={{ ...SECONDARY_BUTTON, ...disabledStyle(busy) }}>
              {attemptsOpening ? copy.appEvent.attemptsLoading : copy.appEvent.attemptsButton}
            </button>
          ) : null}
          <button
            type="button"
            data-routine-btn="secondary"
            disabled={busy || routine.lastRunStatus === "running"}
            onClick={() => void handleRunNow()}
            style={{
              ...SECONDARY_BUTTON,
              ...disabledStyle(busy || routine.lastRunStatus === "running"),
            }}
          >
            {runPending ? copy.runningNowButton : copy.runNowButton}
          </button>
          <button
            type="button"
            data-routine-btn="danger"
            disabled={busy}
            onClick={() => {
              setActionError(null);
              setConfirmingDelete((prev) => !prev);
            }}
            style={{ ...DANGER_BUTTON, ...disabledStyle(busy) }}
          >
            {copy.deleteButton}
          </button>
        </div>
      </div>

      <div
        style={{
          display: "grid",
          gridTemplateColumns: "repeat(auto-fit, minmax(170px, 1fr))",
          gap: "8px 16px",
          paddingTop: 8,
          borderTop: `1px solid ${LINE}`,
        }}
      >
        <div style={{ display: "flex", flexDirection: "column", gap: 3, minWidth: 0 }}>
          <span style={text(12, FAINT, 500)}>{copy.nextRunLabel}</span>
          <span style={{ ...TABULAR_VALUE, color: routine.enabled ? INK : MUTED }}>
            {nextRunText}
          </span>
        </div>

        {([["start", copy.startLabel, routine.startsAt], ["end", copy.endLabel, routine.expiresAt]] as const).map(([edge, label, at]) =>
          at ? (
            <div key={edge} data-routine-window={edge} style={{ display: "flex", flexDirection: "column", gap: 3, minWidth: 0 }}>
              <span style={text(12, FAINT, 500)}>{label}</span>
              <span style={{ ...TABULAR_VALUE, color: MUTED }}>{formatRoutineTimestamp(at, locale)}</span>
            </div>
          ) : null,
        )}

        <div style={{ display: "flex", flexDirection: "column", gap: 3, minWidth: 0 }}>
          <span style={text(12, FAINT, 500)}>{copy.lastRunLabel}</span>
          <div style={{ display: "flex", alignItems: "center", gap: 8, flexWrap: "wrap" }}>
            <StatusPill
              label={copy.lastRunStatuses[routine.lastRunStatus]}
              tone={lastRunTone(routine.lastRunStatus)}
              dot
            />
            {routine.lastRunAt ? (
              <span style={{ ...TABULAR_VALUE, color: MUTED }}>
                {formatRoutineTimestamp(routine.lastRunAt, locale)}
              </span>
            ) : null}
            {routine.lastRunThreadId && onOpenThread ? (
              <button
                type="button"
                data-routine-btn="link"
                onClick={() => onOpenThread(routine.lastRunThreadId ?? "")}
                style={INLINE_LINK_BUTTON}
              >
                {copy.openLastRunThreadButton}
              </button>
            ) : null}
          </div>
        </div>

        <div style={{ display: "flex", flexDirection: "column", gap: 3, minWidth: 0 }}>
          <span style={text(12, FAINT, 500)}>{copy.notificationsLabel}</span>
          <span style={text(12, MUTED)}>
            {copy.notificationPolicies[routine.notificationPolicy]}
          </span>
        </div>

        <div data-routine-owner={routine.id} style={{ display: "flex", flexDirection: "column", gap: 3, minWidth: 0 }}>
          <span style={text(12, FAINT, 500)}>{copy.botFieldLabel}</span>
          {onChangeBot ? (
            <select
              className="goat2-select"
              data-routine-bot-select=""
              aria-label={copy.botSelectLabel(routine.title)}
              aria-busy={botPending || undefined}
              value={routine.boundThreadId ?? ""}
              disabled={busy}
              onChange={(event) => void handleChangeBot(event.target.value)}
              style={{ ...SELECT_STYLE, height: 28, maxWidth: "100%", padding: "3px 28px 3px 8px", ...disabledStyle(busy) }}
            >
              {botChoices.map((choice) => (
                <option key={choice.value} value={choice.value}>
                  {choice.label}
                </option>
              ))}
            </select>
          ) : (
            <span style={text(12, INK)}>{ownerLabel}</span>
          )}
        </div>
      </div>

      {preCheckSlot ?? null}

      {routine.schedule.type === "webhook" ? (
        <WebhookRoutinePanel
          routine={routine}
          schedule={routine.schedule}
          locale={locale}
          copy={copy}
          disabled={busy}
          {...(onRotateWebhookSecret ? { onRotateSecret: onRotateWebhookSecret } : {})}
          {...(onReplaceWebhookSigningSecret
            ? { onReplaceSigningSecret: onReplaceWebhookSigningSecret }
            : {})}
          {...(onToggleCaptureMode ? { onToggleCaptureMode } : {})}
          {...(onSendWebhookTestEvent ? { onSendTestEvent: onSendWebhookTestEvent } : {})}
          {...(onListWebhookDeliveries ? { onListDeliveries: onListWebhookDeliveries } : {})}
          {...(onGetWebhookDelivery ? { onGetDelivery: onGetWebhookDelivery } : {})}
          {...(onReplayWebhookDelivery ? { onReplayDelivery: onReplayWebhookDelivery } : {})}
          {...(onOpenThread ? { onOpenThread } : {})}
        />
      ) : null}

      {routine.lastRunStatus === "failed" && routine.lastRunError ? (
        <div
          role="alert"
          style={{
            ...SUBTLE_BOX_STYLE,
            border: "1px solid var(--goat2-danger-border, #F2C9C9)",
            ...text(12, "var(--goat2-danger, #D83A3A)"),
          }}
        >
          <CardPreview text={routine.lastRunError} />
        </div>
      ) : null}

      {actionError ? (
        <div role="alert" style={text(12, "var(--goat2-danger, #D83A3A)")}>
          <HostErrorText message={actionError} />
        </div>
      ) : null}

      {confirmingDelete ? (
        <div
          role="region"
          aria-label={copy.confirmDeleteButton}
          style={{
            ...SUBTLE_BOX_STYLE,
            border: "1px solid var(--goat2-danger-border, #F2C9C9)",
          }}
        >
          <div style={{ ...text(12, INK), maxWidth: "65ch" }}>
            {copy.deleteConfirmPrompt(routine.title)}
          </div>
          <div style={{ display: "flex", alignItems: "center", gap: 8, flexWrap: "wrap" }}>
            <button
              type="button"
              data-routine-btn="danger"
              disabled={deletePending}
              onClick={() => void handleConfirmDelete()}
              style={{ ...DANGER_BUTTON, ...disabledStyle(deletePending) }}
            >
              {deletePending ? copy.deletingButton : copy.confirmDeleteButton}
            </button>
            <button
              type="button"
              data-routine-btn="secondary"
              disabled={deletePending}
              onClick={() => setConfirmingDelete(false)}
              style={{ ...SECONDARY_BUTTON, ...disabledStyle(deletePending) }}
            >
              {copy.cancelButton}
            </button>
          </div>
        </div>
      ) : null}
      {attemptsOpen && drawerInitial && routine.schedule.type === "app_event" ? (
        <AppEventAttemptsDrawer
          scheduledTaskId={routine.id}
          title={routine.title}
          locale={locale}
          copy={copy}
          hostClient={hostClient}
          {...drawerInitial}
          onClose={() => setAttemptsOpen(false)}
        />
      ) : null}
    </article>
  );
}
