import { HostErrorText } from "../../i18n/HostErrorText";
import { useId, useRef, useState, type CSSProperties, type FormEvent, type KeyboardEvent } from "react";
import type { AppEventCatalogItem } from "@goat2/contracts-rs";
import { useOptionalHostClient } from "../../host/HostProvider.tsx";
import type { HostClient } from "../../host/client.ts";
import { t, type WebLocale } from "../../i18n/index.ts";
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
import type { RoutinesCopy } from "./copy.ts";
import { AppEventTriggerForm, buildAppEventSchedule, emptyAppEventTriggerValue, type AppEventTriggerValue } from "./AppEventTriggerForm.tsx";
import { listAppEventCatalog } from "./appEventHost.ts";
import { GateScriptSection, parseGateTimeoutSecondsToMs } from "./GateScriptSection.tsx";
import { CREATABLE_SCHEDULE_TYPES, loadRoutinesGlobalSettings } from "./globalSettings.ts";
import type { RoutineStarterTemplate } from "./starterTemplates.ts";
import { WebhookFilterBuilder } from "./WebhookFilterBuilder.tsx";
import { WebhookPresetPicker } from "./WebhookPresetPicker.tsx";
import {
  generateWebhookSigningSecret,
  isSignedWebhookPreset,
  isValidStandardWebhooksSecret,
} from "./webhookHostCodec.ts";
import {
  getWebhookPreset,
  MAX_WEBHOOK_FILTER_ROWS,
  parseWebhookFilterDraftRows,
  type WebhookFilterDraft,
  type WebhookPresetId,
  type WebhookSignatureEncoding,
} from "./webhookPresets.ts";
import {
  allowedNotificationPolicies,
  getWeekdayLabels,
  MIN_ROUTINE_INTERVAL_MS,
  normalizeWeekdays,
  routineBotChoices,
  validateTimeOfDay,
  type CreateRoutineInput,
  type RoutineBotOption,
  type RoutineEntry,
  type RoutineNotificationPolicy,
  type RoutineSchedule,
  type RoutineScheduleType,
  type RoutinesMutationResult,
} from "./types.ts";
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

/** A computer the new routine can run on. */
export interface RoutineFormComputer {
  readonly nodeId: string;
  readonly name: string;
  readonly isLocal: boolean;
  readonly bots: readonly RoutineBotOption[];
}

/** A policy the chosen owner can use: with no bot, Important updates (which posts into a chat) becomes every run. */
function policyFor(policy: RoutineNotificationPolicy, boundThreadId: string | null): RoutineNotificationPolicy {
  return allowedNotificationPolicies(boundThreadId).includes(policy) ? policy : "all_runs";
}

export interface RoutineCreatePanelProps {
  readonly locale: WebLocale;
  readonly copy: RoutinesCopy;
  /** Bots the new routine can belong to. */
  readonly bots?: readonly RoutineBotOption[];
  /** The bot chat the form starts bound to (opened from that bot's Home); no bot when omitted. */
  readonly initialBotThreadId?: string | null;
  /** Optional empty-state starter template that pre-fills the form fields on mount. */
  readonly initialTemplate?: RoutineStarterTemplate | null;
  /** The computers to choose from; none when only this one can run it. */
  readonly computers?: readonly RoutineFormComputer[];
  readonly hostClient?: HostClient | null;
  readonly onSubmit: (input: CreateRoutineInput) => Promise<RoutinesMutationResult<RoutineEntry>>;
  readonly onCancel: () => void;
}

/** Everything typed or chosen in the form except the signing secret. */
interface RoutineForm {
  /** The computer the draft is for, kept with its name: a draft never moves to another computer by itself. */
  readonly computer: { readonly nodeId: string; readonly name: string; readonly isLocal: boolean } | null;
  readonly botThreadId: string | null;
  readonly title: string;
  readonly prompt: string;
  readonly scheduleType: RoutineScheduleType;
  readonly intervalMinutes: string;
  readonly timeOfDay: string;
  readonly weekdays: readonly number[];
  readonly webhookPreset: WebhookPresetId;
  readonly webhookHeader: string;
  readonly webhookPrefix: string;
  readonly webhookEncoding: WebhookSignatureEncoding;
  readonly webhookFilters: readonly WebhookFilterDraft[];
  readonly appEventValue: AppEventTriggerValue;
  readonly gateScript: string;
  readonly gateTimeoutSeconds: string;
  readonly notificationPolicy: RoutineNotificationPolicy;
}

const draftComputer = (computer: RoutineFormComputer | undefined): RoutineForm["computer"] =>
  computer ? { nodeId: computer.nodeId, name: computer.name, isLocal: computer.isLocal } : null;

export function RoutineCreatePanel({ locale, copy, bots: ownBots = [], initialBotThreadId = null, initialTemplate = null, computers = [], hostClient: hostClientProp, onSubmit, onCancel }: RoutineCreatePanelProps) {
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

  const [initialDefaults] = useState(() => loadRoutinesGlobalSettings());
  const [start] = useState<RoutineForm>(() => ({
    computer: draftComputer(computers.find((item) => item.isLocal) ?? computers[0]),
    botThreadId: initialBotThreadId,
    title: initialTemplate?.title ?? "",
    prompt: initialTemplate?.prompt ?? "",
    scheduleType: initialTemplate?.scheduleType ?? initialDefaults.defaultScheduleType,
    intervalMinutes: String(initialDefaults.defaultIntervalMinutes),
    timeOfDay: initialTemplate?.timeOfDay ?? initialDefaults.defaultTimeOfDay,
    weekdays: initialTemplate ? [...initialTemplate.weekdays] : [],
    webhookPreset: "simple_url",
    webhookHeader: "X-Signature-256",
    webhookPrefix: "sha256=",
    webhookEncoding: "hex",
    webhookFilters: [],
    appEventValue: emptyAppEventTriggerValue(),
    gateScript: "",
    gateTimeoutSeconds: "15",
    notificationPolicy: policyFor(initialTemplate?.notificationPolicy ?? initialDefaults.defaultNotificationPolicy, initialBotThreadId),
  }));
  const form = useKeptForm<RoutineForm>(routineFormPlace(initialBotThreadId, initialTemplate?.id ?? null), start);
  const {
    botThreadId, title, prompt, scheduleType: keptScheduleType, intervalMinutes, timeOfDay, weekdays, webhookPreset, webhookHeader,
    webhookPrefix, webhookEncoding, webhookFilters, appEventValue, gateScript, gateTimeoutSeconds, notificationPolicy,
  } = form.values;
  const chosen = form.values.computer;
  const computer = computers.find((item) => item.nodeId === chosen?.nodeId) ?? null;
  // The draft's computer is offline, too old or gone. It stays named and the form waits for another choice. A page that
  // knows only this computer lists none, and this computer's own draft goes on there.
  const goneComputer = computer === null && chosen !== null && !(chosen.isLocal && computers.length === 0) ? chosen : null;
  const bots = computer?.bots ?? (goneComputer ? [] : ownBots);
  const scheduleTypes = chosen && !chosen.isLocal ? REMOTE_SCHEDULE_TYPES : SCHEDULE_TYPES;
  const scheduleType = scheduleTypes.includes(keptScheduleType) ? keptScheduleType : "interval";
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
  const [appEventCatalog, setAppEventCatalog] = useState<readonly AppEventCatalogItem[]>([]);
  const [catalogState, setCatalogState] = useState<"loading" | "ready" | "disconnected" | "unavailable" | "error">("loading");
  const catalogRequestRef = useRef(0);
  const [gateError, setGateError] = useState<string | null>(null);
  const botChoices = routineBotChoices(bots, botThreadId, { none: copy.botNone, otherThread: copy.botOtherThread });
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
    if (scheduleType === "app_event") void loadAppEventCatalog();
  };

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
    if (submitting || submittingRef.current || goneComputer) return;

    const trimmedTitle = title.trim();
    const trimmedPrompt = prompt.trim();
    const nextTitleError = trimmedTitle.length === 0 ? copy.titleRequiredError : null;
    const nextPromptError = trimmedPrompt.length === 0 ? copy.promptRequiredError : null;

    let schedule: RoutineSchedule | null = null;
    let nextScheduleError: string | null = null;
    let nextSecretError: string | null = null;
    let nextFilterError: string | null = null;

    if (scheduleType === "interval") {
      const parsedMinutes = Number(intervalMinutes.trim());
      if (!Number.isFinite(parsedMinutes) || !Number.isInteger(parsedMinutes) || parsedMinutes < 1) {
        nextScheduleError = copy.intervalInvalidError;
      } else {
        schedule = {
          type: "interval",
          everyMs: Math.max(MIN_ROUTINE_INTERVAL_MS, parsedMinutes * 60_000),
        };
      }
    } else if (scheduleType === "fixed_time") {
      const normalizedTime = validateTimeOfDay(timeOfDay);
      if (!normalizedTime) {
        nextScheduleError = copy.timeInvalidError;
      } else {
        const normalizedDays = normalizeWeekdays(weekdays);
        schedule = {
          type: "fixed_time",
          timeOfDay: normalizedTime,
          ...(normalizedDays ? { weekdays: normalizedDays } : {}),
        };
      }
    } else if (scheduleType === "app_event") {
      // Only a connection the host lists now: the kept one can be gone.
      const chosen = appEventValue.connection;
      const connection = appEventCatalog.find((item) => item.connectionId === chosen?.connectionId && item.provider === chosen.provider) ?? null;
      const result = buildAppEventSchedule({ ...appEventValue, connection });
      if (result.ok) schedule = result.schedule;
      else nextScheduleError = copy.appEvent.errors[result.errorKey];
    } else {
      const presetConfig = getWebhookPreset(webhookPreset);
      const isSignedPreset = isSignedWebhookPreset(webhookPreset);
      const trimmedSecret = webhookSecret.trim();
      if (isSignedPreset) {
        if (trimmedSecret.length === 0) {
          nextSecretError = copy.webhook.signingSecretRequiredError;
        } else if (
          webhookPreset === "standard_webhooks" &&
          !isValidStandardWebhooksSecret(trimmedSecret)
        ) {
          nextSecretError = copy.webhook.signingSecretBase64Error;
        }
      }
      const parsedFilters = parseWebhookFilterDraftRows(webhookFilters);
      if (!parsedFilters.ok) {
        if (parsedFilters.reason === "limit") {
          nextFilterError = copy.webhook.filterErrorLimit(MAX_WEBHOOK_FILTER_ROWS);
        } else if (parsedFilters.reason === "path") {
          nextFilterError = copy.webhook.filterErrorPath(parsedFilters.rowIndex + 1);
        } else if (parsedFilters.reason === "in_values") {
          nextFilterError = copy.webhook.filterErrorInValues(parsedFilters.rowIndex + 1);
        } else {
          nextFilterError = copy.webhook.filterErrorValue(parsedFilters.rowIndex + 1);
        }
      }
      if (webhookPreset === "custom_hmac") {
        const trimmedHeader = webhookHeader.trim();
        if (trimmedHeader.length === 0) {
          nextScheduleError = copy.webhook.customHeaderRequiredError;
        } else if (parsedFilters.ok && !nextSecretError) {
          const trimmedPrefix = webhookPrefix.trim();
          schedule = {
            type: "webhook",
            preset: webhookPreset,
            scheme: presetConfig.scheme,
            signatureSet: true,
            signatureHeader: trimmedHeader,
            ...(trimmedPrefix.length > 0 ? { signaturePrefix: trimmedPrefix } : {}),
            signatureEncoding: webhookEncoding,
            secret: trimmedSecret,
            ...(parsedFilters.filters.length > 0 ? { filters: parsedFilters.filters } : {}),
          };
        }
      } else if (parsedFilters.ok && !nextSecretError) {
        schedule = {
          type: "webhook",
          preset: webhookPreset,
          scheme: presetConfig.scheme,
          signatureSet: presetConfig.requiresSignature,
          ...(presetConfig.defaultHeader ? { signatureHeader: presetConfig.defaultHeader } : {}),
          ...(presetConfig.defaultPrefix ? { signaturePrefix: presetConfig.defaultPrefix } : {}),
          ...(presetConfig.defaultEncoding ? { signatureEncoding: presetConfig.defaultEncoding } : {}),
          ...(presetConfig.timestampHeader ? { timestampHeader: presetConfig.timestampHeader } : {}),
          ...(isSignedPreset ? { secret: trimmedSecret } : {}),
          ...(parsedFilters.filters.length > 0 ? { filters: parsedFilters.filters } : {}),
        };
      }
    }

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
      !schedule
    ) {
      return;
    }

    submittingRef.current = true;
    setSubmitting(true);
    await (async () => {
      try {
        const result = await onSubmit({
          title: trimmedTitle,
          prompt: trimmedPrompt,
          enabled: true,
          schedule,
          notificationPolicy: policyFor(notificationPolicy, botThreadId),
          boundThreadId: botThreadId,
          ...(computer ? { computerId: computer.nodeId } : {}),
          ...(trimmedGateScript.length > 0 ? { gateScript: trimmedGateScript } : {}),
          ...(trimmedGateScript.length > 0 && gateTimeoutMs !== null ? { gateTimeoutMs } : {}),
        });
        if (result.ok) {
          form.sent();
          setWebhookSecret("");
          setWebhookSecretError(null);
          setWebhookFilterError(null);
          setGateError(null);
          setFormError(null);
        } else {
          setFormError(result.message || copy.genericCreateError);
        }
      } catch {
        setFormError(copy.genericCreateError);
      }
    })().finally(() => {
      submittingRef.current = false;
      setSubmitting(false);
    });
  };

  return (
    <section aria-label={copy.createTitle} style={CARD_STYLE}>
      <CardHeader title={copy.createTitle} description={copy.createSubtitle} />
      <form {...imeForm}
        ref={readKeptCatalog}
        onSubmit={(event) => void handleSubmit(event)}
        noValidate
        style={{ display: "flex", flexDirection: "column", gap: 14 }}
      >
        <div style={FORM_GRID}>
          <div style={FIELD_STYLE}>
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
              {allowedNotificationPolicies(botThreadId).map((policy) => (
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
          <div role="radiogroup" aria-label={copy.scheduleTypeFieldLabel} className="goat2-segmented">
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
        </div>

        {scheduleType === "interval" ? (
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
          <div style={FORM_GRID}>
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
              value={appEventValue}
              catalog={appEventCatalog}
              locale={locale}
              copy={copy}
              disabled={submitting}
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

        <div style={{ display: "flex", alignItems: "center", justifyContent: "flex-end", gap: 8 }}>
          <button
            type="button"
            data-routine-btn="secondary"
            disabled={submitting}
            onClick={() => { form.clear(); onCancel(); }}
            style={{ ...SECONDARY_BUTTON, ...disabledStyle(submitting) }}
          >
            {copy.cancelButton}
          </button>
          <button
            type="submit"
            disabled={submitting || goneComputer !== null}
            style={{ ...PRIMARY_BUTTON, ...disabledStyle(submitting || goneComputer !== null) }}
          >
            {submitting ? copy.savingRoutineButton : copy.saveRoutineButton}
          </button>
        </div>
      </form>
    </section>
  );
}
