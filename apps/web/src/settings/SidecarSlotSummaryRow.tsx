// One sidecar slot: a single summary row (name, state, receipt, security exceptions) and a Details disclosure.
import type { SidecarDeliveryReceiptState, SidecarSlotState, SidecarSlotView } from "@goat2/client/bot-channels";
import { redactBotChannelSecrets } from "@goat2/client/bot-channels";
import type { CSSProperties } from "react";
import { useWebT, type WebTranslationKey } from "../i18n/index.ts";
import { text } from "../providers/ui.tsx";
import { StatusPill, type PillTone } from "./projects/styles.tsx";

const ROW_CSS = [
  "[data-sidecar-summary-row] summary { list-style: none; cursor: pointer; }",
  "[data-sidecar-summary-row] summary::-webkit-details-marker { display: none; }",
  "[data-sidecar-summary-row] details[open] [data-sidecar-chevron] { transform: rotate(90deg); }",
  "[data-sidecar-summary-row] summary:focus-visible { outline: 2px solid var(--goat2-focus-ring); outline-offset: 2px; }",
].join(" ");

const STATE_KEY: Record<SidecarSlotState | "disabled", WebTranslationKey> = {
  stopped: "settings.channels.sidecars.state.stopped",
  starting: "settings.channels.sidecars.state.starting",
  healthy: "settings.channels.sidecars.state.healthy",
  degraded: "settings.channels.sidecars.state.degraded",
  disconnected: "settings.channels.sidecars.state.disconnected",
  stopping: "settings.channels.sidecars.state.stopping",
  failed: "settings.channels.sidecars.state.failed",
  disabled: "settings.channels.sidecars.state.disabled",
};

const RECEIPT_KEY: Record<SidecarDeliveryReceiptState, WebTranslationKey> = {
  pending_send: "settings.channels.sidecars.receipt.pending_send",
  sidecar_accepted: "settings.channels.sidecars.receipt.sidecar_accepted",
  upstream_confirmed: "settings.channels.sidecars.receipt.upstream_confirmed",
  failed: "settings.channels.sidecars.receipt.failed",
};

function stateTone(state: SidecarSlotState | "disabled"): PillTone {
  if (state === "healthy") return "ready";
  if (state === "failed") return "danger";
  if (state === "degraded" || state === "disconnected") return "warn";
  if (state === "starting" || state === "stopping") return "info";
  return "muted";
}

function slotState(slot: SidecarSlotView): SidecarSlotState | "disabled" {
  if (slot.summary) return slot.summary.state;
  return slot.settings.enabled ? "stopped" : "disabled";
}

/** Only a 401/403 from the sidecar means the bearer token was refused (a 4xx reply rejection does not). */
function credentialsRejected(slot: SidecarSlotView): boolean {
  return slot.lastReceipt?.failureReason === "unauthorized";
}

function runtimeLabel(mode: string, t: (key: WebTranslationKey) => string): string {
  if (mode === "approval-required") return t("settings.channels.sidecars.runtimeMode.approval-required");
  if (mode === "auto-accept-edits") return t("settings.channels.sidecars.runtimeMode.auto-accept-edits");
  if (mode === "auto") return t("settings.channels.sidecars.runtimeMode.auto");
  if (mode === "full-access") return t("settings.channels.sidecars.runtimeMode.full-access");
  return mode;
}

const detailRow: CSSProperties = {
  display: "flex",
  flexWrap: "wrap",
  gap: 8,
  justifyContent: "space-between",
  minWidth: 0,
};

function DetailLine({ label, value }: { readonly label: string; readonly value: string }) {
  return (
    <div style={detailRow}>
      <span style={text(12, "var(--fg-secondary)")}>{label}</span>
      <span style={{ ...text(12, "var(--fg-primary)"), minWidth: 0, overflowWrap: "break-word" }}>{value}</span>
    </div>
  );
}

function Chevron() {
  return (
    <svg data-sidecar-chevron width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth={1.75} strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
      <path d="m9 6 6 6-6 6" />
    </svg>
  );
}

export function SidecarSlotSummaryRow({ slot }: { readonly slot: SidecarSlotView }) {
  const t = useWebT();
  const state = slotState(slot);
  const receipt = slot.lastReceipt?.state;
  const settings = slot.settings;
  const rejected = credentialsRejected(slot);
  // Open DM admits every sender only while no sender is listed (the host's sender policy).
  const openToEveryone = settings.openDm && settings.allowedSenderIds.length === 0;
  const senders =
    settings.allowedSenderIds.length > 0
      ? settings.allowedSenderIds.join(", ")
      : settings.openDm
        ? t("settings.channels.sidecars.openDmOn")
        : t("settings.channels.sidecars.allowedSendersNone");
  const lastError = slot.summary?.lastError ? redactBotChannelSecrets(slot.summary.lastError) : undefined;
  const ownerAlert = slot.ownerAlert ? redactBotChannelSecrets(slot.ownerAlert) : undefined;
  return (
    <div data-sidecar-summary-row={settings.slotId} style={{ display: "flex", flexDirection: "column", gap: 8, minWidth: 0 }}>
      <style>{ROW_CSS}</style>
      <div data-sidecar-summary={settings.slotId} data-sidecar-summary-line="" style={{ alignItems: "center", display: "flex", flexWrap: "nowrap", gap: 8, minWidth: 0, overflow: "hidden" }}>
        <span data-sidecar-name style={{ ...text(13, "var(--fg-primary)", 600), flex: "0 1 auto", minWidth: 0, overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap" }}>{settings.displayName}</span>
        <span data-sidecar-state={state}>
          <StatusPill label={t(STATE_KEY[state])} tone={stateTone(state)} dot />
        </span>
        <span data-sidecar-receipt={receipt ?? "none"} style={{ ...text(12, "var(--fg-secondary)"), flexShrink: 0, whiteSpace: "nowrap" }}>
          {receipt ? t(RECEIPT_KEY[receipt]) : t("settings.channels.sidecars.receipt.none")}
        </span>
        {openToEveryone ? (
          <span data-sidecar-security="open-dm" style={{ ...text(12, "var(--signal-danger)", 600), flexShrink: 0, whiteSpace: "nowrap" }}>{t("settings.channels.sidecars.openDmOn")}</span>
        ) : null}
        {settings.hasBearerToken ? null : (
          <span data-sidecar-security="token-missing" style={{ ...text(12, "var(--signal-danger)", 600), flexShrink: 0, whiteSpace: "nowrap" }}>{t("settings.channels.sidecars.tokenMissing")}</span>
        )}
        {rejected ? (
          <span data-sidecar-security="credentials-rejected" style={{ ...text(12, "var(--signal-danger)", 600), flexShrink: 0, whiteSpace: "nowrap" }}>{t("settings.channels.sidecars.failedCredentials")}</span>
        ) : null}
      </div>
      {ownerAlert ? (
        <p data-sidecar-owner-alert="" role="alert" style={{ ...text(12, "var(--signal-danger)", 600), margin: 0, overflowWrap: "anywhere" }}>{ownerAlert}</p>
      ) : null}
      <details data-sidecar-details>
        <summary style={{ alignItems: "center", display: "inline-flex", gap: 6, ...text(12, "var(--fg-secondary)", 600) }}>
          <Chevron />
          {t("settings.channels.sidecars.details")}
        </summary>
        <div style={{ display: "flex", flexDirection: "column", gap: 6, paddingTop: 8 }}>
          <DetailLine label={t("settings.channels.sidecars.baseUrl")} value={settings.baseUrl} />
          <DetailLine label={t("settings.channels.sidecars.allowedSenders")} value={senders} />
          <DetailLine label={t("settings.channels.sidecars.openDm")} value={settings.openDm ? t("settings.channels.sidecars.openDmOn") : t("settings.channels.sidecars.openDmOff")} />
          <DetailLine label={t("settings.channels.sidecars.allowAttachments")} value={settings.allowAttachments ? t("settings.channels.sidecars.attachmentsOn") : t("settings.channels.sidecars.attachmentsOff")} />
          <DetailLine label={t("settings.channels.sidecars.runtimeMode")} value={runtimeLabel(settings.effectiveRuntimeMode, t)} />
          <DetailLine label={t("settings.channels.sidecars.enabledLabel")} value={settings.enabled ? t("settings.channels.sidecars.enabledOn") : t("settings.channels.sidecars.enabledOff")} />
          <DetailLine label={t("settings.channels.sidecars.bearerToken")} value={settings.hasBearerToken ? t("settings.channels.sidecars.tokenSaved") : t("settings.channels.sidecars.tokenMissing")} />
          <DetailLine label={t("settings.channels.sidecars.pendingInbound")} value={String(slot.pendingInbound)} />
          <DetailLine label={t("settings.channels.sidecars.backpressure")} value={settings.backpressurePolicy} />
          {settings.eventsPath ? <DetailLine label={t("settings.channels.sidecars.path.events")} value={settings.eventsPath} /> : null}
          {settings.healthPath ? <DetailLine label={t("settings.channels.sidecars.path.health")} value={settings.healthPath} /> : null}
          {settings.outboundPath ? <DetailLine label={t("settings.channels.sidecars.path.outbound")} value={settings.outboundPath} /> : null}
          {settings.shutdownPath ? <DetailLine label={t("settings.channels.sidecars.path.shutdown")} value={settings.shutdownPath} /> : null}
          {lastError ? <DetailLine label={t("settings.channels.sidecars.lastError")} value={lastError} /> : null}
        </div>
      </details>
    </div>
  );
}
