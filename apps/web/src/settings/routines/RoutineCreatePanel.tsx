import { HostErrorText } from "../../i18n/HostErrorText";
import { useId, useRef, useState, type CSSProperties, type FormEvent, type KeyboardEvent } from "react";
import type { AppEventCatalogItem, MachineRef } from "@goat2/contracts-rs";
import { useOptionalHostClient } from "../../host/HostProvider.tsx";
import type { HostClient } from "../../host/client.ts";
import { t, webT, type WebLocale } from "../../i18n/index.ts";
import { FAINT, INK, MUTED, text } from "../../providers/ui.tsx";
import {
  CARD_STYLE,
  CardHeader,
  disabledStyle,
  INPUT_STYLE,
  PRIMARY_BUTTON,
  SECONDARY_BUTTON,
  SELECT_STYLE,
} from "../projects/styles.tsx";
import { getRoutinesCopy, type RoutinesCopy } from "./copy.ts";
import { AppEventTriggerForm } from "./AppEventTriggerForm.tsx";
import { routineBotOptions } from "./botOptions.ts";
import { readRemoteRoutineBots } from "./computerRoutines.ts";
import { listAppEventCatalog } from "./appEventHost.ts";
import { GateScriptSection, parseGateTimeoutSecondsToMs } from "./GateScriptSection.tsx";
import { CREATABLE_SCHEDULE_TYPES } from "./globalSettings.ts";
import type { RoutineStarterTemplate } from "./starterTemplates.ts";
import { WebhookFilterBuilder } from "./WebhookFilterBuilder.tsx";
import { WebhookPresetPicker } from "./WebhookPresetPicker.tsx";
import { editableWebhookFilter, generateWebhookSigningSecret } from "./webhookHostCodec.ts";
import { allowedNotificationPolicies, formatRoutineSchedule, getWeekdayLabels, routineBotChoices,
  type CreateRoutineInput, type RoutineBotOption, type RoutineEntry, type RoutineNotificationPolicy,
  type RoutineScheduleType, type RoutinesMutationResult, type RoutinesStorePort,
} from "./types.ts";
import type { RoutinesController } from "./useRoutinesController.ts";
import { draftComputer, initialRoutineForm, policyFor, routineChanges, routineTrigger, type RoutineForm, type RoutineFormComputer } from "./routineForm.ts";
import { Dialog, DialogHeader, DialogPopup, DialogTitle } from "../../components/ui/dialog.tsx";
import "./routines.css";
import { useImeSafeFormProps } from "../../ui-state/imeForm.ts";
import { useKeptForm } from "../../ui-state/keptText.ts";
import { routineFormPlace } from "./routineFormPlace.ts";

const FIELD_STYLE: CSSProperties = {
  display: "flex",
  flexDirection: "column",
  gap: 5,
  minWidth: 0,
};

const FORM_GRID: CSSProperties = {
  display: "grid",
  gridTemplateColumns: "repeat(auto-fit, minmax(240px, 1fr))",
  gap: 12,
};

const ERROR_TEXT: CSSProperties = {
  ...text(12, "var(--goat2-danger, #D83A3A)"),
};

const SCHEDULE_TYPES: readonly RoutineScheduleType[] = [...CREATABLE_SCHEDULE_TYPES, "app_event"];
/** What another computer can be given from here: a webhook's secret and an app connection stay on their own computer. */
const REMOTE_SCHEDULE_TYPES: readonly RoutineScheduleType[] = ["interval", "fixed_time"];

interface RoutinePanelProps {
  readonly locale: WebLocale;
  readonly copy?: RoutinesCopy;
  readonly bots?: readonly RoutineBotOption[];
  /** The bot chat the form starts bound to (opened from that bot's Home); no bot when omitted. */
  readonly initialBotThreadId?: string | null;
  /** Optional empty-state starter template that pre-fills the form fields on mount. */
  readonly initialTemplate?: RoutineStarterTemplate | null;
  /** The computers to choose from; none when only this one can run it. */
  readonly computers?: readonly RoutineFormComputer[];
  readonly hostClient?: HostClient | null;
  readonly remoteMachine?: MachineRef | null;
  readonly blocked?: string | null;
  readonly editPlace?: string | undefined;
  readonly onRetry?: (() => void) | undefined;
  readonly onCancel: () => void;
}

interface EditProps {
  readonly editing: RoutineEntry;
  readonly onUpdate: RoutinesStorePort["updateRoutine"];
  readonly onSubmit?: never;
}
export type RoutineEditProps = RoutinePanelProps & EditProps;
export type RoutineCreatePanelProps = RoutinePanelProps & (EditProps | {
  readonly editing?: never;
  readonly onUpdate?: never;
  readonly onSubmit: (input: CreateRoutineInput) => Promise<RoutinesMutationResult<RoutineEntry>>;
});

export function routineEditStatus(editing: RoutineEntry, { routines, loadState, retry }: RoutinesController) {
  if (loadState.kind === "loading") return { blocked: webT("settings.routines.loadingLabel") };
  const owner = editing.computer;
  const listed = routines.some((row) => row.id === editing.id &&
    (owner?.isLocal === false ? row.computer?.nodeId === owner.nodeId : row.computer?.isLocal !== false));
  if (listed) return {};
  const failed = loadState.kind === "ready"
    ? loadState.computers?.find((item) => item.computer.nodeId === owner?.nodeId)?.problem
    : loadState.message;
  return { blocked: failed || webT("settings.routines.error.updateFailed"), onRetry: retry };
}

function useRoutineOptions(
  hostClient: HostClient | null, remoteMachine: MachineRef | null | undefined, ownBots: readonly RoutineBotOption[] | undefined,
  editing: boolean, showEvents: boolean,
) {
  const [ownerBots, setOwnerBots] = useState<readonly RoutineBotOption[]>(() =>
    editing && !ownBots && !remoteMachine && hostClient ? routineBotOptions(hostClient.getSnapshot().state.bots) : []);
  const [appEventCatalog, setAppEventCatalog] = useState<readonly AppEventCatalogItem[]>([]);
  const [catalogState, setCatalogState] = useState<"loading" | "ready" | "disconnected" | "unavailable" | "error">("loading");
  const catalogRequestRef = useRef(0);
  const loadAppEventCatalog = async () => {
    const request = ++catalogRequestRef.current;
    setCatalogState("loading");
    const result = await listAppEventCatalog(hostClient);
    if (request !== catalogRequestRef.current) return;
    if (result.ok) {
      setAppEventCatalog(result.value);
      setCatalogState("ready");
    } else {
      setCatalogState(result.kind);
    }
  };

  // A kept form that waits on an app event opens with that choice made, so its events are read when the form appears.
  const catalogAsked = useRef(false);
  const readKeptCatalog = (form: HTMLFormElement | null) => {
    if (form === null || catalogAsked.current) return;
    catalogAsked.current = true;
    if (remoteMachine && hostClient && !ownBots) void readRemoteRoutineBots(hostClient, remoteMachine).then(setOwnerBots);
    if (showEvents) void loadAppEventCatalog();
  };

  return { ownerBots, appEventCatalog, catalogState, readKeptCatalog, loadAppEventCatalog };
}

export function RoutineCreatePanel({ locale, copy = getRoutinesCopy(locale), bots: ownBots, initialBotThreadId = null, initialTemplate = null,
  computers = [], hostClient: hostClientProp, remoteMachine, blocked, editPlace, onRetry, onSubmit, onCancel, editing, onUpdate }: RoutineCreatePanelProps) {
  const contextHostClient = useOptionalHostClient();
  const hostClient = hostClientProp === undefined ? contextHostClient : hostClientProp;
  const imeForm = useImeSafeFormProps();
  const idPrefix = useId();
  const titleId = `${idPrefix}-title`;
  const promptId = `${idPrefix}-prompt`;
  const intervalId = `${idPrefix}-interval`;
  const timeId = `${idPrefix}-time`;
  const policyId = `${idPrefix}-policy`;
  const botId = `${idPrefix}-bot`;
  const computerFieldId = `${idPrefix}-computer`;

  const [initial] = useState(() => initialRoutineForm(computers, initialBotThreadId, initialTemplate, editing));
  const place = editing ? editPlace ?? null : routineFormPlace(initialBotThreadId, initialTemplate?.id ?? null);
  const form = useKeptForm<RoutineForm & { base?: RoutineForm }>(place, editPlace ? { ...initial, base: initial } : initial);
  const start = form.values.base ?? initial;
  const {
    botThreadId, title, prompt, scheduleType: keptScheduleType, intervalMinutes, timeOfDay, weekdays, webhookPreset, webhookHeader,
    webhookPrefix, webhookEncoding, webhookFilters, appEventValue, gateScript, gateTimeoutSeconds, notificationPolicy,
  } = form.values;
  const chosen = form.values.computer;
  const computer = computers.find((item) => item.nodeId === chosen?.nodeId) ?? null;
  // The draft's computer is offline, too old or gone. It stays named and the form waits for another choice. A page that
  // knows only this computer lists none, and this computer's own draft goes on there.
  const goneComputer = computer === null && chosen !== null && !(chosen.isLocal && computers.length === 0) ? chosen : null;
  const remote = !!remoteMachine || (editing?.computer ?? chosen)?.isLocal === false;
  const scheduleTypes = remote ? REMOTE_SCHEDULE_TYPES : SCHEDULE_TYPES;
  const fixedTrigger = remote && editing && !scheduleTypes.includes(editing.schedule.type);
  const scheduleType = fixedTrigger || scheduleTypes.includes(keptScheduleType) ? keptScheduleType : "interval";
  const { ownerBots, appEventCatalog, catalogState, readKeptCatalog, loadAppEventCatalog } = useRoutineOptions(
    hostClient, remoteMachine, ownBots, !!editing, !fixedTrigger && scheduleType === "app_event",
  );
  const bots = computer?.bots ?? (goneComputer ? [] : ownBots ?? ownerBots);
  const setComputer = form.set("computer");
  const setBotThreadId = form.set("botThreadId");
  const setTitle = form.set("title");
  const setPrompt = form.set("prompt");
  const setScheduleType = form.set("scheduleType");
  const setIntervalMinutes = form.set("intervalMinutes");
  const setTimeOfDay = form.set("timeOfDay");
  const setWeekdays = form.set("weekdays");
  const setWebhookPreset = form.set("webhookPreset");
  const setWebhookHeader = form.set("webhookHeader");
  const setWebhookPrefix = form.set("webhookPrefix");
  const setWebhookEncoding = form.set("webhookEncoding");
  const setWebhookFilters = form.set("webhookFilters");
  const setAppEventValue = form.set("appEventValue");
  const setGateScript = form.set("gateScript");
  const setGateTimeoutSeconds = form.set("gateTimeoutSeconds");
  const setNotificationPolicy = form.set("notificationPolicy");
  // The signing secret stays in this open form alone (never in the kept fields above).
  const [webhookSecret, setWebhookSecret] = useState("");
  const [webhookSecretError, setWebhookSecretError] = useState<string | null>(null);
  const [webhookFilterError, setWebhookFilterError] = useState<string | null>(null);
  const [gateError, setGateError] = useState<string | null>(null);
  const botChoices = routineBotChoices(bots, botThreadId, { none: copy.botNone, otherThread: copy.botOtherThread });
  const policies = allowedNotificationPolicies(botThreadId, editing?.freshSession && !editing.boundThreadId);
  const chooseBot = (value: string) => {
    const next = value.length > 0 ? value : null;
    setBotThreadId(next);
    setNotificationPolicy((policy) => policyFor(policy, next));
  };

  const chooseComputer = (nodeId: string) => {
    setComputer(draftComputer(computers.find((item) => item.nodeId === nodeId)));
    // The other computer has its own bots.
    chooseBot("");
  };

  const [submitting, setSubmitting] = useState(false);
  const submittingRef = useRef(false);
  const [titleError, setTitleError] = useState<string | null>(null);
  const [promptError, setPromptError] = useState<string | null>(null);
  const [scheduleError, setScheduleError] = useState<string | null>(null);
  const [formError, setFormError] = useState<string | null>(null);

  const weekdayLabels = getWeekdayLabels(locale);

  const previousEvent = editing?.schedule.type === "app_event" ? editing.schedule : null;
  const selectedEvent = previousEvent && appEventValue === start.appEventValue
    ? { ...appEventValue, connection: appEventCatalog.find((item) =>
      item.provider === previousEvent.provider && item.connectionId === previousEvent.connectionId) ?? null }
    : appEventValue;
  const chooseScheduleType = (next: RoutineScheduleType) => {
    setScheduleType(next);
    setScheduleError(null);
    setWebhookSecretError(null);
    if (next !== "webhook") setWebhookSecret("");
    setWebhookFilterError(null);
    if (next === "app_event") void loadAppEventCatalog();
  };

  const toggleWeekday = (dayIndex: number) => {
    setWeekdays((prev) =>
      prev.includes(dayIndex) ? prev.filter((item) => item !== dayIndex) : [...prev, dayIndex],
    );
  };

  const handleSubmit = async (event: FormEvent<HTMLFormElement>) => {
    event.preventDefault();
    if (submitting || submittingRef.current || goneComputer || blocked) return;

    const trimmedTitle = title.trim();
    const trimmedPrompt = prompt.trim();
    const nextTitleError = trimmedTitle.length === 0 ? copy.titleRequiredError : null;
    const nextPromptError = trimmedPrompt.length === 0 ? copy.promptRequiredError : null;

    const { schedule, nextScheduleError, nextSecretError, nextFilterError } = routineTrigger(
      { ...form.values, scheduleType }, start, editing?.schedule, webhookSecret, appEventCatalog, copy,
    );

    const trimmedGateScript = gateScript.trim();
    let gateTimeoutMs: number | null = null;
    let nextGateError: string | null = null;
    if (trimmedGateScript.length > 0) {
      const parsedTimeout = parseGateTimeoutSecondsToMs(gateTimeoutSeconds);
      if (!parsedTimeout.ok) {
        nextGateError = t("settings.routines.gate.timeoutInvalidError", undefined, locale);
      } else {
        gateTimeoutMs = parsedTimeout.ms;
      }
    }

    setTitleError(nextTitleError);
    setPromptError(nextPromptError);
    setScheduleError(nextScheduleError);
    setWebhookSecretError(nextSecretError);
    setWebhookFilterError(nextFilterError);
    setGateError(nextGateError);
    setFormError(null);

    if (
      nextTitleError ||
      nextPromptError ||
      nextScheduleError ||
      nextSecretError ||
      nextFilterError ||
      nextGateError ||
      (!schedule && !editing)
    ) {
      return;
    }

    submittingRef.current = true;
    setSubmitting(true);
    const failed = editing ? t("settings.routines.error.updateFailed", undefined, locale) : copy.genericCreateError;
    await (async () => {
      try {
        const fields = {
          title: trimmedTitle, prompt: trimmedPrompt, boundThreadId: botThreadId, notificationPolicy,
          gateScript: trimmedGateScript || null, gateTimeoutMs,
        };
        let result: RoutinesMutationResult<RoutineEntry>;
        if (editing) {
          const patch = routineChanges(start, fields, schedule);
          result = Object.keys(patch).length ? await onUpdate(editing.id, patch) : { ok: true };
        } else if (schedule) {
          result = await onSubmit({
            title: trimmedTitle, prompt: trimmedPrompt, enabled: true, schedule,
            notificationPolicy: policyFor(notificationPolicy, botThreadId),
            boundThreadId: botThreadId,
            ...(computer ? { computerId: computer.nodeId } : {}),
            ...(trimmedGateScript ? { gateScript: trimmedGateScript } : {}),
            ...(trimmedGateScript && gateTimeoutMs !== null ? { gateTimeoutMs } : {}),
          });
        } else return;
        if (!result.ok) {
          setFormError(result.message || failed);
          return;
        }
        form.sent();
        setWebhookSecret("");
        if (editing) onCancel();
      } catch {
        setFormError(failed);
      }
    })().finally(() => {
      submittingRef.current = false;
      setSubmitting(false);
    });
  };

  const cancel = () => {
    if (submittingRef.current) return;
    form.clear();
    onCancel();
  };
  const saveDisabled = submitting || goneComputer !== null || !!blocked;
  const content = (
      <form {...imeForm}
        ref={readKeptCatalog}
        onSubmit={(event) => void handleSubmit(event)}
        noValidate
        style={{ display: "flex", flexDirection: "column", gap: 14 }}
      >
        <div style={FORM_GRID}>
          <div style={{ ...FIELD_STYLE, ...(editing ? { gridColumn: "1 / -1" } : {}) }}>
            <label htmlFor={titleId} style={text(12, INK, 500)}>
              {copy.titleFieldLabel}
            </label>
            <input
              id={titleId}
              name="routineTitle"
              type="text"
              value={title}
              disabled={submitting}
              placeholder={copy.titleFieldPlaceholder}
              aria-invalid={titleError !== null}
              aria-describedby={titleError ? `${titleId}-err` : undefined}
              onChange={(event) => {
                setTitle(event.target.value);
                if (titleError) setTitleError(null);
              }}
              style={INPUT_STYLE}
            />
            {titleError ? (
              <div id={`${titleId}-err`} role="alert" style={ERROR_TEXT}>
                {titleError}
              </div>
            ) : null}
          </div>

          {goneComputer || (computer && (computers.length > 1 || !computer.isLocal)) ? (
            <div style={FIELD_STYLE}>
              <label htmlFor={computerFieldId} style={text(12, INK, 500)}>
                {t("settings.routines.computers.field", undefined, locale)}
              </label>
              <select
                className="goat2-select"
                id={computerFieldId}
                name="routineComputer"
                value={chosen?.nodeId ?? ""}
                disabled={submitting || (!goneComputer && computers.length === 1)}
                aria-invalid={goneComputer !== null}
                aria-describedby={goneComputer ? computerFieldId + "-gone" : undefined}
                onChange={(event) => chooseComputer(event.target.value)}
                style={{ ...SELECT_STYLE, height: 32, padding: "5px 28px 5px 9px" }}
              >
                {goneComputer ? <option value={goneComputer.nodeId} disabled>{goneComputer.name}</option> : null}
                {computers.map((item) => (
                  <option key={item.nodeId} value={item.nodeId}>{item.name}</option>
                ))}
              </select>
              {goneComputer ? (
                <div id={computerFieldId + "-gone"} role="alert" data-routine-computer-gone="" style={ERROR_TEXT}>
                  {t("settings.routines.computers.formGone", { machine: goneComputer.name }, locale)}
                </div>
              ) : null}
            </div>
          ) : null}

          <div style={FIELD_STYLE}>
            <label htmlFor={botId} style={text(12, INK, 500)}>
              {copy.botFieldLabel}
            </label>
            <select
              className="goat2-select"
              id={botId}
              name="routineBot"
              data-routine-bot-select=""
              value={botThreadId ?? ""}
              disabled={submitting}
              aria-describedby={`${botId}-hint`}
              onChange={(event) => chooseBot(event.target.value)}
              style={{ ...SELECT_STYLE, height: 32, padding: "5px 28px 5px 9px" }}
            >
              {botChoices.map((choice) => (
                <option key={choice.value} value={choice.value}>
                  {choice.label}
                </option>
              ))}
            </select>
            <div id={`${botId}-hint`} style={text(12, FAINT)}>
              {copy.botFieldHint}
            </div>
          </div>

          <div style={FIELD_STYLE}>
            <label htmlFor={policyId} style={text(12, INK, 500)}>
              {copy.notificationPolicyFieldLabel}
            </label>
            <select
              className="goat2-select"
              id={policyId}
              name="notificationPolicy"
              value={notificationPolicy}
              disabled={submitting}
              onChange={(event) =>
                setNotificationPolicy(event.target.value as RoutineNotificationPolicy)
              }
              style={{ ...SELECT_STYLE, height: 32, padding: "5px 28px 5px 9px" }}
            >
              {policies.map((policy) => (
                <option key={policy} value={policy}>
                  {copy.notificationPolicies[policy]}
                </option>
              ))}
            </select>
          </div>
        </div>

        <div style={FIELD_STYLE}>
          <label htmlFor={promptId} style={text(12, INK, 500)}>
            {copy.promptFieldLabel}
          </label>
          <textarea
            id={promptId}
            name="routinePrompt"
            rows={3}
            value={prompt}
            disabled={submitting}
            placeholder={copy.promptFieldPlaceholder}
            aria-invalid={promptError !== null}
            aria-describedby={promptError ? `${promptId}-err` : undefined}
            onChange={(event) => {
              setPrompt(event.target.value);
              if (promptError) setPromptError(null);
            }}
            style={{ ...INPUT_STYLE, resize: "vertical", minHeight: 72 }}
          />
          {promptError ? (
            <div id={`${promptId}-err`} role="alert" style={ERROR_TEXT}>
              {promptError}
            </div>
          ) : null}
        </div>

        <div style={FIELD_STYLE}>
          <span style={text(12, INK, 500)}>{copy.scheduleTypeFieldLabel}</span>
          {fixedTrigger ? <span style={text(13, MUTED)}>{formatRoutineSchedule(editing.schedule, locale)}</span> : (
          <div role="radiogroup" aria-label={copy.scheduleTypeFieldLabel} className="goat2-segmented" data-fill="auto">
            {scheduleTypes.map((item, idx) => {
              const active = scheduleType === item;
              return (
                <button
                  key={item}
                  type="button"
                  role="radio"
                  aria-checked={active}
                  tabIndex={active ? 0 : -1}
                  disabled={submitting}
                  onKeyDown={(event: KeyboardEvent<HTMLButtonElement>) => {
                    let nextIdx: number | null = null;
                    if (event.key === "ArrowRight" || event.key === "ArrowDown") nextIdx = (idx + 1) % scheduleTypes.length;
                    else if (event.key === "ArrowLeft" || event.key === "ArrowUp") nextIdx = (idx - 1 + scheduleTypes.length) % scheduleTypes.length;
                    else if (event.key === "Home") nextIdx = 0;
                    else if (event.key === "End") nextIdx = scheduleTypes.length - 1;
                    if (nextIdx === null) return;
                    const nextItem = scheduleTypes[nextIdx];
                    if (!nextItem) return;
                    event.preventDefault();
                    chooseScheduleType(nextItem);
                    const radios = event.currentTarget.parentElement?.querySelectorAll<HTMLButtonElement>('[role="radio"]');
                    radios?.[nextIdx]?.focus();
                  }}
                  onClick={() => {
                    chooseScheduleType(item);
                  }}
                  className="goat2-segment"
                >
                  {copy.scheduleTypes[item]}
                </button>
              );
            })}
          </div>
          )}
        </div>

        {fixedTrigger ? null : scheduleType === "interval" ? (
          <div style={FIELD_STYLE}>
            <label htmlFor={intervalId} style={text(12, INK, 500)}>
              {copy.intervalMinutesLabel}
            </label>
            <input
              id={intervalId}
              name="intervalMinutes"
              type="number"
              min={1}
              step={1}
              value={intervalMinutes}
              disabled={submitting}
              aria-invalid={scheduleError !== null}
              aria-describedby={scheduleError ? `${intervalId}-err` : `${intervalId}-hint`}
              onChange={(event) => {
                setIntervalMinutes(event.target.value);
                if (scheduleError) setScheduleError(null);
              }}
              style={{ ...INPUT_STYLE, maxWidth: 200, fontVariantNumeric: "tabular-nums" }}
            />
            {scheduleError ? (
              <div id={`${intervalId}-err`} role="alert" style={ERROR_TEXT}>
                {scheduleError}
              </div>
            ) : (
              <div id={`${intervalId}-hint`} style={text(12, FAINT)}>
                {copy.intervalMinutesHint}
              </div>
            )}
          </div>
        ) : scheduleType === "fixed_time" ? (
          <div className="rt-fixed-time-fields">
            <div style={FIELD_STYLE}>
              <label htmlFor={timeId} style={text(12, INK, 500)}>
                {copy.timeOfDayLabel}
              </label>
              <input
                id={timeId}
                name="timeOfDay"
                type="text"
                inputMode="numeric"
                value={timeOfDay}
                disabled={submitting}
                placeholder="09:30"
                aria-invalid={scheduleError !== null}
                aria-describedby={scheduleError ? `${timeId}-err` : `${timeId}-hint`}
                onChange={(event) => {
                  setTimeOfDay(event.target.value);
                  if (scheduleError) setScheduleError(null);
                }}
                style={{ ...INPUT_STYLE, maxWidth: 180, fontVariantNumeric: "tabular-nums" }}
              />
              {scheduleError ? (
                <div id={`${timeId}-err`} role="alert" style={ERROR_TEXT}>
                  {scheduleError}
                </div>
              ) : (
                <div id={`${timeId}-hint`} style={text(12, FAINT)}>
                  {copy.timeOfDayHint}
                </div>
              )}
            </div>

            <div style={FIELD_STYLE}>
              <span style={text(12, INK, 500)}>{copy.weekdaysLabel}</span>
              <div style={{ display: "flex", alignItems: "center", gap: 6, flexWrap: "wrap" }}>
                {weekdayLabels.map((label, index) => {
                  const selected = weekdays.includes(index);
                  return (
                    <button
                      key={label}
                      type="button"
                      aria-pressed={selected}
                      disabled={submitting}
                      onClick={() => toggleWeekday(index)}
                      style={{
                        backgroundColor: selected ? "var(--raised-row-selected)" : "transparent",
                        border: selected
                          ? "1px solid transparent"
                          : "1px solid var(--goat2-border-strong, #DADADA)",
                        borderRadius: "var(--radius-control)",
                        cursor: submitting ? "default" : "pointer",
                        padding: "4px 8px",
                        ...text(
                          12,
                          selected ? INK : MUTED,
                          selected ? 500 : undefined,
                        ),
                      }}
                    >
                      {label}
                    </button>
                  );
                })}
              </div>
              <div style={text(12, FAINT)}>{copy.weekdaysHint}</div>
            </div>
          </div>
        ) : scheduleType === "app_event" ? (
          <div style={{ display: "flex", flexDirection: "column", gap: 10 }}>
            {catalogState === "loading" ? (
              <div role="status" style={text(12, FAINT)}>{copy.appEvent.catalogLoading}</div>
            ) : catalogState !== "ready" ? (
              <div role="alert" style={{ display: "flex", alignItems: "center", gap: 8, flexWrap: "wrap", ...ERROR_TEXT }}>
                <span>{catalogState === "disconnected"
                  ? copy.appEvent.catalogDisconnected
                  : catalogState === "unavailable"
                    ? copy.appEvent.catalogUnavailable
                    : copy.appEvent.catalogError}</span>
                <button type="button" onClick={() => void loadAppEventCatalog()} style={SECONDARY_BUTTON}>
                  {copy.retryButton}
                </button>
              </div>
            ) : null}
            <AppEventTriggerForm
              value={selectedEvent}
              original={previousEvent}
              catalog={appEventCatalog}
              locale={locale}
              copy={copy}
              disabled={submitting || catalogState !== "ready"}
              onChange={(next) => {
                setAppEventValue(next);
                setScheduleError(null);
              }}
            />
            {scheduleError ? <div role="alert" style={ERROR_TEXT}>{scheduleError}</div> : null}
          </div>
        ) : (
          <div style={{ display: "flex", flexDirection: "column", gap: 12 }}>
            <WebhookPresetPicker
              copy={copy}
              selectedPreset={webhookPreset}
              keepSignature={editing?.schedule.type === "webhook" && start.webhookPreset === webhookPreset}
              customHeader={webhookHeader}
              customPrefix={webhookPrefix}
              customEncoding={webhookEncoding}
              headerError={scheduleError}
              signingSecret={webhookSecret}
              signingSecretError={webhookSecretError}
              disabled={submitting}
              onSelectPreset={(nextPreset) => {
                if (nextPreset === webhookPreset) return;
                setWebhookPreset(nextPreset);
                setScheduleError(null);
                setWebhookSecretError(null);
                setWebhookSecret("");
              }}
              onCustomHeaderChange={(value) => {
                setWebhookHeader(value);
                if (scheduleError) setScheduleError(null);
              }}
              onCustomPrefixChange={setWebhookPrefix}
              onCustomEncodingChange={setWebhookEncoding}
              onSigningSecretChange={(value) => {
                setWebhookSecret(value);
                if (webhookSecretError) setWebhookSecretError(null);
              }}
              onGenerateSigningSecret={() => {
                const generated = generateWebhookSigningSecret(webhookPreset);
                if (generated === null) {
                  setWebhookSecretError(copy.webhook.generateSecretUnavailable);
                  return;
                }
                setWebhookSecret(generated);
                setWebhookSecretError(null);
              }}
            />

            {editing?.schedule.type === "webhook" && editing.schedule.filters?.some((row) => !editableWebhookFilter(row)) && (
              <div style={FIELD_STYLE}>
                <span style={text(12, MUTED)}>{t("settings.routines.webhook.retainedFilters", undefined, locale)}</span>
                {editing.schedule.filters.filter((row) => !editableWebhookFilter(row)).map((row, index) =>
                  <code key={index} style={{ ...text(12, INK), overflowWrap: "anywhere" }}>{row.path} {row.op} {JSON.stringify(row.value)}</code>)}
              </div>
            )}
            <WebhookFilterBuilder
              copy={copy}
              drafts={webhookFilters}
              error={webhookFilterError}
              disabled={submitting}
              onChange={(updater) => {
                setWebhookFilters(updater);
                if (webhookFilterError) setWebhookFilterError(null);
              }}
            />

            <div style={text(12, FAINT)}>{copy.webhookHint}</div>
          </div>
        )}

        <GateScriptSection
          mode="draft"
          gateScript={gateScript}
          gateTimeoutSeconds={gateTimeoutSeconds}
          onChangeScript={(next) => {
            setGateScript(next);
            if (gateError) setGateError(null);
          }}
          onChangeTimeoutSeconds={(next) => {
            setGateTimeoutSeconds(next);
            if (gateError) setGateError(null);
          }}
          error={gateError}
          disabled={submitting}
        />

        {blocked && (
          <div role="status" style={{ ...text(12, MUTED), display: "flex", gap: 8, alignItems: "center" }}>
            <HostErrorText message={blocked} />
            {onRetry && <button type="button" onClick={onRetry} style={SECONDARY_BUTTON}>{copy.retryButton}</button>}
          </div>
        )}
        {formError ? (
          <div
            role="alert"
            style={{
              backgroundColor: "var(--goat2-surface-subtle, #FAFAFA)",
              border: "1px solid var(--goat2-danger-border, #F2C9C9)",
              borderRadius: "max(1px, calc(var(--radius-control) - 2px))",
              padding: "8px 10px",
              ...ERROR_TEXT,
            }}
          >
            <HostErrorText message={formError} />
          </div>
        ) : null}

        <div style={{ display: "flex", alignItems: "center", justifyContent: "flex-end", gap: 8, flexWrap: "wrap" }}>
          <button
            type="button"
            data-routine-btn="secondary"
            disabled={submitting}
            onClick={cancel}
            style={{ ...SECONDARY_BUTTON, ...disabledStyle(submitting) }}
          >
            {copy.cancelButton}
          </button>
          <button
            type="submit"
            disabled={saveDisabled}
            style={{ ...PRIMARY_BUTTON, ...disabledStyle(saveDisabled) }}
          >
            {editing ? t(submitting ? "settings.routines.editSaving" : "settings.routines.editSave", undefined, locale)
              : submitting ? copy.savingRoutineButton : copy.saveRoutineButton}
          </button>
        </div>
      </form>
  );
  return editing ? (
    <Dialog open disablePointerDismissal onOpenChange={(open) => { if (!open) cancel(); }}>
      <DialogPopup className="max-w-2xl" showCloseButton={!submitting}>
        <DialogHeader>
          <DialogTitle>{t("settings.routines.editTitle", undefined, locale)}</DialogTitle>
          {(editing.computer || remoteMachine) && <div style={text(12, MUTED)}>{editing.computer?.name ?? remoteMachine?.name}</div>}
        </DialogHeader>
        <div data-routine-editor="" className="min-h-0 overflow-y-auto px-5 pb-5 pt-1">{content}</div>
      </DialogPopup>
    </Dialog>
  ) : (
    <section aria-label={copy.createTitle} style={CARD_STYLE}>
      <CardHeader title={copy.createTitle} description={copy.createSubtitle} />
      {content}
    </section>
  );
}
