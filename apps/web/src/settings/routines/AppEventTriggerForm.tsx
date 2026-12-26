import { useId, type CSSProperties } from "react";
import type {
  AppEventCatalogItem,
  AppEventProvider,
  AppEventSourceConfig,
} from "@goat2/contracts-rs";
import { t, type WebLocale } from "../../i18n/index.ts";
import { FAINT, INK, MUTED, Toggle, text } from "../../providers/ui.tsx";
import { INPUT_STYLE, SELECT_STYLE, StatusPill } from "../projects/styles.tsx";
import type { RoutinesCopy } from "./copy.ts";
import type { RoutineAppEventSchedule } from "./types.ts";

export const APP_EVENT_PROVIDERS: readonly AppEventProvider[] = [
  "email", "slack", "discord", "telegram", "github", "sidecar", "connector",
];

export type AppEventListKey =
  | "allowedSenders" | "channelIds" | "keywords" | "emoji" | "repositories" | "branches";

export type AppEventScheduleError =
  | "connectionRequired" | "sendersRequired" | "eventTypeRequired" | "coalesceInvalid";

export interface AppEventTriggerValue {
  readonly provider: AppEventProvider;
  readonly connection: AppEventCatalogItem | null;
  readonly eventType: string;
  readonly config: AppEventSourceConfig;
  /** Unmodified input text. Splitting happens only in buildAppEventSchedule. */
  readonly listText?: Readonly<Partial<Record<AppEventListKey, string>>>;
  readonly coalesceWindowSeconds: number;
  readonly sameConversation: boolean;
}

export function emptyAppEventTriggerValue(): AppEventTriggerValue {
  return {
    provider: "email",
    connection: null,
    eventType: "*",
    config: {},
    listText: {},
    coalesceWindowSeconds: 0,
    sameConversation: false,
  };
}

function normalizedList(value: AppEventTriggerValue, key: AppEventListKey): string[] {
  const raw = value.listText?.[key];
  const parts = raw === undefined ? value.config[key] ?? [] : raw.split(",");
  return parts.map((part) => part.trim()).filter((part) => part.length > 0);
}

export function buildAppEventSchedule(
  value: AppEventTriggerValue,
):
  | { readonly ok: true; readonly schedule: RoutineAppEventSchedule }
  | { readonly ok: false; readonly errorKey: AppEventScheduleError } {
  const { connection, provider } = value;
  if (
    !connection || !connection.available || connection.provider !== provider || !connection.connectionId.trim()
  ) return { ok: false, errorKey: "connectionRequired" };

  const eventType = value.eventType.trim();
  if (!eventType) return { ok: false, errorKey: "eventTypeRequired" };
  if (
    !Number.isInteger(value.coalesceWindowSeconds) ||
    value.coalesceWindowSeconds < 0 || value.coalesceWindowSeconds > 3600
  ) return { ok: false, errorKey: "coalesceInvalid" };

  const config: AppEventSourceConfig = {};
  if (provider === "email") {
    const allowedSenders = normalizedList(value, "allowedSenders");
    if (allowedSenders.length === 0) return { ok: false, errorKey: "sendersRequired" };
    config.allowedSenders = allowedSenders;
    for (const key of ["recipientFilter", "subjectContains", "selfAddress"] as const) {
      const field = value.config[key]?.trim();
      if (field) config[key] = field;
    }
    if (value.config.requireVerifiedAuth) config.requireVerifiedAuth = true;
  } else if (["slack", "discord", "telegram"].includes(provider)) {
    const channelIds = normalizedList(value, "channelIds");
    const keywords = normalizedList(value, "keywords");
    if (channelIds.length > 0) config.channelIds = channelIds;
    if (keywords.length > 0) config.keywords = keywords;
    if (provider === "slack") {
      const emoji = normalizedList(value, "emoji");
      if (emoji.length > 0) config.emoji = emoji;
    }
  } else if (provider === "github") {
    const repositories = normalizedList(value, "repositories");
    const branches = normalizedList(value, "branches");
    if (repositories.length > 0) config.repositories = repositories;
    if (branches.length > 0) config.branches = branches;
    config.transport = connection.transport;
  }

  const accountId = connection.accountId?.trim();
  return {
    ok: true,
    schedule: {
      type: "app_event",
      provider,
      connectionId: connection.connectionId.trim(),
      ...(accountId ? { accountId } : {}),
      eventType,
      config,
      coalesceWindowSeconds: value.coalesceWindowSeconds,
      sameConversation: value.sameConversation,
    },
  };
}

export function appEventTransportLabel(item: AppEventCatalogItem, locale: WebLocale = "en"): string {
  return t(
    item.provider === "github"
      ? "settings.routines.appEvent.transportWebhook"
      : "settings.routines.appEvent.transportInstant",
    undefined,
    locale,
  );
}

export function appEventTypes(
  provider: AppEventProvider,
  connection: AppEventCatalogItem | null,
): readonly string[] {
  if (provider === "email") return ["email.received"];
  if (provider === "slack") return ["message", "message.direct", "app_mention", "reaction_added"];
  if (provider === "discord" || provider === "telegram") return ["message", "message.direct"];
  if (provider === "github") return ["push", "pull_request", "issues", "release", "workflow_run"];
  return connection?.eventTypes.filter((eventType) => eventType !== "*") ?? [];
}

const FIELD_STYLE: CSSProperties = { display: "flex", flexDirection: "column", gap: 5, minWidth: 0 };
const FORM_GRID: CSSProperties = {
  display: "grid", gridTemplateColumns: "repeat(auto-fit, minmax(220px, 1fr))", gap: 12,
};

export interface AppEventTriggerFormProps {
  readonly value: AppEventTriggerValue;
  readonly onChange: (value: AppEventTriggerValue) => void;
  readonly catalog: readonly AppEventCatalogItem[];
  readonly locale: WebLocale;
  readonly copy: RoutinesCopy;
  readonly disabled?: boolean;
}

export function AppEventTriggerForm({
  value, onChange, catalog, locale, copy, disabled = false,
}: AppEventTriggerFormProps) {
  const idPrefix = useId();
  const labels = copy.appEvent;
  const connections = catalog.filter((item) => item.provider === value.provider);
  const providerAvailable = catalog.some((item) => item.provider === value.provider && item.available);
  const updateConfig = (config: AppEventSourceConfig) => onChange({ ...value, config });
  const listKeys: readonly AppEventListKey[] = value.provider === "email"
    ? ["allowedSenders"]
    : value.provider === "github"
      ? ["repositories", "branches"]
      : ["slack", "discord", "telegram"].includes(value.provider)
        ? value.provider === "slack" ? ["channelIds", "keywords", "emoji"] : ["channelIds", "keywords"]
        : [];
  const listLabels: Readonly<Record<AppEventListKey, string>> = {
    allowedSenders: labels.allowedSendersLabel,
    channelIds: labels.channelsLabel,
    keywords: labels.keywordsLabel,
    emoji: labels.emojiLabel,
    repositories: labels.repositoriesLabel,
    branches: labels.branchesLabel,
  };

  return (
    <fieldset
      disabled={disabled}
      data-app-event-form=""
      style={{ border: 0, padding: 0, margin: 0, minWidth: 0, display: "flex", flexDirection: "column", gap: 12 }}
    >
      <legend style={{ ...text(12, INK, 500), padding: 0 }}>{labels.legend}</legend>
      <div style={FORM_GRID}>
        <div style={FIELD_STYLE}>
          <label htmlFor={`${idPrefix}-provider`} style={text(12, INK, 500)}>{labels.providerLabel}</label>
          <select
            id={`${idPrefix}-provider`}
            className="goat2-select"
            data-app-event-provider=""
            style={SELECT_STYLE}
            value={value.provider}
            onChange={(event) => onChange({
              ...emptyAppEventTriggerValue(),
              provider: event.target.value as AppEventProvider,
              coalesceWindowSeconds: value.coalesceWindowSeconds,
              sameConversation: value.sameConversation,
            })}
          >
            {APP_EVENT_PROVIDERS.map((provider) => {
              const available = catalog.some((item) => item.provider === provider && item.available);
              return (
                <option key={provider} value={provider} disabled={!available}>
                  {labels.providers[provider]}{available ? "" : ` — ${labels.noAvailableProvider}`}
                </option>
              );
            })}
          </select>
          {!providerAvailable ? <div style={text(12, FAINT)}>{labels.noAvailableProvider}</div> : null}
        </div>

        <div style={FIELD_STYLE}>
          <label htmlFor={`${idPrefix}-connection`} style={text(12, INK, 500)}>{labels.connectionLabel}</label>
          <select
            id={`${idPrefix}-connection`}
            className="goat2-select"
            data-app-event-connection=""
            style={SELECT_STYLE}
            value={value.connection?.connectionId ?? ""}
            onChange={(event) => onChange({
              ...value,
              connection: connections.find((item) => item.connectionId === event.target.value) ?? null,
              eventType: "*",
            })}
          >
            <option value="">{labels.connectionPlaceholder}</option>
            {connections.map((item) => (
              <option key={item.connectionId} value={item.connectionId} disabled={!item.available}>
                {item.label} — {item.available
                  ? appEventTransportLabel(item, locale)
                  : item.unavailableReason ?? labels.unavailableConnection}
              </option>
            ))}
            {value.connection && !connections.some((item) => item.connectionId === value.connection?.connectionId)
              ? <option value={value.connection.connectionId} disabled>{value.connection.label} — {labels.unavailableConnection}</option>
              : null}
          </select>
          {value.connection ? <StatusPill label={appEventTransportLabel(value.connection, locale)} tone="muted" /> : null}
        </div>

        <div style={FIELD_STYLE}>
          <label htmlFor={`${idPrefix}-event`} style={text(12, INK, 500)}>{labels.eventTypeLabel}</label>
          <select
            id={`${idPrefix}-event`}
            className="goat2-select"
            data-app-event-type=""
            style={SELECT_STYLE}
            value={value.eventType}
            onChange={(event) => onChange({ ...value, eventType: event.target.value })}
          >
            <option value="*">{labels.everyEvent}</option>
            {appEventTypes(value.provider, value.connection).map((eventType) => (
              <option key={eventType} value={eventType}>{eventType}</option>
            ))}
          </select>
        </div>
      </div>

      <div style={FORM_GRID}>
        {listKeys.map((key) => {
          const raw = value.listText?.[key] ?? (value.config[key] ?? []).join(", ");
          return (
            <div style={FIELD_STYLE} key={key}>
              <label htmlFor={`${idPrefix}-${key}`} style={text(12, INK, 500)}>{listLabels[key]}</label>
              <input
                id={`${idPrefix}-${key}`}
                data-app-event-list={key}
                style={INPUT_STYLE}
                value={raw}
                onChange={(event) => onChange({
                  ...value,
                  listText: { ...value.listText, [key]: event.target.value },
                })}
              />
              <div style={text(12, FAINT)}>{labels.listHint}</div>
            </div>
          );
        })}

        {value.provider === "email" ? ([
          ["recipientFilter", labels.recipientLabel],
          ["subjectContains", labels.subjectContainsLabel],
          ["selfAddress", labels.selfAddressLabel],
        ] as const).map(([key, label]) => (
          <div style={FIELD_STYLE} key={key}>
            <label htmlFor={`${idPrefix}-${key}`} style={text(12, INK, 500)}>{label}</label>
            <input
              id={`${idPrefix}-${key}`}
              data-app-event-text={key}
              style={INPUT_STYLE}
              value={value.config[key] ?? ""}
              onChange={(event) => updateConfig({ ...value.config, [key]: event.target.value })}
            />
          </div>
        )) : null}
      </div>

      {value.provider === "email" ? (
        <label style={{ display: "flex", alignItems: "center", gap: 8, ...text(12, MUTED) }}>
          <input
            type="checkbox"
            data-app-event-verified=""
            checked={value.config.requireVerifiedAuth ?? false}
            onChange={(event) => updateConfig({ ...value.config, requireVerifiedAuth: event.target.checked })}
          />
          {labels.requireVerifiedSenderLabel}
        </label>
      ) : null}

      <div style={FORM_GRID}>
        <div style={FIELD_STYLE}>
          <label htmlFor={`${idPrefix}-coalesce`} style={text(12, INK, 500)}>{labels.coalesceLabel}</label>
          <input
            id={`${idPrefix}-coalesce`}
            data-app-event-coalesce=""
            style={{ ...INPUT_STYLE, maxWidth: 200, fontVariantNumeric: "tabular-nums" }}
            type="number"
            min={0}
            max={3600}
            step={1}
            value={value.coalesceWindowSeconds}
            onChange={(event) => onChange({ ...value, coalesceWindowSeconds: Number(event.target.value) })}
          />
          <div style={text(12, FAINT)}>{labels.coalesceHint}</div>
        </div>
        <div style={{ ...FIELD_STYLE, justifyContent: "center" }}>
          <div style={{ display: "flex", alignItems: "center", gap: 10 }}>
            <Toggle
              on={value.sameConversation}
              disabled={disabled}
              label={labels.sameConversationLabel}
              onChange={(sameConversation) => onChange({ ...value, sameConversation })}
            />
            <span style={text(12, INK, 500)}>{labels.sameConversationLabel}</span>
          </div>
          <div style={text(12, FAINT)}>{labels.sameConversationHint}</div>
        </div>
      </div>
    </fieldset>
  );
}
